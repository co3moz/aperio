//! Unit tests for `aperio-mod-quotas`.

use super::*;

#[test]
fn quota_enforces_host_request_limit() {
  let host = Host::from_raw(std::ptr::null());
  let m = QuotasModule::new(host);
  m.on_settings(
    serde_json::json!({
      "host_request_limits": { "demo.example.com": 2 }
    })
    .into(),
  )
  .unwrap();

  let req = RequestView {
    method: "GET".to_string(),
    host: Some("demo.example.com".to_string()),
    path: "/".to_string(),
    query: None,
    caller_ip: "127.0.0.1".to_string(),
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
