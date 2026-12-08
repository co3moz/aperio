//! Dynamic module host (`ModuleHost`): manages official and third-party
//! `.dll` / `.so` / `.dylib` modules, on-demand activation, lifecycle states,
//! capability discovery, and C-ABI hook dispatch.

pub(crate) mod host_api;
pub(crate) mod loader;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, mpsc};

use aperio_abi::{
  APERIO_ABI_VERSION, APERIO_ERR_PANIC, AperioHostApi, AperioResult, AperioSlice,
  CAP_CLIENT_DECLARE, CAP_EVENTS, CAP_EXPLAIN, CAP_FRAME_CODEC, CAP_HTTP_API, CAP_REQUEST_POST,
  CAP_REQUEST_PRE, CAP_SETTINGS, CAP_TICK, CAP_TUNNEL_MSG, CAP_UI,
};
use aperio_config::modules::{
  META_PACKS, ModuleTier, ModulesSettings, OFFICIAL_MODULES, default_enabled_modules, find_module,
  resolve_with_dependencies,
};
use aperio_sdk::types::{
  ApiRequest, ApiResponse, DeclareDecision, DeclareView, EventView, ExplainInput, ExplainStep,
  Manifest, RequestDecision, RequestView, TxView, UiAsset,
};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

use crate::modules::host_api::{HostContext, build_host_api};
use crate::modules::loader::{DynamicModule, find_library_file};
use crate::state::AppState;

/// Runtime lifecycle state of one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ModuleLifecycle {
  Active,
  OnDemand,
  Disabled,
  Dormant,
  Faulted,
}

/// Operator-selected activation mode for a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ModuleMode {
  Enabled,
  OnDemand,
  Disabled,
}

/// Public summary of one module exposed by `/aperio/api/modules` and
/// `/aperio/api/capabilities`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct ModuleView {
  pub(crate) id: String,
  pub(crate) version: String,
  pub(crate) category: String,
  pub(crate) description: String,
  pub(crate) tier: String,
  pub(crate) source: String,
  pub(crate) state: ModuleLifecycle,
  pub(crate) requires: Vec<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) fault: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) path: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) sha256: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) ui: Option<serde_json::Value>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(crate) ui_slots: Vec<serde_json::Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) settings_schema: Option<serde_json::Value>,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub(crate) i18n: BTreeMap<String, BTreeMap<String, String>>,
}

/// Pending client request for a module that is not installed or active.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct PendingModuleRequest {
  pub(crate) module_id: String,
  pub(crate) client: String,
  pub(crate) count: u64,
}

/// Response of `GET /aperio/api/capabilities`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct CapabilitiesPayload {
  pub(crate) core_version: String,
  pub(crate) abi_version: u32,
  pub(crate) active: Vec<String>,
  pub(crate) on_demand: Vec<String>,
  pub(crate) disabled: Vec<String>,
  pub(crate) modules: Vec<ModuleView>,
}

/// Full inventory returned by `GET /aperio/api/modules`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct ModulesInventory {
  pub(crate) abi_version: u32,
  pub(crate) modules_dir: String,
  pub(crate) allow_unsigned: bool,
  pub(crate) modules: Vec<ModuleView>,
  pub(crate) meta_packs: Vec<MetaPackView>,
  pub(crate) pending_requests: Vec<PendingModuleRequest>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct MetaPackView {
  pub(crate) name: String,
  pub(crate) description: String,
  pub(crate) modules: Vec<String>,
}

struct HostInner {
  modules_dir: PathBuf,
  allow_unsigned: bool,
  /// Official or external module lifecycle states by id.
  states: BTreeMap<String, ModuleLifecycle>,
  /// Fault reasons for modules that failed to load or panicked.
  faults: BTreeMap<String, String>,
  /// Dynamic `.dll/.so/.dylib` instances currently loaded in memory, sorted by priority.
  dynamic: Vec<Arc<DynamicModule>>,
  /// Per-module config documents from `settings.modules.config`.
  configs: BTreeMap<String, serde_json::Value>,
  /// Client requests for missing modules (for dashboard operator notification).
  pending_requests: BTreeMap<String, PendingModuleRequest>,
}

/// Central host managing official built-in capability gates and dynamically
/// loaded `.dll`/`.so`/`.dylib` modules.
pub(crate) struct ModuleHost {
  host_ctx: Arc<HostContext>,
  host_api: Box<AperioHostApi>,
  inner: RwLock<HostInner>,
}

impl ModuleHost {
  /// Constructs a `ModuleHost` from `settings`, `data_dir`, and optional
  /// `APERIO_MODULES` boot overrides.
  pub(crate) fn new(
    settings: &ModulesSettings,
    data_dir: &str,
    boot_modules: &[String],
  ) -> Arc<Self> {
    let host_ctx = Arc::new(HostContext::new(data_dir));
    let host_api = build_host_api(&host_ctx);
    let modules_dir = settings
      .dir
      .as_deref()
      .filter(|s| !s.trim().is_empty())
      .map(PathBuf::from)
      .unwrap_or_else(|| Path::new(data_dir).join("modules"));

    let host = Arc::new(Self {
      host_ctx,
      host_api,
      inner: RwLock::new(HostInner {
        modules_dir,
        allow_unsigned: settings.allow_unsigned,
        states: BTreeMap::new(),
        faults: BTreeMap::new(),
        dynamic: Vec::new(),
        configs: settings.config.clone(),
        pending_requests: BTreeMap::new(),
      }),
    });
    host.apply_settings(settings, boot_modules);
    host
  }

  /// Attaches the live [`AppState`] after `AppState` construction completes.
  pub(crate) fn attach_state(&self, state: &Arc<AppState>) {
    self.host_ctx.attach_state(state);
  }

  /// Synchronizes enabled/on-demand/disabled sets and loads any enabled
  /// `.dll/.so/.dylib` files found in `modules_dir`.
  pub(crate) fn apply_settings(&self, settings: &ModulesSettings, boot_modules: &[String]) {
    let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
    inner.allow_unsigned = settings.allow_unsigned;
    inner.configs = settings.config.clone();

    let mut want_enabled: Vec<String> = default_enabled_modules();
    let explicit_list = !settings.enabled.is_empty() || !boot_modules.is_empty();
    if explicit_list {
      want_enabled.extend(settings.enabled.iter().cloned());
      want_enabled.extend(boot_modules.iter().cloned());
    } else {
      // Backward-compatible mode: when no explicit module list is configured,
      // built-in official modules stay active unless explicitly disabled or
      // placed into `on_demand`.
      for entry in OFFICIAL_MODULES {
        if !settings.is_explicitly_disabled(entry.id) && !settings.is_on_demand(entry.id) {
          want_enabled.push(entry.id.to_string());
        }
      }
    }

    let resolved = match resolve_with_dependencies(&want_enabled) {
      Ok(r) => r,
      Err(e) => {
        warn!("Module dependency resolution failed: {e}");
        want_enabled
      }
    };
    let enabled_set: BTreeSet<String> = resolved.into_iter().collect();
    let on_demand_set: BTreeSet<String> = settings
      .on_demand
      .iter()
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty())
      .collect();
    let disabled_set: BTreeSet<String> = settings
      .disabled
      .iter()
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty())
      .collect();

    // Update official catalog module states.
    for entry in OFFICIAL_MODULES {
      let id = entry.id.to_string();
      let state = if disabled_set.contains(&id) {
        ModuleLifecycle::Disabled
      } else if on_demand_set.contains(&id) && !enabled_set.contains(&id) {
        ModuleLifecycle::OnDemand
      } else if enabled_set.contains(&id) {
        ModuleLifecycle::Active
      } else {
        ModuleLifecycle::Disabled
      };
      inner.states.insert(id, state);
    }

    // Track any third-party module ids explicitly named in enabled/on_demand.
    for id in enabled_set.iter().chain(on_demand_set.iter()) {
      if find_module(id).is_none() {
        let state = if disabled_set.contains(id) {
          ModuleLifecycle::Disabled
        } else if enabled_set.contains(id) {
          ModuleLifecycle::Active
        } else {
          ModuleLifecycle::OnDemand
        };
        inner.states.insert(id.clone(), state);
      }
    }

    // Unload any dynamic `.dll/.so/.dylib` whose module is no longer Active so
    // its destructor runs, library handle closes, and no hooks/UI/i18n remain
    // resident after disable or switch to on-demand.
    let active_set: BTreeSet<String> = inner
      .states
      .iter()
      .filter(|(_, s)| **s == ModuleLifecycle::Active)
      .map(|(id, _)| id.clone())
      .collect();
    let unloaded: Vec<Arc<DynamicModule>> = {
      let mut dropped = Vec::new();
      let mut i = 0;
      while i < inner.dynamic.len() {
        if active_set.contains(&inner.dynamic[i].id) {
          i += 1;
        } else {
          dropped.push(inner.dynamic.remove(i));
        }
      }
      dropped
    };
    for m in &unloaded {
      info!("Unloaded dynamic module `{}` v{}", m.id, m.version);
    }

    // Load dynamic `.dll/.so/.dylib` binaries for every Active module that has
    // a library file in `modules_dir` and is not already loaded.
    let active_ids: Vec<String> = active_set.iter().cloned().collect();
    let dir = inner.modules_dir.clone();
    let allow_unsigned = inner.allow_unsigned;
    let host_api_ptr: *const AperioHostApi = &*self.host_api;

    for id in active_ids {
      if inner.dynamic.iter().any(|m| m.id == id) {
        continue;
      }
      if let Some(lib_path) = find_library_file(&dir, &id) {
        match DynamicModule::load(&lib_path, host_api_ptr, allow_unsigned) {
          Ok(module) => {
            let loaded_id = module.id.clone();
            let loaded_ver = module.version.clone();
            let arc_mod = Arc::new(module);
            if let Some(cfg) = inner.configs.get(&loaded_id) {
              push_settings_to_module(&arc_mod, cfg);
            }
            inner.dynamic.push(arc_mod);
            inner.faults.remove(&loaded_id);
            info!(
              "Loaded dynamic module `{loaded_id}` v{loaded_ver} from {}",
              lib_path.display()
            );
          }
          Err(e) => {
            error!("Failed to load dynamic module `{id}`: {e}");
            inner.states.insert(id.clone(), ModuleLifecycle::Faulted);
            inner.faults.insert(id, e);
          }
        }
      }
    }

    // Re-sort dynamic modules by priority (lower runs earlier).
    inner.dynamic.sort_by_key(|m| m.priority);

    // Push updated per-module configs to already-loaded dynamic modules.
    for m in &inner.dynamic {
      if let Some(cfg) = inner.configs.get(&m.id) {
        push_settings_to_module(m, cfg);
      }
    }
    drop(inner);
    // Drop unloaded module handles outside the lock so their destructors can
    // never deadlock on `ModuleHost`.
    drop(unloaded);
    self.host_ctx.notify_capabilities_changed();
  }

  /// Directly loads a dynamic `.dll/.so/.dylib` module from `path` (used by
  /// tests and explicit CLI loading).
  #[allow(dead_code)] // Called by dynamic-module integration tests and CLI loader.
  pub(crate) fn load_dynamic_file(
    &self,
    path: &Path,
    allow_unsigned: bool,
  ) -> Result<String, String> {
    let host_api_ptr: *const AperioHostApi = &*self.host_api;
    let module = DynamicModule::load(path, host_api_ptr, allow_unsigned)?;
    let id = module.id.clone();
    let arc_mod = Arc::new(module);
    let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
    if let Some(cfg) = inner.configs.get(&id) {
      push_settings_to_module(&arc_mod, cfg);
    }
    inner.dynamic.retain(|m| m.id != id);
    inner.dynamic.push(arc_mod);
    inner.dynamic.sort_by_key(|m| m.priority);
    inner.states.insert(id.clone(), ModuleLifecycle::Active);
    inner.faults.remove(&id);
    drop(inner);
    self.host_ctx.notify_capabilities_changed();
    Ok(id)
  }

  /// True when module `id` is currently active.
  pub(crate) fn is_active(&self, id: &str) -> bool {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    inner
      .states
      .get(id)
      .is_some_and(|s| *s == ModuleLifecycle::Active)
  }

  /// True when a dynamic `.dll/.so` binary is currently handling `id`.
  pub(crate) fn has_dynamic_module(&self, id: &str) -> bool {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    inner.dynamic.iter().any(|m| m.id == id)
      && inner
        .states
        .get(id)
        .is_some_and(|s| *s == ModuleLifecycle::Active)
  }

  /// Attempts to activate a module from the operator-approved `on_demand` pool
  /// when a client requests it via `requires:`.
  ///
  /// Returns `Ok(true)` if the module is now active, `Ok(false)` if it is not
  /// approved for on-demand activation, or `Err` if loading the library failed.
  pub(crate) fn activate_on_demand(&self, id: &str) -> Result<bool, String> {
    let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
    match inner.states.get(id).copied() {
      Some(ModuleLifecycle::Active) => return Ok(true),
      Some(ModuleLifecycle::OnDemand | ModuleLifecycle::Dormant) => {}
      _ => return Ok(false),
    }

    // Activate any required dependencies first.
    if let Some(entry) = find_module(id) {
      for dep in entry.requires {
        if inner.states.get(*dep) != Some(&ModuleLifecycle::Active) {
          inner
            .states
            .insert((*dep).to_string(), ModuleLifecycle::Active);
        }
      }
    }

    if !inner.dynamic.iter().any(|m| m.id == id) {
      let dir = inner.modules_dir.clone();
      let allow_unsigned = inner.allow_unsigned;
      if let Some(lib_path) = find_library_file(&dir, id) {
        let host_api_ptr: *const AperioHostApi = &*self.host_api;
        match DynamicModule::load(&lib_path, host_api_ptr, allow_unsigned) {
          Ok(module) => {
            let arc_mod = Arc::new(module);
            if let Some(cfg) = inner.configs.get(id) {
              push_settings_to_module(&arc_mod, cfg);
            }
            inner.dynamic.push(arc_mod);
            inner.dynamic.sort_by_key(|m| m.priority);
          }
          Err(e) => {
            inner
              .states
              .insert(id.to_string(), ModuleLifecycle::Faulted);
            inner.faults.insert(id.to_string(), e.clone());
            return Err(e);
          }
        }
      }
    }

    inner.states.insert(id.to_string(), ModuleLifecycle::Active);
    inner.faults.remove(id);
    drop(inner);
    info!("Activated on-demand module `{id}`");
    self.host_ctx.notify_capabilities_changed();
    Ok(true)
  }

  /// Records a client request for a missing/unapproved module so operators see
  /// it in the dashboard.
  pub(crate) fn record_missing_request(&self, client: &str, module_id: &str) {
    let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
    let entry = inner
      .pending_requests
      .entry(module_id.to_string())
      .or_insert_with(|| PendingModuleRequest {
        module_id: module_id.to_string(),
        client: client.to_string(),
        count: 0,
      });
    entry.client = client.to_string();
    entry.count = entry.count.saturating_add(1);
  }

  /// Formats the `x-aperio-modules` handshake header (`id@ver,id@ver,...`).
  pub(crate) fn handshake_header_value(&self) -> String {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    let mut parts = Vec::new();
    for (id, state) in &inner.states {
      if *state != ModuleLifecycle::Active {
        continue;
      }
      let ver = inner
        .dynamic
        .iter()
        .find(|m| m.id == *id)
        .map(|m| m.version.as_str())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
      parts.push(format!("{id}@{ver}"));
    }
    parts.join(",")
  }

  /// Evaluates client `x-aperio-require-modules` specs (`waf,inbox?`).
  ///
  /// Attempts on-demand activation for approved modules. Returns
  /// `Ok(warnings)` or `Err(missing_required_message)`.
  pub(crate) fn negotiate_client_modules(
    &self,
    client_label: &str,
    specs: &[String],
  ) -> Result<Vec<String>, String> {
    let mut missing_required = Vec::new();
    let mut warnings = Vec::new();

    for raw in specs {
      let (id, required) = aperio_config::parse_require_spec(raw);
      if id.is_empty() {
        continue;
      }
      if self.is_active(&id) {
        continue;
      }
      match self.activate_on_demand(&id) {
        Ok(true) => continue,
        Ok(false) => {
          self.record_missing_request(client_label, &id);
          if required {
            missing_required.push(id);
          } else {
            warnings.push(format!(
              "optional server module `{id}` is not active on this server"
            ));
          }
        }
        Err(e) => {
          self.record_missing_request(client_label, &id);
          if required {
            return Err(format!("failed to activate required module `{id}`: {e}"));
          }
          warnings.push(format!(
            "optional server module `{id}` failed to activate: {e}"
          ));
        }
      }
    }

    if !missing_required.is_empty() {
      let active: Vec<String> = {
        let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
        inner
          .states
          .iter()
          .filter(|(_, s)| **s == ModuleLifecycle::Active)
          .map(|(k, _)| k.clone())
          .collect()
      };
      return Err(format!(
        "required server module(s) not active: {} (active: {})",
        missing_required.join(", "),
        if active.is_empty() {
          "none".to_string()
        } else {
          active.join(", ")
        }
      ));
    }
    Ok(warnings)
  }

  /// Returns capability discovery payload for `GET /aperio/api/capabilities`.
  pub(crate) fn capabilities(&self) -> CapabilitiesPayload {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    let mut active = Vec::new();
    let mut on_demand = Vec::new();
    let mut disabled = Vec::new();
    let mut modules = Vec::new();

    for (id, state) in &inner.states {
      match state {
        ModuleLifecycle::Active => {
          active.push(id.clone());
          modules.push(build_module_view(id, *state, &inner));
        }
        ModuleLifecycle::OnDemand | ModuleLifecycle::Dormant => on_demand.push(id.clone()),
        ModuleLifecycle::Disabled | ModuleLifecycle::Faulted => disabled.push(id.clone()),
      }
    }

    CapabilitiesPayload {
      core_version: env!("CARGO_PKG_VERSION").to_string(),
      abi_version: APERIO_ABI_VERSION,
      active,
      on_demand,
      disabled,
      modules,
    }
  }

  /// Returns full module inventory for `GET /aperio/api/modules`.
  pub(crate) fn inventory(&self) -> ModulesInventory {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    let modules = inner
      .states
      .iter()
      .map(|(id, state)| build_module_view(id, *state, &inner))
      .collect();
    let meta_packs = META_PACKS
      .iter()
      .map(|p| MetaPackView {
        name: p.name.to_string(),
        description: p.description.to_string(),
        modules: p.modules.iter().map(|s| (*s).to_string()).collect(),
      })
      .collect();
    let pending_requests = inner.pending_requests.values().cloned().collect();
    ModulesInventory {
      abi_version: APERIO_ABI_VERSION,
      modules_dir: inner.modules_dir.display().to_string(),
      allow_unsigned: inner.allow_unsigned,
      modules,
      meta_packs,
      pending_requests,
    }
  }

  fn active_dynamic_with_cap(&self, cap: u64) -> Vec<Arc<DynamicModule>> {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    inner
      .dynamic
      .iter()
      .filter(|m| {
        (m.capabilities & cap) != 0 && inner.states.get(&m.id) == Some(&ModuleLifecycle::Active)
      })
      .cloned()
      .collect()
  }

  fn mark_faulted(&self, id: &str, reason: String) {
    error!("Dynamic module `{id}` faulted and was isolated: {reason}");
    let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
    inner
      .states
      .insert(id.to_string(), ModuleLifecycle::Faulted);
    inner.faults.insert(id.to_string(), reason);
  }

  /// Runs `on_request_pre` across active dynamic modules carrying `CAP_REQUEST_PRE`.
  pub(crate) fn run_request_pre(&self, req: &RequestView) -> RequestDecision {
    let mods = self.active_dynamic_with_cap(CAP_REQUEST_PRE);
    if mods.is_empty() {
      return RequestDecision::Allow;
    }
    let Ok(req_json) = serde_json::to_string(req) else {
      return RequestDecision::Allow;
    };
    let mut merged_add = Vec::new();
    let mut merged_remove = Vec::new();
    for m in mods {
      let Some(hook) = m.desc().on_request_pre else {
        continue;
      };
      let res = hook(m.instance, AperioSlice::from_str(&req_json));
      if res.code == APERIO_ERR_PANIC {
        self.mark_faulted(&m.id, "panic in on_request_pre".to_string());
        continue;
      }
      if !res.is_ok() {
        continue;
      }
      let Ok(raw) = res.payload.into_local_string() else {
        continue;
      };
      match serde_json::from_str::<RequestDecision>(&raw) {
        Ok(RequestDecision::Allow) => {}
        Ok(deny @ RequestDecision::Deny { .. }) => return deny,
        Ok(RequestDecision::ModifyHeaders { add, remove }) => {
          merged_add.extend(add);
          merged_remove.extend(remove);
        }
        Err(e) => warn!("Module `{}` returned invalid RequestDecision: {e}", m.id),
      }
    }
    if merged_add.is_empty() && merged_remove.is_empty() {
      RequestDecision::Allow
    } else {
      RequestDecision::ModifyHeaders {
        add: merged_add,
        remove: merged_remove,
      }
    }
  }

  /// Dispatches `on_request_post` to active dynamic modules carrying `CAP_REQUEST_POST`.
  pub(crate) fn run_request_post(&self, tx: &TxView) {
    let mods = self.active_dynamic_with_cap(CAP_REQUEST_POST);
    if mods.is_empty() {
      return;
    }
    let Ok(tx_json) = serde_json::to_string(tx) else {
      return;
    };
    for m in mods {
      if let Some(hook) = m.desc().on_request_post {
        hook(m.instance, AperioSlice::from_str(&tx_json));
      }
    }
  }

  /// Dispatches `on_client_declare` to active dynamic modules carrying `CAP_CLIENT_DECLARE`.
  pub(crate) fn run_client_declare(&self, decl: &DeclareView) -> Vec<(String, DeclareDecision)> {
    let mods = self.active_dynamic_with_cap(CAP_CLIENT_DECLARE);
    if mods.is_empty() {
      return Vec::new();
    }
    let Ok(decl_json) = serde_json::to_string(decl) else {
      return Vec::new();
    };
    let mut out = Vec::new();
    for m in mods {
      let Some(hook) = m.desc().on_client_declare else {
        continue;
      };
      let res = hook(m.instance, AperioSlice::from_str(&decl_json));
      if res.code == APERIO_ERR_PANIC {
        self.mark_faulted(&m.id, "panic in on_client_declare".to_string());
        continue;
      }
      if !res.is_ok() {
        continue;
      }
      if let Ok(raw) = res.payload.into_local_string()
        && let Ok(decision) = serde_json::from_str::<DeclareDecision>(&raw)
        && decision != DeclareDecision::Allow
      {
        out.push((m.id.clone(), decision));
      }
    }
    out
  }

  /// Dispatches a custom tunnel message to active dynamic modules carrying `CAP_TUNNEL_MSG`.
  pub(crate) fn run_tunnel_msg(&self, client_id: &str, msg: &serde_json::Value) -> bool {
    let mods = self.active_dynamic_with_cap(CAP_TUNNEL_MSG);
    if mods.is_empty() {
      return false;
    }
    let Ok(msg_json) = serde_json::to_string(msg) else {
      return false;
    };
    for m in mods {
      let Some(hook) = m.desc().on_tunnel_msg else {
        continue;
      };
      let code = hook(
        m.instance,
        AperioSlice::from_str(client_id),
        AperioSlice::from_str(&msg_json),
      );
      if code == APERIO_ERR_PANIC {
        self.mark_faulted(&m.id, "panic in on_tunnel_msg".to_string());
      } else if code > 0 {
        return true;
      }
    }
    false
  }

  /// Broadcasts a server event to active dynamic modules carrying `CAP_EVENTS`.
  pub(crate) fn run_event(&self, ev: &EventView) {
    let mods = self.active_dynamic_with_cap(CAP_EVENTS);
    if mods.is_empty() {
      return;
    }
    let Ok(ev_json) = serde_json::to_string(ev) else {
      return;
    };
    for m in mods {
      if let Some(hook) = m.desc().on_event {
        hook(m.instance, AperioSlice::from_str(&ev_json));
      }
    }
  }

  /// Drives one periodic tick across all active dynamic modules carrying `CAP_TICK`.
  pub(crate) fn run_tick(&self, now_unix_ms: u64) {
    for m in self.active_dynamic_with_cap(CAP_TICK) {
      if let Some(hook) = m.desc().on_tick {
        hook(m.instance, now_unix_ms);
      }
    }
  }

  /// Collects dry-run explain steps from active dynamic modules carrying `CAP_EXPLAIN`.
  pub(crate) fn run_explain(&self, input: &ExplainInput) -> Vec<ExplainStep> {
    let mods = self.active_dynamic_with_cap(CAP_EXPLAIN);
    if mods.is_empty() {
      return Vec::new();
    }
    let Ok(in_json) = serde_json::to_string(input) else {
      return Vec::new();
    };
    let mut steps = Vec::new();
    for m in mods {
      let Some(hook) = m.desc().on_explain else {
        continue;
      };
      let res = hook(m.instance, AperioSlice::from_str(&in_json));
      if res.code == APERIO_ERR_PANIC {
        self.mark_faulted(&m.id, "panic in on_explain".to_string());
        continue;
      }
      if res.is_ok()
        && let Ok(raw) = res.payload.into_local_string()
        && !raw.is_empty()
        && let Ok(step) = serde_json::from_str::<ExplainStep>(&raw)
      {
        steps.push(step);
      }
    }
    steps
  }

  /// Routes an Admin API request to a loaded dynamic module (`CAP_HTTP_API`).
  pub(crate) fn handle_api(&self, id: &str, req: ApiRequest) -> Option<ApiResponse> {
    let module = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      if inner.states.get(id) != Some(&ModuleLifecycle::Active) {
        return None;
      }
      inner
        .dynamic
        .iter()
        .find(|m| m.id == id && (m.capabilities & CAP_HTTP_API) != 0)
        .cloned()?
    };
    let hook = module.desc().handle_api?;
    let req_json = serde_json::to_string(&req).ok()?;

    extern "C" fn reply_cb(ctx: *mut c_void, result: AperioResult) {
      let tx = unsafe { Box::from_raw(ctx as *mut mpsc::Sender<AperioResult>) };
      let _ = tx.send(result);
    }

    let (tx, rx) = mpsc::channel::<AperioResult>();
    let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
    hook(
      module.instance,
      AperioSlice::from_str(&req_json),
      reply_cb,
      ctx,
    );
    let res = rx.recv().ok()?;
    if res.code == APERIO_ERR_PANIC {
      self.mark_faulted(id, "panic in handle_api".to_string());
      return Some(ApiResponse::text(500, "module panicked"));
    }
    let is_ok = res.is_ok();
    let body = res.payload.into_local_string().ok()?;
    if !is_ok {
      return Some(ApiResponse::text(500, body));
    }
    serde_json::from_str(&body).ok()
  }

  /// Serves an embedded static UI asset from a loaded dynamic module (`CAP_UI`).
  pub(crate) fn serve_ui_asset(&self, id: &str, path: &str) -> Option<UiAsset> {
    let module = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      if inner.states.get(id) != Some(&ModuleLifecycle::Active) {
        return None;
      }
      inner
        .dynamic
        .iter()
        .find(|m| m.id == id && (m.capabilities & CAP_UI) != 0)
        .cloned()?
    };
    let hook = module.desc().serve_ui_asset?;
    let res = hook(module.instance, AperioSlice::from_str(path));
    if !res.is_ok() {
      return None;
    }
    let raw = res.payload.into_local_string().ok()?;
    serde_json::from_str(&raw).ok()
  }

  /// Encodes a binary payload through an active `CAP_FRAME_CODEC` module.
  #[allow(dead_code)] // Invoked when the `compression` dynamic module handles frame encoding.
  pub(crate) fn codec_encode(&self, input: &[u8]) -> Option<Vec<u8>> {
    for m in self.active_dynamic_with_cap(CAP_FRAME_CODEC) {
      if let Some(hook) = m.desc().codec_encode {
        let res = hook(m.instance, AperioSlice::from_bytes(input));
        if res.is_ok() {
          return Some(res.payload.into_local_vec());
        }
      }
    }
    None
  }

  /// Decodes a binary payload through an active `CAP_FRAME_CODEC` module.
  #[allow(dead_code)] // Invoked when the `compression` dynamic module handles frame decoding.
  pub(crate) fn codec_decode(
    &self,
    input: &[u8],
    max_out: usize,
  ) -> Option<Result<Vec<u8>, String>> {
    for m in self.active_dynamic_with_cap(CAP_FRAME_CODEC) {
      if let Some(hook) = m.desc().codec_decode {
        let res = hook(m.instance, AperioSlice::from_bytes(input), max_out);
        if res.is_ok() {
          return Some(Ok(res.payload.into_local_vec()));
        }
        return Some(Err(
          res
            .payload
            .into_local_string()
            .unwrap_or_else(|_| "decode failed".to_string()),
        ));
      }
    }
    None
  }

  /// Returns dynamic module settings schemas keyed by module id for currently
  /// active modules so `/aperio/api/config/schema/server` exposes them only
  /// while the module is loaded.
  pub(crate) fn dynamic_settings_schemas(&self) -> BTreeMap<String, serde_json::Value> {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    let mut out = BTreeMap::new();
    for m in &inner.dynamic {
      if inner.states.get(&m.id) != Some(&ModuleLifecycle::Active) {
        continue;
      }
      if let Some(schema) = &m.manifest.settings_schema {
        out.insert(m.id.clone(), schema.clone());
      }
    }
    out
  }

  /// Returns `ServerSettings` section paths owned by official modules that are
  /// not currently active, so `/aperio/api/config/schema/server` omits them
  /// until those modules are loaded.
  pub(crate) fn inactive_settings_sections(&self) -> Vec<&'static str> {
    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for entry in OFFICIAL_MODULES {
      if inner.states.get(entry.id) != Some(&ModuleLifecycle::Active) {
        out.extend_from_slice(entry.settings_sections);
      }
    }
    out
  }
}

fn push_settings_to_module(module: &DynamicModule, cfg: &serde_json::Value) {
  if (module.capabilities & CAP_SETTINGS) == 0 {
    return;
  }
  let Some(hook) = module.desc().on_settings else {
    return;
  };
  let Ok(json) = serde_json::to_string(cfg) else {
    return;
  };
  let res = hook(module.instance, AperioSlice::from_str(&json));
  if !res.is_ok() {
    let msg = res
      .payload
      .into_local_string()
      .unwrap_or_else(|_| "settings rejected".to_string());
    warn!("Module `{}` rejected settings: {msg}", module.id);
  }
}

fn build_module_view(id: &str, state: ModuleLifecycle, inner: &HostInner) -> ModuleView {
  let is_active = state == ModuleLifecycle::Active;
  let dyn_mod = is_active
    .then(|| inner.dynamic.iter().find(|m| m.id == id))
    .flatten();
  let cat = find_module(id);
  let manifest: Option<&Manifest> = dyn_mod.map(|m| &m.manifest);

  let version = dyn_mod
    .map(|m| m.version.clone())
    .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
  let category = cat
    .map(|c| c.category.to_string())
    .unwrap_or_else(|| "third-party".to_string());
  let description = manifest
    .filter(|m| !m.description.is_empty())
    .map(|m| m.description.clone())
    .or_else(|| cat.map(|c| c.description.to_string()))
    .unwrap_or_default();
  let tier = match cat.map(|c| c.tier) {
    Some(ModuleTier::DefaultEnabled) => "default-enabled".to_string(),
    Some(ModuleTier::Optional) => "optional".to_string(),
    None => "third-party".to_string(),
  };
  let source = if dyn_mod.is_some() {
    "dynamic".to_string()
  } else {
    "builtin".to_string()
  };
  let requires = manifest
    .filter(|m| !m.requires.is_empty())
    .map(|m| m.requires.clone())
    .or_else(|| cat.map(|c| c.requires.iter().map(|s| (*s).to_string()).collect()))
    .unwrap_or_default();

  ModuleView {
    id: id.to_string(),
    version,
    category,
    description,
    tier,
    source,
    state,
    requires,
    fault: inner.faults.get(id).cloned(),
    path: dyn_mod.map(|m| m.path.display().to_string()),
    sha256: dyn_mod.map(|m| m.sha256.clone()),
    ui: manifest
      .and_then(|m| m.ui.as_ref())
      .and_then(|u| serde_json::to_value(u).ok()),
    ui_slots: manifest
      .map(|m| {
        m.ui_slots
          .iter()
          .filter_map(|s| serde_json::to_value(s).ok())
          .collect()
      })
      .unwrap_or_default(),
    settings_schema: manifest.and_then(|m| m.settings_schema.clone()),
    i18n: manifest.map(|m| m.i18n.clone()).unwrap_or_default(),
  }
}

#[cfg(test)]
#[path = "modules_tests.rs"]
mod tests;
