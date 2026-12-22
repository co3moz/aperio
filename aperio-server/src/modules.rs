//! Dynamic module host (`ModuleHost`): manages official and third-party
//! `.dll` / `.so` / `.dylib` modules, on-demand activation, lifecycle states,
//! capability discovery, and C-ABI hook dispatch.

pub(crate) mod dirs;
pub(crate) mod host_api;
pub(crate) mod in_use;
pub(crate) mod loader;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::Duration;

use aperio_abi::{
  APERIO_ABI_VERSION, APERIO_ERR_PANIC, AperioResult, AperioSlice, CAP_CLIENT_DECLARE, CAP_EVENTS,
  CAP_EXPLAIN, CAP_FRAME_CODEC, CAP_HTTP_API, CAP_QUERY, CAP_REQUEST_ADMITTED, CAP_REQUEST_BODY,
  CAP_REQUEST_POST, CAP_REQUEST_PRE, CAP_SETTINGS, CAP_TICK, CAP_UI, CAP_VISITOR_GATE,
};
use aperio_config::modules::{
  ModuleTier, OFFICIAL_MODULES, default_enabled_modules, find_module, resolve_with_dependencies,
};
use aperio_config::server_settings::ServerSettings;
use aperio_sdk::types::{
  ApiRequest, ApiResponse, DeclareDecision, DeclareView, EventView, ExplainInput, ExplainStep,
  Manifest, RequestDecision, RequestView, TxView, UiAsset,
};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

use crate::modules::dirs::ModuleDirs;
use crate::modules::host_api::HostContext;
use crate::modules::in_use::{configured_but_unnamed, guards_in_use, refusal};
use crate::modules::loader::{DynamicModule, valid_module_id};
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
  /// Ids that were modules once and are built into the server now: always
  /// there, so the dashboard treats them as active.
  pub(crate) built_in: Vec<String>,
}

/// Full inventory returned by `GET /aperio/api/modules`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct ModulesInventory {
  pub(crate) abi_version: u32,
  /// Where `module install` writes, and where a library is looked up first.
  pub(crate) modules_dir: String,
  /// Where the modules that came with the server are, when any did.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) shipped_dir: Option<String>,
  pub(crate) allow_unsigned: bool,
  pub(crate) modules: Vec<ModuleView>,
  pub(crate) pending_requests: Vec<PendingModuleRequest>,
}

struct HostInner {
  dirs: Arc<ModuleDirs>,
  allow_unsigned: bool,
  /// Official or external module lifecycle states by id.
  states: BTreeMap<String, ModuleLifecycle>,
  /// Fault reasons for modules that failed to load or panicked.
  faults: BTreeMap<String, String>,
  /// Dynamic `.dll/.so/.dylib` instances currently loaded in memory, sorted by priority.
  dynamic: Vec<Arc<DynamicModule>>,
  /// The settings document in force, as JSON. Each module is handed only
  /// its own part of it, see [`settings_envelope`].
  settings_doc: serde_json::Value,
  /// Client requests for missing modules (for dashboard operator notification).
  pending_requests: BTreeMap<String, PendingModuleRequest>,
  /// Modules a client's `requires:` activated, mapped to whether the client
  /// asked for it (`true`) or it came along as a dependency (`false`). A
  /// settings change recomputes every state from the settings document, and
  /// without this it would put these back to on-demand and unload them under
  /// the clients that negotiated them.
  activated_on_demand: BTreeMap<String, bool>,
  /// Ids the operator listed under `disabled`. On-demand activation never
  /// pulls one of these in as a dependency.
  explicitly_disabled: BTreeSet<String>,
}

/// The value a module sees in place of a credential header's.
pub(crate) const REDACTED: &str = "[redacted]";

/// True for request headers that carry a visitor's or a client's
/// credentials. A module hook receives these by name only: the request it
/// inspects is the one the backend will get, and neither needs the secret to
/// decide on it.
pub(crate) fn is_credential_header(name: &str) -> bool {
  matches!(
    name.to_ascii_lowercase().as_str(),
    "authorization"
      | "proxy-authorization"
      | "cookie"
      | "x-aperio-token"
      | "x-api-key"
      | "x-auth-token"
  )
}

/// Most distinct ids `pending_requests` keeps. The ids come from clients'
/// handshake headers, so the map is bounded rather than trusted to stay small.
const MAX_PENDING_REQUESTS: usize = 256;

/// One library to load, planned under the state lock and loaded outside it.
struct LoadJob {
  id: String,
  path: PathBuf,
}

/// Central host managing official built-in capability gates and dynamically
/// loaded `.dll`/`.so`/`.dylib` modules.
pub(crate) struct ModuleHost {
  host_ctx: Arc<HostContext>,
  inner: RwLock<HostInner>,
  /// Serializes lifecycle changes (settings, on-demand activation, explicit
  /// loads). Libraries are read, hashed, opened and initialized while only
  /// this is held, never the `inner` lock every proxied request reads.
  lifecycle: Mutex<()>,
}

impl ModuleHost {
  /// Constructs a `ModuleHost` from the server's settings and `data_dir`.
  pub(crate) fn new(server: &ServerSettings, data_dir: &str) -> Arc<Self> {
    Self::with_dirs(server, data_dir, ModuleDirs::new(&server.modules, data_dir))
  }

  /// `new` with the library directories given rather than worked out.
  fn with_dirs(server: &ServerSettings, data_dir: &str, dirs: ModuleDirs) -> Arc<Self> {
    let settings = &server.modules;
    let host_ctx = Arc::new(HostContext::new(data_dir));

    let host = Arc::new(Self {
      host_ctx,
      lifecycle: Mutex::new(()),
      inner: RwLock::new(HostInner {
        dirs: Arc::new(dirs),
        allow_unsigned: settings.allow_unsigned,
        states: BTreeMap::new(),
        faults: BTreeMap::new(),
        dynamic: Vec::new(),
        settings_doc: serde_json::Value::Null,
        pending_requests: BTreeMap::new(),
        activated_on_demand: BTreeMap::new(),
        explicitly_disabled: BTreeSet::new(),
      }),
    });
    host.apply_settings(server);
    host
  }

  /// Attaches the live [`AppState`] after `AppState` construction completes.
  pub(crate) fn attach_state(&self, state: &Arc<AppState>) {
    self.host_ctx.attach_state(state);
  }

  /// Writes `key` into module `module_id`'s own KV namespace unless it is
  /// already set: how data a feature kept in the server's own tables before
  /// it became a module is handed to that module, once.
  pub(crate) fn adopt_kv(&self, module_id: &str, key: &str, value: &str) {
    if self.host_ctx.kv_get(module_id, key).is_none()
      && !self.host_ctx.kv_put(module_id, key, value)
    {
      warn!("Could not hand `{key}` to module `{module_id}`");
    }
  }

  /// Rows of module `module_id`'s KV namespace under `prefix`, newest key
  /// first: for translating a module's data into a dump.
  pub(crate) fn module_kv_list(&self, module_id: &str, prefix: &str) -> Vec<(String, String)> {
    self
      .host_ctx
      .kv_list(module_id, prefix, 5000)
      .into_iter()
      .map(|r| (r.key, r.value))
      .collect()
  }

  /// Replaces every row of module `module_id`'s namespace under `prefix`
  /// with `rows`: how a dump's section is restored into the module that owns
  /// it. `false` when any write failed.
  pub(crate) fn module_kv_replace(
    &self,
    module_id: &str,
    prefix: &str,
    rows: &[(String, String)],
  ) -> bool {
    let mut ok = true;
    for r in self.host_ctx.kv_list(module_id, prefix, 5000) {
      ok &= self.host_ctx.kv_delete(module_id, &r.key);
    }
    for (key, value) in rows {
      ok &= self.host_ctx.kv_put(module_id, key, value);
    }
    ok
  }

  /// Recomputes the metrics snapshot modules read through `read_metrics`.
  pub(crate) async fn refresh_metrics(&self, state: &Arc<AppState>) {
    self.host_ctx.refresh_metrics(state).await;
  }

  /// Says which modules hold data an older release kept in the server
  /// itself and are off, so nothing acts on it: the first start after an
  /// upgrade is where a webhook that no longer fires goes unnoticed.
  pub(crate) fn warn_if_off(&self, holding_data: &BTreeSet<&str>) {
    let off: Vec<&str> = holding_data
      .iter()
      .copied()
      .filter(|id| !self.has_dynamic_module(id))
      .collect();
    if !off.is_empty() {
      warn!(
        "This server kept data for {off:?}, which are modules now and are not running: nothing acts on it until they are enabled (`aperio-server module enable {}`, or Settings -> Modules)",
        off.join(" ")
      );
    }
  }

  /// Synchronizes enabled/on-demand/disabled sets and loads the library of
  /// every active module, see [`ModuleDirs`].
  ///
  /// With no `enabled` list, what runs is what the operator installed by
  /// hand. The modules that came with the server wait to be named.
  ///
  /// Blocking (it reads, hashes and opens libraries): call it from a blocking
  /// thread, not a runtime worker.
  pub(crate) fn apply_settings(&self, server: &ServerSettings) {
    let _life = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
    // An id that names one of the server's own features (`cache`, `tls`,
    // `tunnels`, ...) is no module: it was a catalog entry once, and a
    // document that still lists one is told so instead of tracking it as a
    // third-party module that never loads.
    let cleaned;
    let settings = {
      let named: Vec<&String> = server
        .modules
        .enabled
        .iter()
        .chain(&server.modules.on_demand)
        .chain(&server.modules.disabled)
        .filter(|id| aperio_config::modules::is_built_in_feature(id))
        .collect();
      if named.is_empty() {
        &server.modules
      } else {
        warn!(
          "modules.enabled / on_demand / disabled name {named:?}, which are built into the server and are not modules; they are ignored there (configure each through its own settings)"
        );
        let keep = |list: &[String]| -> Vec<String> {
          list
            .iter()
            .filter(|id| !aperio_config::modules::is_built_in_feature(id))
            .cloned()
            .collect()
        };
        cleaned = aperio_config::modules::ModulesSettings {
          enabled: keep(&server.modules.enabled),
          on_demand: keep(&server.modules.on_demand),
          disabled: keep(&server.modules.disabled),
          ..server.modules.clone()
        };
        &cleaned
      }
    };
    let settings_doc = serde_json::to_value(server).unwrap_or(serde_json::Value::Null);
    let (dirs, by_path): (Arc<ModuleDirs>, BTreeSet<String>) = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      let by_path = inner
        .dynamic
        .iter()
        .filter(|m| !inner.dirs.is_shipped(&m.path))
        .map(|m| m.id.clone())
        .collect();
      (inner.dirs.clone(), by_path)
    };
    let mut want_enabled: Vec<String> = default_enabled_modules();
    if !settings.enabled.is_empty() {
      want_enabled.extend(settings.enabled.iter().cloned());
    } else {
      // No list: a library the operator put in place (or loaded by path) is
      // its own request to run. One that came with the server is not.
      for entry in OFFICIAL_MODULES {
        if !settings.is_explicitly_disabled(entry.id)
          && !settings.is_on_demand(entry.id)
          && (by_path.contains(entry.id) || dirs.installed_library(entry.id).is_some())
        {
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

    let unheard = configured_but_unnamed(server, |id| {
      enabled_set.contains(id) || on_demand_set.contains(id) || disabled_set.contains(id)
    });
    if !unheard.is_empty() {
      warn!(
        "The settings configure {unheard:?}, which are modules and are not enabled: those settings do nothing until they are (`aperio-server module enable {}`, or Settings -> Modules)",
        unheard.join(" ")
      );
    }

    // Phase 1, under the state lock: decide every state, take out what is
    // unloaded, and plan what to load. Nothing here touches a library.
    let (unloaded, jobs, allow_unsigned, kept) = {
      let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
      inner.allow_unsigned = settings.allow_unsigned;
      inner.settings_doc = settings_doc.clone();
      inner.explicitly_disabled = disabled_set.clone();

      // A client's activation survives the recompute, until the operator
      // disables the module or withdraws the approval it was activated under.
      inner.activated_on_demand.retain(|id, requested| {
        !disabled_set.contains(id)
          && (!*requested || on_demand_set.contains(id) || enabled_set.contains(id))
      });
      let activated: BTreeSet<String> = inner.activated_on_demand.keys().cloned().collect();

      // Update official catalog module states.
      for entry in OFFICIAL_MODULES {
        let id = entry.id.to_string();
        let state = if disabled_set.contains(&id) {
          ModuleLifecycle::Disabled
        } else if enabled_set.contains(&id) || activated.contains(&id) {
          ModuleLifecycle::Active
        } else if on_demand_set.contains(&id) {
          ModuleLifecycle::OnDemand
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
          } else if enabled_set.contains(id) || activated.contains(id) {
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
      let mut unloaded = Vec::new();
      let mut i = 0;
      while i < inner.dynamic.len() {
        if active_set.contains(&inner.dynamic[i].id) {
          i += 1;
        } else {
          unloaded.push(inner.dynamic.remove(i));
        }
      }

      let jobs: Vec<LoadJob> = active_set
        .iter()
        .filter(|id| !inner.dynamic.iter().any(|m| &m.id == *id))
        .filter_map(|id| {
          dirs.library_to_load(id).map(|path| LoadJob {
            id: id.clone(),
            path,
          })
        })
        .collect();
      let kept: Vec<Arc<DynamicModule>> = inner.dynamic.clone();
      (unloaded, jobs, inner.allow_unsigned, kept)
    };
    for m in &unloaded {
      info!("Unloaded dynamic module `{}` v{}", m.id, m.version);
    }

    // Phase 2, outside the state lock: load, then push settings, to new and
    // already-loaded modules alike.
    let loaded = self.load_jobs(jobs, allow_unsigned);
    for m in &kept {
      push_settings_to_module(m, &settings_envelope(&settings_doc, &m.id));
    }

    // Phase 3: publish the result.
    {
      let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
      self.commit_loads(&mut inner, loaded);
    }
    // Drop unloaded module handles outside the lock so their destructors can
    // never deadlock on `ModuleHost`.
    self.host_ctx.retire(unloaded);
    self.host_ctx.notify_capabilities_changed();

    // Asked once everything that will load has loaded: a module that is
    // named and has no library, or a faulty one, leaves its routes refused
    // just as one nobody named does.
    for (key, id) in self.refusing(server) {
      warn!(
        "The `{id}` module is not running, so {}, until it runs (`aperio-server module enable {id}`, or Settings -> Modules)",
        refusal(key)
      );
    }
  }

  /// The guarded settings `server` uses whose module is not running, with
  /// that module: what this server refuses right now for the want of one.
  fn refusing(&self, server: &ServerSettings) -> Vec<(&'static str, &'static str)> {
    guards_in_use(server)
      .into_iter()
      .filter_map(|key| self.unenforced(key).map(|id| (key, id)))
      .collect()
  }

  /// Loads every planned library and pushes its settings. Runs with no
  /// `inner` lock held.
  fn load_jobs(
    &self,
    jobs: Vec<LoadJob>,
    allow_unsigned: bool,
  ) -> Vec<(String, Result<Arc<DynamicModule>, String>)> {
    let doc = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      inner.settings_doc.clone()
    };
    jobs
      .into_iter()
      .map(|job| {
        let res = DynamicModule::load(&job.path, &self.host_ctx, allow_unsigned, Some(&job.id))
          .map(|module| {
            let module = Arc::new(module);
            push_settings_to_module(&module, &settings_envelope(&doc, &module.id));
            info!(
              "Loaded dynamic module `{}` v{} from {}",
              module.id,
              module.version,
              job.path.display()
            );
            module
          });
        (job.id, res)
      })
      .collect()
  }

  /// Publishes loaded libraries, or the faults of those that failed.
  fn commit_loads(
    &self,
    inner: &mut HostInner,
    loaded: Vec<(String, Result<Arc<DynamicModule>, String>)>,
  ) {
    for (id, res) in loaded {
      match res {
        Ok(module) => {
          inner.dynamic.retain(|m| m.id != id);
          inner.dynamic.push(module);
          inner.faults.remove(&id);
        }
        Err(e) => {
          error!("Failed to load dynamic module `{id}`: {e}");
          inner.states.insert(id.clone(), ModuleLifecycle::Faulted);
          inner.faults.insert(id, e);
        }
      }
    }
    // Re-sort dynamic modules by priority (lower runs earlier).
    inner.dynamic.sort_by_key(|m| m.priority);
  }

  /// Directly loads a dynamic `.dll/.so/.dylib` module from `path` (used by
  /// tests and explicit CLI loading).
  #[allow(dead_code)] // Called by dynamic-module integration tests and CLI loader.
  pub(crate) fn load_dynamic_file(
    &self,
    path: &Path,
    allow_unsigned: bool,
  ) -> Result<String, String> {
    let _life = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
    let module = DynamicModule::load(path, &self.host_ctx, allow_unsigned, None)?;
    let id = module.id.clone();
    let arc_mod = Arc::new(module);
    let envelope = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      settings_envelope(&inner.settings_doc, &id)
    };
    push_settings_to_module(&arc_mod, &envelope);
    let replaced = {
      let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
      let replaced: Vec<_> = inner
        .dynamic
        .iter()
        .filter(|m| m.id == id)
        .cloned()
        .collect();
      inner.dynamic.retain(|m| m.id != id);
      inner.dynamic.push(arc_mod);
      inner.dynamic.sort_by_key(|m| m.priority);
      inner.states.insert(id.clone(), ModuleLifecycle::Active);
      inner.faults.remove(&id);
      replaced
    };
    self.host_ctx.retire(replaced);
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
  /// approved for on-demand activation, or `Err` if a dependency is disabled
  /// or loading a library failed.
  ///
  /// Its dependencies are activated with it, each loaded the same way, except
  /// one the operator disabled or one that faulted: that refuses the
  /// activation instead of switching it on behind the operator's back.
  pub(crate) fn activate_on_demand(&self, id: &str) -> Result<bool, String> {
    let _life = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());

    // Plan under the state lock: which modules come on, which libraries load.
    let (to_activate, jobs, allow_unsigned) = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      match inner.states.get(id).copied() {
        Some(ModuleLifecycle::Active) => return Ok(true),
        Some(ModuleLifecycle::OnDemand | ModuleLifecycle::Dormant) => {}
        _ => return Ok(false),
      }
      let order = resolve_with_dependencies(&[id.to_string()])?;
      let mut to_activate = Vec::new();
      for dep in order.iter().filter(|d| d.as_str() != id) {
        match inner.states.get(dep).copied() {
          Some(ModuleLifecycle::Active) => continue,
          _ if inner.explicitly_disabled.contains(dep) => {
            return Err(format!(
              "dependency `{dep}` of `{id}` is disabled on this server"
            ));
          }
          Some(ModuleLifecycle::Faulted) => {
            let reason = inner.faults.get(dep).cloned().unwrap_or_default();
            return Err(format!("dependency `{dep}` of `{id}` is faulted: {reason}"));
          }
          _ => to_activate.push(dep.clone()),
        }
      }
      to_activate.push(id.to_string());
      let jobs: Vec<LoadJob> = to_activate
        .iter()
        .filter(|m| !inner.dynamic.iter().any(|d| &d.id == *m))
        .filter_map(|m| {
          inner.dirs.library_to_load(m).map(|path| LoadJob {
            id: m.clone(),
            path,
          })
        })
        .collect();
      (to_activate, jobs, inner.allow_unsigned)
    };

    let loaded = self.load_jobs(jobs, allow_unsigned);
    let failure = loaded
      .iter()
      .find_map(|(m, r)| r.as_ref().err().map(|e| (m.clone(), e.clone())));

    {
      let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
      if let Some((failed_id, e)) = failure {
        // Nothing comes on when any part fails: keep what loaded out of the
        // hook path, and record the fault where the operator sees it.
        let unused: Vec<_> = loaded.into_iter().filter_map(|(_, r)| r.ok()).collect();
        inner
          .states
          .insert(failed_id.clone(), ModuleLifecycle::Faulted);
        inner.faults.insert(failed_id.clone(), e.clone());
        drop(inner);
        self.host_ctx.retire(unused);
        self.host_ctx.notify_capabilities_changed();
        return Err(if failed_id == id {
          e
        } else {
          format!("dependency `{failed_id}` of `{id}` failed to load: {e}")
        });
      }
      self.commit_loads(&mut inner, loaded);
      for m in &to_activate {
        inner.states.insert(m.clone(), ModuleLifecycle::Active);
        inner.faults.remove(m);
        inner
          .activated_on_demand
          .entry(m.clone())
          .and_modify(|requested| *requested |= m == id)
          .or_insert(m == id);
      }
    }
    info!("Activated on-demand module `{id}`");
    self.host_ctx.notify_capabilities_changed();
    Ok(true)
  }

  /// Records a client request for a missing/unapproved module so operators see
  /// it in the dashboard.
  ///
  /// Ids that are not well-formed are not recorded, and past
  /// [`MAX_PENDING_REQUESTS`] distinct ids only those already listed count.
  pub(crate) fn record_missing_request(&self, client: &str, module_id: &str) {
    if !valid_module_id(module_id) {
      return;
    }
    let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
    if !inner.pending_requests.contains_key(module_id)
      && inner.pending_requests.len() >= MAX_PENDING_REQUESTS
    {
      return;
    }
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
      // Empty, or a feature the server has built in: nothing to activate.
      if id.is_empty() || aperio_config::modules::is_built_in_feature(&id) {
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
      built_in: aperio_config::modules::BUILT_IN_FEATURES
        .iter()
        .map(|s| (*s).to_string())
        .collect(),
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
    let pending_requests = inner.pending_requests.values().cloned().collect();
    ModulesInventory {
      abi_version: APERIO_ABI_VERSION,
      modules_dir: inner.dirs.installed_dir().display().to_string(),
      shipped_dir: inner.dirs.shipped_dir().map(|d| d.display().to_string()),
      allow_unsigned: inner.allow_unsigned,
      modules,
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

  /// Isolates a module whose hook panicked: it leaves the hook path and its
  /// instance is dropped (once callers still holding it finish), so a later
  /// settings change loads a fresh one instead of reusing a corrupted state.
  /// Nothing takes over meanwhile: what the module guards is refused, not
  /// served unprotected.
  fn mark_faulted(&self, id: &str, reason: String) {
    error!("Dynamic module `{id}` faulted and was isolated: {reason}");
    let removed = {
      let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
      inner
        .states
        .insert(id.to_string(), ModuleLifecycle::Faulted);
      inner.faults.insert(id.to_string(), reason);
      let removed: Vec<_> = inner
        .dynamic
        .iter()
        .filter(|m| m.id == id)
        .cloned()
        .collect();
      inner.dynamic.retain(|m| m.id != id);
      removed
    };
    self.host_ctx.retire(removed);
    self.host_ctx.notify_capabilities_changed();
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

  /// The module that enforces setting `key` when it is not running, so the
  /// caller refuses what the setting covers rather than letting it through
  /// unenforced; `None` while the module runs. A setting no catalog module
  /// enforces is reported as unenforced too.
  pub(crate) fn unenforced(&self, key: &str) -> Option<&'static str> {
    match aperio_config::modules::guard_owner(key) {
      Some(id) if self.has_dynamic_module(id) => None,
      Some(id) => Some(id),
      None => Some("(no module)"),
    }
  }

  /// Asks module `id` a named question (`CAP_QUERY`). `None` while the
  /// module is not active, does not answer queries, or does not know `name`.
  pub(crate) fn query(
    &self,
    id: &str,
    name: &str,
    input: &serde_json::Value,
  ) -> Option<serde_json::Value> {
    let module = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      if inner.states.get(id) != Some(&ModuleLifecycle::Active) {
        return None;
      }
      inner
        .dynamic
        .iter()
        .find(|m| m.id == id && (m.capabilities & CAP_QUERY) != 0)
        .cloned()?
    };
    let hook = module.desc().on_query?;
    let input = input.to_string();
    let res = hook(
      module.instance,
      AperioSlice::from_str(name),
      AperioSlice::from_str(&input),
    );
    if res.code == APERIO_ERR_PANIC {
      self.mark_faulted(id, format!("panic in on_query({name})"));
      return None;
    }
    if !res.is_ok() {
      return None;
    }
    serde_json::from_str(&res.payload.into_local_string().ok()?).ok()
  }

  /// Asks the module that enforces visitor-auth method `key` (a
  /// `modules::guard` key) to decide `req`. `None` while that module is not
  /// running, does not decide gates, faulted on this call, or did not answer
  /// within `GATE_DEADLINE`: the caller refuses then, it never admits.
  ///
  /// The hook may block on the network, so it runs on the blocking pool. The
  /// module stays loaded until it returns, because the call holds it.
  pub(crate) async fn run_gate(
    self: &Arc<Self>,
    key: &str,
    req: &aperio_sdk::types::GateRequest,
  ) -> Option<aperio_sdk::types::GateVerdict> {
    const GATE_DEADLINE: Duration = Duration::from_secs(60);
    let id = aperio_config::modules::guard_owner(key)?;
    let module = {
      let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
      if inner.states.get(id) != Some(&ModuleLifecycle::Active) {
        return None;
      }
      inner
        .dynamic
        .iter()
        .find(|m| m.id == id && (m.capabilities & CAP_VISITOR_GATE) != 0)
        .cloned()?
    };
    let hook = module.desc().on_gate?;
    let json = serde_json::to_string(req).ok()?;
    let call = tokio::task::spawn_blocking(move || {
      let res = hook(module.instance, AperioSlice::from_str(&json));
      let code = res.code;
      (code, res.payload.into_local_string().ok())
    });
    let (code, raw) = match tokio::time::timeout(GATE_DEADLINE, call).await {
      Ok(Ok(answer)) => answer,
      Ok(Err(_)) => return None,
      Err(_) => {
        warn!(
          "Module `{id}` did not decide a visitor within {}s; refusing",
          GATE_DEADLINE.as_secs()
        );
        return None;
      }
    };
    if code == APERIO_ERR_PANIC {
      self.mark_faulted(id, "panic in on_gate".to_string());
      return None;
    }
    if code != aperio_abi::APERIO_OK {
      warn!(
        "Module `{id}` could not decide a visitor: {}",
        raw.unwrap_or_default()
      );
      return None;
    }
    match serde_json::from_str(&raw?) {
      Ok(verdict) => Some(verdict),
      Err(e) => {
        warn!("Module `{id}` returned an invalid GateVerdict: {e}");
        None
      }
    }
  }

  /// Runs `on_request_admitted` across active modules carrying
  /// `CAP_REQUEST_ADMITTED`: the first `Deny` wins, header changes are ignored.
  pub(crate) fn run_request_admitted(&self, req: &RequestView) -> RequestDecision {
    self.run_decision_stage(
      CAP_REQUEST_ADMITTED,
      "on_request_admitted",
      req,
      |m, json| {
        m.desc()
          .on_request_admitted
          .map(|hook| hook(m.instance, AperioSlice::from_str(json)))
      },
    )
  }

  /// Runs `on_request_body` across active modules carrying
  /// `CAP_REQUEST_BODY`: the first `Deny` wins, header changes are ignored.
  pub(crate) fn run_request_body(&self, req: &RequestView, body_len: u64) -> RequestDecision {
    self.run_decision_stage(CAP_REQUEST_BODY, "on_request_body", req, |m, json| {
      m.desc()
        .on_request_body
        .map(|hook| hook(m.instance, AperioSlice::from_str(json), body_len))
    })
  }

  fn run_decision_stage(
    &self,
    cap: u64,
    hook_name: &str,
    req: &RequestView,
    call: impl Fn(&DynamicModule, &str) -> Option<AperioResult>,
  ) -> RequestDecision {
    let mods = self.active_dynamic_with_cap(cap);
    if mods.is_empty() {
      return RequestDecision::Allow;
    }
    let Ok(req_json) = serde_json::to_string(req) else {
      return RequestDecision::Allow;
    };
    for m in mods {
      let Some(res) = call(&m, &req_json) else {
        continue;
      };
      if res.code == APERIO_ERR_PANIC {
        self.mark_faulted(&m.id, format!("panic in {hook_name}"));
        continue;
      }
      if !res.is_ok() {
        continue;
      }
      let Ok(raw) = res.payload.into_local_string() else {
        continue;
      };
      match serde_json::from_str::<RequestDecision>(&raw) {
        Ok(deny @ RequestDecision::Deny { .. }) => return deny,
        Ok(_) => {}
        Err(e) => warn!("Module `{}` returned invalid RequestDecision: {e}", m.id),
      }
    }
    RequestDecision::Allow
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
  ///
  /// Waits at most `timeout` for the module's reply: one that never calls
  /// back answers 504 instead of holding a blocking thread forever.
  pub(crate) fn handle_api(
    &self,
    id: &str,
    req: ApiRequest,
    timeout: Duration,
  ) -> Option<ApiResponse> {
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
    let res = match rx.recv_timeout(timeout) {
      Ok(res) => res,
      Err(mpsc::RecvTimeoutError::Timeout) => {
        warn!(
          "Module `{id}` did not answer its API request within {}s",
          timeout.as_secs()
        );
        return Some(ApiResponse::text(504, "module did not answer in time"));
      }
      Err(mpsc::RecvTimeoutError::Disconnected) => return None,
    };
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

  /// The tunnel frame codec of the active `compression` module, if one is
  /// loaded. The server has no codec of its own: without this, tunnel
  /// compression is not offered.
  pub(crate) fn frame_codec(&self) -> Option<FrameCodec> {
    self
      .active_dynamic_with_cap(CAP_FRAME_CODEC)
      .into_iter()
      .find(|m| m.desc().codec_encode.is_some() && m.desc().codec_decode.is_some())
      .map(FrameCodec)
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

/// The frame codec one tunnel connection compresses with, pinned when the
/// connection agreed to compress. Holding the module keeps its library
/// loaded until the connection ends, whatever happens to the module in the
/// meantime: the peer keeps sending frames only this codec can read.
#[derive(Clone)]
pub(crate) struct FrameCodec(Arc<DynamicModule>);

impl FrameCodec {
  /// Encodes `input`; `None` when the module declines or fails, in which case
  /// the frame goes out uncompressed.
  pub(crate) fn encode(&self, input: &[u8]) -> Option<Vec<u8>> {
    let hook = self.0.desc().codec_encode?;
    let res = hook(self.0.instance, AperioSlice::from_bytes(input));
    res.is_ok().then(|| res.payload.into_local_vec())
  }

  /// Decodes `input` into at most `max_out` bytes.
  pub(crate) fn decode(&self, input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    let hook = self
      .0
      .desc()
      .codec_decode
      .ok_or_else(|| "the codec module has no decoder".to_string())?;
    let res = hook(self.0.instance, AperioSlice::from_bytes(input), max_out);
    if !res.is_ok() {
      return Err(
        res
          .payload
          .into_local_string()
          .unwrap_or_else(|_| "decode failed".to_string()),
      );
    }
    let out = res.payload.into_local_vec();
    if out.len() > max_out {
      return Err("decompressed size exceeds limit".to_string());
    }
    Ok(out)
  }
}

/// What module `id` is handed of the settings document: its own
/// `modules.config.<id>` as `config`, and, for an official module, the
/// sections the catalog gives it as `sections` (keyed by their dotted path).
///
/// This is the whole of a module's view of the settings. A third-party module
/// gets no sections at all, and no module gets a section the catalog gives
/// another. Where a section sits in the document does not matter; which
/// module the catalog names for it does.
pub(crate) fn settings_envelope(doc: &serde_json::Value, id: &str) -> serde_json::Value {
  let config = doc
    .pointer(&format!(
      "/modules/config/{}",
      id.replace('~', "~0").replace('/', "~1")
    ))
    .cloned()
    .unwrap_or(serde_json::Value::Null);
  let mut sections = serde_json::Map::new();
  if let Some(entry) = find_module(id) {
    for path in entry.settings_sections.iter().chain(entry.reads) {
      let pointer = format!("/{}", path.replace('.', "/"));
      if let Some(value) = doc.pointer(&pointer) {
        sections.insert((*path).to_string(), value.clone());
      }
    }
  }
  serde_json::json!({ "config": config, "sections": sections })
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
pub(crate) mod tests;
