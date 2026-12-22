//! Safe Rust wrapper around [`aperio_abi::AperioHostApi`].

use std::ffi::c_void;
use std::sync::mpsc;

use aperio_abi::{
  APERIO_OK, AperioHostApi, AperioResult, AperioSlice, LOG_DEBUG, LOG_ERROR, LOG_INFO, LOG_WARN,
};

use crate::types::{DispatchRequest, DispatchResponse, KvEntry, MetricsSnapshot};

/// Thread-safe handle to host services provided to a loaded module.
#[derive(Clone, Copy)]
pub struct Host {
  api: *const AperioHostApi,
}

// Safety: `AperioHostApi` vtable is immutable and backed by thread-safe host
// functions valid for the entire lifetime of the module instance.
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

impl Host {
  /// Wraps a raw host API pointer supplied to `create`.
  pub fn from_raw(api: *const AperioHostApi) -> Self {
    Self { api }
  }

  fn api(&self) -> Option<&AperioHostApi> {
    if self.api.is_null() {
      None
    } else {
      Some(unsafe { &*self.api })
    }
  }

  /// Logs an info message through the host logger.
  pub fn info(&self, target: &str, msg: &str) {
    let Some(api) = self.api() else { return };
    (api.log)(
      api.host_ctx,
      LOG_INFO,
      AperioSlice::from_str(target),
      AperioSlice::from_str(msg),
    );
  }

  /// Logs a warning message through the host logger.
  pub fn warn(&self, target: &str, msg: &str) {
    let Some(api) = self.api() else { return };
    (api.log)(
      api.host_ctx,
      LOG_WARN,
      AperioSlice::from_str(target),
      AperioSlice::from_str(msg),
    );
  }

  /// Logs an error message through the host logger.
  pub fn error(&self, target: &str, msg: &str) {
    let Some(api) = self.api() else { return };
    (api.log)(
      api.host_ctx,
      LOG_ERROR,
      AperioSlice::from_str(target),
      AperioSlice::from_str(msg),
    );
  }

  /// Logs a debug message through the host logger.
  pub fn debug(&self, target: &str, msg: &str) {
    let Some(api) = self.api() else { return };
    (api.log)(
      api.host_ctx,
      LOG_DEBUG,
      AperioSlice::from_str(target),
      AperioSlice::from_str(msg),
    );
  }

  /// Reads one JSON or text value from the host SQLite KV store under `ns`.
  pub fn kv_get(&self, ns: &str, key: &str) -> Option<String> {
    let api = self.api()?;
    let res = (api.kv_get)(
      api.host_ctx,
      AperioSlice::from_str(ns),
      AperioSlice::from_str(key),
    );
    if res.is_ok() {
      res.payload.into_local_string().ok()
    } else {
      None
    }
  }

  /// Writes one value into the host SQLite KV store under `ns`.
  pub fn kv_put(&self, ns: &str, key: &str, val: &str) -> bool {
    let Some(api) = self.api() else { return false };
    (api.kv_put)(
      api.host_ctx,
      AperioSlice::from_str(ns),
      AperioSlice::from_str(key),
      AperioSlice::from_str(val),
    ) == APERIO_OK
  }

  /// Deletes one key from the host SQLite KV store under `ns`.
  pub fn kv_delete(&self, ns: &str, key: &str) -> bool {
    let Some(api) = self.api() else { return false };
    (api.kv_delete)(
      api.host_ctx,
      AperioSlice::from_str(ns),
      AperioSlice::from_str(key),
    ) == APERIO_OK
  }

  /// Lists entries in `ns` whose key starts with `prefix` (newest/lexicographic order).
  pub fn kv_list(&self, ns: &str, prefix: &str, limit: u32) -> Vec<KvEntry> {
    let Some(api) = self.api() else {
      return Vec::new();
    };
    let res = (api.kv_list)(
      api.host_ctx,
      AperioSlice::from_str(ns),
      AperioSlice::from_str(prefix),
      limit,
    );
    if !res.is_ok() {
      return Vec::new();
    }
    res
      .payload
      .into_local_string()
      .ok()
      .and_then(|s| serde_json::from_str(&s).ok())
      .unwrap_or_default()
  }

  /// Emits a server event onto the host event bus.
  pub fn emit_event(&self, org: Option<&str>, name: &str, data: &serde_json::Value) {
    let Some(api) = self.api() else { return };
    let json = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
    (api.emit_event)(
      api.host_ctx,
      AperioSlice::from_str(org.unwrap_or("")),
      AperioSlice::from_str(name),
      AperioSlice::from_str(&json),
    );
  }

  /// Appends an entry to the host audit log.
  pub fn audit_log(&self, org: Option<&str>, action: &str, actor: &str, ip: &str, detail: &str) {
    let Some(api) = self.api() else { return };
    (api.audit_log)(
      api.host_ctx,
      AperioSlice::from_str(org.unwrap_or("")),
      AperioSlice::from_str(action),
      AperioSlice::from_str(actor),
      AperioSlice::from_str(ip),
      AperioSlice::from_str(detail),
    );
  }

  /// Tells open dashboards that a stream topic's document changed for `org`
  /// (`None` = master), so they fetch it again.
  pub fn notify_changed(&self, org: Option<&str>, topic: &str) {
    let Some(api) = self.api() else { return };
    (api.notify_changed)(
      api.host_ctx,
      AperioSlice::from_str(org.unwrap_or("")),
      AperioSlice::from_str(topic),
    );
  }

  /// True when organization `org` (`None` = master) may act on `hostname`,
  /// by the same rule the server applies to its own tenant features.
  pub fn scope_allows(&self, org: Option<&str>, hostname: &str) -> bool {
    let Some(api) = self.api() else { return false };
    (api.scope_allows)(
      api.host_ctx,
      AperioSlice::from_str(org.unwrap_or("")),
      AperioSlice::from_str(hostname),
    ) == 1
  }

  /// The hostnames connected clients serve and the dashboard's own panel
  /// hostnames (sorted, deduplicated); with `include_offline`, also those an
  /// unexpired token permits.
  pub fn served_hostnames(&self, include_offline: bool) -> Vec<String> {
    let Some(api) = self.api() else {
      return Vec::new();
    };
    let res = (api.served_hostnames)(api.host_ctx, i32::from(include_offline));
    if !res.is_ok() {
      return Vec::new();
    }
    res
      .payload
      .into_local_string()
      .ok()
      .and_then(|s| serde_json::from_str(&s).ok())
      .unwrap_or_default()
  }

  /// Makes one outbound HTTP request under the server's outbound policy.
  /// `Ok` for a request that completed with any status, `Err(text)` when the
  /// policy refused it or it never completed. Redirects are not followed.
  /// Blocks: call it from a thread of the module's own, or from `on_gate`,
  /// which the host runs off its async runtime.
  pub fn http_request(
    &self,
    req: &crate::types::HttpRequest,
  ) -> Result<crate::types::HttpResponse, String> {
    let Some(api) = self.api() else {
      return Err("no host".to_string());
    };
    let json = serde_json::to_string(req).map_err(|e| e.to_string())?;
    let res = (api.http_request)(api.host_ctx, AperioSlice::from_str(&json));
    let ok = res.is_ok();
    let text = res.payload.into_local_string().unwrap_or_default();
    if !ok {
      return Err(text);
    }
    serde_json::from_str::<crate::types::HttpResponse>(&text)
      .map_err(|e| format!("bad host answer: {e}"))
  }

  /// Asks a connected client to call an endpoint on its own network about a
  /// visitor. Blocks until it answers or the ask times out: call it from
  /// `on_gate` or a thread of the module's own.
  pub fn ask_client(
    &self,
    ask: &crate::types::ClientAsk,
  ) -> Result<crate::types::ClientAnswer, crate::types::ClientAskError> {
    use crate::types::ClientAskError;
    let Some(api) = self.api() else {
      return Err(ClientAskError::Failed("no host".to_string()));
    };
    let json = serde_json::to_string(ask).map_err(|e| ClientAskError::Failed(e.to_string()))?;
    let res = (api.ask_client)(api.host_ctx, AperioSlice::from_str(&json));
    let code = res.code;
    let text = res.payload.into_local_string().unwrap_or_default();
    if code == aperio_abi::APERIO_ERR_RATE_LIMITED {
      return Err(ClientAskError::RateLimited);
    }
    if code != aperio_abi::APERIO_OK {
      return Err(ClientAskError::Failed(text));
    }
    serde_json::from_str(&text).map_err(|e| ClientAskError::Failed(format!("bad host answer: {e}")))
  }

  /// Whether the server's outbound policy lets a request go to `url`;
  /// `Err` names the reason it does not.
  pub fn outbound_check(&self, url: &str) -> Result<(), String> {
    self
      .http_request(&crate::types::HttpRequest {
        method: "POST".to_string(),
        url: url.to_string(),
        check_only: true,
        ..Default::default()
      })
      .map(|_| ())
  }

  /// Every service entity's availability, observed now. Empty without a
  /// host. Blocks briefly: call it from a thread of the module's own.
  pub fn service_availability(&self) -> Vec<crate::types::ServiceAvailability> {
    let Some(api) = self.api() else {
      return Vec::new();
    };
    let res = (api.service_availability)(api.host_ctx);
    if !res.is_ok() {
      return Vec::new();
    }
    res
      .payload
      .into_local_string()
      .ok()
      .and_then(|s| serde_json::from_str(&s).ok())
      .unwrap_or_default()
  }

  /// Reads a live metrics snapshot from the host server.
  pub fn read_metrics(&self) -> Option<MetricsSnapshot> {
    let api = self.api()?;
    let res = (api.read_metrics)(api.host_ctx);
    if !res.is_ok() {
      return None;
    }
    res
      .payload
      .into_local_string()
      .ok()
      .and_then(|s| serde_json::from_str(&s).ok())
  }

  /// Dispatches an HTTP request through a connected client tunnel in `org` and
  /// blocks until the host replies via callback.
  pub fn dispatch_request(
    &self,
    org: Option<&str>,
    req: &DispatchRequest,
  ) -> Result<DispatchResponse, String> {
    extern "C" fn reply_cb(ctx: *mut c_void, result: AperioResult) {
      let tx = unsafe { Box::from_raw(ctx as *mut mpsc::Sender<AperioResult>) };
      let _ = tx.send(result);
    }

    let Some(api) = self.api() else {
      return Err("no host attached".to_string());
    };
    let req_json = serde_json::to_string(req).map_err(|e| format!("encode error: {e}"))?;
    let (tx, rx) = mpsc::channel::<AperioResult>();
    let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
    (api.dispatch_request)(
      api.host_ctx,
      AperioSlice::from_str(org.unwrap_or("")),
      AperioSlice::from_str(&req_json),
      reply_cb,
      ctx,
    );
    let res = rx
      .recv()
      .map_err(|_| "host dropped dispatch reply channel".to_string())?;
    let ok = res.is_ok();
    let body = res
      .payload
      .into_local_string()
      .map_err(|e| format!("utf-8 error: {e}"))?;
    if !ok {
      return Err(body);
    }
    serde_json::from_str(&body).map_err(|e| format!("decode dispatch response: {e}"))
  }
}
