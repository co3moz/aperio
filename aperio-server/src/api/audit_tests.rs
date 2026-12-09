//! The audit trail API: org-scoped listing and the chain verification,
//! which only a server admin may run.

use super::*;
use crate::store::users::Role;
use crate::test_support::{admin_headers, cookie_headers, json_body, seed_session, test_state};
use axum::extract::State;

// --- audit ---

#[tokio::test]
async fn audit_handler_returns_org_scoped_events() {
  let state = Arc::new(test_state());
  {
    let mut a = state.audit.lock().await;
    a.record("login", "alice", "127.0.0.1", None, "master event");
    a.record(
      "login",
      "bob",
      "127.0.0.1",
      Some("other".to_string()),
      "foreign",
    );
  }
  let headers = admin_headers(&state).await; // master org (None)
  let resp = audit_handler(
    State(state.clone()),
    headers,
    axum::extract::Query(Default::default()),
  )
  .await;
  let events = resp.0;
  assert_eq!(events.len(), 1);
  assert_eq!(events[0].details, "master event");
}

#[tokio::test]
async fn audit_verify_reports_ok_chain() {
  let state = Arc::new(test_state());
  state
    .audit
    .lock()
    .await
    .record("x", "a", "127.0.0.1", None, "d");
  let headers = admin_headers(&state).await;
  let resp = audit_verify_handler(State(state.clone()), headers).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = json_body(resp).await;
  assert_eq!(body["ok"], true);
  assert_eq!(body["broken"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn audit_verify_is_server_admin_only() {
  let state = Arc::new(test_state());
  // The audit files cover every organization, so a tenant viewer must not be
  // able to ask whether the server-wide log is intact.
  let token = seed_session(&state, Role::Viewer, None, None).await;
  let resp = audit_verify_handler(State(state.clone()), cookie_headers(&token)).await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

// --- webhook CRUD ---
