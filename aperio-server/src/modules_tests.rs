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

fn find_compiled_cdylib(crate_stem: &str) -> Option<PathBuf> {
  let file_name = if cfg!(target_os = "windows") {
    format!("{crate_stem}.dll")
  } else if cfg!(target_os = "macos") {
    format!("lib{crate_stem}.dylib")
  } else {
    format!("lib{crate_stem}.so")
  };
  let mut candidates: Vec<PathBuf> = Vec::new();
  if let Ok(exe) = std::env::current_exe() {
    for ancestor in exe.ancestors().skip(1).take(5) {
      candidates.push(ancestor.join(&file_name));
      candidates.push(ancestor.join("deps").join(&file_name));
    }
  }
  if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
    candidates.push(PathBuf::from(&target_dir).join("debug").join(&file_name));
  }
  candidates.push(
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
      .join("../target/debug")
      .join(&file_name),
  );
  candidates.into_iter().find(|p| p.is_file())
}

#[test]
fn real_dynamic_cdylib_modules_load_and_execute_end_to_end() {
  let Some(inbox_path) = find_compiled_cdylib("aperio_mod_inbox") else {
    // Only skip when running a single-crate test without building workspace cdylibs.
    return;
  };
  let Some(alerts_path) = find_compiled_cdylib("aperio_mod_alerts") else {
    return;
  };

  let dir = temp_data_dir("cdylib-e2e");
  let host = ModuleHost::new(&ModulesSettings::default(), &dir, &[]);

  // 1. Load real compiled `aperio_mod_inbox.{dll,so,dylib}` over C-ABI.
  let loaded_inbox = host
    .load_dynamic_file(&inbox_path, true)
    .expect("load aperio_mod_inbox cdylib");
  assert_eq!(loaded_inbox, "inbox");
  assert!(host.has_dynamic_module("inbox"));

  // Capabilities reflect the dynamic UI manifest from the loaded shared library.
  let caps = host.capabilities();
  assert!(caps.active.contains(&"inbox".to_string()));
  let inbox_view = caps
    .modules
    .iter()
    .find(|m| m.id == "inbox")
    .expect("inbox in capabilities");
  assert_eq!(inbox_view.source, "dynamic");
  assert!(inbox_view.ui.is_some());

  // Fire `on_request_post` across the FFI boundary -> persists into SQLite KV.
  host.run_request_post(&TxView {
    id: "wh-001".to_string(),
    timestamp: "2026-12-08T00:00:00Z".to_string(),
    method: "POST".to_string(),
    host: Some("hooks.example.com".to_string()),
    uri: "/stripe".to_string(),
    status: 200,
    duration_ms: 14,
    caller_ip: "203.0.113.5".to_string(),
    org_id: Some("acme".to_string()),
    service: Some("billing".to_string()),
    webhook_inbox: true,
    request_headers: vec![("content-type".to_string(), "application/json".to_string())],
    request_body_b64: Some("eyJvayI6dHJ1ZX0=".to_string()),
    body_truncated: false,
  });

  // Query the dynamic module's own HTTP API across FFI.
  let list_resp = host
    .handle_api(
      "inbox",
      ApiRequest {
        method: "GET".to_string(),
        path: "/".to_string(),
        query: BTreeMap::new(),
        org_id: Some("acme".to_string()),
        role: "viewer".to_string(),
        actor: "tester".to_string(),
        caller_ip: "127.0.0.1".to_string(),
        body: None,
      },
    )
    .expect("inbox handled GET /");
  assert_eq!(list_resp.status, 200);
  assert!(list_resp.body.contains("wh-001"));
  assert!(list_resp.body.contains("hooks.example.com"));

  // Delete the stored webhook across FFI.
  let del_resp = host
    .handle_api(
      "inbox",
      ApiRequest {
        method: "DELETE".to_string(),
        path: "/wh-001".to_string(),
        query: BTreeMap::new(),
        org_id: Some("acme".to_string()),
        role: "operator".to_string(),
        actor: "tester".to_string(),
        caller_ip: "127.0.0.1".to_string(),
        body: None,
      },
    )
    .expect("inbox handled DELETE");
  assert_eq!(del_resp.status, 200);

  // 2. Load real compiled `aperio_mod_alerts.{dll,so,dylib}` over C-ABI.
  let loaded_alerts = host
    .load_dynamic_file(&alerts_path, true)
    .expect("load aperio_mod_alerts cdylib");
  assert_eq!(loaded_alerts, "alerts");

  // Push alert rules via settings update and query module API.
  let mut cfg_map = BTreeMap::new();
  cfg_map.insert(
    "alerts".to_string(),
    serde_json::json!({
      "rules": [
        { "id": "high-err", "metric": "error_rate_pct", "op": ">", "threshold": 5.0 }
      ]
    }),
  );
  host.apply_settings(
    &ModulesSettings {
      enabled: vec!["inbox".to_string(), "alerts".to_string()],
      config: cfg_map,
      ..Default::default()
    },
    &[],
  );
  host.run_tick(1_700_000_000_000);
  let alerts_resp = host
    .handle_api(
      "alerts",
      ApiRequest {
        method: "GET".to_string(),
        path: "/".to_string(),
        query: BTreeMap::new(),
        org_id: None,
        role: "viewer".to_string(),
        actor: "tester".to_string(),
        caller_ip: "127.0.0.1".to_string(),
        body: None,
      },
    )
    .expect("alerts handled GET /");
  assert_eq!(alerts_resp.status, 200);
  assert!(alerts_resp.body.contains("high-err"));

  let _ = std::fs::remove_dir_all(&dir);
}
