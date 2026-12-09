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
