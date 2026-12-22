//! Stable C-ABI contract between `aperio-server` and dynamic modules
//! (`.dll` / `.so` / `.dylib`).
//!
//! No Rust-ABI type (`String`, `Vec`, `Arc`, `Future`, `dyn Trait`) ever
//! crosses this boundary. Every owned buffer carries the allocator's own
//! `free` function pointer so memory allocated inside a module is always freed
//! by the same allocator, preventing heap corruption across DLL boundaries on
//! Windows and mismatched allocators on Unix.

use std::ffi::c_void;

/// Current C-ABI contract version. A module whose `abi_version` differs from
/// the host's is refused cleanly before `create` is ever called.
pub const APERIO_ABI_VERSION: u32 = 1;

/// C symbol name exported by every Aperio dynamic module.
pub const ENTRY_SYMBOL: &[u8] = b"aperio_module_entry\0";

/// Result codes returned across the C-ABI boundary.
pub const APERIO_OK: i32 = 0;
pub const APERIO_ERR: i32 = -1;
pub const APERIO_ERR_PANIC: i32 = -2;
pub const APERIO_ERR_NOT_FOUND: i32 = -3;
pub const APERIO_ERR_FORBIDDEN: i32 = -4;
pub const APERIO_ERR_BAD_REQUEST: i32 = -5;
pub const APERIO_ERR_UNAVAILABLE: i32 = -6;
/// The caller spent its allowance (a visitor's rate-limit bucket).
pub const APERIO_ERR_RATE_LIMITED: i32 = -7;

/// Log levels accepted by [`AperioHostApi::log`].
pub const LOG_ERROR: u8 = 0;
pub const LOG_WARN: u8 = 1;
pub const LOG_INFO: u8 = 2;
pub const LOG_DEBUG: u8 = 3;

/// Capability bitflags declared by a module so the host skips FFI calls on
/// hooks the module does not implement (zero hot-path overhead).
pub const CAP_SETTINGS: u64 = 1 << 0;
pub const CAP_REQUEST_PRE: u64 = 1 << 1;
pub const CAP_REQUEST_POST: u64 = 1 << 2;
pub const CAP_CLIENT_DECLARE: u64 = 1 << 3;
/// Reserved: the tunnel protocol carries no message type for modules, so
/// nothing calls `on_tunnel_msg`; a module declaring it is warned at load.
pub const CAP_TUNNEL_MSG: u64 = 1 << 4;
pub const CAP_EVENTS: u64 = 1 << 5;
pub const CAP_TICK: u64 = 1 << 6;
pub const CAP_HTTP_API: u64 = 1 << 7;
pub const CAP_UI: u64 = 1 << 8;
pub const CAP_EXPLAIN: u64 = 1 << 9;
pub const CAP_FRAME_CODEC: u64 = 1 << 10;
/// Reserved for a TLS certificate resolver hook. ABI v1 has no descriptor
/// field for it: the host never calls a module for it, and logs a warning
/// when a module declares it.
pub const CAP_CERT_RESOLVER: u64 = 1 << 11;
/// Reserved for a streaming response-body hook. Same standing as
/// [`CAP_CERT_RESOLVER`]: declared for the bit's sake, called by nothing.
pub const CAP_RESPONSE_STREAM: u64 = 1 << 12;
/// Decides on a request after the visitor gate and the server's own
/// admission let it through, before it is dispatched (`on_request_admitted`).
pub const CAP_REQUEST_ADMITTED: u64 = 1 << 13;
/// Decides on a request once its body length is known (`on_request_body`).
pub const CAP_REQUEST_BODY: u64 = 1 << 14;
/// Answers named questions the host asks it (`on_query`), such as whether a
/// hostname is in maintenance.
pub const CAP_QUERY: u64 = 1 << 15;
/// Decides one visitor-auth method of the gate (`on_gate`), such as `jwt`.
/// The host asks only the official module the catalog names as that
/// method's owner, never a third-party one.
pub const CAP_VISITOR_GATE: u64 = 1 << 16;

/// Borrowed read-only byte slice valid only for the duration of the FFI call.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AperioSlice {
  pub ptr: *const u8,
  pub len: usize,
}

impl AperioSlice {
  /// Empty slice with a null pointer and zero length.
  pub const fn empty() -> Self {
    Self {
      ptr: std::ptr::null(),
      len: 0,
    }
  }

  /// Borrows a Rust byte slice as a C-ABI slice.
  pub const fn from_bytes(bytes: &[u8]) -> Self {
    Self {
      ptr: bytes.as_ptr(),
      len: bytes.len(),
    }
  }

  /// Borrows a UTF-8 string as a C-ABI slice.
  pub const fn from_str(s: &str) -> Self {
    Self::from_bytes(s.as_bytes())
  }

  /// Views this slice as Rust bytes.
  ///
  /// # Safety
  /// The caller must ensure `ptr` is valid for `len` bytes when `len > 0`.
  pub unsafe fn as_bytes<'a>(self) -> &'a [u8] {
    if self.ptr.is_null() || self.len == 0 {
      &[]
    } else {
      unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
  }

  /// Views this slice as UTF-8 text.
  ///
  /// # Safety
  /// Same safety requirements as [`Self::as_bytes`].
  pub unsafe fn as_str<'a>(self) -> Result<&'a str, std::str::Utf8Error> {
    std::str::from_utf8(unsafe { self.as_bytes() })
  }
}

/// Standard allocator destructor for Rust `Vec<u8>` buffers crossing the FFI.
extern "C" fn rust_vec_free(ptr: *mut u8, len: usize, cap: usize) {
  if !ptr.is_null() && cap > 0 {
    unsafe {
      drop(Vec::from_raw_parts(ptr, len, cap));
    }
  }
}

/// Owned byte buffer whose ownership crosses the FFI boundary.
///
/// Dropping this value invokes the allocating side's `free` function pointer,
/// guaranteeing heap safety across DLL boundaries.
#[repr(C)]
#[derive(Debug)]
pub struct AperioOwnedBuf {
  pub ptr: *mut u8,
  pub len: usize,
  pub cap: usize,
  pub free: Option<extern "C" fn(ptr: *mut u8, len: usize, cap: usize)>,
}

// Safety: `AperioOwnedBuf` uniquely owns its heap allocation and carries its
// own destructor function pointer, just like `Box<[u8]>`.
unsafe impl Send for AperioOwnedBuf {}

impl Default for AperioOwnedBuf {
  fn default() -> Self {
    Self::empty()
  }
}

impl AperioOwnedBuf {
  /// Empty buffer with no allocation.
  pub const fn empty() -> Self {
    Self {
      ptr: std::ptr::null_mut(),
      len: 0,
      cap: 0,
      free: None,
    }
  }

  /// Transfers ownership of a Rust `Vec<u8>` into a C-ABI owned buffer.
  pub fn from_vec(mut vec: Vec<u8>) -> Self {
    if vec.is_empty() {
      return Self::empty();
    }
    let ptr = vec.as_mut_ptr();
    let len = vec.len();
    let cap = vec.capacity();
    std::mem::forget(vec);
    Self {
      ptr,
      len,
      cap,
      free: Some(rust_vec_free),
    }
  }

  /// Transfers ownership of a UTF-8 `String` into a C-ABI owned buffer.
  pub fn from_string(s: String) -> Self {
    Self::from_vec(s.into_bytes())
  }

  /// Borrows the underlying bytes.
  pub fn as_bytes(&self) -> &[u8] {
    if self.ptr.is_null() || self.len == 0 {
      &[]
    } else {
      unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
  }

  /// Copies the bytes into a local `Vec<u8>` owned by the caller's allocator
  /// and frees the remote allocation immediately.
  pub fn into_local_vec(self) -> Vec<u8> {
    self.as_bytes().to_vec()
  }

  /// Copies the bytes into a local UTF-8 `String` and frees the remote buffer.
  pub fn into_local_string(self) -> Result<String, std::string::FromUtf8Error> {
    String::from_utf8(self.into_local_vec())
  }
}

impl Drop for AperioOwnedBuf {
  fn drop(&mut self) {
    if let Some(free) = self.free.take() {
      let ptr = self.ptr;
      let len = self.len;
      let cap = self.cap;
      self.ptr = std::ptr::null_mut();
      self.len = 0;
      self.cap = 0;
      free(ptr, len, cap);
    }
  }
}

/// Standard FFI return value: status code plus an optional payload buffer.
#[repr(C)]
#[derive(Debug)]
pub struct AperioResult {
  pub code: i32,
  pub payload: AperioOwnedBuf,
}

impl AperioResult {
  /// Successful result with no payload.
  pub const fn ok_empty() -> Self {
    Self {
      code: APERIO_OK,
      payload: AperioOwnedBuf::empty(),
    }
  }

  /// Successful result carrying owned bytes.
  pub fn ok_bytes(bytes: Vec<u8>) -> Self {
    Self {
      code: APERIO_OK,
      payload: AperioOwnedBuf::from_vec(bytes),
    }
  }

  /// Successful result carrying UTF-8 text (typically JSON).
  pub fn ok_string(s: String) -> Self {
    Self {
      code: APERIO_OK,
      payload: AperioOwnedBuf::from_string(s),
    }
  }

  /// Error result with a code and UTF-8 message.
  pub fn err(code: i32, message: impl Into<String>) -> Self {
    Self {
      code,
      payload: AperioOwnedBuf::from_string(message.into()),
    }
  }

  /// True when `code == APERIO_OK`.
  pub const fn is_ok(&self) -> bool {
    self.code == APERIO_OK
  }
}

/// Callback invoked when an asynchronous host or module operation finishes.
pub type AperioReplyFn = extern "C" fn(ctx: *mut c_void, result: AperioResult);

/// Host services vtable passed to a module during `create`.
///
/// Every function pointer is thread-safe and remains valid until `destroy`
/// returns.
#[repr(C)]
pub struct AperioHostApi {
  pub abi_version: u32,
  pub host_ctx: *const c_void,

  /// Emits a structured log message through the host's tracing subscriber.
  pub log: extern "C" fn(host: *const c_void, level: u8, target: AperioSlice, msg: AperioSlice),

  /// Reads one value from the host SQLite KV store under the module's namespace.
  pub kv_get: extern "C" fn(host: *const c_void, ns: AperioSlice, key: AperioSlice) -> AperioResult,
  /// Writes one value into the host SQLite KV store under the module's namespace.
  pub kv_put:
    extern "C" fn(host: *const c_void, ns: AperioSlice, key: AperioSlice, val: AperioSlice) -> i32,
  /// Deletes one key from the host SQLite KV store.
  pub kv_delete: extern "C" fn(host: *const c_void, ns: AperioSlice, key: AperioSlice) -> i32,
  /// Lists `(key, value)` JSON entries matching `prefix` up to `limit` rows.
  pub kv_list: extern "C" fn(
    host: *const c_void,
    ns: AperioSlice,
    prefix: AperioSlice,
    limit: u32,
  ) -> AperioResult,

  /// Emits a server event to the host event bus (dashboard notifications, webhooks).
  pub emit_event:
    extern "C" fn(host: *const c_void, org: AperioSlice, name: AperioSlice, data_json: AperioSlice),

  /// Appends an entry to the host audit log.
  pub audit_log: extern "C" fn(
    host: *const c_void,
    org: AperioSlice,
    action: AperioSlice,
    actor: AperioSlice,
    ip: AperioSlice,
    detail: AperioSlice,
  ),

  /// Returns a JSON snapshot of live server counters and process metrics.
  pub read_metrics: extern "C" fn(host: *const c_void) -> AperioResult,

  /// Dispatches an HTTP request through a connected client tunnel in `org`.
  /// Completes via `reply_cb(reply_ctx, result)` without crossing Tokio ABI.
  pub dispatch_request: extern "C" fn(
    host: *const c_void,
    org: AperioSlice,
    req_json: AperioSlice,
    reply_cb: AperioReplyFn,
    reply_ctx: *mut c_void,
  ),

  /// Tells open dashboards that the document of a stream topic (`"inbox"`,
  /// `"maintenance"`, ...) changed for `org` (empty = master), so they fetch
  /// it again. Unknown topics are ignored.
  pub notify_changed: extern "C" fn(host: *const c_void, org: AperioSlice, topic: AperioSlice),

  /// True (`1`) when organization `org` (empty = master) may act on
  /// `hostname`: the same check the server applies to its own features that
  /// take a hostname from a tenant (a share link, a maintenance flag).
  pub scope_allows:
    extern "C" fn(host: *const c_void, org: AperioSlice, hostname: AperioSlice) -> i32,

  /// The hostnames connected clients serve and the dashboard's own panel
  /// hostnames, sorted and deduplicated, as a JSON array; with
  /// `include_offline` (`1`) also those an unexpired token permits that no
  /// client serves right now.
  pub served_hostnames: extern "C" fn(host: *const c_void, include_offline: i32) -> AperioResult,

  /// Makes one outbound HTTP request for the module, under the server's
  /// outbound (SSRF) policy: `req_json` is an `HttpRequest`, the answer an
  /// `HttpResponse` JSON, and an error names why the request was refused or
  /// never completed. Redirects are not followed. Blocks until it is done, so
  /// a module calls it from a thread of its own, not from a request hook.
  pub http_request: extern "C" fn(host: *const c_void, req_json: AperioSlice) -> AperioResult,

  /// Every service entity's availability right now, observed when called,
  /// as a JSON array of `ServiceAvailability`. Blocks briefly; call it from a
  /// thread of the module's own.
  pub service_availability: extern "C" fn(host: *const c_void) -> AperioResult,

  /// Asks a connected client to call an endpoint on its own network about a
  /// visitor (the `forward` method's `via: client`): `ask_json` is a
  /// `ClientAsk`, the answer a `ClientAnswer`. Priced from the visitor's
  /// rate-limit bucket (`APERIO_ERR_RATE_LIMITED` once it is spent) and
  /// capped per connection. Blocks until the client answers or the ask times
  /// out; call it from `on_gate` or a thread of the module's own.
  pub ask_client: extern "C" fn(host: *const c_void, ask_json: AperioSlice) -> AperioResult,
}

// Safety: `AperioHostApi` is an immutable vtable of thread-safe C functions
// backed by an `Arc`-owned host context alive for the module's lifetime.
unsafe impl Send for AperioHostApi {}
unsafe impl Sync for AperioHostApi {}

/// Descriptor exported by every dynamic module via `aperio_module_entry`.
#[repr(C)]
pub struct AperioModuleDescriptor {
  pub abi_version: u32,
  pub id: AperioSlice,
  pub version: AperioSlice,
  pub capabilities: u64,
  pub priority: i32,

  /// Constructs the module instance with the host services vtable.
  pub create: extern "C" fn(host: *const AperioHostApi) -> *mut c_void,
  /// Destroys the module instance cleanly before shutdown.
  pub destroy: extern "C" fn(instance: *mut c_void),

  /// Returns the module's JSON manifest (settings schema, UI slots, routes).
  pub manifest: extern "C" fn(instance: *mut c_void) -> AperioResult,

  /// Validates and applies updated module settings JSON.
  pub on_settings: Option<extern "C" fn(instance: *mut c_void, json: AperioSlice) -> AperioResult>,

  /// Pre-dispatch HTTP request decision hook (`CAP_REQUEST_PRE`).
  pub on_request_pre:
    Option<extern "C" fn(instance: *mut c_void, req_json: AperioSlice) -> AperioResult>,
  /// Decision on a request that passed the visitor gate and admission, just
  /// before dispatch (`CAP_REQUEST_ADMITTED`). Same input and answer as
  /// `on_request_pre`; header changes are not applied at this stage.
  pub on_request_admitted:
    Option<extern "C" fn(instance: *mut c_void, req_json: AperioSlice) -> AperioResult>,
  /// Decision on a buffered request once its body length is known
  /// (`CAP_REQUEST_BODY`). Streamed bodies never reach it.
  pub on_request_body: Option<
    extern "C" fn(instance: *mut c_void, req_json: AperioSlice, body_len: u64) -> AperioResult,
  >,
  /// Answers a named question from the host (`CAP_QUERY`): `name` says what
  /// is asked, `input_json` carries its arguments. An unknown name answers
  /// `APERIO_ERR_NOT_FOUND`.
  pub on_query: Option<
    extern "C" fn(
      instance: *mut c_void,
      name: AperioSlice,
      input_json: AperioSlice,
    ) -> AperioResult,
  >,
  /// Decides one visitor-auth method for a request (`CAP_VISITOR_GATE`):
  /// `req_json` is a `GateRequest`, the answer a `GateVerdict`. It may block
  /// (a key-set fetch, a round trip to an endpoint), so the host calls it off
  /// its async runtime.
  pub on_gate: Option<extern "C" fn(instance: *mut c_void, req_json: AperioSlice) -> AperioResult>,
  /// Post-response HTTP transaction hook (`CAP_REQUEST_POST`).
  pub on_request_post: Option<extern "C" fn(instance: *mut c_void, tx_json: AperioSlice)>,

  /// Client declaration / connection policy hook (`CAP_CLIENT_DECLARE`).
  pub on_client_declare:
    Option<extern "C" fn(instance: *mut c_void, decl_json: AperioSlice) -> AperioResult>,

  /// Custom tunnel message handler (`CAP_TUNNEL_MSG`).
  pub on_tunnel_msg: Option<
    extern "C" fn(instance: *mut c_void, client_id: AperioSlice, msg_json: AperioSlice) -> i32,
  >,

  /// Server event subscriber hook (`CAP_EVENTS`).
  pub on_event: Option<extern "C" fn(instance: *mut c_void, event_json: AperioSlice)>,

  /// Periodic background tick driven by the host scheduler (`CAP_TICK`).
  pub on_tick: Option<extern "C" fn(instance: *mut c_void, now_unix_ms: u64)>,

  /// Dry-run request explain hook (`CAP_EXPLAIN`).
  pub on_explain:
    Option<extern "C" fn(instance: *mut c_void, input_json: AperioSlice) -> AperioResult>,

  /// Admin API request handler for `/aperio/api/modules/<id>/*` (`CAP_HTTP_API`).
  pub handle_api: Option<
    extern "C" fn(
      instance: *mut c_void,
      req_json: AperioSlice,
      reply_cb: AperioReplyFn,
      reply_ctx: *mut c_void,
    ),
  >,

  /// Serves embedded static UI assets under `/aperio/api/modules/<id>/ui/*` (`CAP_UI`).
  pub serve_ui_asset:
    Option<extern "C" fn(instance: *mut c_void, path: AperioSlice) -> AperioResult>,

  /// Optional frame compression encoder (`CAP_FRAME_CODEC`).
  pub codec_encode:
    Option<extern "C" fn(instance: *mut c_void, input: AperioSlice) -> AperioResult>,
  /// Optional frame compression decoder with output size cap (`CAP_FRAME_CODEC`).
  pub codec_decode: Option<
    extern "C" fn(instance: *mut c_void, input: AperioSlice, max_out: usize) -> AperioResult,
  >,
}

// Safety: the descriptor is a static vtable of `extern "C"` function pointers.
unsafe impl Send for AperioModuleDescriptor {}
unsafe impl Sync for AperioModuleDescriptor {}

/// Signature of the single exported entrypoint symbol [`ENTRY_SYMBOL`].
pub type EntryFn = unsafe extern "C" fn() -> *const AperioModuleDescriptor;

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
