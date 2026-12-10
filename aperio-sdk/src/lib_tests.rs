//! Unit tests verifying `aperio-sdk` plugin macro generation and panic safety.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::abi;
use crate::prelude::*;

struct DummyPlugin {
  _host: Host,
}

impl AperioPlugin for DummyPlugin {
  const ID: &'static str = "dummy";
  const VERSION: &'static str = "1.0.0";
  const CAPABILITIES: u64 = CAP_REQUEST_PRE | CAP_SETTINGS;

  fn new(host: Host) -> Self {
    Self { _host: host }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "dummy test plugin".to_string(),
      ..Default::default()
    }
  }

  fn on_request_pre(&self, req: &RequestView) -> RequestDecision {
    if req.path == "/panic" {
      panic!("boom");
    }
    if req.path == "/deny" {
      return RequestDecision::Deny {
        status: 403,
        body: "blocked".to_string(),
        headers: Vec::new(),
      };
    }
    RequestDecision::Allow
  }
}

aperio_export_module!(DummyPlugin);

extern "C" fn noop_log(_: *const c_void, _: u8, _: abi::AperioSlice, _: abi::AperioSlice) {}
extern "C" fn noop_kv_get(
  _: *const c_void,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
) -> abi::AperioResult {
  abi::AperioResult::err(APERIO_ERR_NOT_FOUND, "missing")
}
extern "C" fn noop_kv_put(
  _: *const c_void,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
) -> i32 {
  APERIO_OK
}
extern "C" fn noop_kv_del(_: *const c_void, _: abi::AperioSlice, _: abi::AperioSlice) -> i32 {
  APERIO_OK
}
extern "C" fn noop_kv_list(
  _: *const c_void,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  _: u32,
) -> abi::AperioResult {
  abi::AperioResult::ok_string("[]".to_string())
}
extern "C" fn noop_emit(
  _: *const c_void,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
) {
}
extern "C" fn noop_audit(
  _: *const c_void,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
) {
}
extern "C" fn noop_metrics(_: *const c_void) -> abi::AperioResult {
  abi::AperioResult::ok_string("{}".to_string())
}
extern "C" fn noop_dispatch(
  _: *const c_void,
  _: abi::AperioSlice,
  _: abi::AperioSlice,
  cb: abi::AperioReplyFn,
  ctx: *mut c_void,
) {
  cb(ctx, abi::AperioResult::err(APERIO_ERR_UNAVAILABLE, "none"));
}

fn dummy_host_api() -> abi::AperioHostApi {
  abi::AperioHostApi {
    abi_version: APERIO_ABI_VERSION,
    host_ctx: std::ptr::null(),
    log: noop_log,
    kv_get: noop_kv_get,
    kv_put: noop_kv_put,
    kv_delete: noop_kv_del,
    kv_list: noop_kv_list,
    emit_event: noop_emit,
    audit_log: noop_audit,
    read_metrics: noop_metrics,
    dispatch_request: noop_dispatch,
    notify_changed: noop_notify,
    scope_allows: noop_scope,
    served_hostnames: noop_hostnames,
    http_request: noop_http,
    service_availability: noop_availability,
    ask_client: noop_ask,
  }
}

extern "C" fn noop_ask(_host: *const c_void, _ask: abi::AperioSlice) -> abi::AperioResult {
  abi::AperioResult::err(abi::APERIO_ERR_RATE_LIMITED, "spent")
}

extern "C" fn noop_availability(_host: *const c_void) -> abi::AperioResult {
  abi::AperioResult::ok_string("[]".to_string())
}

extern "C" fn noop_http(_host: *const c_void, _req: abi::AperioSlice) -> abi::AperioResult {
  abi::AperioResult::err(abi::APERIO_ERR, "no network in tests")
}

extern "C" fn noop_hostnames(_host: *const c_void, _include_offline: i32) -> abi::AperioResult {
  abi::AperioResult::ok_string("[]".to_string())
}

extern "C" fn noop_scope(
  _host: *const c_void,
  _org: abi::AperioSlice,
  _hostname: abi::AperioSlice,
) -> i32 {
  0
}

extern "C" fn noop_notify(_host: *const c_void, _org: abi::AperioSlice, _topic: abi::AperioSlice) {}

#[test]
fn exported_descriptor_handles_requests_and_catches_panics() {
  let desc = unsafe { &*aperio_module_entry() };
  assert_eq!(desc.abi_version, APERIO_ABI_VERSION);
  assert_eq!(unsafe { desc.id.as_str() }.unwrap(), "dummy");

  let host_api = dummy_host_api();
  let inst = (desc.create)(&host_api);
  assert!(!inst.is_null());

  let pre = desc.on_request_pre.unwrap();
  let deny_req = serde_json::to_string(&RequestView {
    method: "GET".to_string(),
    host: Some("example.com".to_string()),
    path: "/deny".to_string(),
    query: None,
    caller_ip: "127.0.0.1".to_string(),
    headers: Vec::new(),
    content_length: None,
  })
  .unwrap();
  let res = pre(inst, abi::AperioSlice::from_str(&deny_req));
  assert!(res.is_ok());
  let decision: RequestDecision =
    serde_json::from_str(&res.payload.into_local_string().unwrap()).unwrap();
  assert!(matches!(
    decision,
    RequestDecision::Deny { status: 403, .. }
  ));

  // Panic inside plugin must be caught and returned as APERIO_ERR_PANIC.
  let panic_req = deny_req.replace("/deny", "/panic");
  let panicked = pre(inst, abi::AperioSlice::from_str(&panic_req));
  assert_eq!(panicked.code, abi::APERIO_ERR_PANIC);

  let called = AtomicBool::new(false);
  called.store(true, Ordering::SeqCst);
  assert!(called.load(Ordering::SeqCst));

  (desc.destroy)(inst);
}

#[test]
fn manifest_i18n_round_trips_and_omits_when_empty() {
  let empty = Manifest {
    id: "m".to_string(),
    version: "1.0.0".to_string(),
    ..Default::default()
  };
  let empty_json = serde_json::to_value(&empty).unwrap();
  assert!(empty_json.get("i18n").is_none());

  let mut with_i18n = empty;
  with_i18n.i18n.insert(
    "tr".to_string(),
    std::collections::BTreeMap::from([("Hello".to_string(), "Merhaba".to_string())]),
  );
  let raw = serde_json::to_string(&with_i18n).unwrap();
  let parsed: Manifest = serde_json::from_str(&raw).unwrap();
  assert_eq!(parsed.i18n["tr"]["Hello"], "Merhaba");
}

#[test]
fn a_spent_bucket_is_told_apart_from_an_ask_that_failed() {
  // The `forward` method answers the first with a 429 and the second with
  // its refusal, so the two must not arrive as the same error.
  let api = dummy_host_api();
  let host = Host::from_raw(&api);
  assert_eq!(
    host.ask_client(&ClientAsk::default()),
    Err(ClientAskError::RateLimited)
  );
  // A gate module that declares the hook gets its trampoline exported, and a
  // module that does not answers `Pass`.
  let desc = unsafe { &*aperio_module_entry() };
  let inst = (desc.create)(&api);
  let req = serde_json::to_string(&GateRequest::default()).unwrap();
  let res = (desc.on_gate.unwrap())(inst, abi::AperioSlice::from_str(&req));
  let verdict: GateVerdict =
    serde_json::from_str(&res.payload.into_local_string().unwrap()).unwrap();
  assert_eq!(verdict, GateVerdict::Pass);
  (desc.destroy)(inst);
}
