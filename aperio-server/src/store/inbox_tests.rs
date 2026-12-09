//! What the server still has to get right about the inbox once the module
//! owns it: moving an old table's rows out exactly once, and keys that sort
//! the way the module lists them.

use super::*;

fn entry(id: &str, timestamp: &str) -> InboxEntry {
  InboxEntry {
    id: id.to_string(),
    timestamp: timestamp.to_string(),
    method: "POST".to_string(),
    uri: "/hook".to_string(),
    host: None,
    headers: Vec::new(),
    body: None,
    body_truncated: false,
    status: 200,
    service: None,
    org_id: None,
  }
}

#[test]
fn keys_order_by_arrival_whatever_the_offset() {
  let a = module_key(&entry("a", "2026-12-09T10:00:00+03:00"));
  let b = module_key(&entry("b", "2026-12-09T08:00:01+00:00"));
  assert!(a < b, "07:00Z sorts before 08:00:01Z");
  assert!(a.starts_with(KEY_PREFIX));
}

#[test]
fn an_old_inbox_table_is_handed_over_once_and_emptied() {
  let dir = crate::test_support::test_temp_root().join(format!("inbox-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  let dir = dir.to_string_lossy().to_string();
  let conn = crate::store::open_db(&dir);
  let row = entry("old-1", "2026-01-01T00:00:00+00:00");
  conn
    .execute(
      "INSERT INTO inbox (id, data) VALUES (?1, ?2)",
      rusqlite::params![row.id, serde_json::to_string(&row).unwrap()],
    )
    .unwrap();

  let taken = take_legacy_rows(&dir);
  assert_eq!(taken.len(), 1);
  assert_eq!(taken[0].id, "old-1");
  assert!(take_legacy_rows(&dir).is_empty(), "taken means gone");
}
