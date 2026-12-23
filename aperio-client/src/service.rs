//! One tunnel connection, from the dial to the read loop: the reconnect loop,
//! the heartbeat, the backend health probes and the forwarding state. The
//! supervisor spawns one task per connection and then talks to it: a changed
//! configuration is a new list of services for the connection that is up, and
//! only what a connection is opened with needs another one.
//!
//! Split by what each piece is about, leaving [`run_service`] itself here
//! because it *is* the connection: the reconnect loop, the handshake, and the
//! dispatch loop that reads a frame and finds the service it belongs to.
//!
//! - [`member`] is what the supervisor hands a connection: the services it
//!   carries, the link it is opened with, and how it is asked to go.
//! - [`carried`] is that list on one connection, and how a frame finds its
//!   service in it.
//! - [`startup`] is the gates a connection passes before its first dial.
//! - [`heartbeat`] is what the connection says about itself every few seconds,
//!   and where a changed list and a request to go take effect.
//! - [`open`] counts what is open on a connection, which is what its closing
//!   waits on.
//! - [`writer`] is the write half of an established connection, the mirror of
//!   [`dispatch`].
//! - [`spec`] is what a service is once the config has been resolved, plus the
//!   process-wide state every service task shares and the lifecycle gates
//!   (`depends_on`, drain, idle retirement) that run around it.
//! - [`connect`] is what has to be settled per service before a connection can
//!   serve it: its backend health, the visitor gate this server will accept,
//!   the connection ceiling, and how a request reaches its backend.
//! - [`dispatch`] is the read loop itself: one frame in, the work it names
//!   dispatched, and the two things the reconnect loop needs when it ends.
//! - [`relay`] is that loop's delivery side, the four helpers that hand a
//!   frame to a TCP, UDP or WebSocket stream without blocking it.
//! - [`device_key`] is the trust-on-first-use key this client identifies with.
//!
//! Everything is re-exported, so `crate::service::Thing` resolves where it did.

pub(crate) mod carried;
pub(crate) mod connect;
pub(crate) mod device_key;
pub(crate) mod dispatch;
pub(crate) mod heartbeat;
pub(crate) mod member;
pub(crate) mod open;
pub(crate) mod relay;
pub(crate) mod spec;
pub(crate) mod startup;
pub(crate) mod writer;

pub(crate) use carried::*;
pub(crate) use connect::*;
pub(crate) use device_key::*;
pub(crate) use heartbeat::*;
pub(crate) use member::*;
pub(crate) use open::*;
pub(crate) use relay::*;
pub(crate) use spec::*;

use base64::prelude::*;
use futures_util::stream::StreamExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, mpsc, watch};
use tokio_tungstenite::tungstenite::{
  client::IntoClientRequest,
  http::HeaderValue,
  protocol::{Message, WebSocketConfig},
};
use tracing::{error, info, warn};

use crate::events::{self, Event, Reason};
use crate::protocol::{
  FRAME_REQUEST_CHUNK, FRAME_REQUEST_FULL, FRAME_REQUEST_FULL_ZLIB, FRAME_RESPONSE_FULL,
  FRAME_RESPONSE_FULL_ZLIB, PROTOCOL_VERSION, TunnelDecl, TunnelMessage, compress_frame,
  decode_binary_frame, decompress_frame, encode_binary_frame, split_full_response,
};
use crate::proxy::http::{
  ForwardContext, ForwardRequest, HeaderTransform, handle_incoming_request,
};
use crate::proxy::ws::{WsStreamHandle, handle_upgrade_request};
use crate::tcp::{TcpStreamHandle, handle_tcp_open};
use crate::udp::{UdpStreamHandle, handle_udp_open};
use crate::upload::{Fed, UploadFeeder};

/// What one connection's task runs on.
pub(crate) struct Connection {
  pub(crate) link: Link,
  /// The services to carry, which the supervisor may change at any time.
  pub(crate) members: watch::Receiver<Members>,
  pub(crate) shared: Shared,
  pub(crate) stop: watch::Receiver<Stop>,
  /// This connection's number in its service's pool, from one.
  pub(crate) index: u32,
  pub(crate) ceiling: ConnectionCeiling,
  pub(crate) progress: Arc<Progress>,
}

/// Runs one tunnel connection until the process shuts down or the supervisor
/// asks it to go.
pub(crate) async fn run_service(connection: Connection) {
  let Connection {
    link,
    mut members,
    shared,
    mut stop,
    index,
    ceiling,
    progress,
  } = connection;
  let first: Members = members.borrow_and_update().clone();
  let ready = tokio::select! {
    ready = startup::prepare(&first, &shared, index, &ceiling) => ready,
    // Nothing is open yet, so there is nothing to wait for.
    _ = asked_to_go(&mut stop) => false,
  };
  if !ready {
    return;
  }
  // The backend is probed from here on, connected or not: what a server is
  // told on the first heartbeat is what is already known.
  for member in first.iter() {
    member.probe.start();
  }
  // This connection's view of each service, kept across reconnects.
  let runtimes = Arc::new(std::sync::Mutex::new(Runtimes::default()));
  let named = members.clone();
  let label = || label_of(named.borrow().iter().map(|m| &m.spec));
  let labels = || -> Vec<String> { named.borrow().iter().map(|m| m.spec.label()).collect() };
  let refused = |reason: Reason, message: &dyn std::fmt::Display| {
    events::emit(|| Event::Refused {
      services: labels(),
      reason,
      message: message.to_string(),
      server_version: None,
    });
  };

  // Reconnection Loop. Retries use exponential backoff with jitter so that a
  // fleet of clients does not stampede the server after a restart; the
  // counter resets once a connection proves stable.
  let mut reconnect_attempt: u32 = 0;
  // Set when the server announces a graceful shutdown: the next reconnect
  // skips the exponential backoff (one short jittered delay instead).
  let mut fast_reconnect = false;
  // Set when the server refused the handshake as full (`503`): a known,
  // transient refusal, retried at a steady short pace rather than doubling
  // towards the ceiling (`planned_features.md` #156).
  let mut server_full = false;
  // A connection an elastic pool opened past its floor exists because the pool
  // had load to spread and assumed the server had room. When the server says
  // it has none (`503`: its tunnel limit, or the organization's client quota)
  // this one gives the slot back by not waiting for it: it stands down rather
  // than queueing, and the pool asks again later if the load stays. A floor
  // connection, or one of a fixed pool, is one the file asked for and keeps
  // retrying as before.
  let yields_when_full = link.connections_min < link.connections && index > link.connections_min;
  // Index into `link.ws_urls` for cross-server failover: advanced after each
  // failed/dropped connection so the client rotates across the server fleet.
  let mut server_idx = 0usize;
  // This connection's candidate servers: the configured list, plus whatever
  // the servers on it announce. Owned here rather than on the link because it
  // grows at runtime.
  let mut ws_urls: Vec<String> = link.ws_urls.clone();
  // Self-reported health for this connection: the ping task fills it in, the
  // read loop times the pongs, and the reconnect counter lives across
  // attempts, which is the point of it.
  let health_report = Arc::new(crate::health_report::HealthReport::default());
  let mut connected_once = false;
  'outer: loop {
    if *stop.borrow() != Stop::No {
      break;
    }
    exit_if_shutting_down(&shared).await;

    let current_ws = ws_urls
      .get(server_idx % ws_urls.len().max(1))
      .cloned()
      .unwrap_or_else(|| link.ws_url.clone());
    info!(
      "[{}] Connecting to Aperio Server at: {}...",
      label(),
      current_ws
    );
    events::emit(|| Event::Connecting {
      services: labels(),
      server: current_ws.clone(),
    });

    let ws_req_result = current_ws.into_client_request();
    let ws_req = match ws_req_result {
      Ok(mut req) => {
        // Set Authorization Token Header securely (avoids leaking token in query params / logs)
        match HeaderValue::from_str(&format!("Bearer {}", link.token)) {
          Ok(val) => {
            req.headers_mut().insert("Authorization", val);
            // Announce the process-wide instance group so the server can group
            // this process's connections and share one random hostname across
            // them. Non-secret; safe as a plain header.
            if let Ok(g) = HeaderValue::from_str(&link.instance_group) {
              req.headers_mut().insert("x-aperio-instance", g);
            }
            // Announce required and optional server modules for this connection
            // so the server can activate approved on-demand modules or reject
            // with HTTP 424 when a hard requirement is unavailable.
            if !link.requires.is_empty()
              && let Ok(val) = HeaderValue::from_str(&link.requires.join(","))
            {
              req
                .headers_mut()
                .insert(aperio_config::REQUIRE_MODULES_HEADER, val);
            }
            Ok(req)
          }
          Err(e) => Err(format!("Invalid token header format: {:?}", e)),
        }
      }
      Err(e) => Err(format!("Failed to construct connection request: {:?}", e)),
    };

    match ws_req {
      Ok(req) => {
        // Built from the default rather than as a literal: the config struct
        // is non-exhaustive, so its future fields keep their own defaults.
        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(link.max_message_size);
        ws_config.max_frame_size = Some(link.max_message_size);
        // Dial under the cancel signal so a shutdown aborts an in-progress
        // connect/handshake immediately instead of waiting for it to finish
        // (a half-open server can otherwise stall the handshake with no
        // timeout, keeping the service alive past cancel).
        let connect_fut = crate::dial::connect_ws(req, Some(ws_config));
        tokio::pin!(connect_fut);
        let connect_result = tokio::select! {
          _ = asked_to_go(&mut stop) => break 'outer,
          r = &mut connect_fut => r,
        };
        match connect_result {
          // Labelled so a refusal below can give this connection up without
          // giving up the *loop*. `continue` reads like the right word for
          // "retry", and it is the wrong one here: the backoff, the jitter and
          // the failover to the next server all live at the tail of the loop,
          // and skipping them turned a refused connection into a dial as fast
          // as the network allows, forever, with an error line per attempt.
          Ok((ws_stream, response)) => 'connection: {
            info!("[{}] Successfully connected to Aperio Server!", label());
            // The same rule from this end: a server on another minor is not
            // served. Retried rather than given up, so the service comes back
            // by itself once the server is upgraded.
            if let Some(unpaired) = crate::dial::unpaired_server(&response) {
              error!("[{}] Refusing to serve: {}", label(), unpaired);
              refused(Reason::Release, &unpaired);
              break 'connection;
            }
            // Warn when a module this client asks for as optional is not
            // running on the server.
            let active_modules = response
              .headers()
              .get(aperio_config::MODULES_HEADER)
              .and_then(|v| v.to_str().ok());
            for svc in members.borrow().iter() {
              for id in aperio_config::inactive_optional_modules(&svc.spec.requires, active_modules)
              {
                warn!(
                  "[{}] Optional server module '{}' is not active on this server; features backed by it will stay inactive.",
                  svc.spec.label(),
                  id
                );
              }
            }
            // The server announces what this token may open for one service.
            // Published for the siblings waiting on it above; refreshed on
            // every reconnect, so raising the number on the server reaches a
            // running client without restarting it.
            if let Some(permitted) = response
              .headers()
              .get("x-aperio-max-connections")
              .and_then(|v| v.to_str().ok())
              .and_then(|v| v.trim().parse::<u32>().ok())
              .filter(|v| *v > 0)
            {
              ceiling.tx.send_replace(Some(permitted));
            }
            // Servers this one says a client may fall back to
            // (planned_features #52). Appended after the ones this client's
            // own config names, never replacing them: the operator's list
            // decides the order, and this is advice from one of the servers on
            // it. Learned per connection, so a migration set up on the server
            // reaches a running client without a restart.
            //
            // The rotation is round-robin and wraps, so an alternate is never
            // a one-way door: a client that failed over keeps coming back to
            // try the primary, and a server that was briefly restarting gets
            // its clients back on the next pass.
            if let Some(learned) = response
              .headers()
              .get("x-aperio-alternate-servers")
              .and_then(|v| v.to_str().ok())
            {
              for url in learned.split(',').map(str::trim) {
                if (url.starts_with("ws://") || url.starts_with("wss://"))
                  && !ws_urls.iter().any(|u| u == url)
                  && ws_urls.len() < MAX_SERVER_URLS
                {
                  info!("[{}] Server announced an alternate: {}", label(), url);
                  ws_urls.push(url.to_string());
                }
              }
            }
            // Channel to write messages to the WebSocket
            let (tx_write, rx_write) = mpsc::channel::<Message>(100);

            // The services on this socket. What this server accepts as a
            // client-declared visitor gate is read from the handshake because
            // that is the only moment where the answer is known and nothing
            // has been declared yet.
            let carrier = Carrier {
              tunnel_tx: tx_write.clone(),
              pauses: crate::flow::PauseRegistry::default(),
              gate_methods: response
                .headers()
                .get("x-aperio-visitor-auth-methods")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            };
            progress.learned_gate_methods(carrier.gate_methods.as_deref());
            let set = {
              let wanted: Members = members.borrow_and_update().clone();
              let on_socket = runtimes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .follow(&wanted);
              carrier.carry(&CarriedSet::default(), on_socket)
            };
            // Nothing left to serve, so there is no connection to hold open.
            // Retried rather than abandoned: every refusal is about what
            // *this* server accepts, and the next reconnect may reach a
            // different one.
            let withheld = set.current.iter().filter(|c| c.withheld).count();
            if withheld == set.current.len() {
              warn!(
                "[{}] No service on this connection can be served by this server. Retrying.",
                label()
              );
              refused(
                Reason::Access,
                &"the server takes none of the visitor gates configured here",
              );
              break 'connection;
            }
            if withheld > 0 {
              warn!(
                "[{}] Serving {} of this connection's {} services; the rest are held back for the reasons above",
                label(),
                set.current.len() - withheld,
                set.current.len()
              );
            }
            let (set, set_rx) = watch::channel(Arc::new(set));
            let carried = set_rx.clone();

            let connected_at = Instant::now();
            // Every established connection after the first is a reconnect,
            // and the count is what tells a flapping link from a quiet one:
            // two clients both answering pings look identical otherwise.
            if connected_once {
              health_report.reconnected();
            }
            connected_once = true;
            let (ws_sender, mut ws_receiver) = ws_stream.split();

            // OTel bridge, tunnel transport: one task per connection drains the
            // process-wide queue onto this socket. The queue is behind a mutex,
            // so exactly one live connection holds it; when this one ends the
            // lock is released and the next connection picks the queue up where
            // it was left, which is what makes exports survive a reconnect.
            let otel_task = shared.otel_exports.clone().map(|queue| {
              let tx = tx_write.clone();
              tokio::spawn(async move {
                use base64::Engine;
                let mut rx = queue.lock().await;
                while let Some(export) = rx.recv().await {
                  let msg = TunnelMessage::OtlpExport {
                    signal: export.signal.to_string(),
                    data: base64::engine::general_purpose::STANDARD.encode(&export.payload),
                  };
                  let Ok(json) = serde_json::to_string(&msg) else {
                    continue;
                  };
                  if tx.send(Message::Text(json.into())).await.is_err() {
                    break;
                  }
                }
              })
            });

            // Ends the socket loop from outside it, saying why.
            let (abort_tx, mut abort_rx) = mpsc::channel::<AbortReason>(1);

            // Every Pong read: the link is alive, and the server has acted
            // on that many heartbeats.
            let (pongs, pongs_rx) = watch::channel(Pongs::none_yet());

            // Active WebSocket proxy streams: stream_id → handle
            let active_ws_streams: Arc<Mutex<HashMap<String, WsStreamHandle>>> =
              Arc::new(Mutex::new(HashMap::new()));

            // Active raw TCP tunnel streams: stream_id → handle
            let active_tcp_streams: Arc<Mutex<HashMap<String, TcpStreamHandle>>> =
              Arc::new(Mutex::new(HashMap::new()));

            // Active UDP relay streams: stream_id → handle
            let active_udp_streams: Arc<Mutex<HashMap<String, UdpStreamHandle>>> =
              Arc::new(Mutex::new(HashMap::new()));

            // Outgoing compression is enabled after the server's offer is Acked.
            let compress_out = Arc::new(AtomicBool::new(false));

            // Spawn task to handle WebSocket writes.
            let compress_out_writer = compress_out.clone();
            let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
            let mut writer_task = tokio::spawn(writer::run_writer(
              ws_sender,
              rx_write,
              finish_rx,
              compress_out_writer,
            ));

            // Every connection subscribes with the full filter set. The
            // server collapses the copies to one per client process, and a
            // connection that never subscribed would leave the process deaf
            // the moment its sibling dropped. Before the first heartbeat, so
            // by the time that one is answered the subscription stands.
            let bus_key = shared
              .messages
              .attach(&link.client_id, tx_write.clone())
              .await;
            shared.messages.subscribe_on(&tx_write).await;

            // What is open here, which the connection's closing waits on
            // (`planned_features.md` #156).
            let open = Arc::new(OpenWork::default());
            let stream_pauses = carrier.pauses.clone();
            let heartbeat = Heartbeat {
              shared: shared.clone(),
              client_id: link.client_id.clone(),
              bus_key: bus_key.clone(),
              members: members.clone(),
              runtimes: runtimes.clone(),
              carrier,
              set,
              stop: stop.clone(),
              pongs: pongs_rx,
              open: open.clone(),
              tx: tx_write.clone(),
              abort_tx,
              health_report: health_report.clone(),
              progress: progress.clone(),
              otel_task: otel_task.as_ref().map(|t| t.abort_handle()),
            };
            let ping_task = tokio::spawn(heartbeat.run());

            // Streamed request bodies in flight: request id → chunk feeder.
            let active_request_streams: Arc<Mutex<HashMap<String, UploadFeeder>>> =
              Arc::new(Mutex::new(HashMap::new()));

            // Read messages from Server. The loop's own state is `Dispatch`;
            // what comes back is the two things the reconnect loop below acts
            // on.
            let dispatch = dispatch::Dispatch {
              set: set_rx,
              shared: &shared,
              health_report: &health_report,
              tx_write: tx_write.clone(),
              pongs: &pongs,
              compress_out: compress_out.clone(),
              stream_pauses,
              max_message_size: link.max_message_size,
              active_request_streams: active_request_streams.clone(),
              active_ws_streams: active_ws_streams.clone(),
              active_tcp_streams: active_tcp_streams.clone(),
              active_udp_streams: active_udp_streams.clone(),
              open: open.clone(),
              answering: Arc::default(),
            };
            let dispatch::Ended {
              closed_on_request,
              server_announced_shutdown,
            } = dispatch.run(&mut abort_rx, &mut ws_receiver).await;

            // Cleanup tasks on connection loss.
            //
            // Asked to finish rather than aborted, so anything already queued
            // reaches the socket. Bounded, because a connection that is gone
            // will never accept the writes and this must not become the thing
            // that holds a shutdown open.
            let _ = finish_tx.send(());
            if tokio::time::timeout(Duration::from_secs(2), &mut writer_task)
              .await
              .is_err()
            {
              writer_task.abort();
            }
            // Releases the export queue for the next connection to pick up.
            if let Some(task) = otel_task {
              task.abort();
            }
            // Awaited, so nothing marks a service up on this connection after
            // the line below has said that none of them is.
            ping_task.abort();
            let _ = ping_task.await;
            for c in &carried.borrow().current {
              c.mark_down();
            }
            // This connection's writer is gone: take it out of the bus so a
            // publish is not handed to a dead channel, and so "no tunnel
            // connection is up" stays a true statement when every one of them
            // has dropped.
            shared.messages.detach(&bus_key).await;
            if pongs.borrow().count == 0 && !closed_on_request {
              // Accepted and then closed without an answer to the first
              // heartbeat, which is how a server refuses one connection too
              // many for a service: it only learns the service from there.
              progress.closed_unanswered();
            }
            if closed_on_request {
              info!("[{}] Connection closed.", label());
            } else {
              warn!("[{}] Connection to server lost.", label());
            }

            // A connection that survived for a while counts as healthy:
            // start the next retry sequence from the base delay again.
            if connected_at.elapsed() >= Duration::from_secs(RECONNECT_STABLE_SECS) {
              reconnect_attempt = 0;
            }
            fast_reconnect = server_announced_shutdown;
          }
          Err(e) => {
            use tokio_tungstenite::tungstenite::Error as WsError;
            if let WsError::Http(resp) = &e {
              let code = resp.status().as_u16();
              if code == 401 || code == 403 {
                error!(
                  "[{}] Authentication failed (HTTP {}): the server rejected the tunnel token. Check --server-token / APERIO_SERVER_TOKEN / yaml server.token, it may be wrong, expired, or revoked.",
                  label(),
                  code
                );
                refused(Reason::Token, &format_args!("HTTP {code}"));
              } else if code == 503 && yields_when_full {
                warn!(
                  "[{}] The server has no room for another connection (HTTP 503); this one \
                   stands down, and the pool asks again later if the load stays.",
                  label()
                );
                break 'outer;
              } else if code == 503 {
                // The server is full, which is a transient refusal and not
                // the connection failing: the slot frees when a sibling's old
                // connection closes, or a ghost is reaped, and doubling
                // towards a minute's wait here is how a reload's third
                // service stayed dark long after the way was clear.
                server_full = true;
                progress.found_it_full();
                warn!(
                  "[{}] The server refused this connection as full (HTTP 503); retrying shortly.",
                  label()
                );
                refused(Reason::Full, &"HTTP 503");
              } else if code == 426 {
                // The pairing gate. Its whole value is the sentence in the
                // body, which names both releases and which side to upgrade,
                // so reporting the bare status would throw away the answer and
                // leave a retry loop with no visible cause.
                let detail = resp
                  .body()
                  .as_ref()
                  .and_then(|b| std::str::from_utf8(b).ok())
                  .map(str::trim)
                  .filter(|d| !d.is_empty())
                  .unwrap_or("this client and this server are not a supported pairing");
                error!("[{}] Refused by the server: {}", label(), detail);
                refused(Reason::Release, &detail);
              } else if code == 424 {
                let detail = resp
                  .body()
                  .as_ref()
                  .and_then(|b| std::str::from_utf8(b).ok())
                  .map(str::trim)
                  .filter(|d| !d.is_empty())
                  .unwrap_or("one or more required server modules are not active");
                error!(
                  "[{}] Required server module unavailable (HTTP 424): {}",
                  label(),
                  detail
                );
                refused(Reason::Modules, &detail);
              } else {
                error!(
                  "[{}] Server rejected the connection with HTTP {}.",
                  label(),
                  code
                );
                refused(Reason::Answer, &format_args!("HTTP {code}"));
              }
            } else {
              error!("[{}] Failed to connect to server: {}.", label(), e);
              refused(Reason::Unreachable, &e);
            }
          }
        }
      }
      Err(e) => {
        error!("WebSocket configuration request building error: {}", e);
        refused(Reason::Unreachable, &e);
      }
    }

    exit_if_shutting_down(&shared).await;
    if *stop.borrow() != Stop::No {
      break 'outer;
    }
    let delay = if fast_reconnect {
      // The server told us it is restarting: come back right away (with a
      // little jitter so a fleet does not stampede), and reset the backoff
      // so a slow restart falls back to the normal schedule from the start.
      fast_reconnect = false;
      reconnect_attempt = 0;
      let d = fast_reconnect_delay();
      info!(
        "[{}] Server shutdown announced; reconnecting in {:.2} seconds...",
        label(),
        d.as_secs_f64()
      );
      d
    } else if server_full {
      // A steady short pace, and the attempt counter untouched: being told
      // "full" says nothing about whether the next try will be, and it is
      // usually clear within seconds.
      server_full = false;
      let d = full_retry_delay();
      info!(
        "[{}] Retrying in {:.1} seconds, the server was full...",
        label(),
        d.as_secs_f64()
      );
      d
    } else {
      reconnect_attempt = reconnect_attempt.saturating_add(1);
      let d = reconnect_delay(reconnect_attempt);
      info!(
        "[{}] Retrying connection in {:.1} seconds (attempt {})...",
        label(),
        d.as_secs_f64(),
        reconnect_attempt
      );
      d
    };
    // Cross-server failover: after a failed/dropped connection, try the next
    // server on the next attempt (no-op with a single server).
    if ws_urls.len() > 1 {
      server_idx = server_idx.wrapping_add(1);
    }
    tokio::select! {
      _ = tokio::time::sleep(delay) => {}
      _ = asked_to_go(&mut stop) => break 'outer,
      // The loop head does the exiting; this arm only cuts the wait short.
      _ = shutdown_requested(&shared) => {}
    }
  }

  info!("[{}] Connection task ended.", label());
}

/// Resolves once the supervisor wants this connection to go, whichever way.
async fn asked_to_go(stop: &mut watch::Receiver<Stop>) {
  if stop.wait_for(|s| *s != Stop::No).await.is_err() {
    // The supervisor is gone and never asked.
    std::future::pending::<()>().await;
  }
}

/// One connect-probe of the wait-for-backend gate: true when the backend
/// accepts a TCP (or unix-socket) connection. Deliberately connection-level
/// only, the gate answers "is anything listening yet", not "is it healthy"
/// (that is `target_health`'s job).
async fn backend_accepts_connections(target: &str) -> bool {
  let attempt = async {
    #[cfg(unix)]
    if let Some(path) = crate::proxy::unix::unix_socket_path(target) {
      return tokio::net::UnixStream::connect(path).await.is_ok();
    }
    let wire = target
      .replacen("h2c://", "http://", 1)
      .replacen("h2://", "https://", 1);
    let Ok(url) = url::Url::parse(&wire) else {
      return false;
    };
    let Some(host) = url.host_str() else {
      return false;
    };
    let Some(port) = url.port_or_known_default() else {
      return false;
    };
    tokio::net::TcpStream::connect((host, port)).await.is_ok()
  };
  tokio::time::timeout(Duration::from_secs(3), attempt)
    .await
    .unwrap_or(false)
}

/// First retry delay of the reconnect backoff.
const RECONNECT_BASE_DELAY_MS: u64 = 1_000;
/// Upper bound for the reconnect backoff.
const RECONNECT_MAX_DELAY_MS: u64 = 60_000;
/// A connection lasting at least this long resets the backoff counter.
const RECONNECT_STABLE_SECS: u64 = 30;

/// Exponential reconnect backoff with jitter: the deterministic delay doubles
/// per attempt (1s, 2s, 4s, ... capped at 60s) and the returned value is
/// drawn from [cap/2, cap] so simultaneously disconnected clients spread out
/// instead of reconnecting in lockstep. The jitter is derived from the clock
/// to avoid pulling in a RNG dependency.
fn reconnect_delay(attempt: u32) -> Duration {
  let doublings = attempt.saturating_sub(1).min(6); // 2^6 * 1s covers the 60s cap
  let cap = (RECONNECT_BASE_DELAY_MS << doublings).min(RECONNECT_MAX_DELAY_MS);
  let nanos = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .subsec_nanos() as u64;
  let jitter = nanos % (cap / 2 + 1);
  Duration::from_millis(cap / 2 + jitter)
}

/// Retry delay after the server refused the handshake as full: one to two
/// seconds of clock-derived jitter, and no doubling. Long enough not to hammer
/// a server that really is full, short enough that a slot freed by a closing
/// sibling or a reaped ghost is taken within seconds rather than a minute.
fn full_retry_delay() -> Duration {
  let nanos = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .subsec_nanos() as u64;
  Duration::from_millis(1_000 + nanos % 1_001)
}

/// Reconnect delay used after the server announces a graceful shutdown:
/// 100–500 ms of clock-derived jitter, no exponential backoff. Short enough
/// that a rolling restart is barely visible, jittered enough that a fleet of
/// clients does not stampede the returning server.
fn fast_reconnect_delay() -> Duration {
  let nanos = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .subsec_nanos() as u64;
  Duration::from_millis(100 + nanos % 401)
}

#[cfg(test)]
#[path = "service_tests.rs"]
pub(crate) mod tests;
