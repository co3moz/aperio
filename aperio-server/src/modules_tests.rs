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

#[test]
fn dynamic_security_codec_and_traffic_modules_work_end_to_end() {
  let Some(waf_path) = find_compiled_cdylib("aperio_mod_waf") else {
    return;
  };
  let Some(comp_path) = find_compiled_cdylib("aperio_mod_compression") else {
    return;
  };
  let Some(pin_path) = find_compiled_cdylib("aperio_mod_guard_pinning") else {
    return;
  };
  let Some(canary_path) = find_compiled_cdylib("aperio_mod_guard_canary") else {
    return;
  };
  let Some(stealth_path) = find_compiled_cdylib("aperio_mod_guard_stealth") else {
    return;
  };
  let Some(rl_path) = find_compiled_cdylib("aperio_mod_rate_limit") else {
    return;
  };
  let Some(quota_path) = find_compiled_cdylib("aperio_mod_quotas") else {
    return;
  };

  let dir = temp_data_dir("cdylib-suite");
  let host = ModuleHost::new(&ModulesSettings::default(), &dir, &[]);

  for path in [
    &waf_path,
    &comp_path,
    &pin_path,
    &canary_path,
    &stealth_path,
    &rl_path,
    &quota_path,
  ] {
    host
      .load_dynamic_file(path, true)
      .expect("load dynamic module");
  }

  let mut cfg = BTreeMap::new();
  cfg.insert(
    "waf".to_string(),
    serde_json::json!({ "blocked_paths": ["^/wp-admin"] }),
  );
  cfg.insert(
    "rate-limit".to_string(),
    serde_json::json!({ "burst": 2.0, "per_second": 0.01 }),
  );
  cfg.insert(
    "quotas".to_string(),
    serde_json::json!({ "host_request_limits": { "limited.example.com": 1 } }),
  );
  host.apply_settings(
    &ModulesSettings {
      enabled: vec![
        "waf".to_string(),
        "compression".to_string(),
        "guard-pinning".to_string(),
        "guard-canary".to_string(),
        "guard-stealth".to_string(),
        "rate-limit".to_string(),
        "quotas".to_string(),
      ],
      config: cfg,
      ..Default::default()
    },
    &[],
  );

  // 1. WAF blocks `/wp-admin` across FFI and explains why.
  let waf_req = RequestView {
    method: "GET".to_string(),
    host: Some("app.example.com".to_string()),
    path: "/wp-admin/install.php".to_string(),
    query: None,
    caller_ip: "203.0.113.10".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert!(matches!(
    host.run_request_pre(&waf_req),
    RequestDecision::Deny { status: 403, .. }
  ));
  let steps = host.run_explain(&ExplainInput {
    hostname: "app.example.com".to_string(),
    path: "/wp-admin".to_string(),
    method: "GET".to_string(),
  });
  assert!(steps.iter().any(|s| s.code == "waf_rule_blocked"));

  // 2. Quota module enforces 1-request cap for `limited.example.com`.
  let q_req = RequestView {
    method: "GET".to_string(),
    host: Some("limited.example.com".to_string()),
    path: "/ok".to_string(),
    query: None,
    caller_ip: "203.0.113.11".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert!(!matches!(
    host.run_request_pre(&q_req),
    RequestDecision::Deny { .. }
  ));
  assert!(matches!(
    host.run_request_pre(&q_req),
    RequestDecision::Deny { status: 429, .. }
  ));

  // 3. Compression codec round-trips across FFI.
  let payload = b"aperio dynamic codec payload ".repeat(48);
  let encoded = host
    .codec_encode(&payload)
    .expect("compression module encoded payload");
  assert!(encoded.len() < payload.len());
  let decoded = host
    .codec_decode(&encoded, payload.len() + 32)
    .expect("compression module decoded payload")
    .expect("valid zlib payload");
  assert_eq!(decoded, payload);

  // 4. Guard-pinning TOFU: first key pins, matching key passes, different key vetoes.
  let base_decl = DeclareView {
    client_id: "c1".to_string(),
    client_ip: "198.51.100.7".to_string(),
    org_id: None,
    token_id: Some("tok-pin".to_string()),
    token_name: Some("prod".to_string()),
    device_key: Some("dev-key-A".to_string()),
    service_name: Some("web".to_string()),
    hostnames: vec!["app.example.com".to_string()],
    path: None,
    public: false,
    canary_token: false,
    module_config: serde_json::Value::Null,
  };
  let has_veto = |decisions: &[(String, DeclareDecision)]| {
    decisions
      .iter()
      .any(|(_, d)| matches!(d, DeclareDecision::Veto { .. }))
  };
  assert!(!has_veto(&host.run_client_declare(&base_decl)));
  assert!(!has_veto(&host.run_client_declare(&base_decl)));
  let mismatch = DeclareView {
    device_key: Some("dev-key-B".to_string()),
    ..base_decl.clone()
  };
  assert!(has_veto(&host.run_client_declare(&mismatch)));

  // 5. Guard-canary vetoes canary tokens.
  let canary = DeclareView {
    canary_token: true,
    token_id: Some("tok-canary".to_string()),
    ..base_decl
  };
  assert!(has_veto(&host.run_client_declare(&canary)));

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inactive_modules_only_appear_in_inventory_and_unload_cleanly_on_disable() {
  let dir = temp_data_dir("unload-and-isolation");
  let initial = ModulesSettings {
    enabled: vec!["tunnels".to_string()],
    on_demand: vec!["cache".to_string()],
    disabled: vec!["inbox".to_string(), "waf".to_string()],
    ..Default::default()
  };
  let host = ModuleHost::new(&initial, &dir, &[]);

  // Capabilities list only Active modules; inactive modules remain catalog
  // references in `inventory()` for the Modules management page only.
  let caps = host.capabilities();
  assert!(
    caps
      .modules
      .iter()
      .all(|m| m.state == ModuleLifecycle::Active)
  );
  assert!(
    !caps
      .modules
      .iter()
      .any(|m| m.id == "inbox" || m.id == "cache" || m.id == "waf")
  );

  let inv = host.inventory();
  let inv_inbox = inv
    .modules
    .iter()
    .find(|m| m.id == "inbox")
    .expect("inbox listed as reference in inventory");
  assert_eq!(inv_inbox.state, ModuleLifecycle::Disabled);
  assert!(inv_inbox.ui.is_none());
  assert!(inv_inbox.ui_slots.is_empty());
  assert!(inv_inbox.i18n.is_empty());
  assert!(inv_inbox.settings_schema.is_none());

  // If the compiled cdylib exists, verify dynamic load -> active UI/i18n/schema
  // -> disable truly unloads it and removes every runtime contribution.
  if let Some(inbox_path) = find_compiled_cdylib("aperio_mod_inbox") {
    host
      .load_dynamic_file(&inbox_path, true)
      .expect("load inbox cdylib");
    assert!(host.has_dynamic_module("inbox"));
    assert!(host.dynamic_settings_schemas().contains_key("inbox"));
    let active_caps = host.capabilities();
    let active_inbox = active_caps
      .modules
      .iter()
      .find(|m| m.id == "inbox")
      .expect("active inbox appears in capabilities");
    assert!(active_inbox.ui.is_some());
    assert!(!active_inbox.i18n.is_empty());

    // Disabling must unload the dynamic handle and drop all runtime metadata.
    let after_disable = ModulesSettings {
      enabled: vec!["tunnels".to_string()],
      disabled: vec!["inbox".to_string()],
      ..Default::default()
    };
    host.apply_settings(&after_disable, &[]);
    assert!(!host.is_active("inbox"));
    assert!(!host.has_dynamic_module("inbox"));
    assert!(!host.dynamic_settings_schemas().contains_key("inbox"));
    assert!(!host.capabilities().modules.iter().any(|m| m.id == "inbox"));
    let inv_after = host.inventory();
    let ref_inbox = inv_after
      .modules
      .iter()
      .find(|m| m.id == "inbox")
      .expect("inbox remains catalog reference in inventory");
    assert!(ref_inbox.ui.is_none());
    assert!(ref_inbox.i18n.is_empty());
    assert!(ref_inbox.settings_schema.is_none());
  }

  let _ = std::fs::remove_dir_all(&dir);
}
