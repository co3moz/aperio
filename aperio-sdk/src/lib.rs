//! Safe Rust SDK for building official and third-party Aperio dynamic modules.
//!
//! Module authors implement [`AperioPlugin`] using ordinary safe Rust types and
//! invoke [`aperio_export_module!`] once. The macro generates the `extern "C"`
//! descriptor, `std::panic::catch_unwind` guards on every boundary call, and
//! allocator-safe buffer ownership transfers.

pub mod host;
pub mod types;
pub mod workers;

pub use aperio_abi as abi;
pub use host::Host;
pub use types::*;
pub use workers::Workers;

/// Commonly used imports for module implementations.
pub mod prelude {
  pub use crate::abi::{
    APERIO_ABI_VERSION, APERIO_ERR, APERIO_ERR_BAD_REQUEST, APERIO_ERR_FORBIDDEN,
    APERIO_ERR_NOT_FOUND, APERIO_ERR_RATE_LIMITED, APERIO_ERR_UNAVAILABLE, APERIO_OK,
    CAP_CERT_RESOLVER, CAP_CLIENT_DECLARE, CAP_EVENTS, CAP_EXPLAIN, CAP_FRAME_CODEC, CAP_HTTP_API,
    CAP_QUERY, CAP_REQUEST_ADMITTED, CAP_REQUEST_BODY, CAP_REQUEST_POST, CAP_REQUEST_PRE,
    CAP_RESPONSE_STREAM, CAP_SETTINGS, CAP_TICK, CAP_TUNNEL_MSG, CAP_UI, CAP_VISITOR_GATE,
  };
  pub use crate::host::Host;
  pub use crate::types::*;
  pub use crate::workers::Workers;
  pub use crate::{AperioPlugin, aperio_export_module};
}

/// Safe trait implemented by every Rust Aperio dynamic module.
///
/// Only methods corresponding to bits set in [`Self::CAPABILITIES`] are called
/// by the host. Unused hooks default to cheap no-ops.
pub trait AperioPlugin: Send + Sync + 'static {
  /// Stable kebab-case identifier, e.g. `"inbox"`, `"alerts"`, `"waf"`.
  const ID: &'static str;
  /// Semantic version of the module, e.g. `"0.13.1"`.
  const VERSION: &'static str;
  /// Bitmask of `CAP_*` flags describing which hooks the host should invoke.
  const CAPABILITIES: u64;
  /// Hook ordering priority (lower runs earlier; default `0`).
  const PRIORITY: i32 = 0;

  /// Constructs a module instance bound to `host`.
  fn new(host: Host) -> Self
  where
    Self: Sized;

  /// Describes the module's settings schema, UI slots, routes, and metadata.
  fn manifest(&self) -> Manifest;

  /// Validates and applies updated module settings JSON.
  fn on_settings(&self, _settings: ModuleSettings) -> Result<(), String> {
    Ok(())
  }

  /// Decides one visitor-auth method for a request (`CAP_VISITOR_GATE`).
  /// May block; the host calls it off its async runtime.
  fn on_gate(&self, _req: &GateRequest) -> GateVerdict {
    GateVerdict::Pass
  }

  /// Inspects an incoming HTTP request before dispatch (`CAP_REQUEST_PRE`).
  fn on_request_pre(&self, _req: &RequestView) -> RequestDecision {
    RequestDecision::Allow
  }

  /// Decides on a request the visitor gate and admission let through, just
  /// before dispatch (`CAP_REQUEST_ADMITTED`). `ModifyHeaders` is ignored here.
  fn on_request_admitted(&self, _req: &RequestView) -> RequestDecision {
    RequestDecision::Allow
  }

  /// Decides on a buffered request once its body length is known
  /// (`CAP_REQUEST_BODY`). `ModifyHeaders` is ignored here.
  fn on_request_body(&self, _req: &RequestView, _body_len: u64) -> RequestDecision {
    RequestDecision::Allow
  }

  /// Answers a named question from the host (`CAP_QUERY`); `None` for a
  /// name this module does not answer.
  fn on_query(&self, _name: &str, _input: &serde_json::Value) -> Option<serde_json::Value> {
    None
  }

  /// Observes a completed HTTP transaction (`CAP_REQUEST_POST`).
  fn on_request_post(&self, _tx: &TxView) {}

  /// Validates or reacts to a client connection / service declaration (`CAP_CLIENT_DECLARE`).
  fn on_client_declare(&self, _decl: &DeclareView) -> DeclareDecision {
    DeclareDecision::Allow
  }

  /// Handles a custom tunnel protocol message (`CAP_TUNNEL_MSG`).
  /// Returns `true` when the message was handled.
  fn on_tunnel_msg(&self, _client_id: &str, _msg: &serde_json::Value) -> bool {
    false
  }

  /// Observes a server event (`CAP_EVENTS`).
  fn on_event(&self, _event: &EventView) {}

  /// Runs one background tick driven by the host scheduler (`CAP_TICK`).
  fn on_tick(&self, _now_unix_ms: u64) {}

  /// Produces a dry-run explain step for `GET /aperio/api/explain` (`CAP_EXPLAIN`).
  fn on_explain(&self, _input: &ExplainInput) -> Option<ExplainStep> {
    None
  }

  /// Handles an admin API call under `/aperio/api/modules/<id>/*` (`CAP_HTTP_API`).
  fn handle_api(&self, _req: ApiRequest) -> ApiResponse {
    ApiResponse::not_found("endpoint not handled by module")
  }

  /// Serves an embedded static UI asset under `/aperio/api/modules/<id>/ui/*` (`CAP_UI`).
  fn serve_ui_asset(&self, _path: &str) -> Option<UiAsset> {
    None
  }

  /// Encodes a binary tunnel frame payload (`CAP_FRAME_CODEC`).
  fn codec_encode(&self, _input: &[u8]) -> Option<Vec<u8>> {
    None
  }

  /// Decodes a binary tunnel frame payload up to `max_out` bytes (`CAP_FRAME_CODEC`).
  fn codec_decode(&self, _input: &[u8], _max_out: usize) -> Result<Vec<u8>, String> {
    Err("codec_decode not implemented".to_string())
  }
}

/// Internal runtime shims invoked by [`aperio_export_module!`].
#[doc(hidden)]
pub mod __private {
  use std::ffi::c_void;
  use std::panic::{AssertUnwindSafe, catch_unwind};

  use aperio_abi::{
    APERIO_ERR, APERIO_ERR_BAD_REQUEST, APERIO_ERR_NOT_FOUND, APERIO_ERR_PANIC, AperioHostApi,
    AperioReplyFn, AperioResult, AperioSlice,
  };

  use crate::AperioPlugin;
  use crate::host::Host;
  use crate::types::{ApiRequest, DeclareView, EventView, ExplainInput, RequestView, TxView};

  pub extern "C" fn create_trampoline<T: AperioPlugin>(host: *const AperioHostApi) -> *mut c_void {
    if host.is_null() {
      return std::ptr::null_mut();
    }
    let res = catch_unwind(AssertUnwindSafe(|| {
      let host_handle = Host::from_raw(host);
      Box::into_raw(Box::new(T::new(host_handle))) as *mut c_void
    }));
    res.unwrap_or(std::ptr::null_mut())
  }

  pub extern "C" fn destroy_trampoline<T: AperioPlugin>(instance: *mut c_void) {
    if instance.is_null() {
      return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
      drop(Box::from_raw(instance as *mut T));
    }));
  }

  pub extern "C" fn manifest_trampoline<T: AperioPlugin>(instance: *mut c_void) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      match serde_json::to_string(&plugin.manifest()) {
        Ok(json) => AperioResult::ok_string(json),
        Err(e) => AperioResult::err(APERIO_ERR, format!("manifest serialization error: {e}")),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in manifest"))
  }

  pub extern "C" fn settings_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    json: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { json.as_bytes() };
      let val: crate::ModuleSettings = if raw.is_empty() {
        crate::ModuleSettings::default()
      } else {
        match serde_json::from_slice(raw) {
          Ok(v) => v,
          Err(e) => {
            return AperioResult::err(
              APERIO_ERR_BAD_REQUEST,
              format!("invalid settings json: {e}"),
            );
          }
        }
      };
      match plugin.on_settings(val) {
        Ok(()) => AperioResult::ok_empty(),
        Err(e) => AperioResult::err(APERIO_ERR_BAD_REQUEST, e),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in on_settings"))
  }

  pub extern "C" fn request_pre_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    req_json: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { req_json.as_bytes() };
      let req: RequestView = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(e) => return AperioResult::err(APERIO_ERR_BAD_REQUEST, format!("bad req json: {e}")),
      };
      let decision = plugin.on_request_pre(&req);
      match serde_json::to_string(&decision) {
        Ok(s) => AperioResult::ok_string(s),
        Err(e) => AperioResult::err(APERIO_ERR, format!("decision json error: {e}")),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in on_request_pre"))
  }

  fn decide_request<T: AperioPlugin>(
    instance: *mut c_void,
    req_json: AperioSlice,
    hook: &str,
    decide: impl FnOnce(&T, &RequestView) -> crate::RequestDecision,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { req_json.as_bytes() };
      let req: RequestView = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(e) => return AperioResult::err(APERIO_ERR_BAD_REQUEST, format!("bad req json: {e}")),
      };
      match serde_json::to_string(&decide(plugin, &req)) {
        Ok(s) => AperioResult::ok_string(s),
        Err(e) => AperioResult::err(APERIO_ERR, format!("decision json error: {e}")),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, format!("module panicked in {hook}")))
  }

  pub extern "C" fn request_admitted_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    req_json: AperioSlice,
  ) -> AperioResult {
    decide_request::<T>(instance, req_json, "on_request_admitted", |p, r| {
      p.on_request_admitted(r)
    })
  }

  pub extern "C" fn request_body_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    req_json: AperioSlice,
    body_len: u64,
  ) -> AperioResult {
    decide_request::<T>(instance, req_json, "on_request_body", |p, r| {
      p.on_request_body(r, body_len)
    })
  }

  pub extern "C" fn gate_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    req_json: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { req_json.as_bytes() };
      let req: crate::GateRequest = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(e) => return AperioResult::err(APERIO_ERR_BAD_REQUEST, format!("bad gate json: {e}")),
      };
      match serde_json::to_string(&plugin.on_gate(&req)) {
        Ok(s) => AperioResult::ok_string(s),
        Err(e) => AperioResult::err(APERIO_ERR, format!("verdict json error: {e}")),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in on_gate"))
  }

  pub extern "C" fn query_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    name: AperioSlice,
    input_json: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let name = unsafe { name.as_str() }.unwrap_or_default();
      let raw = unsafe { input_json.as_bytes() };
      let input: serde_json::Value = if raw.is_empty() {
        serde_json::Value::Null
      } else {
        serde_json::from_slice(raw).unwrap_or(serde_json::Value::Null)
      };
      match plugin.on_query(name, &input) {
        Some(answer) => AperioResult::ok_string(answer.to_string()),
        None => AperioResult::err(APERIO_ERR_NOT_FOUND, "unknown query"),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in on_query"))
  }

  pub extern "C" fn request_post_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    tx_json: AperioSlice,
  ) {
    if instance.is_null() {
      return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { tx_json.as_bytes() };
      if let Ok(tx) = serde_json::from_slice::<TxView>(raw) {
        plugin.on_request_post(&tx);
      }
    }));
  }

  pub extern "C" fn client_declare_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    decl_json: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { decl_json.as_bytes() };
      let decl: DeclareView = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(e) => return AperioResult::err(APERIO_ERR_BAD_REQUEST, format!("bad decl json: {e}")),
      };
      let decision = plugin.on_client_declare(&decl);
      match serde_json::to_string(&decision) {
        Ok(s) => AperioResult::ok_string(s),
        Err(e) => AperioResult::err(APERIO_ERR, format!("declare decision json error: {e}")),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in on_client_declare"))
  }

  pub extern "C" fn tunnel_msg_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    client_id: AperioSlice,
    msg_json: AperioSlice,
  ) -> i32 {
    if instance.is_null() {
      return APERIO_ERR;
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let cid = unsafe { client_id.as_str() }.unwrap_or_default();
      let raw = unsafe { msg_json.as_bytes() };
      match serde_json::from_slice::<serde_json::Value>(raw) {
        Ok(val) => i32::from(plugin.on_tunnel_msg(cid, &val)),
        Err(_) => APERIO_ERR_BAD_REQUEST,
      }
    }))
    .unwrap_or(APERIO_ERR_PANIC)
  }

  pub extern "C" fn event_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    event_json: AperioSlice,
  ) {
    if instance.is_null() {
      return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { event_json.as_bytes() };
      if let Ok(ev) = serde_json::from_slice::<EventView>(raw) {
        plugin.on_event(&ev);
      }
    }));
  }

  pub extern "C" fn tick_trampoline<T: AperioPlugin>(instance: *mut c_void, now_unix_ms: u64) {
    if instance.is_null() {
      return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      plugin.on_tick(now_unix_ms);
    }));
  }

  pub extern "C" fn explain_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    input_json: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let raw = unsafe { input_json.as_bytes() };
      let input: ExplainInput = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(e) => {
          return AperioResult::err(APERIO_ERR_BAD_REQUEST, format!("bad explain json: {e}"));
        }
      };
      match plugin.on_explain(&input) {
        Some(step) => match serde_json::to_string(&step) {
          Ok(s) => AperioResult::ok_string(s),
          Err(e) => AperioResult::err(APERIO_ERR, format!("explain step json error: {e}")),
        },
        None => AperioResult::ok_empty(),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in on_explain"))
  }

  pub extern "C" fn handle_api_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    req_json: AperioSlice,
    reply_cb: AperioReplyFn,
    reply_ctx: *mut c_void,
  ) {
    let result = if instance.is_null() {
      AperioResult::err(APERIO_ERR, "null module instance")
    } else {
      catch_unwind(AssertUnwindSafe(|| {
        let plugin = unsafe { &*(instance as *const T) };
        let raw = unsafe { req_json.as_bytes() };
        let req: ApiRequest = match serde_json::from_slice(raw) {
          Ok(v) => v,
          Err(e) => {
            return AperioResult::err(APERIO_ERR_BAD_REQUEST, format!("bad api req json: {e}"));
          }
        };
        let resp = plugin.handle_api(req);
        match serde_json::to_string(&resp) {
          Ok(s) => AperioResult::ok_string(s),
          Err(e) => AperioResult::err(APERIO_ERR, format!("api resp json error: {e}")),
        }
      }))
      .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in handle_api"))
    };
    reply_cb(reply_ctx, result);
  }

  pub extern "C" fn serve_ui_asset_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    path: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let p = unsafe { path.as_str() }.unwrap_or_default();
      match plugin.serve_ui_asset(p) {
        Some(asset) => match serde_json::to_string(&asset) {
          Ok(s) => AperioResult::ok_string(s),
          Err(e) => AperioResult::err(APERIO_ERR, format!("ui asset json error: {e}")),
        },
        None => AperioResult::err(APERIO_ERR_NOT_FOUND, "ui asset not found"),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in serve_ui_asset"))
  }

  pub extern "C" fn codec_encode_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    input: AperioSlice,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let bytes = unsafe { input.as_bytes() };
      match plugin.codec_encode(bytes) {
        Some(encoded) => AperioResult::ok_bytes(encoded),
        None => AperioResult::err(APERIO_ERR_NOT_FOUND, "uncompressed"),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in codec_encode"))
  }

  pub extern "C" fn codec_decode_trampoline<T: AperioPlugin>(
    instance: *mut c_void,
    input: AperioSlice,
    max_out: usize,
  ) -> AperioResult {
    if instance.is_null() {
      return AperioResult::err(APERIO_ERR, "null module instance");
    }
    catch_unwind(AssertUnwindSafe(|| {
      let plugin = unsafe { &*(instance as *const T) };
      let bytes = unsafe { input.as_bytes() };
      match plugin.codec_decode(bytes, max_out) {
        Ok(decoded) => AperioResult::ok_bytes(decoded),
        Err(e) => AperioResult::err(APERIO_ERR_BAD_REQUEST, e),
      }
    }))
    .unwrap_or_else(|_| AperioResult::err(APERIO_ERR_PANIC, "module panicked in codec_decode"))
  }
}

/// Exports `aperio_module_entry` for a type implementing [`AperioPlugin`].
#[macro_export]
macro_rules! aperio_export_module {
  ($plugin_ty:ty) => {
    static __APERIO_DESCRIPTOR: $crate::abi::AperioModuleDescriptor =
      $crate::abi::AperioModuleDescriptor {
        abi_version: $crate::abi::APERIO_ABI_VERSION,
        id: $crate::abi::AperioSlice::from_str(<$plugin_ty as $crate::AperioPlugin>::ID),
        version: $crate::abi::AperioSlice::from_str(<$plugin_ty as $crate::AperioPlugin>::VERSION),
        capabilities: <$plugin_ty as $crate::AperioPlugin>::CAPABILITIES,
        priority: <$plugin_ty as $crate::AperioPlugin>::PRIORITY,
        create: $crate::__private::create_trampoline::<$plugin_ty>,
        destroy: $crate::__private::destroy_trampoline::<$plugin_ty>,
        manifest: $crate::__private::manifest_trampoline::<$plugin_ty>,
        on_settings: Some($crate::__private::settings_trampoline::<$plugin_ty>),
        on_request_pre: Some($crate::__private::request_pre_trampoline::<$plugin_ty>),
        on_request_admitted: Some($crate::__private::request_admitted_trampoline::<$plugin_ty>),
        on_request_body: Some($crate::__private::request_body_trampoline::<$plugin_ty>),
        on_query: Some($crate::__private::query_trampoline::<$plugin_ty>),
        on_gate: Some($crate::__private::gate_trampoline::<$plugin_ty>),
        on_request_post: Some($crate::__private::request_post_trampoline::<$plugin_ty>),
        on_client_declare: Some($crate::__private::client_declare_trampoline::<$plugin_ty>),
        on_tunnel_msg: Some($crate::__private::tunnel_msg_trampoline::<$plugin_ty>),
        on_event: Some($crate::__private::event_trampoline::<$plugin_ty>),
        on_tick: Some($crate::__private::tick_trampoline::<$plugin_ty>),
        on_explain: Some($crate::__private::explain_trampoline::<$plugin_ty>),
        handle_api: Some($crate::__private::handle_api_trampoline::<$plugin_ty>),
        serve_ui_asset: Some($crate::__private::serve_ui_asset_trampoline::<$plugin_ty>),
        codec_encode: Some($crate::__private::codec_encode_trampoline::<$plugin_ty>),
        codec_decode: Some($crate::__private::codec_decode_trampoline::<$plugin_ty>),
      };

    #[unsafe(no_mangle)]
    pub extern "C" fn aperio_module_entry() -> *const $crate::abi::AperioModuleDescriptor {
      &__APERIO_DESCRIPTOR
    }
  };
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
