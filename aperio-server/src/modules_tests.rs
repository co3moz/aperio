//! Tests pinning down `ModuleHost` lifecycle, on-demand activation, client
//! negotiation, and SQLite KV persistence.

use super::*;

fn temp_data_dir(label: &str) -> String {
  let dir = std::env::temp_dir().join(format!("aperio-modhost-{label}-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  dir.to_string_lossy().to_string()
}

#[test]
fn explicit_enabled_and_disabled_lists_control_module_states() {
  let dir = temp_data_dir("states");
  let settings = ModulesSettings {
    enabled: vec!["exposes-policy".to_string()],
    on_demand: vec!["inbox".to_string()],
    disabled: vec!["inspector".to_string()],
    ..Default::default()
  };
  let host = ModuleHost::new(&settings, &dir, &[]);
  assert!(host.is_active("tunnels"));
  assert!(host.is_active("exposes"));
  assert!(host.is_active("exposes-policy"));
  assert!(!host.is_active("inspector"));
  assert!(!host.is_active("inbox"));

  // Client requesting optional/required on-demand module activates it.
  let warnings = host
    .negotiate_client_modules("web-1", &["inbox".to_string(), "cache?".to_string()])
    .unwrap();
  assert!(host.is_active("inbox"));
  assert_eq!(warnings.len(), 1);
  assert!(warnings[0].contains("cache"));

  // Client requesting a required module that is not active/on-demand fails fast.
  let err = host
    .negotiate_client_modules("web-1", &["waf".to_string()])
    .unwrap_err();
  assert!(err.contains("waf"));

  let inv = host.inventory();
  assert!(inv.pending_requests.iter().any(|p| p.module_id == "waf"));
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn host_kv_store_persists_and_lists_by_prefix() {
  let dir = temp_data_dir("kv");
  let ctx = host_api::HostContext::new(&dir);
  assert!(ctx.kv_put("inbox", "org1:001", "{\"a\":1}"));
  assert!(ctx.kv_put("inbox", "org1:002", "{\"a\":2}"));
  assert!(ctx.kv_put("inbox", "org2:001", "{\"a\":3}"));

  assert_eq!(
    ctx.kv_get("inbox", "org1:001").as_deref(),
    Some("{\"a\":1}")
  );
  let rows = ctx.kv_list("inbox", "org1:", 10);
  assert_eq!(rows.len(), 2);
  assert_eq!(rows[0].key, "org1:002");

  assert!(ctx.kv_delete("inbox", "org1:001"));
  assert!(ctx.kv_get("inbox", "org1:001").is_none());
  let _ = std::fs::remove_dir_all(&dir);
}
