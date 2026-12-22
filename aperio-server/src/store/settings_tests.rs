//! What this pins down: a fresh database has no settings, a written document
//! reads back the same, it is stored in its minimal form, a document an
//! older release stored keeps the `access` it had, and a stored document this
//! build cannot read is an error rather than the defaults.

use super::*;

fn temp_dir() -> String {
  let dir =
    crate::test_support::test_temp_root().join(format!("settings-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  dir.to_string_lossy().into_owned()
}

#[test]
fn a_fresh_database_has_no_settings() {
  let store = SettingsStore::load(&temp_dir());
  assert_eq!(store.get().unwrap(), None);
}

#[test]
fn a_written_document_reads_back_and_is_stored_minimal() {
  let dir = temp_dir();
  let mut settings = ServerSettings::default();
  settings.cache.enabled = true;
  settings.limits.tunnels = 7;
  assert!(SettingsStore::load(&dir).put(&settings));

  let store = SettingsStore::load(&dir);
  assert_eq!(store.get().unwrap(), Some(settings));
  let raw: String = store
    .conn
    .query_row("SELECT data FROM settings WHERE id = 'server'", [], |r| {
      r.get(0)
    })
    .unwrap();
  assert_eq!(
    serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
    serde_json::json!({
      "access": "aperio",
      "cache": {"enabled": true},
      "limits": {"tunnels": 7}
    })
  );
}

/// Stores `raw` the way an older release left it, past everything this build
/// does to a document it writes.
fn stored_by_an_older_release(dir: &str, raw: &str) {
  let mut conn = super::super::open_db(dir);
  assert!(super::super::replace_all(
    &mut conn,
    "settings",
    &[("server".to_string(), raw.to_string())],
  ));
}

fn access_of(dir: &str) -> serde_json::Value {
  let settings = SettingsStore::load(dir).get().unwrap().unwrap();
  serde_json::to_value(settings.access).unwrap()
}

/// What 0.13 stored for a document that says `access: deny`: nothing, since
/// that was its default.
const STORED_BY_0_13: &str = r#"{"cache":{"enabled":true}}"#;

#[test]
fn a_database_0_13_stored_stays_closed() {
  let dir = temp_dir();
  stored_by_an_older_release(&dir, STORED_BY_0_13);
  assert_eq!(access_of(&dir), "deny");
  // Written down, so the first start creating the modules' table does not
  // turn it into a 0.14.0 database on the second.
  drop(crate::modules::host_api::HostContext::new(&dir));
  assert_eq!(access_of(&dir), "deny");
  let settings = SettingsStore::load(&dir).get().unwrap().unwrap();
  assert!(settings.cache.enabled, "the rest of the document is kept");
}

#[test]
fn a_database_0_14_0_has_served_keeps_what_it_served_under() {
  let dir = temp_dir();
  stored_by_an_older_release(&dir, STORED_BY_0_13);
  drop(crate::modules::host_api::HostContext::new(&dir));
  assert_eq!(access_of(&dir), "aperio");
}

#[test]
fn an_access_that_is_stored_is_never_touched() {
  let dir = temp_dir();
  stored_by_an_older_release(&dir, r#"{"access":"public"}"#);
  assert_eq!(access_of(&dir), "public");
}

#[test]
fn a_stored_document_this_build_cannot_read_is_an_error() {
  let dir = temp_dir();
  let mut store = SettingsStore::load(&dir);
  assert!(super::super::replace_all(
    &mut store.conn,
    "settings",
    &[(
      "server".to_string(),
      r#"{"no_such_section":{}}"#.to_string()
    )],
  ));
  let err = store
    .get()
    .expect_err("an unknown key must not read as defaults");
  assert!(err.contains("no_such_section"), "{err}");
}
