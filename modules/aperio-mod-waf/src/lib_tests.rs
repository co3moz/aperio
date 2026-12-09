//! Unit tests for `aperio-mod-waf`.

use super::*;

#[test]
fn waf_blocks_matching_path_and_allows_clean_requests() {
  let host = Host::from_raw(std::ptr::null());
  let m = WafModule::new(host);
  m.on_settings(
    serde_json::json!({
      "blocked_paths": ["^/wp-admin", "\\.env$"],
      "blocked_methods": ["TRACE"],
      "denied_ips": ["198.51.100.4"]
    })
    .into(),
  )
  .unwrap();

  let ok_req = RequestView {
    method: "GET".to_string(),
    host: Some("app.example.com".to_string()),
    path: "/api/health".to_string(),
    query: None,
    caller_ip: "203.0.113.10".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert_eq!(m.on_request_pre(&ok_req), RequestDecision::Allow);

  let bad_req = RequestView {
    path: "/.env".to_string(),
    ..ok_req
  };
  assert!(matches!(
    m.on_request_pre(&bad_req),
    RequestDecision::Deny { status: 403, .. }
  ));
}
