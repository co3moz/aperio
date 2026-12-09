//! Unit tests for the `aperio-mod-inbox` dynamic module.

use super::*;

#[test]
fn manifest_declares_declarative_inbox_view() {
  let host = Host::from_raw(std::ptr::null());
  let module = InboxModule::new(host);
  let m = module.manifest();
  assert_eq!(m.id, "inbox");
  assert!(m.settings_schema.is_some());
  let ui = m.ui.expect("declarative ui present");
  assert_eq!(ui.kind, UiKind::Declarative);
  let view = ui.view.expect("declarative view");
  assert_eq!(view.list_endpoint, "/");
  assert_eq!(view.row_actions.len(), 2);
}

#[test]
fn settings_validation_accepts_partial_config() {
  let host = Host::from_raw(std::ptr::null());
  let module = InboxModule::new(host);
  module
    .on_settings(serde_json::json!({ "max_entries": 120 }).into())
    .expect("valid settings");
  let cfg = module.settings.read().unwrap();
  assert_eq!(cfg.max_entries, 120);
  assert_eq!(cfg.max_body_bytes, DEFAULT_MAX_BODY_BYTES);
}
