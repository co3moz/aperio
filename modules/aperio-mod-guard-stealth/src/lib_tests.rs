//! Unit tests for `aperio-mod-guard-stealth`: it strips nothing until it is
//! configured, then strips what it was told (its defaults once a config of
//! its own exists).

use super::*;

fn req() -> RequestView {
  RequestView {
    method: "GET".to_string(),
    host: None,
    path: "/".to_string(),
    query: None,
    caller_ip: "127.0.0.1".to_string(),
    headers: Vec::new(),
    content_length: None,
  }
}

#[test]
fn unconfigured_it_strips_nothing() {
  let m = GuardStealthModule::new(Host::from_raw(std::ptr::null()));
  assert!(matches!(m.on_request_pre(&req()), RequestDecision::Allow));
  m.on_settings(ModuleSettings::default()).unwrap();
  assert!(matches!(m.on_request_pre(&req()), RequestDecision::Allow));
}

#[test]
fn configured_it_strips_its_defaults_or_what_it_was_told() {
  let m = GuardStealthModule::new(Host::from_raw(std::ptr::null()));
  m.on_settings(serde_json::json!({}).into()).unwrap();
  match m.on_request_pre(&req()) {
    RequestDecision::ModifyHeaders { remove, .. } => {
      assert!(remove.contains(&"server".to_string()));
    }
    other => panic!("expected ModifyHeaders, got {other:?}"),
  }
  m.on_settings(serde_json::json!({ "strip_headers": ["x-internal"] }).into())
    .unwrap();
  match m.on_request_pre(&req()) {
    RequestDecision::ModifyHeaders { remove, .. } => assert_eq!(remove, vec!["x-internal"]),
    other => panic!("expected ModifyHeaders, got {other:?}"),
  }
}
