//! The outbound request a module may make through the host: it is checked
//! against the outbound policy before anything is sent, a redirect is never
//! followed past what the policy vetted, and the webhooks module delivers
//! through it end to end (signature, delivery log, org scoping).

use super::*;
use crate::test_support::*;
use aperio_sdk::types::{ApiRequest, HttpRequest};
use std::sync::Arc;

/// What one receiver saw, per receiver.
type Received = Arc<std::sync::Mutex<Vec<String>>>;

/// A local receiver answering `status` with `extra` headers to every
/// connection, recording each request head it was sent.
async fn receiver(status: u16, extra: String) -> (std::net::SocketAddr, Received) {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let addr = listener.local_addr().unwrap();
  let received: Received = Arc::new(std::sync::Mutex::new(Vec::new()));
  let sink = received.clone();
  tokio::spawn(async move {
    loop {
      let Ok((mut socket, _)) = listener.accept().await else {
        return;
      };
      let sink = sink.clone();
      let extra = extra.clone();
      tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut buf = [0u8; 8192];
        let n = socket.read(&mut buf).await.unwrap_or(0);
        sink
          .lock()
          .unwrap()
          .push(String::from_utf8_lossy(&buf[..n]).to_string());
        let response =
          format!("HTTP/1.1 {status} X\r\n{extra}content-length: 0\r\nconnection: close\r\n\r\n");
        let _ = socket.write_all(response.as_bytes()).await;
      });
    }
  });
  (addr, received)
}

fn post(url: String) -> HttpRequest {
  HttpRequest {
    method: "POST".to_string(),
    url,
    body: Some("{}".to_string()),
    ..Default::default()
  }
}

#[tokio::test]
async fn a_policy_refusal_never_contacts_the_destination() {
  let (addr, saw) = receiver(200, String::new()).await;
  let fenced = crate::outbound::OutboundPolicy {
    allowlist: Vec::new(),
    block_private: true,
    egress: Default::default(),
  };
  let err = perform_http_request(&fenced, &post(format!("http://{addr}/hook")))
    .await
    .unwrap_err();
  assert!(err.contains("internal address"), "{err}");
  assert!(saw.lock().unwrap().is_empty());
  // `check_only` asks the same question and sends nothing either way.
  let open = crate::outbound::OutboundPolicy::default();
  let mut probe = post(format!("http://{addr}/hook"));
  probe.check_only = true;
  assert_eq!(perform_http_request(&open, &probe).await.unwrap().status, 0);
  assert!(saw.lock().unwrap().is_empty());
  assert!(
    perform_http_request(&open, &post("ftp://example.com".to_string()))
      .await
      .is_err()
  );
}

#[tokio::test]
async fn a_destination_a_client_named_is_fenced_whatever_the_policy_says() {
  // The operator's policy is permissive by default, and a URL from a
  // tunnel-token holder is not theirs to aim the server with: loopback and
  // plain http are refused before anything is contacted.
  let (addr, saw) = receiver(200, String::new()).await;
  let open = crate::outbound::OutboundPolicy::default();
  let mut fenced = post(format!("http://{addr}/keys.json"));
  fenced.client_fence = Some(aperio_sdk::types::ClientFence {
    allow_http: true,
    allow_private: false,
    setting: "security.jwks".to_string(),
  });
  let err = perform_http_request(&open, &fenced).await.unwrap_err();
  assert!(err.contains("internal address"), "{err}");
  fenced.client_fence.as_mut().unwrap().allow_http = false;
  let err = perform_http_request(&open, &fenced).await.unwrap_err();
  assert!(err.contains("allow_http"), "{err}");
  tokio::time::sleep(std::time::Duration::from_millis(100)).await;
  assert!(saw.lock().unwrap().is_empty());
  // Relaxed by the operator, the same URL is reached, and the body read when
  // asked for, up to the limit.
  fenced.client_fence = Some(aperio_sdk::types::ClientFence {
    allow_http: true,
    allow_private: true,
    setting: "security.jwks".to_string(),
  });
  fenced.read_body_limit = 1024;
  let res = perform_http_request(&open, &fenced).await.unwrap();
  assert_eq!(res.status, 200);
  assert!(res.body.is_some());
}

/// A receiver answering 200 with `body_bytes` of body, or, with `promise`,
/// a `content-length` it never satisfies while holding the socket open.
async fn body_receiver(body_bytes: usize, promise: Option<usize>) -> std::net::SocketAddr {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let addr = listener.local_addr().unwrap();
  tokio::spawn(async move {
    while let Ok((mut socket, _)) = listener.accept().await {
      tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let declared = promise.unwrap_or(body_bytes);
        let mut out =
          format!("HTTP/1.1 200 OK\r\ncontent-length: {declared}\r\nconnection: close\r\n\r\n");
        if promise.is_none() {
          out.push_str(&"x".repeat(body_bytes));
        }
        let _ = socket.write_all(out.as_bytes()).await;
        if promise.is_some() {
          tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
      });
    }
  });
  addr
}

async fn body_of(addr: std::net::SocketAddr, limit: usize) -> Option<String> {
  let mut req = post(format!("http://{addr}/"));
  req.method = "GET".to_string();
  req.read_body_limit = limit;
  req.timeout_ms = 5_000;
  perform_http_request(&crate::outbound::OutboundPolicy::default(), &req)
    .await
    .unwrap()
    .body
}

#[tokio::test]
async fn a_body_is_read_whole_up_to_the_limit_and_not_at_all_past_it() {
  // Not a prefix past the limit: half an answer is not an answer, and would
  // hand the module something that parses and means something else.
  assert_eq!(
    body_of(body_receiver(128, None).await, 256)
      .await
      .map(|b| b.len()),
    Some(128)
  );
  assert_eq!(body_of(body_receiver(512, None).await, 256).await, None);
  // The cheap refusal: a body that says it is too big never costs a chunk,
  // so this answers at once although the receiver never sends it.
  let started = std::time::Instant::now();
  assert_eq!(body_of(body_receiver(0, Some(1024)).await, 256).await, None);
  assert!(started.elapsed() < std::time::Duration::from_secs(5));
  // And nothing is read when nothing is asked for.
  assert_eq!(body_of(body_receiver(16, None).await, 0).await, None);
}

#[test]
fn every_module_request_goes_through_one_shared_client() {
  // A `reqwest::Client` owns a connection pool, and a gate method asks on the
  // request path: one per call would be a fresh handshake per visitor request.
  let first = module_http_client().expect("a client");
  let second = module_http_client().expect("the same client");
  assert!(std::ptr::eq(first, second));
}

#[tokio::test]
async fn a_redirect_is_reported_not_followed() {
  // Following a `Location` would send the request somewhere the policy never
  // vetted: an allowed receiver could point the server at the loopback.
  let (internal, internal_saw) = receiver(200, String::new()).await;
  let (redirector, _) = receiver(302, format!("location: http://{internal}/internal\r\n")).await;
  let status = perform_http_request(
    &crate::outbound::OutboundPolicy::default(),
    &post(format!("http://{redirector}/hook")),
  )
  .await
  .unwrap();
  assert_eq!(status.status, 302);
  assert!(
    status
      .header_values("location")
      .any(|v| v.ends_with("/internal"))
  );
  assert!(internal_saw.lock().unwrap().is_empty());
}

fn api(method: &str, path: &str, org: Option<&str>, body: Option<serde_json::Value>) -> ApiRequest {
  ApiRequest {
    method: method.to_string(),
    path: path.to_string(),
    query: Default::default(),
    org_id: org.map(str::to_string),
    role: "admin".to_string(),
    actor: "alice".to_string(),
    caller_ip: "127.0.0.1".to_string(),
    body: body.map(|b| b.to_string()),
    headers: Vec::new(),
  }
}

/// Calls the webhooks module's API off the runtime, as the router does.
async fn call(state: &Arc<AppState>, req: ApiRequest) -> (u16, serde_json::Value) {
  let modules = state.modules.clone();
  let resp = tokio::task::spawn_blocking(move || {
    modules.handle_api("webhooks", req, std::time::Duration::from_secs(30))
  })
  .await
  .unwrap()
  .expect("the webhooks module answers");
  let body = serde_json::from_str(&resp.body).unwrap_or(serde_json::Value::Null);
  (resp.status, body)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_webhooks_module_delivers_signed_events_of_its_own_org() {
  let state = Arc::new(test_state());
  state.modules.attach_state(&state);
  if !ensure_webhooks_module(&state) {
    return;
  }
  let (addr, saw) = receiver(200, String::new()).await;
  let url = format!("http://{addr}/hook");

  let (status, created) = call(
    &state,
    api(
      "POST",
      "/",
      None,
      Some(serde_json::json!({
        "name": "ops", "url": url, "events": ["client_connected"],
        "secret": "a-signing-secret-1234",
      })),
    ),
  )
  .await;
  assert_eq!(status, 200, "{created}");
  let id = created["id"].as_str().unwrap().to_string();

  // Listed in its own org with the secret hidden, absent from another.
  let (_, list) = call(&state, api("GET", "/", None, None)).await;
  assert_eq!(list[0]["signed"], true);
  assert!(list[0].get("secret").is_none());
  let (_, other) = call(&state, api("GET", "/", Some("acme"), None)).await;
  assert_eq!(other, serde_json::json!([]));

  // Another org's event and an unsubscribed event are not delivered.
  state
    .emit_event_in(
      "client_connected",
      serde_json::json!({"id": "x"}),
      Some("acme".into()),
    )
    .await;
  state
    .emit_event("client_disconnected", serde_json::json!({"id": "x"}))
    .await;
  state
    .emit_event("client_connected", serde_json::json!({"client_id": "c1"}))
    .await;
  let mut deliveries = serde_json::json!([]);
  for _ in 0..100 {
    deliveries = call(&state, api("GET", "/deliveries", None, None)).await.1;
    if deliveries.as_array().is_some_and(|d| !d.is_empty()) {
      break;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
  }
  tokio::time::sleep(std::time::Duration::from_millis(200)).await;
  let heads = saw.lock().unwrap().clone();
  assert_eq!(heads.len(), 1, "{heads:?}");
  let head = heads[0].to_ascii_lowercase();
  assert!(head.contains("x-aperio-signature: sha256="), "{head}");
  assert!(head.contains("client_connected"), "{head}");
  assert_eq!(deliveries[0]["success"], true, "{deliveries}");
  assert_eq!(deliveries[0]["attempts"], 1);

  // A test fire answers with the receiver's status; another org cannot.
  let (_, fired) = call(&state, api("POST", &format!("/{id}/test"), None, None)).await;
  assert_eq!(fired["ok"], true, "{fired}");
  assert_eq!(fired["status"], 200);
  let (status, _) = call(
    &state,
    api("POST", &format!("/{id}/test"), Some("acme"), None),
  )
  .await;
  assert_eq!(status, 404);
  let (status, _) = call(&state, api("DELETE", &format!("/{id}"), Some("acme"), None)).await;
  assert_eq!(status, 404);

  // Redelivery of a foreign or unknown row is 404; of its own, queued.
  let row = deliveries[0]["id"].as_str().unwrap().to_string();
  let (status, _) = call(
    &state,
    api(
      "POST",
      &format!("/deliveries/{row}/redeliver"),
      Some("acme"),
      None,
    ),
  )
  .await;
  assert_eq!(status, 404);
  let (status, _) = call(
    &state,
    api("POST", &format!("/deliveries/{row}/redeliver"), None, None),
  )
  .await;
  assert_eq!(status, 202);
  // The redelivery lands as a row of its own: the event, the test, and it.
  // Waited for, so no delivery is still in flight when the runtime ends.
  let mut rows = 0;
  for _ in 0..100 {
    rows = call(&state, api("GET", "/deliveries", None, None))
      .await
      .1
      .as_array()
      .map_or(0, Vec::len);
    if rows == 3 {
      break;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
  }
  assert_eq!(rows, 3);

  let (status, _) = call(&state, api("DELETE", &format!("/{id}"), None, None)).await;
  assert_eq!(status, 200);
  let (_, list) = call(&state, api("GET", "/", None, None)).await;
  assert_eq!(list, serde_json::json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_webhooks_module_refuses_bad_input_and_fenced_destinations() {
  let mut config = test_config();
  config.outbound_policy.block_private = true;
  let state = Arc::new(test_state_with(config));
  state.modules.attach_state(&state);
  if !ensure_webhooks_module(&state) {
    return;
  }
  for (body, why) in [
    (
      serde_json::json!({"name": "", "url": "https://example.com"}),
      "name",
    ),
    (
      serde_json::json!({"name": "n", "url": "ftp://example.com"}),
      "http(s)",
    ),
    (
      serde_json::json!({"name": "n", "url": "https://example.com", "secret": "short"}),
      "secret",
    ),
    (
      serde_json::json!({"name": "n", "url": "https://example.com", "format": "irc"}),
      "format",
    ),
    (
      serde_json::json!({"name": "n", "url": "http://127.0.0.1:9/hook"}),
      "refused",
    ),
  ] {
    let modules = state.modules.clone();
    let req = api("POST", "/", None, Some(body));
    let resp = tokio::task::spawn_blocking(move || {
      modules.handle_api("webhooks", req, std::time::Duration::from_secs(30))
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(resp.status, 400);
    let text = resp.body.clone();
    assert!(text.contains(why), "{text}");
  }
}

/// Calls a module's API off the runtime.
async fn call_module(state: &Arc<AppState>, id: &str, req: ApiRequest) -> serde_json::Value {
  let modules = state.modules.clone();
  let id = id.to_string();
  let resp = tokio::task::spawn_blocking(move || {
    modules.handle_api(&id, req, std::time::Duration::from_secs(30))
  })
  .await
  .unwrap()
  .expect("the module answers");
  serde_json::from_str(&resp.body).unwrap_or(serde_json::Value::Null)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_analytics_module_reports_requests_and_observed_availability() {
  let state = Arc::new(test_state());
  state.modules.attach_state(&state);
  if !ensure_analytics_module(&state) {
    return;
  }
  let mut settings = aperio_config::server_settings::ServerSettings::default();
  settings.uptime.tick = aperio_config::units::Span::secs(1);
  state.modules.apply_settings(&settings);
  state
    .clients
    .write()
    .await
    .insert("c1".to_string(), mock_client(Some("app.example.com"), None));

  for status in [200u16, 200, 200, 200, 503] {
    state.modules.run_request_post(&aperio_sdk::types::TxView {
      id: "r".to_string(),
      timestamp: String::new(),
      method: "GET".to_string(),
      host: Some("app.example.com".to_string()),
      uri: "/api?x=1".to_string(),
      status,
      duration_ms: 12,
      caller_ip: "127.0.0.1".to_string(),
      org_id: None,
      service: None,
      webhook_inbox: false,
      request_headers: Vec::new(),
      request_body_b64: None,
      body_truncated: false,
      stages: vec![Some(10), Some(20)],
    });
  }
  let slow = call_module(
    &state,
    "analytics",
    api("GET", "/slow-endpoints", None, None),
  )
  .await;
  assert_eq!(slow[0]["path"], "/api", "{slow}");
  assert_eq!(slow[0]["errors"], 1);
  let trends = call_module(&state, "analytics", api("GET", "/route-trends", None, None)).await;
  assert_eq!(trends[0]["total"], 5);
  let stages = call_module(&state, "analytics", api("GET", "/stage-stats", None, None)).await;
  assert_eq!(stages[0]["host"], "app.example.com");
  let other = call_module(
    &state,
    "analytics",
    api("GET", "/stage-stats", Some("acme"), None),
  )
  .await;
  assert_eq!(other, serde_json::json!([]));

  // The ticker observes the connected client through the host.
  let mut uptime = serde_json::json!([]);
  for _ in 0..60 {
    uptime = call_module(&state, "analytics", api("GET", "/uptime", None, None)).await;
    if uptime.as_array().is_some_and(|rows| !rows.is_empty()) {
      break;
    }
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
  }
  assert_eq!(uptime[0]["name"], "c1", "{uptime}");
  assert_eq!(uptime[0]["status"], "up");
}
