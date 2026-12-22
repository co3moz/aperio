//! What a heartbeat is allowed to say, and what happens when it says too much:
//! the binds and limits it declares, token pinning, the self-reported health
//! figures, the ceiling on how many services one connection may carry, and the
//! concurrency limit the dispatcher follows.

use super::super::tests::*;
use super::super::*;
use crate::protocol::TunnelDecl;
use crate::protocol::TunnelMessage;
use crate::state::*;
use crate::test_support::*;
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as TMessage;

// --- Ping handler -----------------------------------------------------------

#[tokio::test]
async fn ping_master_applies_all_binds() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services,
    ref mut version,
    ref mut protocol,
    ..
  } = ping
  {
    let d = &mut services[0];
    d.path_bind = Some("/api".into());
    d.hostname_bind = Some("example.com".into());
    d.hostname_binds = vec!["a.example.com".into(), "b.example.com".into()];
    d.max_concurrent = Some(4);
    d.tcp = true;
    *version = Some("9.9.9".into());
    *protocol = Some(9999);
    d.priority = 7;
    d.bandwidth_bps = Some(1_000_000);
    d.service = Some("svc".into());
    d.public = true;
    d.visitor_auth = Some("user:pass".into());
    d.allowed_ips = vec!["127.0.0.1".into(), "bogus".into()];
    d.tunnels = vec![TunnelDecl {
      custom_name: None,
      name: None,
      target: "127.0.0.1:9".into(),
      protocol: "tcp".into(),
      encrypt: false,
      idle_timeout: None,
    }];
    d.cache = true;
    d.resilience = true;
    d.max_request_body = Some(1000);
    d.response_timeout = Some(30);
    d.webhook_inbox = true;
    d.denied = Some("https://example.com/denied".into());
    d.backend_healthy = false;
  }
  send(&mut ws, &ping).await;
  read_until_pong(&mut ws).await;

  {
    let clients = state.clients.read().await;
    let h = clients.get(&cid).unwrap();
    assert_eq!(h.sole().declared_path.as_deref(), Some("/api"));
    assert_eq!(h.sole().declared_hostnames.len(), 2);
    assert_eq!(h.sole().max_concurrent, Some(4));
    assert!(h.sole().tcp_enabled);
    assert!(h.sole().cache);
    assert!(h.sole().resilience);
    assert!(h.sole().webhook_inbox);
    assert!(h.sole().public);
    assert!(h.sole().visitor_auth.is_some());
    assert_eq!(h.sole().allowed_ips, vec!["127.0.0.1".to_string()]);
    assert!(h.sole().denied.is_some());
    assert_eq!(h.sole().response_timeout, Some(30));
    assert_eq!(h.sole().max_request_body, Some(1000));
    assert_eq!(h.sole().priority, 7);
    assert_eq!(h.sole().service_name.as_deref(), Some("svc"));
    assert_eq!(h.reported_instance_id.as_deref(), Some("self"));
    assert!(!h.sole().backend_healthy);
  }

  // A second, identical Ping exercises the "no change" / warn-once branches
  // and the healthy-again transition.
  let mut ping2 = ping.clone();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping2
  {
    let d = &mut services[0];
    d.backend_healthy = true;
  }
  send(&mut ws, &ping2).await;
  read_until_pong(&mut ws).await;
  assert!(
    state
      .clients
      .write()
      .await
      .get(&cid)
      .unwrap()
      .sole()
      .backend_healthy
  );

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn ping_master_invalid_visitor_and_denied() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    let d = &mut services[0];
    d.visitor_auth = Some("no-colon-here".into()); // invalid creds
    d.denied = Some("ftp://bad".into()); // not http(s) -> filtered
  }
  send(&mut ws, &ping).await;
  read_until_pong(&mut ws).await;

  let clients = state.clients.read().await;
  let h = clients.get(&cid).unwrap();
  assert!(h.sole().visitor_auth.is_none());
  assert!(h.sole().denied.is_none());
}

#[tokio::test]
async fn ping_dynamic_token_denies_public_and_visitor_auth() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let (secret, _id) = make_dynamic_token(&state, false).await;
  let mut ws = connect(&url, &secret).await;
  let cid = wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    let d = &mut services[0];
    d.public = true;
    d.visitor_auth = Some("user:pass".into());
    d.allowed_ips = vec!["10.0.0.0/8".into(), "junk".into()];
  }
  send(&mut ws, &ping).await;
  read_until_pong(&mut ws).await;
  // Second ping to hit the warned-once guards.
  send(&mut ws, &ping).await;
  read_until_pong(&mut ws).await;

  let clients = state.clients.read().await;
  let h = clients.get(&cid).unwrap();
  assert!(!h.sole().public);
  assert!(h.sole().visitor_auth.is_none());
  assert!(h.sole().public_denied_warned);
  assert!(h.sole().visitor_auth_denied_warned);
  assert_eq!(h.sole().allowed_ips, vec!["10.0.0.0/8".to_string()]);
}

/// Every `Notice` the server sends before the next `Pong`.
async fn notices_until_pong(ws: &mut Client) -> Vec<(Option<String>, String)> {
  let mut notices = Vec::new();
  loop {
    if let TMessage::Text(t) = next_frame(ws).await.expect("stream ended before pong") {
      match serde_json::from_str::<TunnelMessage>(&t) {
        Ok(TunnelMessage::Pong { .. }) => return notices,
        Ok(TunnelMessage::Notice { service, message }) => notices.push((service, message)),
        _ => {}
      }
    }
  }
}

#[tokio::test]
async fn a_gate_the_token_cannot_set_is_told_to_the_client_once() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let (secret, _id) = make_dynamic_token(&state, false).await;
  let mut ws = connect(&url, &secret).await;
  wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    services[0].service = Some("web".into());
    services[0].public = true;
  }
  send(&mut ws, &ping).await;
  let notices = notices_until_pong(&mut ws).await;
  assert_eq!(notices.len(), 1, "{notices:?}");
  assert_eq!(notices[0].0.as_deref(), Some("web"));
  assert!(
    notices[0].1.contains("`access: public` was not applied"),
    "{}",
    notices[0].1
  );

  // The log line is said once per connection; so is the notice.
  send(&mut ws, &ping).await;
  assert!(notices_until_pong(&mut ws).await.is_empty());
}

#[tokio::test]
async fn a_service_refused_by_the_closed_default_is_told_why() {
  let mut cfg = test_config();
  cfg.default_access = crate::settings::DefaultAccess::Deny;
  let state = Arc::new(test_state_with(cfg));
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;

  // A web service with a hostname of its own and no `access:`.
  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    services[0].hostname_bind = Some("app.example.com".into());
    services[0].http = true;
  }
  send(&mut ws, &ping).await;
  let notices = notices_until_pong(&mut ws).await;
  assert_eq!(notices.len(), 1, "{notices:?}");
  assert_eq!(notices[0].0, None, "an unnamed service is not named");
  assert!(
    notices[0].1.contains("visitors are refused"),
    "{}",
    notices[0].1
  );
  assert!(notices[0].1.contains("access: public"), "{}", notices[0].1);
}

#[tokio::test]
async fn a_tunnel_carrier_under_the_closed_default_is_not_told_to_open() {
  // A client that only declares tunnels has no web target, so the gate has
  // nothing of it to refuse, and `access: public` would open nothing.
  let mut cfg = test_config();
  cfg.default_access = crate::settings::DefaultAccess::Deny;
  let state = Arc::new(test_state_with(cfg));
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;

  // `base_ping` is such a client: no web target, no `access:`.
  send(&mut ws, &base_ping()).await;
  let notices = notices_until_pong(&mut ws).await;
  assert!(
    !said(&notices).contains("visitors are refused"),
    "{notices:?}"
  );
}

// --- Token pinning ----------------------------------------------------------

/// Waits for the server to end `ws` without ever answering a heartbeat.
async fn expect_closed_without_pong(
  ws: &mut tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
  >,
) {
  loop {
    let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
      .await
      .expect("frame timeout");
    match frame {
      None | Some(Err(_)) | Some(Ok(TMessage::Close(_))) => break,
      Some(Ok(TMessage::Text(t))) => {
        if let Ok(msg) = serde_json::from_str::<TunnelMessage>(&t) {
          assert!(
            !matches!(msg, TunnelMessage::Pong { .. }),
            "unexpected pong from a refused client"
          );
        }
      }
      Some(Ok(_)) => {}
    }
  }
}

fn ping_with_key(key: Option<&str>) -> TunnelMessage {
  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut client_key, ..
  } = ping
  {
    *client_key = key.map(str::to_string);
  }
  ping
}

#[tokio::test]
async fn the_guard_pinning_module_pins_then_refuses_a_keyless_client() {
  let mut cfg = test_config();
  cfg.token_pinning = true;
  let state = Arc::new(test_state_with(cfg));
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_guard_pinning") else {
    return;
  };
  state.modules.load_dynamic_file(&path, true).unwrap();
  let mut settings = aperio_config::server_settings::ServerSettings::default();
  settings.security.token_pinning = true;
  state.modules.apply_settings(&settings);

  let url = start_server(state.clone()).await;
  let (secret, _id) = make_dynamic_token(&state, false).await;

  // First connection pins the device key.
  let mut ws = connect(&url, &secret).await;
  let _cid = wait_client_id(&state).await;
  send(&mut ws, &ping_with_key(Some("device-key-1"))).await;
  read_until_pong(&mut ws).await;
  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;

  // Second connection with no key: the module refuses the client, the
  // server closes the connection.
  let mut ws2 = connect(&url, &secret).await;
  wait_client_id(&state).await;
  send(&mut ws2, &ping_with_key(None)).await;
  expect_closed_without_pong(&mut ws2).await;
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn token_pinning_without_its_module_refuses_dynamic_token_clients() {
  let mut cfg = test_config();
  cfg.token_pinning = true;
  let state = Arc::new(test_state_with(cfg));
  let url = start_server(state.clone()).await;
  let (secret, _id) = make_dynamic_token(&state, false).await;

  // The setting is on and nothing enforces it: refused, never admitted
  // unpinned.
  let mut ws = connect(&url, &secret).await;
  wait_client_id(&state).await;
  send(&mut ws, &ping_with_key(Some("device-key-1"))).await;
  expect_closed_without_pong(&mut ws).await;
  wait_no_clients(&state).await;
}

// --- disconnect cleanup -----------------------------------------------------

#[tokio::test]
async fn disconnect_drains_all_owned_state() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  // Seed owned entries across every map.
  let (preq_tx, _preq_rx) = oneshot::channel::<TunnelResponse>();
  state.pending_requests.lock().await.insert(
    "p1".into(),
    PendingRequest {
      tx: preq_tx,
      client_id: cid.clone(),
    },
  );
  let (pup_tx, _pup_rx) = oneshot::channel::<TunnelResponse>();
  state.pending_upgrades.lock().await.insert(
    "u1".into(),
    PendingRequest {
      tx: pup_tx,
      client_id: cid.clone(),
    },
  );
  let (rs_tx, _rs_rx) = mpsc::channel::<Result<BodyFrame, std::io::Error>>(4);
  state.response_streams.lock().await.insert(
    "r1".into(),
    ResponseStreamHandle {
      tx: crate::state::test_pump(rs_tx),
      client_id: cid.clone(),
    },
  );
  let (tcp_tx, mut tcp_rx) = mpsc::channel::<TcpConsumerMsg>(4);
  state.tcp_streams.lock().await.insert(
    "t1".into(),
    TcpStreamHandle {
      tx: crate::state::test_pump(tcp_tx),
      client_id: cid.clone(),
    },
  );
  let (udp_tx, mut udp_rx) = mpsc::channel::<TcpConsumerMsg>(4);
  state.udp_streams.lock().await.insert(
    "d1".into(),
    crate::state::UdpStreamHandle {
      public: None,
      tx: udp_tx,
      client_id: cid.clone(),
    },
  );
  let (wss_tx, mut wss_rx) = mpsc::channel::<WsStreamMessage>(4);
  state.ws_streams.lock().await.insert(
    "w1".into(),
    WsStreamHandle {
      tx: crate::state::test_pump(wss_tx),
      client_id: cid.clone(),
    },
  );
  // A foreign entry that must survive.
  let (foreign_tx, _foreign_rx) = mpsc::channel::<TcpConsumerMsg>(4);
  state.tcp_streams.lock().await.insert(
    "keep".into(),
    TcpStreamHandle {
      tx: crate::state::test_pump(foreign_tx),
      client_id: "foreign".into(),
    },
  );

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;

  // Give cleanup a moment to drain the maps.
  for _ in 0..200 {
    if state.pending_requests.lock().await.is_empty()
      && state.pending_upgrades.lock().await.is_empty()
      && state.response_streams.lock().await.is_empty()
      && state.udp_streams.lock().await.is_empty()
      && state.ws_streams.lock().await.is_empty()
      && !state.tcp_streams.lock().await.contains_key("t1")
    {
      break;
    }
    tokio::time::sleep(Duration::from_millis(5)).await;
  }

  assert!(state.pending_requests.lock().await.is_empty());
  assert!(state.pending_upgrades.lock().await.is_empty());
  assert!(state.response_streams.lock().await.is_empty());
  assert!(!state.tcp_streams.lock().await.contains_key("t1"));
  assert!(state.tcp_streams.lock().await.contains_key("keep")); // foreign kept
  assert!(state.udp_streams.lock().await.is_empty());
  assert!(state.ws_streams.lock().await.is_empty());
  // Consumers were signalled Close.
  assert!(matches!(tcp_rx.recv().await, Some(TcpConsumerMsg::Close)));
  assert!(matches!(udp_rx.recv().await, Some(TcpConsumerMsg::Close)));
  assert!(matches!(wss_rx.recv().await, Some(WsStreamMessage::Close)));
  // Tunnel slot released.
  assert_eq!(
    state
      .active_tunnel_count
      .load(std::sync::atomic::Ordering::SeqCst),
    0
  );
}

// --- self-reported client health (planned_features #37) ---------------------

#[tokio::test]
async fn a_v8_ping_declaring_one_service_is_the_shape_that_already_worked() {
  // The list is authoritative when present, and one entry has to mean exactly
  // what the top-level fields have always meant, or the two spellings would
  // half-agree and every later step of #46 would be built on the difference.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = vec![crate::protocol::ServiceDecl {
      hostname_bind: Some("one.e2e.local".into()),
      ..Default::default()
    }];
  }
  send(&mut ws, &ping).await;

  let id = wait_client_id(&state).await;
  let _ = read_until_pong(&mut ws).await;
  assert!(
    state.clients.read().await.contains_key(&id),
    "a one-service declaration is served, not refused"
  );
}

/// The reconnect wait in `proxy/forward.rs` sleeps on `client_connected`
/// and re-asks `route_exists` each time it changes. The socket opening set
/// the flag once, before any bind existed, so a waiter woke to no route and
/// then slept until the gateway timeout: the flag was already `true` and
/// nothing said it again. The first heartbeat is where the route appears,
/// and it has to be the second thing that says so.
#[tokio::test]
async fn the_first_heartbeat_wakes_whoever_is_waiting_for_the_route() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;

  // Subscribed after the connect notification, exactly like a request that
  // woke on it, found nothing declared, and went back to waiting.
  let mut rx = state.client_connected.subscribe();
  rx.mark_unchanged();

  send(&mut ws, &base_ping()).await;
  tokio::time::timeout(Duration::from_secs(2), rx.changed())
    .await
    .expect("the first heartbeat must notify the reconnect waiters")
    .unwrap();
  assert!(*rx.borrow());
  let _ = read_until_pong(&mut ws).await;

  // A later heartbeat changes nothing a waiter is waiting for, so it stays
  // quiet: the route it declares is the route that already exists.
  rx.mark_unchanged();
  send(&mut ws, &base_ping()).await;
  let _ = read_until_pong(&mut ws).await;
  assert!(
    tokio::time::timeout(Duration::from_millis(200), rx.changed())
      .await
      .is_err(),
    "a second heartbeat is not a new route"
  );
}

#[tokio::test]
async fn a_ping_carrying_client_health_stores_it_on_the_handle() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut cpu_percent,
    ref mut rss_bytes,
    ref mut rtt_ms,
    ref mut jitter_ms,
    ref mut reconnects,
    ..
  } = ping
  {
    *cpu_percent = Some(12.5);
    *rss_bytes = Some(48 * 1024 * 1024);
    *rtt_ms = Some(23);
    *jitter_ms = Some(4);
    *reconnects = Some(2);
  }
  send(&mut ws, &ping).await;

  let id = wait_client_id(&state).await;
  let _ = read_until_pong(&mut ws).await;
  let clients = state.clients.read().await;
  let handle = clients.get(&id).expect("the client is registered");
  assert_eq!(handle.cpu_percent, Some(12.5));
  assert_eq!(handle.rss_bytes, Some(48 * 1024 * 1024));
  assert_eq!(handle.rtt_ms, Some(23));
  assert_eq!(handle.jitter_ms, Some(4));
  assert_eq!(handle.reconnects, Some(2));
}

#[tokio::test]
async fn a_client_that_stops_reporting_shows_nothing_rather_than_a_stale_value() {
  // An older client, or a platform where a figure cannot be read, omits it.
  // Keeping the last value would let a number age silently while looking live.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;

  let mut p = base_ping();
  if let TunnelMessage::Ping {
    ref mut rtt_ms,
    ref mut cpu_percent,
    ..
  } = p
  {
    *rtt_ms = Some(99);
    *cpu_percent = Some(50.0);
  }
  send(&mut ws, &p).await;
  let id = wait_client_id(&state).await;
  let _ = read_until_pong(&mut ws).await;
  assert_eq!(
    state.clients.read().await.get(&id).unwrap().rtt_ms,
    Some(99)
  );

  send(&mut ws, &base_ping()).await;
  let _ = read_until_pong(&mut ws).await;
  let clients = state.clients.read().await;
  let handle = clients.get(&id).unwrap();
  assert_eq!(handle.rtt_ms, None, "the absence is stored, not ignored");
  assert_eq!(handle.cpu_percent, None);
}

// A declaration is bounded before anything is built from it
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_service_list_past_the_ceiling_is_refused_before_it_is_walked() {
  // Everything the Ping does with this list is proportional to its length,
  // some of it quadratic, all of it under the `clients` write lock, and the
  // allocation at the end is one `ServiceState` per entry. A 20 MB frame holds
  // several million `{}` entries, so without a bound one authenticated client
  // could hold that lock through a quadratic pass over them, blocking every
  // other client and every dashboard request, and then ask for the memory.
  //
  // Refused rather than truncated: serving the first 256 of a longer list is a
  // connection that establishes and then serves less than it was told to.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = (0..MAX_DECLARED_SERVICES + 1)
      .map(|i| crate::protocol::ServiceDecl {
        service: Some(format!("svc{i}")),
        ..Default::default()
      })
      .collect();
  }
  send(&mut ws, &ping).await;

  // The connection goes, and the services were never built.
  wait_no_clients(&state).await;
  assert!(state.clients.read().await.get(&cid).is_none());
}

#[tokio::test]
async fn a_list_at_the_ceiling_is_served() {
  // The other half: the bound is a fence around a failure mode, not a limit
  // anybody legitimate is meant to feel.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = (0..MAX_DECLARED_SERVICES)
      .map(|i| crate::protocol::ServiceDecl {
        service: Some(format!("svc{i}")),
        ..Default::default()
      })
      .collect();
  }
  send(&mut ws, &ping).await;
  read_until_pong(&mut ws).await;
  assert_eq!(
    state.clients.read().await.get(&cid).unwrap().services.len(),
    MAX_DECLARED_SERVICES
  );

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

// ---------------------------------------------------------------------------
// The concurrency limit follows the client that announces it (#65, #121)
// ---------------------------------------------------------------------------

/// A Ping declaring `n` as this connection's concurrency limit.
fn ping_with_concurrency(n: u32) -> TunnelMessage {
  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    let d = &mut services[0];
    d.max_concurrent = Some(n);
  }
  ping
}

/// (enforced limit, permits the semaphore is handing out) for the sole service.
async fn concurrency_of(state: &AppState, cid: &str) -> (Option<u32>, Option<usize>) {
  let clients = state.clients.write().await;
  let service = clients.get(cid).unwrap().sole();
  (
    service.max_concurrent,
    service
      .inflight_limiter
      .as_ref()
      .map(|l| l.available_permits()),
  )
}

#[tokio::test]
async fn a_lowered_concurrency_limit_reaches_the_dispatcher() {
  // `adaptive_concurrency` exists so a client whose backend has fallen behind
  // stops being sent work it cannot do, and the three answers that buys, the
  // server holding the request, handing it to a healthier client, or asking
  // for capacity, are all the server's to make. It could make none of them:
  // the limiter was built on the first Ping that named a number and never
  // moved again, so a client announcing 8 and then 4 was still dispatched 8.
  // The excess queued on the struggling client instead, which is the one place
  // the feature's own documentation says is the wrong place for it.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  send(&mut ws, &ping_with_concurrency(8)).await;
  read_until_pong(&mut ws).await;
  assert_eq!(concurrency_of(&state, &cid).await, (Some(8), Some(8)));

  send(&mut ws, &ping_with_concurrency(4)).await;
  read_until_pong(&mut ws).await;
  assert_eq!(concurrency_of(&state, &cid).await, (Some(4), Some(4)));

  // And back up when the backend recovers, one step at a time, the way the
  // client's own additive increase moves it.
  send(&mut ws, &ping_with_concurrency(5)).await;
  read_until_pong(&mut ws).await;
  assert_eq!(concurrency_of(&state, &cid).await, (Some(5), Some(5)));

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn a_client_cannot_climb_above_the_limit_it_first_announced() {
  // The band is the operator's: this lowers a ceiling under pressure, it does
  // not raise one. Without the clamp a peer could announce an ever-growing
  // number and talk its way into more concurrency than its config asked for,
  // and a legitimate raise already arrives the right way: a client whose file
  // changed opens another connection for it, where the new number is the first.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  send(&mut ws, &ping_with_concurrency(4)).await;
  read_until_pong(&mut ws).await;
  send(&mut ws, &ping_with_concurrency(9999)).await;
  read_until_pong(&mut ws).await;
  assert_eq!(concurrency_of(&state, &cid).await, (Some(4), Some(4)));

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

#[tokio::test]
async fn a_shrink_under_load_reports_what_it_could_actually_take() {
  // Forgetting permits takes at most what is free, so a shrink while requests
  // are in flight takes fewer than it asked for. What matters is that the
  // number on screen is the one the semaphore is enforcing: the alternative
  // puts a client at 1 in the dashboard while the dispatcher still sends it 4,
  // and the autoscaler reads that same pair to decide whether to add capacity.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;

  send(&mut ws, &ping_with_concurrency(4)).await;
  read_until_pong(&mut ws).await;

  // Three of the four permits are out with in-flight requests.
  let limiter = {
    let clients = state.clients.write().await;
    clients
      .get(&cid)
      .unwrap()
      .sole()
      .inflight_limiter
      .clone()
      .unwrap()
  };
  let held = limiter.clone().acquire_many_owned(3).await.unwrap();

  // The client asks to drop to 1, so it wants three permits gone; only one is
  // free to take.
  send(&mut ws, &ping_with_concurrency(1)).await;
  read_until_pong(&mut ws).await;
  assert_eq!(concurrency_of(&state, &cid).await, (Some(3), Some(0)));

  // The requests finish, and the next heartbeat takes the rest.
  drop(held);
  send(&mut ws, &ping_with_concurrency(1)).await;
  read_until_pong(&mut ws).await;
  assert_eq!(concurrency_of(&state, &cid).await, (Some(1), Some(1)));

  ws.close(None).await.unwrap();
  wait_no_clients(&state).await;
}

// --- server-side serving ----------------------------------------------------

/// Builds a state whose operator has named `targets` as reachable directly.
fn state_allowing(targets: &str) -> Arc<AppState> {
  let mut cfg = test_config();
  cfg.server_side_targets = crate::outbound::parse_patterns(targets).expect("valid patterns");
  Arc::new(test_state_with(cfg))
}

/// A token that may ask for it, and a target the operator named: the service
/// is served from the server.
#[tokio::test]
async fn a_permitted_target_is_served_from_the_server() {
  let state = state_allowing("10.0.0.0/8");
  let url = start_server(state.clone()).await;
  let secret = {
    let mut store = state.token_store.lock().await;
    let (_rec, secret) = store
      .create(crate::store::tokens::TokenSpec {
        name: "ss".into(),
        allow_server_side: true,
        ..Default::default()
      })
      .expect("the test store can be written to");
    secret
  };
  let mut ws = connect(&url, &secret).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = vec![crate::protocol::ServiceDecl {
      server_side_target: Some("http://10.1.2.3:8080".into()),
      ..Default::default()
    }];
  }
  send(&mut ws, &ping).await;
  let cid = wait_client_id(&state).await;
  read_until_pong(&mut ws).await;

  let clients = state.clients.read().await;
  let h = clients.get(&cid).unwrap();
  assert_eq!(
    h.sole().server_side_target.as_deref(),
    Some("http://10.1.2.3:8080"),
    "the target the operator permitted should be what the server dials"
  );
  assert!(h.sole().server_side_refused.is_none());
}

/// The token gates the asking, and a token that may not ask is refused even
/// when the operator's list would have allowed the address.
#[tokio::test]
async fn a_token_without_the_permission_is_refused_and_not_relayed() {
  let state = state_allowing("10.0.0.0/8");
  let url = start_server(state.clone()).await;
  let (secret, _id) = make_dynamic_token(&state, false).await;
  let mut ws = connect(&url, &secret).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = vec![crate::protocol::ServiceDecl {
      server_side_target: Some("http://10.1.2.3:8080".into()),
      ..Default::default()
    }];
  }
  send(&mut ws, &ping).await;
  let cid = wait_client_id(&state).await;
  read_until_pong(&mut ws).await;

  let clients = state.clients.read().await;
  let h = clients.get(&cid).unwrap();
  assert!(h.sole().server_side_target.is_none());
  let why = h
    .sole()
    .server_side_refused
    .as_deref()
    .expect("a refusal, not a silent relay");
  assert!(
    why.contains("allow_server_side"),
    "the refusal should name the permission that is missing: {why}"
  );
}

/// A target the operator never named is refused, and the refusal says so.
///
/// The service is then excluded from routing rather than relayed, which
/// `select.rs` enforces: relaying looks kind and is not, since a client asking
/// for this usually cannot reach the target itself.
#[tokio::test]
async fn a_target_outside_the_operators_list_is_refused() {
  let state = state_allowing("10.0.0.0/8");
  let url = start_server(state.clone()).await;
  let secret = {
    let mut store = state.token_store.lock().await;
    let (_rec, secret) = store
      .create(crate::store::tokens::TokenSpec {
        name: "ss".into(),
        allow_server_side: true,
        ..Default::default()
      })
      .expect("the test store can be written to");
    secret
  };
  let mut ws = connect(&url, &secret).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = vec![crate::protocol::ServiceDecl {
      hostname_bind: Some("ss.e2e.local".into()),
      server_side_target: Some("http://192.168.9.9:8080".into()),
      ..Default::default()
    }];
  }
  send(&mut ws, &ping).await;
  let cid = wait_client_id(&state).await;
  read_until_pong(&mut ws).await;

  {
    let clients = state.clients.read().await;
    let h = clients.get(&cid).unwrap();
    assert!(h.sole().server_side_target.is_none());
    let why = h.sole().server_side_refused.as_deref().expect("refused");
    assert!(why.contains("not on server_side_targets"), "{why}");
  }

  // And it is not routed: a refused service answers as an unclaimed route
  // does, rather than quietly falling back to the tunnel.
  let picked = crate::routing::select::pick_proxy_client(
    &state,
    "/",
    Some("ss.e2e.local"),
    None,
    None,
    Some("127.0.0.1".parse().unwrap()),
    None,
  )
  .await;
  assert!(
    matches!(picked, crate::routing::select::PickOutcome::NoRoute),
    "a refused service must not be routed to"
  );
}

// --- what a client calls itself -------------------------------------------

/// Sends a Ping declaring `name` and returns the handle's stored value.
async fn name_after_ping(name: Option<&str>) -> (Arc<AppState>, String, Option<String>) {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    name: ref mut declared,
    ..
  } = ping
  {
    *declared = name.map(str::to_string);
  }
  send(&mut ws, &ping).await;
  let cid = wait_client_id(&state).await;
  read_until_pong(&mut ws).await;
  let stored = state
    .clients
    .read()
    .await
    .get(&cid)
    .and_then(|h| h.declared_name.clone());
  (state, cid, stored)
}

#[tokio::test]
async fn a_client_that_names_itself_is_shown_by_that_name() {
  let (_s, _cid, stored) = name_after_ping(Some("eu_server_1")).await;
  assert_eq!(stored.as_deref(), Some("eu_server_1"));
}

/// A name that is not one is dropped rather than shown.
///
/// It arrives on every heartbeat from a party the server trusts for nothing
/// else, and it reaches the dashboard, the logs and an operator's eye. A name
/// is only worth having if it is the name, so an unusable one leaves the
/// client showing its id, which is what it did before.
#[tokio::test]
async fn a_name_that_does_not_validate_is_dropped_rather_than_shown() {
  for bad in ["Has Spaces", "UPPER", "with-hyphen", "", "  "] {
    let (_s, _cid, stored) = name_after_ping(Some(bad)).await;
    assert_eq!(stored, None, "{bad:?} should not have been kept");
  }
}

#[tokio::test]
async fn a_client_that_sends_no_name_keeps_showing_its_id() {
  let (_s, _cid, stored) = name_after_ping(None).await;
  assert_eq!(stored, None);
}

/// The name is a label, and nothing addresses the client by it.
///
/// This is the property the whole design rests on: `client_id` stays the
/// identity because failover and `binds:` need one value per process,
/// and a name is shared by replicas on purpose. Two connections calling
/// themselves the same thing must therefore stay two connections.
#[tokio::test]
async fn two_clients_may_share_a_name_and_stay_two_clients() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut first = connect(&url, "test").await;
  let mut second = connect(&url, "test").await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    name: ref mut declared,
    ..
  } = ping
  {
    *declared = Some("eu_server".to_string());
  }
  send(&mut first, &ping).await;
  read_until_pong(&mut first).await;
  send(&mut second, &ping).await;
  read_until_pong(&mut second).await;

  let clients = state.clients.read().await;
  let named: Vec<&String> = clients
    .iter()
    .filter(|(_, h)| h.declared_name.as_deref() == Some("eu_server"))
    .map(|(id, _)| id)
    .collect();
  assert_eq!(
    named.len(),
    2,
    "a shared name must not merge two connections into one"
  );
}

#[tokio::test]
async fn a_service_whose_hostname_a_site_gates_is_told_its_access_does_not_decide() {
  let mut cfg = test_config();
  cfg.sites =
    crate::test_support::sites("- hostname: app.example.com\n  access: {method: aperio}\n");
  let state = Arc::new(test_state_with(cfg));
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    services[0].service = Some("web".into());
    services[0].hostname_bind = Some("app.example.com".into());
    services[0].public = true;
  }
  send(&mut ws, &ping).await;
  let notices = notices_until_pong(&mut ws).await;
  assert_eq!(notices.len(), 1, "{notices:?}");
  assert!(
    notices[0]
      .1
      .contains("is not what decides who reaches app.example.com"),
    "{}",
    notices[0].1
  );
  send(&mut ws, &ping).await;
  assert!(notices_until_pong(&mut ws).await.is_empty(), "said once");
}

/// A ping declaring one service with these hostname binds, serving HTTP.
fn ping_with_hostnames(hostname: Option<&str>, http: bool) -> TunnelMessage {
  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    services[0].service = Some("web".into());
    services[0].hostname_bind = hostname.map(str::to_string);
    services[0].http = http;
    services[0].public = true;
  }
  ping
}

#[tokio::test]
async fn a_star_hostname_asks_for_every_hostname_and_a_master_token_may() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  let cid = wait_client_id(&state).await;
  send(&mut ws, &ping_with_hostnames(Some("*"), true)).await;
  assert!(
    notices_until_pong(&mut ws).await.is_empty(),
    "nothing to say"
  );
  let clients = state.clients.read().await;
  let s = clients.get(&cid).unwrap().sole();
  assert!(s.catch_all);
  assert!(s.effective_hostnames().is_empty(), "`*` is not a hostname");
}

#[tokio::test]
async fn a_token_limited_to_hostnames_may_not_claim_all_of_them() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let (secret, _) = {
    let mut store = state.token_store.lock().await;
    let (rec, secret) = store
      .create(crate::store::tokens::TokenSpec {
        name: "fenced".into(),
        hostnames: vec!["app.example.com".into()],
        allow_public: true,
        ..Default::default()
      })
      .unwrap();
    (secret, rec.id)
  };
  let mut ws = connect(&url, &secret).await;
  let cid = wait_client_id(&state).await;
  send(&mut ws, &ping_with_hostnames(Some("*"), true)).await;
  let notices = notices_until_pong(&mut ws).await;
  assert_eq!(notices.len(), 1, "{notices:?}");
  assert!(notices[0].1.contains("was not applied"), "{}", notices[0].1);
  assert!(
    !state
      .clients
      .read()
      .await
      .get(&cid)
      .unwrap()
      .sole()
      .catch_all
  );
}

#[tokio::test]
async fn a_web_service_with_no_hostname_is_told_nothing_routes_to_it() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;
  send(&mut ws, &ping_with_hostnames(None, true)).await;
  let notices = notices_until_pong(&mut ws).await;
  assert_eq!(notices.len(), 1, "{notices:?}");
  assert!(
    notices[0].1.contains("nothing routes to this service"),
    "{}",
    notices[0].1
  );
  send(&mut ws, &ping_with_hostnames(None, true)).await;
  assert!(notices_until_pong(&mut ws).await.is_empty(), "said once");
}

#[tokio::test]
async fn a_carrier_with_no_web_target_is_not_told() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;
  send(&mut ws, &ping_with_hostnames(None, false)).await;
  assert!(notices_until_pong(&mut ws).await.is_empty());
}

// --- what the server does not apply is said to the client ------------------

/// The text of every notice, for a `contains` over all of them.
fn said(notices: &[(Option<String>, String)]) -> String {
  notices
    .iter()
    .map(|(_, m)| m.as_str())
    .collect::<Vec<_>>()
    .join("\n")
}

/// A client asks for features the server has off: the response cache,
/// serve-stale, autoscaling; and writes an allowlist entry that is not an
/// address. Each is said to the client, by name, the first time only.
#[tokio::test]
async fn every_feature_the_server_does_not_apply_is_told_to_the_client_once() {
  // The test configuration has the cache and autoscaling off.
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let mut ws = connect(&url, "test").await;
  wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    let d = &mut services[0];
    d.service = Some("web".into());
    d.cache = true;
    d.resilience = true;
    d.allowed_ips = vec!["10.0.0.0/8".into(), "not-an-ip".into()];
    d.scaling = Some(
      serde_json::from_value(serde_json::json!({"url": "https://scale.example.com/up"}))
        .expect("a scaling block"),
    );
  }
  send(&mut ws, &ping).await;
  let notices = notices_until_pong(&mut ws).await;
  let text = said(&notices);
  assert!(text.contains("`cache:` is not applied"), "{text}");
  assert!(text.contains("`cache.offline` is not applied"), "{text}");
  assert!(text.contains("`allowed_ips` entries not-an-ip"), "{text}");
  assert!(text.contains("`scaling:` is not applied"), "{text}");
  assert!(
    notices.iter().all(|(s, _)| s.as_deref() == Some("web")),
    "each names its service: {notices:?}"
  );

  // The next heartbeat repeats the declaration, and says nothing new.
  send(&mut ws, &ping).await;
  assert!(notices_until_pong(&mut ws).await.is_empty());
}

/// A hostname the token does not grant is dropped, and the client hears
/// which one, rather than finding its route answering 504.
#[tokio::test]
async fn a_hostname_the_token_does_not_grant_is_told_to_the_client() {
  let state = Arc::new(test_state());
  let url = start_server(state.clone()).await;
  let secret = {
    let mut store = state.token_store.lock().await;
    store
      .create(crate::store::tokens::TokenSpec {
        name: "narrow".into(),
        hostnames: vec!["a.example.com".into()],
        ..Default::default()
      })
      .expect("the test store can be written to")
      .1
  };
  let mut ws = connect(&url, &secret).await;
  wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    services[0].hostname_binds = vec!["a.example.com".into(), "b.example.com".into()];
  }
  send(&mut ws, &ping).await;
  let text = said(&notices_until_pong(&mut ws).await);
  assert!(
    text.contains("`hostname: b.example.com` was not applied"),
    "{text}"
  );
  assert!(!text.contains("a.example.com"), "{text}");
  send(&mut ws, &ping).await;
  assert!(notices_until_pong(&mut ws).await.is_empty());
}

/// A refused `server_side` is the client's to hear too: its service is not
/// routed, which looks like an outage from the client's side otherwise.
#[tokio::test]
async fn a_refused_server_side_is_told_to_the_client() {
  let state = state_allowing("10.0.0.0/8");
  let url = start_server(state.clone()).await;
  let (secret, _id) = make_dynamic_token(&state, false).await;
  let mut ws = connect(&url, &secret).await;
  wait_client_id(&state).await;

  let mut ping = base_ping();
  if let TunnelMessage::Ping {
    ref mut services, ..
  } = ping
  {
    *services = vec![crate::protocol::ServiceDecl {
      server_side_target: Some("http://10.1.2.3:8080".into()),
      ..Default::default()
    }];
  }
  send(&mut ws, &ping).await;
  let text = said(&notices_until_pong(&mut ws).await);
  assert!(text.contains("`server_side` is refused"), "{text}");
  assert!(text.contains("allow_server_side"), "{text}");
}
