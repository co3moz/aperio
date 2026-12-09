//! The handoff to the `analytics` module: the history an earlier release
//! kept in the `stats` table comes out once, verbatim.

use super::*;

#[test]
fn the_legacy_history_is_taken_once() {
  let dir =
    crate::test_support::test_temp_root().join(format!("uptime-legacy-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  let dir = dir.to_string_lossy().to_string();
  {
    let conn = crate::store::open_db(&dir);
    conn
      .execute(
        "INSERT INTO stats (key, data) VALUES ('uptime', ?1)",
        rusqlite::params![r#"{"web":{"status":"up","last_seen":1,"days":{}}}"#],
      )
      .unwrap();
  }
  let raw = take_legacy_history(&dir).expect("the old row");
  let parsed: HashMap<String, EntityUptime> = serde_json::from_str(&raw).unwrap();
  assert_eq!(parsed["web"].status, Availability::Up);
  assert!(take_legacy_history(&dir).is_none(), "the row is gone");
}
