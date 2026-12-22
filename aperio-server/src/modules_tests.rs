//! Tests pinning down `ModuleHost` lifecycle, on-demand activation, client
//! negotiation, and SQLite KV persistence.

use super::*;
use aperio_config::modules::ModulesSettings;

/// A settings document that differs from the defaults only in its `modules`.
pub(crate) fn server_with(modules: &ModulesSettings) -> ServerSettings {
  ServerSettings {
    modules: modules.clone(),
    ..Default::default()
  }
}

impl ModuleHost {
  /// `new` for a test that only cares about the `modules` block.
  pub(crate) fn with_modules(modules: &ModulesSettings, data_dir: &str) -> Arc<Self> {
    Self::new(&server_with(modules), data_dir)
  }

  /// `apply_settings` for a test that only cares about the `modules` block.
  pub(crate) fn apply_modules(&self, modules: &ModulesSettings) {
    self.apply_settings(&server_with(modules))
  }
}

fn temp_data_dir(label: &str) -> String {
  let dir = std::env::temp_dir().join(format!("aperio-modhost-{label}-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  dir.to_string_lossy().to_string()
}

#[test]
fn explicit_enabled_and_disabled_lists_control_module_states() {
  let dir = temp_data_dir("states");
  let settings = ModulesSettings {
    enabled: vec!["waf".to_string()],
    on_demand: vec!["inbox".to_string()],
    disabled: vec!["quotas".to_string()],
    ..Default::default()
  };
  let host = ModuleHost::with_modules(&settings, &dir);
  assert!(host.is_active("waf"));
  assert!(!host.is_active("quotas"));
  assert!(!host.is_active("inbox"));

  // A client requiring an on-demand module activates it; one naming a
  // built-in feature (`cache`) needs nothing, since the server has it.
  let warnings = host
    .negotiate_client_modules(
      "web-1",
      &[
        "inbox".to_string(),
        "cache".to_string(),
        "nope?".to_string(),
      ],
    )
    .unwrap();
  assert!(host.is_active("inbox"));
  assert_eq!(warnings.len(), 1, "{warnings:?}");
  assert!(warnings[0].contains("nope"));

  // A required module that is neither active nor on-demand fails fast.
  let err = host
    .negotiate_client_modules("web-1", &["alerts".to_string()])
    .unwrap_err();
  assert!(err.contains("alerts"));
  let inv = host.inventory();
  assert!(inv.pending_requests.iter().any(|p| p.module_id == "alerts"));
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_module_that_came_with_the_server_waits_to_be_named() {
  let Some(built) = compiled_cdylib("aperio_mod_waf") else {
    return;
  };
  let dir = temp_data_dir("shipped");
  let root = Path::new(&dir);
  let shipped = root.join("shipped");
  std::fs::create_dir_all(&shipped).unwrap();
  let library = shipped.join(built.file_name().unwrap());
  std::fs::copy(&built, &library).unwrap();
  let modules = |enabled: &[&str], on_demand: &[&str]| ModulesSettings {
    enabled: enabled.iter().map(|s| s.to_string()).collect(),
    on_demand: on_demand.iter().map(|s| s.to_string()).collect(),
    allow_unsigned: true,
    ..Default::default()
  };
  let quiet = modules(&[], &[]);
  let host = ModuleHost::with_dirs(
    &server_with(&quiet),
    &dir,
    ModuleDirs::with_shipped(&quiet, &dir, Some(shipped.clone())),
  );
  let state_of = |id: &str| {
    let inv = host.inventory();
    inv.modules.into_iter().find(|m| m.id == id).unwrap().state
  };
  assert_eq!(state_of("waf"), ModuleLifecycle::Disabled);
  assert!(!host.has_dynamic_module("waf"));
  assert_eq!(
    host.inventory().shipped_dir,
    Some(shipped.display().to_string())
  );

  // Named, it runs; no longer named, it is off again rather than left on.
  host.apply_modules(&modules(&["waf"], &[]));
  assert!(host.has_dynamic_module("waf"));
  // And the header a client reads says so, in the form it is read in.
  let header = host.handshake_header_value();
  assert!(
    aperio_config::active_module_ids(&header).contains("waf"),
    "{header}"
  );
  host.apply_modules(&quiet);
  assert_eq!(state_of("waf"), ModuleLifecycle::Disabled);
  assert!(!host.has_dynamic_module("waf"));

  // `on_demand` names it too: it runs for the first client that asks.
  host.apply_modules(&modules(&[], &["waf"]));
  assert!(!host.has_dynamic_module("waf"));
  host
    .negotiate_client_modules("web-1", &["waf".to_string()])
    .unwrap();
  assert!(host.has_dynamic_module("waf"));
  host.apply_modules(&quiet);
  drop(host);
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_module_the_operator_installed_runs_without_a_list() {
  let Some(built) = compiled_cdylib("aperio_mod_waf") else {
    return;
  };
  let dir = temp_data_dir("installed");
  let installed = Path::new(&dir).join("modules");
  std::fs::create_dir_all(&installed).unwrap();
  std::fs::copy(&built, installed.join(built.file_name().unwrap())).unwrap();
  let settings = ModulesSettings {
    allow_unsigned: true,
    ..Default::default()
  };
  let host = ModuleHost::with_modules(&settings, &dir);
  assert!(host.has_dynamic_module("waf"));
  // Nothing is reported on that has no library to run.
  assert!(!host.is_active("inbox"));
  host.apply_modules(&ModulesSettings {
    disabled: vec!["waf".to_string()],
    ..settings
  });
  assert!(!host.has_dynamic_module("waf"));
  drop(host);
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_guard_is_refusing_until_its_module_runs() {
  let Some(built) = compiled_cdylib("aperio_mod_waf") else {
    return;
  };
  let dir = temp_data_dir("refusing");
  let mut server = ServerSettings {
    sites: vec![aperio_config::Site {
      hostname: "*".to_string(),
      waf: vec![aperio_config::WafRule {
        path: Some("^/x".to_string()),
        ..Default::default()
      }],
      ..Default::default()
    }],
    ..Default::default()
  };
  let waf = vec![(aperio_config::modules::guard::SITES_WAF, "waf")];

  // Off, and then named with no library to run: the routes are refused the
  // same, so it is reported the same.
  let host = ModuleHost::new(&server, &dir);
  assert_eq!(host.refusing(&server), waf);
  server.modules.enabled = vec!["waf".to_string()];
  host.apply_settings(&server);
  assert_eq!(host.refusing(&server), waf);

  let installed = Path::new(&dir).join("modules");
  std::fs::create_dir_all(&installed).unwrap();
  std::fs::copy(&built, installed.join(built.file_name().unwrap())).unwrap();
  server.modules.allow_unsigned = true;
  host.apply_settings(&server);
  assert!(host.refusing(&server).is_empty());
  drop(host);
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_built_in_feature_in_a_modules_list_is_ignored_there() {
  let dir = temp_data_dir("built-in");
  let host = ModuleHost::with_modules(
    &ModulesSettings {
      enabled: vec!["cache".to_string(), "waf".to_string()],
      disabled: vec!["tunnels".to_string()],
      ..Default::default()
    },
    &dir,
  );
  assert!(host.is_active("waf"));
  let ids: Vec<String> = host.inventory().modules.into_iter().map(|m| m.id).collect();
  assert!(!ids.contains(&"cache".to_string()), "{ids:?}");
  assert!(!ids.contains(&"tunnels".to_string()), "{ids:?}");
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

/// Loads the official `compression` module into `host`; `false` only when
/// the library is skipped on purpose (`APERIO_SKIP_CDYLIB_TESTS=1`).
pub(crate) fn load_compression(host: &ModuleHost) -> bool {
  let Some(path) = compiled_cdylib("aperio_mod_compression") else {
    return false;
  };
  host
    .load_dynamic_file(&path, true)
    .expect("load compression");
  true
}

/// The frame codec of a freshly loaded `compression` module, kept alive by
/// the codec itself after the host that loaded it is gone.
pub(crate) fn compression_codec() -> Option<FrameCodec> {
  let dir = temp_data_dir("codec");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);
  if !load_compression(&host) {
    return None;
  }
  host.frame_codec()
}

/// A module library the workspace build produced, for the tests that load
/// real ones. Missing, it fails the test with the command that builds it: a
/// test that returned early here would pass having tested nothing.
/// `APERIO_SKIP_CDYLIB_TESTS=1` skips on purpose, for a single-crate run.
pub(crate) fn compiled_cdylib(crate_stem: &str) -> Option<PathBuf> {
  if let Some(path) = find_compiled_cdylib(crate_stem) {
    return Some(path);
  }
  if std::env::var("APERIO_SKIP_CDYLIB_TESTS").is_ok_and(|v| v == "1") {
    eprintln!("skipping: {crate_stem} is not built and APERIO_SKIP_CDYLIB_TESTS=1");
    return None;
  }
  panic!(
    "{crate_stem} is not built: `cargo test` never builds a module's cdylib, run `cargo build --workspace --lib` first (or `cargo build -p {}`), or set APERIO_SKIP_CDYLIB_TESTS=1 to skip",
    crate_stem.replace('_', "-")
  );
}

#[test]
fn real_dynamic_cdylib_modules_load_and_execute_end_to_end() {
  let Some(inbox_path) = compiled_cdylib("aperio_mod_inbox") else {
    return;
  };
  let Some(alerts_path) = compiled_cdylib("aperio_mod_alerts") else {
    return;
  };

  let dir = temp_data_dir("cdylib-e2e");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);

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
    stages: Vec::new(),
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
        headers: Vec::new(),
      },
      Duration::from_secs(10),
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
        headers: Vec::new(),
      },
      Duration::from_secs(10),
    )
    .expect("inbox handled DELETE");
  assert_eq!(del_resp.status, 200);

  // 2. Load real compiled `aperio_mod_alerts.{dll,so,dylib}` over C-ABI.
  let loaded_alerts = host
    .load_dynamic_file(&alerts_path, true)
    .expect("load aperio_mod_alerts cdylib");
  assert_eq!(loaded_alerts, "alerts");

  // Alerting reads the server's `alerts` section, handed to it by the host.
  let settings: ServerSettings = serde_json::from_value(serde_json::json!({
    "modules": { "enabled": ["inbox", "alerts"] },
    "alerts": {
      "error_rate": 0.05,
      "rules": [{ "name": "high-err", "metric": "connected_clients", "above": 100 }]
    }
  }))
  .unwrap();
  host.apply_settings(&settings);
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
        headers: Vec::new(),
      },
      Duration::from_secs(10),
    )
    .expect("alerts handled GET /");
  assert_eq!(alerts_resp.status, 200);
  assert!(alerts_resp.body.contains("high-err"));

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dynamic_security_codec_and_traffic_modules_work_end_to_end() {
  let Some(waf_path) = compiled_cdylib("aperio_mod_waf") else {
    return;
  };
  let Some(comp_path) = compiled_cdylib("aperio_mod_compression") else {
    return;
  };
  let Some(pin_path) = compiled_cdylib("aperio_mod_guard_pinning") else {
    return;
  };
  let Some(canary_path) = compiled_cdylib("aperio_mod_guard_canary") else {
    return;
  };
  let Some(stealth_path) = compiled_cdylib("aperio_mod_guard_stealth") else {
    return;
  };
  let Some(rl_path) = compiled_cdylib("aperio_mod_rate_limit") else {
    return;
  };
  let Some(quota_path) = compiled_cdylib("aperio_mod_quotas") else {
    return;
  };

  let dir = temp_data_dir("cdylib-suite");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);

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
  // Pinning only runs when configured (or with `security.token_pinning`).
  cfg.insert("guard-pinning".to_string(), serde_json::json!({}));
  cfg.insert(
    "quotas".to_string(),
    serde_json::json!({ "host_request_limits": { "limited.example.com": 1 } }),
  );
  host.apply_modules(&ModulesSettings {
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
  });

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
  let codec = host
    .frame_codec()
    .expect("compression module is the frame codec");
  let encoded = codec
    .encode(&payload)
    .expect("compression module encoded payload");
  assert!(encoded.len() < payload.len());
  let decoded = codec
    .decode(&encoded, payload.len() + 32)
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
    decisions.iter().any(|(_, d)| {
      matches!(
        d,
        DeclareDecision::Veto { .. } | DeclareDecision::Disconnect { .. }
      )
    })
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
  let host = ModuleHost::with_modules(&initial, &dir);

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

  // A loaded module contributes its slots, translations and settings schema
  // while active, and disabling it unloads it and takes every one away:
  // `alerts` has a slot and translations, `waf` a settings schema.
  let (Some(alerts_path), Some(waf_path)) = (
    compiled_cdylib("aperio_mod_alerts"),
    compiled_cdylib("aperio_mod_waf"),
  ) else {
    let _ = std::fs::remove_dir_all(&dir);
    return;
  };
  host
    .load_dynamic_file(&alerts_path, true)
    .expect("load alerts");
  host.load_dynamic_file(&waf_path, true).expect("load waf");
  assert!(host.has_dynamic_module("alerts"));
  assert!(host.dynamic_settings_schemas().contains_key("waf"));
  let active_caps = host.capabilities();
  let active_alerts = active_caps
    .modules
    .iter()
    .find(|m| m.id == "alerts")
    .expect("active alerts appears in capabilities");
  assert!(!active_alerts.ui_slots.is_empty());
  assert!(!active_alerts.i18n.is_empty());

  host.apply_modules(&ModulesSettings {
    enabled: vec!["tunnels".to_string()],
    disabled: vec!["alerts".to_string(), "waf".to_string()],
    ..Default::default()
  });
  for id in ["alerts", "waf"] {
    assert!(!host.is_active(id));
    assert!(!host.has_dynamic_module(id));
    assert!(!host.capabilities().modules.iter().any(|m| m.id == id));
    let inv_after = host.inventory();
    let reference = inv_after
      .modules
      .iter()
      .find(|m| m.id == id)
      .expect("a disabled module remains a catalog reference in inventory");
    assert!(reference.ui_slots.is_empty());
    assert!(reference.i18n.is_empty());
    assert!(reference.settings_schema.is_none());
  }
  assert!(!host.dynamic_settings_schemas().contains_key("waf"));

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_faulted_module_stops_handling_its_id_so_its_routes_are_refused() {
  // The server has no WAF or route limit of its own: once the module that
  // holds them faults, `has_dynamic_module` says so and the proxy refuses the
  // routes those rules cover (see `missing_site_module`).
  let Some(waf_path) = compiled_cdylib("aperio_mod_waf") else {
    return;
  };
  let dir = temp_data_dir("fault-closed");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);
  host.load_dynamic_file(&waf_path, true).expect("load waf");
  assert!(host.has_dynamic_module("waf"));
  host.mark_faulted("waf", "panic in on_request_pre".to_string());
  assert!(!host.has_dynamic_module("waf"));
  assert!(!host.is_active("waf"));
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn on_demand_activation_survives_settings_changes_until_the_operator_revokes_it() {
  let dir = temp_data_dir("activation-kept");
  let settings = ModulesSettings {
    on_demand: vec!["inbox".to_string()],
    ..Default::default()
  };
  let host = ModuleHost::with_modules(&settings, &dir);
  host
    .negotiate_client_modules("web-1", &["inbox".to_string()])
    .unwrap();

  // An unrelated change keeps it active.
  host.apply_modules(&ModulesSettings {
    allow_unsigned: true,
    ..settings.clone()
  });
  assert!(host.is_active("inbox"));

  // Disabling it is the operator's word and ends the activation.
  host.apply_modules(&ModulesSettings {
    on_demand: Vec::new(),
    disabled: vec!["inbox".to_string()],
    ..Default::default()
  });
  assert!(!host.is_active("inbox"));

  // Approving it again does not bring the old activation back.
  host.apply_modules(&settings);
  assert!(!host.is_active("inbox"));
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pending_requests_ignore_malformed_ids_and_stay_bounded() {
  let dir = temp_data_dir("pending-bound");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);
  host.record_missing_request("web-1", "../etc");
  host.record_missing_request("web-1", "NOT-AN-ID");
  assert!(host.inventory().pending_requests.is_empty());

  for i in 0..(MAX_PENDING_REQUESTS + 50) {
    host.record_missing_request("web-1", &format!("mod-{i}"));
  }
  assert_eq!(
    host.inventory().pending_requests.len(),
    MAX_PENDING_REQUESTS
  );
  // An id already listed still counts past the bound.
  host.record_missing_request("web-2", "mod-0");
  let inv = host.inventory();
  let first = inv
    .pending_requests
    .iter()
    .find(|p| p.module_id == "mod-0")
    .unwrap();
  assert_eq!(first.count, 2);
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn module_kv_calls_are_confined_to_the_calling_modules_namespace() {
  let dir = temp_data_dir("kv-scope");
  let shared = Arc::new(host_api::HostContext::new(&dir));
  let a = host_api::build_module_api(&shared, "alpha");
  let b = host_api::build_module_api(&shared, "beta");
  let (a, b) = unsafe { (&*a.as_ptr(), &*b.as_ptr()) };
  let s = AperioSlice::from_str;

  // `beta` writes its own row; `alpha` naming `beta` gets a row of its own.
  assert_eq!((b.kv_put)(b.host_ctx, s("beta"), s("k"), s("from-beta")), 0);
  assert_eq!(
    (a.kv_put)(a.host_ctx, s("beta"), s("k"), s("from-alpha")),
    0
  );

  let read = |api: &aperio_abi::AperioHostApi, ns: &str| {
    let res = (api.kv_get)(api.host_ctx, s(ns), s("k"));
    res
      .is_ok()
      .then(|| res.payload.into_local_string().unwrap())
  };
  assert_eq!(read(b, "beta").as_deref(), Some("from-beta"));
  assert_eq!(read(a, "beta").as_deref(), Some("from-alpha"));
  assert_eq!(read(a, "alpha"), None);
  assert_eq!(
    shared.kv_get("alpha:beta", "k").as_deref(),
    Some("from-alpha")
  );

  // `read_metrics` answers from the cached snapshot, without the runtime.
  let res = (a.read_metrics)(a.host_ctx);
  assert!(res.is_ok());
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn library_declaring_another_id_is_refused_and_retired_modules_wait_for_dispatches() {
  let Some(inbox_path) = compiled_cdylib("aperio_mod_inbox") else {
    return;
  };
  let dir = temp_data_dir("id-and-retire");
  let shared = Arc::new(host_api::HostContext::new(&dir));

  let err = loader::DynamicModule::load(&inbox_path, &shared, true, Some("waf"))
    .err()
    .expect("a library loaded as `waf` that declares `inbox` is refused");
  assert!(err.contains("declares module id `inbox`"), "{err}");

  let module = Arc::new(
    loader::DynamicModule::load(&inbox_path, &shared, true, Some("inbox")).expect("load inbox"),
  );
  shared.dispatch_started();
  shared.retire(vec![module]);
  assert_eq!(shared.retired_count(), 1);
  shared.dispatch_finished();
  assert_eq!(shared.retired_count(), 0);
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hooks_see_credential_headers_by_name_only() {
  for name in [
    "Authorization",
    "cookie",
    "PROXY-AUTHORIZATION",
    "x-aperio-token",
    "X-Api-Key",
  ] {
    assert!(is_credential_header(name), "{name}");
  }
  for name in ["user-agent", "content-type", "x-forwarded-for", "host"] {
    assert!(!is_credential_header(name), "{name}");
  }
}

#[test]
fn a_loaded_compression_module_encodes_the_tunnel_frames_the_client_can_inflate() {
  use axum::extract::ws::Message;
  let Some(path) = compiled_cdylib("aperio_mod_compression") else {
    return;
  };
  let dir = temp_data_dir("codec-wired");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);
  host
    .load_dynamic_file(&path, true)
    .expect("load compression");

  let text = format!("{{\"type\":\"ping\",\"pad\":\"{}\"}}", "a".repeat(512));
  let codec = host.frame_codec().expect("compression is the frame codec");
  let Message::Binary(frame) =
    crate::tunnel::ws::writer_transform(Message::Text(text.clone().into()), Some(&codec))
  else {
    panic!("a compressed text frame goes out binary");
  };
  // The client inflates with plain zlib, which is what the built-in reader is.
  assert_eq!(
    crate::protocol::decompress_frame(&frame, 1 << 20).as_deref(),
    Some(text.as_str())
  );
  // And the module reads what the built-in writer makes.
  let builtin = crate::protocol::compress_frame(&text);
  let decoded = codec.decode(&builtin, 1 << 20).unwrap();
  assert_eq!(decoded, text.as_bytes());
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_module_is_handed_only_its_own_config_and_catalog_sections() {
  let mut server = ServerSettings::default();
  server
    .modules
    .config
    .insert("acme-thing".to_string(), serde_json::json!({ "x": 1 }));
  server
    .modules
    .config
    .insert("alerts".to_string(), serde_json::json!({ "y": 2 }));
  let doc = serde_json::to_value(&server).unwrap();

  // An official module: its own config, and exactly the catalog's sections.
  let alerts = settings_envelope(&doc, "alerts");
  assert_eq!(alerts["config"], serde_json::json!({ "y": 2 }));
  let sections = alerts["sections"].as_object().unwrap();
  let want: Vec<&str> = find_module("alerts").unwrap().settings_sections.to_vec();
  assert_eq!(
    sections.keys().map(String::as_str).collect::<Vec<_>>(),
    want
  );
  assert!(!sections.contains_key("oidc"));

  // A third-party module: its config and nothing of the settings document.
  let third = settings_envelope(&doc, "acme-thing");
  assert_eq!(third["config"], serde_json::json!({ "x": 1 }));
  assert!(third["sections"].as_object().unwrap().is_empty());

  // A module with no config gets null, never another module's.
  assert!(settings_envelope(&doc, "waf")["config"].is_null());
}

#[test]
fn without_the_compression_module_the_server_has_no_frame_codec() {
  let dir = temp_data_dir("no-codec");
  let host = ModuleHost::with_modules(&ModulesSettings::default(), &dir);
  assert!(host.frame_codec().is_none());
  let _ = std::fs::remove_dir_all(&dir);
}
