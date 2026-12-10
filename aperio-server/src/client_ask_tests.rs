//! An ask over the tunnel: it carries exactly what the module composed to the
//! connection named, is paid for from the visitor's bucket and capped per
//! connection, only that connection may answer it, and every way the answer
//! can fail to come back is a failure rather than an admission.

use super::*;
use crate::test_support::*;
use axum::extract::ws::Message;
use std::sync::Arc;

const VISITOR: &str = "203.0.113.40";

fn question(client: &str) -> ClientAsk {
  ClientAsk {
    client_id: client.to_string(),
    visitor_ip: VISITOR.to_string(),
    url: "http://127.0.0.1:7070/check".to_string(),
    method: "GET".to_string(),
    uri: "/private/page?x=1".to_string(),
    host: Some("app.test".to_string()),
    request_headers: vec![
      (
        "x-forwarded-uri".to_string(),
        "/private/page?x=1".to_string(),
      ),
      ("cookie".to_string(), "sid=1".to_string()),
    ],
    response_headers: vec!["x-auth-user".to_string()],
    timeout_ms: 300,
  }
}

/// A state with one connection, `c1`, whose frames the test can read.
async fn state_with_client(
  config: crate::settings::ServerConfig,
) -> (Arc<AppState>, tokio::sync::mpsc::Receiver<Message>) {
  let state = Arc::new(test_state_with(config));
  let (tx, rx) = tokio::sync::mpsc::channel::<Message>(64);
  let mut c = mock_client(None, None);
  c.tx = tx;
  state.clients.write().await.insert("c1".to_string(), c);
  (state, rx)
}

/// Reads the next frame as the ask it is, returning its id and the question.
async fn next_ask(rx: &mut tokio::sync::mpsc::Receiver<Message>) -> (String, serde_json::Value) {
  let frame = tokio::time::timeout(Duration::from_secs(2), rx.recv())
    .await
    .expect("an ask within two seconds")
    .expect("the connection is open");
  let Message::Text(text) = frame else {
    panic!("an ask travels as text");
  };
  let value: serde_json::Value = serde_json::from_str(&text).unwrap();
  assert_eq!(value["type"], "AuthAsk");
  (value["id"].as_str().unwrap().to_string(), value)
}

fn answer(status: u16) -> AskAnswer {
  AskAnswer {
    status,
    headers: vec![("x-auth-user".to_string(), "alice".to_string())],
    error: None,
  }
}

#[tokio::test]
async fn the_frame_carries_what_the_module_composed_and_the_answer_comes_back() {
  let (state, mut rx) = state_with_client(test_config()).await;
  let asking = {
    let state = state.clone();
    tokio::spawn(async move { ask(&state, &question("c1")).await })
  };
  let (id, frame) = next_ask(&mut rx).await;
  assert_eq!(frame["url"], "http://127.0.0.1:7070/check");
  assert_eq!(frame["method"], "GET");
  assert_eq!(frame["host"], "app.test");
  assert_eq!(frame["visitor_ip"], VISITOR);
  assert_eq!(frame["timeout_ms"], 300);
  assert_eq!(frame["response_headers"][0], "x-auth-user");
  let sent: Vec<(String, String)> =
    serde_json::from_value(frame["request_headers"].clone()).unwrap();
  assert_eq!(
    sent,
    question("c1").request_headers,
    "exactly, and nothing added"
  );

  resolve(&state, "c1", &id, answer(200)).await;
  let got = asking.await.unwrap().expect("answered");
  assert_eq!(got.status, 200);
  assert_eq!(got.headers[0].1, "alice");
  assert!(state.pending_auth_asks.lock().await.is_empty());
}

#[tokio::test]
async fn every_way_the_answer_fails_to_come_back_is_a_failure() {
  let (state, mut rx) = state_with_client(test_config()).await;

  // No answer at all: the timeout fails it and the ask is forgotten.
  let asking = {
    let state = state.clone();
    tokio::spawn(async move { ask(&state, &question("c1")).await })
  };
  let _ = next_ask(&mut rx).await;
  assert!(matches!(asking.await.unwrap(), Err(AskError::Failed(_))));
  assert!(state.pending_auth_asks.lock().await.is_empty());

  // The connection went away while the ask was open.
  let asking = {
    let state = state.clone();
    tokio::spawn(async move { ask(&state, &question("c1")).await })
  };
  let _ = next_ask(&mut rx).await;
  assert_eq!(forget_client(&state, "c1").await, 1);
  assert!(matches!(asking.await.unwrap(), Err(AskError::Failed(_))));

  // A connection that is not there.
  assert!(matches!(
    ask(&state, &question("gone")).await,
    Err(AskError::Failed(_))
  ));
}

#[tokio::test]
async fn the_ask_is_priced_from_the_visitors_bucket_and_capped_per_connection() {
  let mut config = test_config();
  // One credential attempt's worth, then nothing.
  config.ip_limit_max = 2.0;
  config.ip_limit_refill = 0.0;
  let (state, mut rx) = state_with_client(config).await;
  let first = {
    let state = state.clone();
    tokio::spawn(async move { ask(&state, &question("c1")).await })
  };
  let (id, _) = next_ask(&mut rx).await;
  resolve(&state, "c1", &id, answer(200)).await;
  assert!(first.await.unwrap().is_ok());
  // The bucket is spent: refused before anything crosses the tunnel.
  assert_eq!(
    ask(&state, &question("c1")).await.unwrap_err(),
    AskError::RateLimited
  );
  assert!(
    tokio::time::timeout(Duration::from_millis(100), rx.recv())
      .await
      .is_err(),
    "nothing was asked"
  );

  // And a connection holds at most MAX_ASKS_PER_CONNECTION open asks.
  let mut config = test_config();
  config.ip_limit_max = 100.0;
  let (roomy, mut rx2) = state_with_client(config).await;
  {
    let mut pending = roomy.pending_auth_asks.lock().await;
    for i in 0..MAX_ASKS_PER_CONNECTION {
      let (tx, _rx) = oneshot::channel();
      pending.insert(
        format!("open-{i}"),
        PendingAsk {
          client_id: "c1".to_string(),
          tx,
        },
      );
    }
  }
  assert!(matches!(
    ask(&roomy, &question("c1")).await,
    Err(AskError::Failed(_))
  ));
  assert!(
    tokio::time::timeout(Duration::from_millis(100), rx2.recv())
      .await
      .is_err(),
    "nothing was asked past the ceiling"
  );
}

#[tokio::test]
async fn only_the_asked_connection_can_answer() {
  let (state, mut rx) = state_with_client(test_config()).await;
  let asking = {
    let state = state.clone();
    tokio::spawn(async move { ask(&state, &question("c1")).await })
  };
  let (id, _) = next_ask(&mut rx).await;
  // Another connection presenting the id: ignored, and the ask still waits
  // for its own client.
  resolve(&state, "intruder", &id, answer(200)).await;
  assert!(state.pending_auth_asks.lock().await.contains_key(&id));
  resolve(&state, "c1", &id, answer(403)).await;
  assert_eq!(asking.await.unwrap().unwrap().status, 403);
}

#[tokio::test]
async fn the_connection_asked_is_the_one_the_proxy_would_pick() {
  // Round robin over two connections serving the hostname: the pick moves,
  // as the dispatch would, and nothing serving it means nobody to ask.
  let state = Arc::new(test_state());
  for id in ["a", "b"] {
    state
      .clients
      .write()
      .await
      .insert(id.to_string(), mock_client(Some("app.test"), None));
  }
  let none = HeaderMap::new();
  let pick = || {
    serving_client(
      &state,
      &axum::http::Method::GET,
      &none,
      Some("app.test"),
      "/",
      VISITOR.parse().unwrap(),
    )
  };
  let first = pick().await.expect("a connection serves it");
  let second = pick().await.expect("a connection serves it");
  assert_ne!(first, second, "round robin chooses the peer");
  let empty = test_state();
  assert_eq!(
    serving_client(
      &empty,
      &axum::http::Method::GET,
      &HeaderMap::new(),
      Some("app.test"),
      "/",
      VISITOR.parse().unwrap(),
    )
    .await,
    None
  );
}
