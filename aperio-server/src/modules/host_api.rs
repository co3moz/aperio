//! Host services vtable ([`aperio_abi::AperioHostApi`]) exposed to loaded
//! dynamic modules (`.dll` / `.so` / `.dylib`).

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use aperio_abi::{
  APERIO_ABI_VERSION, APERIO_ERR, APERIO_ERR_NOT_FOUND, APERIO_ERR_RATE_LIMITED,
  APERIO_ERR_UNAVAILABLE, APERIO_OK, AperioHostApi, AperioReplyFn, AperioResult, AperioSlice,
  LOG_DEBUG, LOG_ERROR, LOG_INFO, LOG_WARN,
};
use aperio_sdk::types::{DispatchRequest, DispatchResponse, KvEntry, MetricsSnapshot};
use rusqlite::{Connection, params};
use tokio::runtime::Handle;
use tracing::{debug, error, info, warn};

use crate::modules::loader::DynamicModule;
use crate::state::AppState;

/// Host state shared by every loaded module.
///
/// Holds its own SQLite connection to `<data_dir>/aperio.db` (WAL mode) so
/// synchronous `kv_*` C-ABI calls never contend with async Tokio locks, plus
/// a weak handle to [`AppState`] and the Tokio runtime for async callbacks.
pub(crate) struct HostContext {
  kv_conn: StdMutex<Connection>,
  state: StdMutex<Weak<AppState>>,
  runtime: StdMutex<Option<Handle>>,
  /// The last metrics snapshot, refreshed off the module path by
  /// [`HostContext::refresh_metrics`]. `read_metrics` answers from here so a
  /// hook never blocks on an async lock: hooks run under the `clients` lock
  /// (`on_client_declare`) and on runtime workers, where waiting on it would
  /// deadlock or panic.
  metrics: StdMutex<MetricsSnapshot>,
  /// `dispatch_request` calls whose reply callback has not run yet. The
  /// callback is code inside the calling module, so its library must stay
  /// mapped until the count drops.
  inflight_dispatches: AtomicUsize,
  /// Modules unloaded while a dispatch was in flight, dropped (and their
  /// libraries closed) once the last one completes.
  retired: StdMutex<Vec<Arc<DynamicModule>>>,
}

/// One module's view of the host, referenced by its own
/// [`AperioHostApi::host_ctx`]. Knowing which module is calling is what lets
/// the host keep each module's KV data in its own namespace.
pub(crate) struct ModuleCtx {
  shared: Arc<HostContext>,
  module_id: String,
}

impl ModuleCtx {
  /// The storage namespace for what the module calls `ns`: its own id when it
  /// names itself or nothing, and `<id>:<ns>` otherwise. A module therefore
  /// cannot reach another module's rows whatever it passes.
  pub(crate) fn namespace(&self, ns: &str) -> String {
    let ns = ns.trim();
    if ns.is_empty() || ns == self.module_id {
      self.module_id.clone()
    } else {
      format!("{}:{ns}", self.module_id)
    }
  }
}

/// A module's host vtable and the context it points at, owned by the
/// [`DynamicModule`] so both outlive the module's `destroy`.
pub(crate) struct ModuleHostApi {
  _ctx: Box<ModuleCtx>,
  api: Box<AperioHostApi>,
}

// Safety: the vtable holds only `extern "C"` functions and a pointer to the
// boxed `ModuleCtx` beside it, which is itself `Send + Sync`.
unsafe impl Send for ModuleHostApi {}
unsafe impl Sync for ModuleHostApi {}

impl ModuleHostApi {
  pub(crate) fn as_ptr(&self) -> *const AperioHostApi {
    &*self.api
  }
}

impl HostContext {
  pub(crate) fn new(data_dir: &str) -> Self {
    let conn = crate::store::open_db(data_dir);
    let _ = conn.execute_batch(
      "CREATE TABLE IF NOT EXISTS module_kv (
         ns    TEXT NOT NULL,
         key   TEXT NOT NULL,
         value TEXT NOT NULL,
         PRIMARY KEY (ns, key)
       );",
    );
    Self {
      kv_conn: StdMutex::new(conn),
      state: StdMutex::new(Weak::new()),
      runtime: StdMutex::new(Handle::try_current().ok()),
      metrics: StdMutex::new(MetricsSnapshot::default()),
      inflight_dispatches: AtomicUsize::new(0),
      retired: StdMutex::new(Vec::new()),
    }
  }

  /// Drops unloaded modules now, or parks them until every in-flight
  /// `dispatch_request` has replied, so no reply callback runs into a closed
  /// library. Decided under the same lock [`Self::dispatch_finished`] takes.
  pub(crate) fn retire(&self, modules: Vec<Arc<DynamicModule>>) {
    if modules.is_empty() {
      return;
    }
    let mut parked = self.retired.lock().unwrap_or_else(|e| e.into_inner());
    if self.inflight_dispatches.load(Ordering::SeqCst) > 0 {
      parked.extend(modules);
      return;
    }
    drop(parked);
    drop(modules);
  }

  pub(crate) fn dispatch_started(&self) {
    self.inflight_dispatches.fetch_add(1, Ordering::SeqCst);
  }

  pub(crate) fn dispatch_finished(&self) {
    let release = {
      let mut parked = self.retired.lock().unwrap_or_else(|e| e.into_inner());
      if self.inflight_dispatches.fetch_sub(1, Ordering::SeqCst) == 1 {
        std::mem::take(&mut *parked)
      } else {
        Vec::new()
      }
    };
    drop(release);
  }

  /// Number of unloaded modules still waiting on a dispatch reply.
  #[cfg(test)]
  pub(crate) fn retired_count(&self) -> usize {
    self.retired.lock().map(|g| g.len()).unwrap_or(0)
  }

  /// Recomputes the snapshot `read_metrics` serves. Runs on the runtime, in
  /// the module ticker, before the modules' own `on_tick`.
  pub(crate) async fn refresh_metrics(&self, state: &Arc<AppState>) {
    let snap = collect_metrics(state).await;
    *self.metrics.lock().unwrap_or_else(|e| e.into_inner()) = snap;
  }

  pub(crate) fn metrics_snapshot(&self) -> MetricsSnapshot {
    self.metrics.lock().map(|g| g.clone()).unwrap_or_default()
  }

  /// Attaches the live [`AppState`] once server construction finishes.
  pub(crate) fn attach_state(&self, state: &Arc<AppState>) {
    if let Ok(mut guard) = self.state.lock() {
      *guard = Arc::downgrade(state);
    }
    if let Ok(mut rt) = self.runtime.lock()
      && rt.is_none()
    {
      *rt = Handle::try_current().ok();
    }
  }

  /// Pushes a live `capabilities` SSE invalidation to every connected dashboard
  /// stream whenever a module loads, unloads, or changes lifecycle state.
  pub(crate) fn notify_capabilities_changed(&self) {
    let Some(state) = self.state.lock().ok().and_then(|g| g.upgrade()) else {
      return;
    };
    let _ = state.changes_tx.send(crate::api::clients::topics::Change {
      topic: crate::api::clients::topics::Topic::Capabilities,
      org: None,
      everyone: true,
    });
  }

  fn upgrade_state(&self) -> Option<(Arc<AppState>, Handle)> {
    let state = self.state.lock().ok()?.upgrade()?;
    let rt = self
      .runtime
      .lock()
      .ok()
      .and_then(|g| g.clone())
      .or_else(|| Handle::try_current().ok())?;
    Some((state, rt))
  }

  pub(crate) fn kv_get(&self, ns: &str, key: &str) -> Option<String> {
    let conn = self.kv_conn.lock().ok()?;
    conn
      .query_row(
        "SELECT value FROM module_kv WHERE ns = ?1 AND key = ?2",
        params![ns, key],
        |row| row.get::<_, String>(0),
      )
      .ok()
  }

  pub(crate) fn kv_put(&self, ns: &str, key: &str, value: &str) -> bool {
    let Ok(conn) = self.kv_conn.lock() else {
      return false;
    };
    conn
      .execute(
        "INSERT OR REPLACE INTO module_kv (ns, key, value) VALUES (?1, ?2, ?3)",
        params![ns, key, value],
      )
      .is_ok()
  }

  pub(crate) fn kv_delete(&self, ns: &str, key: &str) -> bool {
    let Ok(conn) = self.kv_conn.lock() else {
      return false;
    };
    conn
      .execute(
        "DELETE FROM module_kv WHERE ns = ?1 AND key = ?2",
        params![ns, key],
      )
      .is_ok()
  }

  pub(crate) fn kv_list(&self, ns: &str, prefix: &str, limit: u32) -> Vec<KvEntry> {
    let Ok(conn) = self.kv_conn.lock() else {
      return Vec::new();
    };
    let like_pat = format!("{}%", prefix.replace('%', "\\%").replace('_', "\\_"));
    let cap = limit.clamp(1, 5000);
    let Ok(mut stmt) = conn.prepare(
      "SELECT key, value FROM module_kv
       WHERE ns = ?1 AND key LIKE ?2 ESCAPE '\\'
       ORDER BY key DESC
       LIMIT ?3",
    ) else {
      return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![ns, like_pat, cap], |row| {
      Ok(KvEntry {
        key: row.get(0)?,
        value: row.get(1)?,
      })
    }) else {
      return Vec::new();
    };
    rows.flatten().collect()
  }
}

/// Builds the host vtable for module `module_id`, pointing at a context of
/// its own.
pub(crate) fn build_module_api(shared: &Arc<HostContext>, module_id: &str) -> ModuleHostApi {
  let ctx = Box::new(ModuleCtx {
    shared: shared.clone(),
    module_id: module_id.to_string(),
  });
  let api = Box::new(AperioHostApi {
    abi_version: APERIO_ABI_VERSION,
    host_ctx: &*ctx as *const ModuleCtx as *const c_void,
    log: host_log,
    kv_get: host_kv_get,
    kv_put: host_kv_put,
    kv_delete: host_kv_delete,
    kv_list: host_kv_list,
    emit_event: host_emit_event,
    audit_log: host_audit_log,
    read_metrics: host_read_metrics,
    dispatch_request: host_dispatch_request,
    notify_changed: host_notify_changed,
    scope_allows: host_scope_allows,
    served_hostnames: host_served_hostnames,
    http_request: host_http_request,
    service_availability: host_service_availability,
    ask_client: host_ask_client,
  });
  ModuleHostApi { _ctx: ctx, api }
}

unsafe fn ctx_ref<'a>(host: *const c_void) -> Option<&'a ModuleCtx> {
  if host.is_null() {
    None
  } else {
    Some(unsafe { &*(host as *const ModuleCtx) })
  }
}

extern "C" fn host_log(host: *const c_void, level: u8, target: AperioSlice, msg: AperioSlice) {
  let _ = host;
  let target = unsafe { target.as_str() }.unwrap_or("module");
  let msg = unsafe { msg.as_str() }.unwrap_or("");
  match level {
    LOG_ERROR => error!(module = target, "{msg}"),
    LOG_WARN => warn!(module = target, "{msg}"),
    LOG_INFO => info!(module = target, "{msg}"),
    LOG_DEBUG => debug!(module = target, "{msg}"),
    _ => info!(module = target, "{msg}"),
  }
}

extern "C" fn host_kv_get(host: *const c_void, ns: AperioSlice, key: AperioSlice) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let ns = unsafe { ns.as_str() }.unwrap_or("");
  let key = unsafe { key.as_str() }.unwrap_or("");
  match ctx.shared.kv_get(&ctx.namespace(ns), key) {
    Some(val) => AperioResult::ok_string(val),
    None => AperioResult::err(APERIO_ERR_NOT_FOUND, "not found"),
  }
}

extern "C" fn host_kv_put(
  host: *const c_void,
  ns: AperioSlice,
  key: AperioSlice,
  val: AperioSlice,
) -> i32 {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return APERIO_ERR;
  };
  let ns = unsafe { ns.as_str() }.unwrap_or("");
  let key = unsafe { key.as_str() }.unwrap_or("");
  let val = unsafe { val.as_str() }.unwrap_or("");
  if ctx.shared.kv_put(&ctx.namespace(ns), key, val) {
    APERIO_OK
  } else {
    APERIO_ERR
  }
}

extern "C" fn host_kv_delete(host: *const c_void, ns: AperioSlice, key: AperioSlice) -> i32 {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return APERIO_ERR;
  };
  let ns = unsafe { ns.as_str() }.unwrap_or("");
  let key = unsafe { key.as_str() }.unwrap_or("");
  if ctx.shared.kv_delete(&ctx.namespace(ns), key) {
    APERIO_OK
  } else {
    APERIO_ERR
  }
}

extern "C" fn host_kv_list(
  host: *const c_void,
  ns: AperioSlice,
  prefix: AperioSlice,
  limit: u32,
) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let ns = unsafe { ns.as_str() }.unwrap_or("");
  let prefix = unsafe { prefix.as_str() }.unwrap_or("");
  let rows = ctx.shared.kv_list(&ctx.namespace(ns), prefix, limit);
  match serde_json::to_string(&rows) {
    Ok(json) => AperioResult::ok_string(json),
    Err(e) => AperioResult::err(APERIO_ERR, format!("kv_list json error: {e}")),
  }
}

extern "C" fn host_emit_event(
  host: *const c_void,
  org: AperioSlice,
  name: AperioSlice,
  data_json: AperioSlice,
) {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return;
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return;
  };
  let org_str = unsafe { org.as_str() }.unwrap_or("").trim().to_string();
  let org_opt = (!org_str.is_empty()).then_some(org_str);
  let name = unsafe { name.as_str() }
    .unwrap_or("module_event")
    .to_string();
  let data: serde_json::Value = unsafe { data_json.as_str() }
    .ok()
    .and_then(|s| serde_json::from_str(s).ok())
    .unwrap_or_else(|| serde_json::json!({}));
  rt.spawn(async move {
    state.emit_event_in(&name, data, org_opt).await;
  });
}

extern "C" fn host_audit_log(
  host: *const c_void,
  org: AperioSlice,
  action: AperioSlice,
  actor: AperioSlice,
  ip: AperioSlice,
  detail: AperioSlice,
) {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return;
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return;
  };
  let org_str = unsafe { org.as_str() }.unwrap_or("").trim().to_string();
  let org_opt = (!org_str.is_empty()).then_some(org_str);
  let action = unsafe { action.as_str() }
    .unwrap_or("module_action")
    .to_string();
  let actor = unsafe { actor.as_str() }.unwrap_or("module").to_string();
  let ip = unsafe { ip.as_str() }.unwrap_or("system").to_string();
  let detail = unsafe { detail.as_str() }.unwrap_or("").to_string();
  rt.spawn(async move {
    state.audit_in(&action, &actor, &ip, org_opt, &detail).await;
  });
}

extern "C" fn host_notify_changed(host: *const c_void, org: AperioSlice, topic: AperioSlice) {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return;
  };
  let Some(topic) = unsafe { topic.as_str() }
    .ok()
    .and_then(crate::api::clients::topics::Topic::parse)
  else {
    return;
  };
  let Some(state) = ctx.shared.state.lock().ok().and_then(|g| g.upgrade()) else {
    return;
  };
  let org = unsafe { org.as_str() }.unwrap_or("").trim().to_string();
  state.changed(topic, (!org.is_empty()).then_some(org));
}

extern "C" fn host_scope_allows(
  host: *const c_void,
  org: AperioSlice,
  hostname: AperioSlice,
) -> i32 {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return 0;
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return 0;
  };
  let org = unsafe { org.as_str() }.unwrap_or("").trim().to_string();
  let hostname = unsafe { hostname.as_str() }.unwrap_or("").to_string();
  let org = (!org.is_empty()).then_some(org);
  // Answered on the runtime from a blocking caller (module hooks run on
  // blocking threads or the API's spawn_blocking).
  let allowed = std::thread::scope(|s| {
    s.spawn(|| rt.block_on(state.org_may_act_on_hostname(org.as_deref(), &hostname)))
      .join()
      .unwrap_or(false)
  });
  i32::from(allowed)
}

extern "C" fn host_served_hostnames(host: *const c_void, include_offline: i32) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return AperioResult::ok_string("[]".to_string());
  };
  // Answered on the runtime from a module hook's thread, like `scope_allows`.
  let hosts = std::thread::scope(|s| {
    s.spawn(|| rt.block_on(served_hostnames(&state, include_offline == 1)))
      .join()
      .unwrap_or_default()
  });
  match serde_json::to_string(&hosts) {
    Ok(json) => AperioResult::ok_string(json),
    Err(e) => AperioResult::err(APERIO_ERR, format!("hostnames json error: {e}")),
  }
}

/// The hostnames connected clients serve and the panel hostnames, sorted and
/// deduplicated, and with `include_offline` those an unexpired token permits
/// as well (`*` aside). Connected rather than routable: a client whose
/// backend fails its probe still owns its hostname, and an edge withdrawing
/// its route or certificate would turn a recoverable 504 into a TLS failure.
///
/// A panel (`dashboard.hostname`, an organization's) is the server's own, so
/// no client ever brings it here. It is there for as long as the dashboard is.
pub(crate) async fn served_hostnames(state: &AppState, include_offline: bool) -> Vec<String> {
  let mut hosts: Vec<String> = {
    let clients = state.clients.read().await;
    clients
      .values()
      .flat_map(|c| c.effective_hostnames().into_iter().cloned())
      .collect()
  };
  if state.dashboard_enabled {
    let panels = state
      .panel_hostnames
      .read()
      .unwrap_or_else(|e| e.into_inner());
    hosts.extend(panels.iter().cloned());
  }
  if include_offline {
    let store = state.token_store.lock().await;
    for token in store.list() {
      if token.is_expired() {
        continue;
      }
      hosts.extend(token.hostnames.iter().filter(|h| *h != "*").cloned());
    }
  }
  hosts.sort();
  hosts.dedup();
  hosts
}

extern "C" fn host_ask_client(host: *const c_void, ask_json: AperioSlice) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return AperioResult::err(APERIO_ERR, "the server is shutting down");
  };
  let ask: aperio_sdk::types::ClientAsk =
    match unsafe { ask_json.as_str() }.ok().map(serde_json::from_str) {
      Some(Ok(a)) => a,
      _ => return AperioResult::err(APERIO_ERR, "malformed client ask"),
    };
  let outcome = std::thread::scope(|s| {
    s.spawn(|| rt.block_on(crate::client_ask::ask(&state, &ask)))
      .join()
      .unwrap_or_else(|_| {
        Err(crate::client_ask::AskError::Failed(
          "the ask panicked".to_string(),
        ))
      })
  });
  match outcome {
    Ok(answer) => AperioResult::ok_string(
      serde_json::to_string(&aperio_sdk::types::ClientAnswer {
        status: answer.status,
        headers: answer.headers,
        error: answer.error,
      })
      .unwrap_or_default(),
    ),
    Err(crate::client_ask::AskError::RateLimited) => {
      AperioResult::err(APERIO_ERR_RATE_LIMITED, "the visitor's bucket is spent")
    }
    Err(crate::client_ask::AskError::Failed(why)) => AperioResult::err(APERIO_ERR_UNAVAILABLE, why),
  }
}

extern "C" fn host_service_availability(host: *const c_void) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return AperioResult::ok_string("[]".to_string());
  };
  // Observed now, on the runtime, from the module's own thread.
  let observed = std::thread::scope(|s| {
    s.spawn(|| rt.block_on(crate::observe_service_availability(&state)))
      .join()
      .unwrap_or_default()
  });
  let rows: Vec<aperio_sdk::types::ServiceAvailability> = observed
    .into_iter()
    .map(|(name, (status, org_id))| {
      use crate::store::uptime::Availability;
      let status = match status {
        Availability::Up => "up",
        Availability::Degraded => "degraded",
        Availability::Down => "down",
      };
      aperio_sdk::types::ServiceAvailability {
        name,
        status: status.to_string(),
        org_id,
      }
    })
    .collect();
  match serde_json::to_string(&rows) {
    Ok(json) => AperioResult::ok_string(json),
    Err(e) => AperioResult::err(APERIO_ERR, format!("availability json error: {e}")),
  }
}

extern "C" fn host_http_request(host: *const c_void, req_json: AperioSlice) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    return AperioResult::err(APERIO_ERR, "the server is shutting down");
  };
  let req: aperio_sdk::types::HttpRequest =
    match unsafe { req_json.as_str() }.ok().map(serde_json::from_str) {
      Some(Ok(r)) => r,
      _ => return AperioResult::err(APERIO_ERR, "malformed http request"),
    };
  let policy = state.config().outbound_policy.clone();
  let outcome = std::thread::scope(|s| {
    s.spawn(|| rt.block_on(perform_http_request(&policy, &req)))
      .join()
      .unwrap_or_else(|_| Err("the request panicked".to_string()))
  });
  match outcome {
    Ok(res) => match serde_json::to_string(&res) {
      Ok(json) => AperioResult::ok_string(json),
      Err(e) => AperioResult::err(APERIO_ERR, e.to_string()),
    },
    Err(e) => AperioResult::err(APERIO_ERR, e),
  }
}

/// One outbound request for a module, under `policy`.
///
/// The policy is checked against the URL the module gave, at the time of the
/// call, so a policy added later also covers what was configured before it.
/// A destination a client named is fenced on top of that (`client_fence`):
/// the operator's policy is their preference about their own callbacks, and
/// is permissive by default, while a URL from a tunnel-token holder is not
/// theirs to aim the server with.
///
/// **Redirects are not followed**: the policy vetted this URL, and following
/// a `Location` would send the request somewhere it did not (an allowed
/// receiver answering `302` to the metadata service). A redirect is reported
/// as the status it is, which is also how a forward-auth endpoint sends a
/// browser to its login. Every request has a timeout, so a receiver that
/// accepts and never answers cannot hold the module's thread forever.
pub(crate) async fn perform_http_request(
  policy: &crate::outbound::OutboundPolicy,
  req: &aperio_sdk::types::HttpRequest,
) -> Result<aperio_sdk::types::HttpResponse, String> {
  if !(req.url.starts_with("http://") || req.url.starts_with("https://")) {
    return Err("the URL must be http(s)".to_string());
  }
  policy.check(&req.url).await?;
  if let Some(fence) = &req.client_fence {
    let parsed = url::Url::parse(&req.url).map_err(|e| e.to_string())?;
    crate::outbound::client_declared_destination_allowed(
      &parsed,
      fence.allow_http,
      fence.allow_private,
      &fence.setting,
    )
    .await?;
  }
  if req.check_only {
    return Ok(aperio_sdk::types::HttpResponse::default());
  }
  let timeout = if req.timeout_ms == 0 {
    std::time::Duration::from_secs(10)
  } else {
    std::time::Duration::from_millis(req.timeout_ms)
  };
  let client = module_http_client()?;
  let method = reqwest::Method::from_bytes(req.method.as_bytes())
    .map_err(|_| format!("bad method `{}`", req.method))?;
  let mut builder = client.request(method, &req.url).timeout(timeout);
  for (k, v) in &req.headers {
    builder = builder.header(k, v);
  }
  if let Some(body) = &req.body {
    builder = builder.body(body.clone());
  }
  let res = builder.send().await.map_err(|e| e.to_string())?;
  let status = res.status().as_u16();
  let headers = res
    .headers()
    .iter()
    .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
    .collect();
  let body = if req.read_body_limit == 0 {
    None
  } else {
    crate::outbound::read_bounded(res, req.read_body_limit).await
  };
  Ok(aperio_sdk::types::HttpResponse {
    status,
    headers,
    body,
  })
}

/// The HTTP client every module request goes through.
///
/// **One, for the life of the process.** A `reqwest::Client` owns a connection
/// pool, and a gate method asks on the request path, so a client per call
/// would be a fresh TCP and TLS handshake per visitor request. The timeout
/// belongs to each request and is set there.
fn module_http_client() -> Result<&'static reqwest::Client, String> {
  static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
  CLIENT
    .get_or_init(|| {
      crate::outbound::client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("cannot build the http client: {e}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

extern "C" fn host_read_metrics(host: *const c_void) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  match serde_json::to_string(&ctx.shared.metrics_snapshot()) {
    Ok(json) => AperioResult::ok_string(json),
    Err(e) => AperioResult::err(APERIO_ERR, format!("metrics json error: {e}")),
  }
}

/// Reads the live counters `read_metrics` reports. Async, and only ever
/// awaited from the runtime, never from inside a module hook.
async fn collect_metrics(state: &Arc<AppState>) -> MetricsSnapshot {
  let stats = state.stats.lock().await;
  let total = stats.total_requests;
  let failed = stats.failed_requests;
  drop(stats);

  let active_requests = state.active_proxied_requests.load(Ordering::Relaxed) as u64;
  let active_tunnels = state.active_tunnel_count.load(Ordering::Relaxed) as u64;
  let store_bytes = crate::api::observe::store_bytes(std::path::Path::new(&state.data_dir));
  let uptime_seconds = state.server_start_time.elapsed().as_secs();

  let mut services_up = Vec::new();
  let mut services_down = Vec::new();
  let clients = state.clients.read().await;
  for (cid, c) in clients.iter() {
    for s in &c.services {
      let label = s
        .display_name()
        .or_else(|| c.process_name())
        .unwrap_or_else(|| cid.clone());
      if s.backend_healthy && !c.draining {
        services_up.push(label);
      } else {
        services_down.push(label);
      }
    }
  }

  let connected_clients = clients.len() as u64;
  drop(clients);
  let pending_requests = state.pending_requests.lock().await.len() as u64;
  let services = crate::observe_service_availability(state)
    .await
    .into_iter()
    .map(|(name, (status, _org))| {
      use crate::store::uptime::Availability;
      let status = match status {
        Availability::Up => "up",
        Availability::Degraded => "degraded",
        Availability::Down => "down",
      };
      (name, status.to_string())
    })
    .collect();

  MetricsSnapshot {
    total_requests: total,
    failed_requests: failed,
    active_requests,
    active_tunnels,
    store_bytes,
    uptime_seconds,
    services_up,
    services_down,
    connected_clients,
    pending_requests,
    rss_bytes: crate::api::observe::process_rss_bytes(),
    services,
  }
}

/// Wrapper keeping a raw `reply_ctx` pointer `Send` across a `tokio::spawn`.
struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}

extern "C" fn host_dispatch_request(
  host: *const c_void,
  org: AperioSlice,
  req_json: AperioSlice,
  reply_cb: AperioReplyFn,
  reply_ctx: *mut c_void,
) {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    reply_cb(
      reply_ctx,
      AperioResult::err(APERIO_ERR, "null host context"),
    );
    return;
  };
  let Some((state, rt)) = ctx.shared.upgrade_state() else {
    reply_cb(
      reply_ctx,
      AperioResult::err(APERIO_ERR_UNAVAILABLE, "server state not attached"),
    );
    return;
  };
  let org_str = unsafe { org.as_str() }.unwrap_or("").trim().to_string();
  let org_opt = (!org_str.is_empty()).then_some(org_str);
  let raw = unsafe { req_json.as_bytes() };
  let req: DispatchRequest = match serde_json::from_slice(raw) {
    Ok(r) => r,
    Err(e) => {
      reply_cb(
        reply_ctx,
        AperioResult::err(APERIO_ERR, format!("invalid dispatch request: {e}")),
      );
      return;
    }
  };
  let ptr = SendPtr(reply_ctx);
  // Counted until the reply callback has returned: it is code inside the
  // calling module, so an unload in the meantime must wait for it.
  let shared = ctx.shared.clone();
  shared.dispatch_started();
  rt.spawn(async move {
    let ptr = ptr;
    let res = dispatch_over_tunnel(&state, org_opt.as_deref(), req).await;
    let abi_res = match res {
      Ok(resp) => match serde_json::to_string(&resp) {
        Ok(json) => AperioResult::ok_string(json),
        Err(e) => AperioResult::err(APERIO_ERR, format!("encode response error: {e}")),
      },
      Err(e) => AperioResult::err(APERIO_ERR_UNAVAILABLE, e),
    };
    reply_cb(ptr.0, abi_res);
    shared.dispatch_finished();
  });
}

/// Dispatches one HTTP request over a connected tunnel client matching `org`
/// and `req.host`.
async fn dispatch_over_tunnel(
  state: &Arc<AppState>,
  org: Option<&str>,
  req: DispatchRequest,
) -> Result<DispatchResponse, String> {
  use axum::extract::ws::Message;
  use base64::Engine;

  let path_only = req.uri.split('?').next().unwrap_or(&req.uri);
  let (tx_write, chosen_id, timeout) = {
    let clients = state.clients.read().await;
    let cfg = state.config();
    let (pool, _) = crate::routing::select_client_pool(
      &clients,
      path_only,
      req.host.as_deref(),
      cfg.client_down_threshold,
    )
    .ok_or_else(|| "no connected tunnel client serves this route".to_string())?;
    let chosen = pool
      .into_iter()
      .find(|sref| {
        clients
          .get(&sref.client)
          .is_some_and(|h| h.perms.org_id.as_deref() == org)
      })
      .ok_or_else(|| "no connected tunnel client serves this route".to_string())?;
    let tx = clients
      .get(&chosen.client)
      .map(|h| h.tx.clone())
      .ok_or_else(|| "client disconnected".to_string())?;
    (tx, chosen.client, cfg.gateway_response_timeout)
  };

  let req_id = uuid::Uuid::new_v4().to_string();
  let (resp_tx, resp_rx) = tokio::sync::oneshot::channel();
  state.pending_requests.lock().await.insert(
    req_id.clone(),
    crate::state::PendingRequest {
      client_id: chosen_id,
      tx: resp_tx,
    },
  );

  let msg = crate::protocol::TunnelMessage::Request {
    id: req_id.clone(),
    method: req.method,
    uri: req.uri,
    headers: req.headers,
    body: req.body_b64,
    service: None,
  };
  let json = serde_json::to_string(&msg).map_err(|e| format!("serialize tunnel req: {e}"))?;
  if tx_write.send(Message::Text(json.into())).await.is_err() {
    state.pending_requests.lock().await.remove(&req_id);
    return Err("failed to send request over tunnel".to_string());
  }

  let tunnel_resp = match tokio::time::timeout(timeout, resp_rx).await {
    Ok(Ok(r)) => r,
    Ok(Err(_)) => return Err("client dropped request".to_string()),
    Err(_) => {
      state.pending_requests.lock().await.remove(&req_id);
      return Err("tunnel request timed out".to_string());
    }
  };

  let body_b64 = if let Some(raw) = tunnel_resp.body_raw {
    Some(base64::engine::general_purpose::STANDARD.encode(raw))
  } else {
    tunnel_resp.body
  };
  Ok(DispatchResponse {
    status: tunnel_resp.status,
    headers: tunnel_resp.headers,
    body_b64,
  })
}

#[cfg(test)]
#[path = "host_api_tests.rs"]
mod tests;
