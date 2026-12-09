//! What the inbox module has to keep straight without a host: the key order
//! that makes a listing newest first, and the settings it reads from the
//! sections the host hands it.

use super::*;

#[test]
fn keys_sort_newest_last_so_a_descending_listing_is_newest_first() {
  let older = entry_key(1_700_000_000_000, "a");
  let newer = entry_key(1_700_000_000_001, "b");
  assert!(older < newer);
  assert_eq!(arrived_ms(&newer), Some(1_700_000_000_001));
  assert_eq!(arrived_ms("x:1:2"), None);
}

#[test]
fn redaction_and_retention_come_from_the_servers_sections() {
  let m = InboxModule::new(Host::from_raw(std::ptr::null()));
  let mut sections = std::collections::BTreeMap::new();
  sections.insert("inspector.redact".to_string(), serde_json::json!(false));
  sections.insert("retention.captures".to_string(), serde_json::json!("7d"));
  m.on_settings(ModuleSettings {
    config: serde_json::Value::Null,
    sections,
  })
  .unwrap();
  let s = m.settings.read().unwrap().clone();
  assert!(!s.redact);
  assert_eq!(s.keep_ms, Some(7 * 86_400 * 1000));

  // Nothing set: redaction stays on, entries are kept up to the cap.
  m.on_settings(ModuleSettings::default()).unwrap();
  let s = m.settings.read().unwrap().clone();
  assert!(s.redact);
  assert_eq!(s.keep_ms, None);
}
