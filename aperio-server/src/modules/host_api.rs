//! Host services vtable ([`aperio_abi::AperioHostApi`]) exposed to loaded
//! dynamic modules (`.dll` / `.so` / `.dylib`).

use std::ffi::c_void;
use std::sync::{Arc, Mutex as StdMutex, Weak};

use aperio_abi::{
  APERIO_ABI_VERSION, APERIO_ERR, APERIO_ERR_NOT_FOUND, APERIO_ERR_UNAVAILABLE, APERIO_OK,
  AperioHostApi, AperioReplyFn, AperioResult, AperioSlice, LOG_DEBUG, LOG_ERROR, LOG_INFO,
  LOG_WARN,
};
use aperio_sdk::types::{DispatchRequest, DispatchResponse, KvEntry, MetricsSnapshot};
use rusqlite::{Connection, params};
use tokio::runtime::Handle;
use tracing::{debug, error, info, warn};

use crate::state::AppState;

/// Backing state referenced by [`AperioHostApi::host_ctx`].
///
/// Holds its own SQLite connection to `<data_dir>/aperio.db` (WAL mode) so
/// synchronous `kv_*` C-ABI calls never contend with async Tokio locks, plus
/// a weak handle to [`AppState`] and the Tokio runtime for async callbacks.
pub(crate) struct HostContext {
  kv_conn: StdMutex<Connection>,
  state: StdMutex<Weak<AppState>>,
  runtime: StdMutex<Option<Handle>>,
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
    }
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

/// Builds a boxed [`AperioHostApi`] pointing at `ctx`.
///
/// The returned `Box<AperioHostApi>` has a stable address for as long as the
/// owning `ModuleHost` stays alive (and `ctx` must outlive it).
pub(crate) fn build_host_api(ctx: &Arc<HostContext>) -> Box<AperioHostApi> {
  Box::new(AperioHostApi {
    abi_version: APERIO_ABI_VERSION,
    host_ctx: Arc::as_ptr(ctx) as *const c_void,
    log: host_log,
    kv_get: host_kv_get,
    kv_put: host_kv_put,
    kv_delete: host_kv_delete,
    kv_list: host_kv_list,
    emit_event: host_emit_event,
    audit_log: host_audit_log,
    read_metrics: host_read_metrics,
    dispatch_request: host_dispatch_request,
  })
}

unsafe fn ctx_ref<'a>(host: *const c_void) -> Option<&'a HostContext> {
  if host.is_null() {
    None
  } else {
    Some(unsafe { &*(host as *const HostContext) })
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
  match ctx.kv_get(ns, key) {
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
  if ctx.kv_put(ns, key, val) {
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
  if ctx.kv_delete(ns, key) {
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
  let rows = ctx.kv_list(ns, prefix, limit);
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
  let Some((state, rt)) = ctx.upgrade_state() else {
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
  let Some((state, rt)) = ctx.upgrade_state() else {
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

extern "C" fn host_read_metrics(host: *const c_void) -> AperioResult {
  let Some(ctx) = (unsafe { ctx_ref(host) }) else {
    return AperioResult::err(APERIO_ERR, "null host context");
  };
  let Some((state, rt)) = ctx.upgrade_state() else {
    let empty = serde_json::to_string(&MetricsSnapshot::default()).unwrap_or_else(|_| "{}".into());
    return AperioResult::ok_string(empty);
  };
  let snap = tokio::task::block_in_place(|| {
    rt.block_on(async {
      let stats = state.stats.lock().await;
      let total = stats.total_requests;
      let failed = stats.failed_requests;
      drop(stats);

      let active_requests = state
        .active_proxied_requests
        .load(std::sync::atomic::Ordering::Relaxed) as u64;
      let active_tunnels = state
        .active_tunnel_count
        .load(std::sync::atomic::Ordering::Relaxed) as u64;
      let db_path = std::path::Path::new(&state.data_dir).join("aperio.db");
      let store_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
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

      MetricsSnapshot {
        total_requests: total,
        failed_requests: failed,
        active_requests,
        active_tunnels,
        store_bytes,
        uptime_seconds,
        services_up,
        services_down,
      }
    })
  });
  match serde_json::to_string(&snap) {
    Ok(json) => AperioResult::ok_string(json),
    Err(e) => AperioResult::err(APERIO_ERR, format!("metrics json error: {e}")),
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
  let Some((state, rt)) = ctx.upgrade_state() else {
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
