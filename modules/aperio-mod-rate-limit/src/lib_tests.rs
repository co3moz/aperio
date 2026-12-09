//! Unit tests for `aperio-mod-rate-limit`.

use super::*;

#[test]
fn token_bucket_exhausts_and_returns_429() {
  let host = Host::from_raw(std::ptr::null());
  let m = RateLimitModule::new(host);
  m.on_settings(
    serde_json::json!({
      "burst": 2.0,
      "per_second": 0.1
    })
    .into(),
  )
  .unwrap();

  let req = RequestView {
    method: "GET".to_string(),
    host: Some("app.example.com".to_string()),
    path: "/".to_string(),
    query: None,
    caller_ip: "203.0.113.2".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert_eq!(m.on_request_pre(&req), RequestDecision::Allow);
  assert_eq!(m.on_request_pre(&req), RequestDecision::Allow);
  assert!(matches!(
    m.on_request_pre(&req),
    RequestDecision::Deny { status: 429, .. }
  ));
}
