//! Unit tests for `aperio-mod-guard-canary`.

use super::*;

#[test]
fn non_canary_declarations_pass_without_tripping() {
  let host = Host::from_raw(std::ptr::null());
  let m = GuardCanaryModule::new(host);
  let decl = DeclareView {
    client_id: "c1".to_string(),
    client_ip: "127.0.0.1".to_string(),
    org_id: None,
    token_id: Some("t1".to_string()),
    token_name: Some("prod".to_string()),
    device_key: None,
    service_name: Some("web".to_string()),
    hostnames: vec!["app.example.com".to_string()],
    path: None,
    public: false,
    canary_token: false,
    module_config: serde_json::Value::Null,
  };
  assert_eq!(m.on_client_declare(&decl), DeclareDecision::Allow);
  assert_eq!(m.trips.load(Ordering::Relaxed), 0);
}
