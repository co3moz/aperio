//! Unit tests for `aperio-mod-guard-pinning`.

use super::*;

#[test]
fn settings_toggle_require_device_key() {
  let host = Host::from_raw(std::ptr::null());
  let m = GuardPinningModule::new(host);
  assert!(!m.require_device_key.load(Ordering::Relaxed));
  m.on_settings(serde_json::json!({ "require_device_key": true }).into())
    .unwrap();
  assert!(m.require_device_key.load(Ordering::Relaxed));
}

#[test]
fn the_servers_token_pinning_switch_requires_a_device_key() {
  let m = GuardPinningModule::new(Host::from_raw(std::ptr::null()));
  let mut sections = std::collections::BTreeMap::new();
  sections.insert(
    "security.token_pinning".to_string(),
    serde_json::Value::Bool(true),
  );
  m.on_settings(ModuleSettings {
    config: serde_json::Value::Null,
    sections,
  })
  .unwrap();
  assert!(m.require_device_key.load(Ordering::Relaxed));

  // A client without a key cannot be pinned, so it is refused outright.
  let decl = DeclareView {
    client_id: "c1".to_string(),
    client_ip: "198.51.100.7".to_string(),
    org_id: None,
    token_id: Some("tok".to_string()),
    token_name: Some("prod".to_string()),
    device_key: None,
    service_name: None,
    hostnames: Vec::new(),
    path: None,
    public: false,
    canary_token: false,
    module_config: serde_json::Value::Null,
  };
  assert!(matches!(
    m.on_client_declare(&decl),
    DeclareDecision::Disconnect { .. }
  ));
}
