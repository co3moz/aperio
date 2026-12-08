//! Unit tests for `aperio-mod-guard-stealth`.

use super::*;

#[test]
fn stealth_strips_configured_headers() {
  let host = Host::from_raw(std::ptr::null());
  let m = GuardStealthModule::new(host);
  let req = RequestView {
    method: "GET".to_string(),
    host: None,
    path: "/".to_string(),
    query: None,
    caller_ip: "127.0.0.1".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  match m.on_request_pre(&req) {
    RequestDecision::ModifyHeaders { remove, .. } => {
      assert!(remove.contains(&"server".to_string()));
    }
    other => panic!("expected ModifyHeaders, got {other:?}"),
  }
}
