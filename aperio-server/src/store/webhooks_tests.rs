//! The handoff to the `webhooks` module: rows an earlier release kept in the
//! server's tables come out once, keyed the way the module reads them, and a
//! dump's webhook records still parse when they predate a field.

use super::*;

#[test]
fn legacy_rows_are_taken_once_with_the_modules_keys() {
  let dir =
    crate::test_support::test_temp_root().join(format!("webhooks-legacy-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  let dir = dir.to_string_lossy().to_string();
  {
    let mut conn = crate::store::open_db(&dir);
    crate::store::replace_all(
      &mut conn,
      "webhooks",
      &[(
        "h1".to_string(),
        r#"{"id":"h1","name":"ops","url":"http://x","events":[],"enabled":true,"created_at":5}"#
          .to_string(),
      )],
    );
    crate::store::replace_all(
      &mut conn,
      "webhook_deliveries",
      &[(
        "d1".to_string(),
        r#"{"id":"d1","webhook_id":"h1","created_at":7}"#.to_string(),
      )],
    );
  }
  let rows = take_legacy_rows(&dir);
  let keys: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
  assert_eq!(keys, vec!["w:h1", "d:000000000007000:d1"]);
  assert!(take_legacy_rows(&dir).is_empty(), "the tables are emptied");
}

#[test]
fn a_dumped_webhook_without_newer_fields_still_parses() {
  let legacy: Webhook = serde_json::from_str(
    r#"{"id":"1","name":"old","url":"http://x","events":[],"enabled":true,"created_at":0}"#,
  )
  .unwrap();
  assert_eq!(legacy.format, WebhookFormat::Generic);
  assert_eq!(hook_key(&legacy.id), "w:1");
}
