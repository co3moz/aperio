//! Typed JSON wire structures shared between `aperio-server` (`ModuleHost`) and
//! every module built against `aperio-sdk`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One entry returned by [`crate::Host::kv_list`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KvEntry {
  pub key: String,
  pub value: String,
}

/// Self-description returned by a module's `manifest` hook.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
  pub id: String,
  pub version: String,
  #[serde(default)]
  pub description: String,
  #[serde(default)]
  pub requires: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub settings_schema: Option<serde_json::Value>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ui: Option<UiSpec>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub ui_slots: Vec<UiSlotSpec>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub routes: Vec<RouteSpec>,
  /// Optional per-language UI translations keyed by ISO 639-1 language code
  /// (for example `"tr"`, `"de"`), mapping source labels/keys to localized strings.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub i18n: BTreeMap<String, BTreeMap<String, String>>,
}

/// Where a module's primary UI page appears in the dashboard.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UiPlacement {
  NavPage,
  SettingsPane,
  ToolsPane,
}

/// How the dashboard mounts a module's UI page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UiKind {
  Declarative,
  Esm,
  Iframe,
}

/// Primary dashboard page registration declared by a module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSpec {
  pub placement: UiPlacement,
  pub label: String,
  #[serde(default)]
  pub icon: String,
  #[serde(default = "default_viewer")]
  pub min_role: String,
  pub kind: UiKind,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub entry: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub view: Option<DeclarativeView>,
}

fn default_viewer() -> String {
  "viewer".to_string()
}

/// Zero-JS declarative table-detail dashboard screen definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclarativeView {
  pub list_endpoint: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub detail_endpoint: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub clear_endpoint: Option<String>,
  pub columns: Vec<String>,
  #[serde(default)]
  pub row_actions: Vec<RowAction>,
}

/// One action button rendered on each row of a declarative table view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RowAction {
  pub label: String,
  pub method: String,
  pub endpoint: String,
  #[serde(default = "default_operator")]
  pub min_role: String,
  #[serde(default)]
  pub confirm: bool,
}

fn default_operator() -> String {
  "operator".to_string()
}

/// Contribution to a named UI slot inside an existing dashboard screen
/// (`token.form`, `org.form`, `client.badges`, `overview.widgets`,
/// `login.methods`, `user.security`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSlotSpec {
  pub slot: String,
  pub title: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub schema: Option<serde_json::Value>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub endpoint: Option<String>,
}

/// Route metadata advertised by a module under `/aperio/api/modules/<id>/...`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteSpec {
  pub method: String,
  pub path: String,
  #[serde(default = "default_viewer")]
  pub min_role: String,
  #[serde(default)]
  pub description: String,
}

/// Embedded static UI asset served by a module (`CAP_UI`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiAsset {
  pub content_type: String,
  pub body_utf8: String,
}

/// Pre-dispatch view of an incoming visitor HTTP request (`CAP_REQUEST_PRE`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestView {
  pub method: String,
  pub host: Option<String>,
  pub path: String,
  pub query: Option<String>,
  pub caller_ip: String,
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  #[serde(default)]
  pub content_length: Option<u64>,
}

/// Outcome of a module's pre-dispatch request check.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum RequestDecision {
  Allow,
  Deny {
    status: u16,
    body: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
  },
  ModifyHeaders {
    #[serde(default)]
    add: Vec<(String, String)>,
    #[serde(default)]
    remove: Vec<String>,
  },
}

/// One visitor-auth method to decide for a request (`CAP_VISITOR_GATE`).
///
/// The host sends only what the method needs to judge the request: the
/// request line, the visitor's headers with Aperio's own cookies taken out,
/// and the method's block as the operator or the client wrote it.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GateRequest {
  /// The method being asked about, e.g. `"jwt"`.
  pub method_name: String,
  /// The method's settings, normalized by the host from the `access:` block.
  #[serde(default)]
  pub config: serde_json::Value,
  /// True when a client declared this method over the tunnel rather than the
  /// operator configuring it: a destination it names is then not the
  /// operator's own network and is fenced.
  #[serde(default)]
  pub declared_by_client: bool,
  /// The visitor's request method, e.g. `"GET"`.
  pub method: String,
  /// Path and query of the visitor's request.
  pub uri: String,
  pub host: Option<String>,
  /// The address the server decided the request came from.
  pub visitor_ip: String,
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  /// For a method asked of the client that would serve the request: that
  /// connection, chosen by the host the way the proxy will choose it. An
  /// admission is valid for that connection only.
  #[serde(default)]
  pub serving_client: Option<String>,
}

impl GateRequest {
  /// The first value of header `name`, matched case-insensitively.
  pub fn header(&self, name: &str) -> Option<&str> {
    self
      .headers
      .iter()
      .find(|(k, _)| k.eq_ignore_ascii_case(name))
      .map(|(_, v)| v.as_str())
  }
}

/// What a method decided about a request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum GateVerdict {
  /// Nothing here for this method (no token presented, a token that does not
  /// verify): the gate goes on to its next method.
  Pass,
  /// Admitted.
  Allow {
    /// Who was admitted, as a backend should be told.
    #[serde(default)]
    who: Option<String>,
    /// Headers to carry onward to the backend.
    #[serde(default)]
    headers: Vec<(String, String)>,
    /// True when the credential came in `Authorization`, which is then not
    /// passed on to the backend.
    #[serde(default)]
    consumed_authorization: bool,
  },
  /// Refused with this answer for the visitor. The gate holds it, so a share
  /// link still gets its chance, and uses it when nothing else admits.
  Deny {
    status: u16,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body: String,
  },
}

/// Post-response summary of a proxied HTTP transaction (`CAP_REQUEST_POST`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxView {
  pub id: String,
  pub timestamp: String,
  pub method: String,
  pub host: Option<String>,
  pub uri: String,
  pub status: u16,
  pub duration_ms: u64,
  pub caller_ip: String,
  pub org_id: Option<String>,
  pub service: Option<String>,
  #[serde(default)]
  pub webhook_inbox: bool,
  #[serde(default)]
  pub request_headers: Vec<(String, String)>,
  #[serde(default)]
  pub request_body_b64: Option<String>,
  #[serde(default)]
  pub body_truncated: bool,
  /// Microseconds the request spent in each stage, in [`STAGE_KEYS`] order;
  /// `None` for a stage the client did not report. Empty when unknown.
  #[serde(default)]
  pub stages: Vec<Option<u64>>,
}

/// The stages of [`TxView::stages`], in order: before dispatch, to the
/// client, inside the client, waiting on the backend, the backend's body,
/// back from the client, and serving the visitor.
pub const STAGE_KEYS: [&str; 7] = [
  "queue",
  "transit_out",
  "client_processing",
  "backend_wait",
  "backend_body",
  "transit_back",
  "serve",
];

/// Client service declaration passed to policy modules (`CAP_CLIENT_DECLARE`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclareView {
  pub client_id: String,
  pub client_ip: String,
  pub org_id: Option<String>,
  pub token_id: Option<String>,
  pub token_name: Option<String>,
  pub device_key: Option<String>,
  pub service_name: Option<String>,
  #[serde(default)]
  pub hostnames: Vec<String>,
  #[serde(default)]
  pub path: Option<String>,
  #[serde(default)]
  pub public: bool,
  #[serde(default)]
  pub canary_token: bool,
  #[serde(default)]
  pub module_config: serde_json::Value,
}

/// Verdict returned by `on_client_declare`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum DeclareDecision {
  Allow,
  Notice {
    message: String,
  },
  /// Refuse this one service; the connection and its other services stay.
  Veto {
    reason: String,
  },
  /// Refuse the whole connection: the host closes it. For a decision about
  /// the client itself rather than one of its services (a device key that
  /// does not match its token's pin).
  Disconnect {
    reason: String,
  },
}

/// Server event delivered to event subscribers (`CAP_EVENTS`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventView {
  pub event: String,
  pub timestamp: String,
  pub org_id: Option<String>,
  pub data: serde_json::Value,
}

/// Dry-run input passed to `on_explain` (`CAP_EXPLAIN`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainInput {
  pub hostname: String,
  pub path: String,
  pub method: String,
}

/// Single explain step produced by a module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainStep {
  pub stage: String,
  pub verdict: String,
  pub code: String,
  pub detail: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub setting: Option<String>,
}

/// Incoming Admin API request routed to `/aperio/api/modules/<id>/*`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiRequest {
  pub method: String,
  /// Path relative to `/aperio/api/modules/<id>`, e.g. `"/"` or `"/123/refire"`.
  pub path: String,
  #[serde(default)]
  pub query: BTreeMap<String, String>,
  pub org_id: Option<String>,
  pub role: String,
  pub actor: String,
  pub caller_ip: String,
  #[serde(default)]
  pub body: Option<String>,
  /// Request headers, for a route the host serves outside the dashboard
  /// session (where the module authenticates the caller itself). Empty for
  /// dashboard calls, whose caller the host has already authenticated.
  #[serde(default)]
  pub headers: Vec<(String, String)>,
}

/// An outbound HTTP request a module asks the host to make
/// ([`crate::Host::http_request`]), under the server's outbound policy.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HttpRequest {
  pub method: String,
  pub url: String,
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  #[serde(default)]
  pub body: Option<String>,
  /// Give up after this long; `0` means the host's default (10 s).
  #[serde(default)]
  pub timeout_ms: u64,
  /// Only ask whether the outbound policy allows `url`; nothing is sent.
  #[serde(default)]
  pub check_only: bool,
  /// Read the answer's body up to this many bytes; `0` reads none. A body
  /// over the limit is not read at all, and comes back as `None`.
  #[serde(default)]
  pub read_body_limit: usize,
  /// Fences `url` as a destination a client named, on top of the outbound
  /// policy: https only and no private address unless this allows them.
  #[serde(default)]
  pub client_fence: Option<ClientFence>,
}

/// What a destination a client named may be, beyond the outbound policy.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ClientFence {
  pub allow_http: bool,
  pub allow_private: bool,
  /// The settings section that relaxes the fence, named in a refusal.
  pub setting: String,
}

/// A question for a connected client: call `url` on its own network about a
/// visitor, sending `request_headers`, and report what came back
/// ([`crate::Host::ask_client`]).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ClientAsk {
  pub client_id: String,
  /// The visitor's address, whose rate-limit bucket pays for the ask.
  pub visitor_ip: String,
  pub url: String,
  /// The visitor's request method and URI, for the client's log.
  pub method: String,
  pub uri: String,
  pub host: Option<String>,
  /// Exactly what the endpoint is sent; the client adds nothing.
  pub request_headers: Vec<(String, String)>,
  /// The response headers the client may send back.
  pub response_headers: Vec<String>,
  pub timeout_ms: u64,
}

/// What a client answered a [`ClientAsk`] with.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ClientAnswer {
  pub status: u16,
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  /// Why the endpoint could not be asked; the status means nothing then.
  #[serde(default)]
  pub error: Option<String>,
}

/// Why a [`ClientAsk`] got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientAskError {
  /// The visitor's rate-limit bucket is spent; nothing was asked.
  RateLimited,
  /// No answer: the connection is gone, saturated, or did not answer in time.
  Failed(String),
}

/// What came back from an [`HttpRequest`] that completed.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HttpResponse {
  /// HTTP status (`0` for a `check_only` request that was allowed).
  pub status: u16,
  /// Every response header, a repeated one once per value.
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  /// The body, when `read_body_limit` asked for it and it fit.
  #[serde(default)]
  pub body: Option<String>,
}

impl HttpResponse {
  /// Every value of header `name`, matched case-insensitively.
  pub fn header_values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    self
      .headers
      .iter()
      .filter(move |(k, _)| k.eq_ignore_ascii_case(name))
      .map(|(_, v)| v.as_str())
  }
}

/// Response returned by a module's `handle_api`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiResponse {
  pub status: u16,
  #[serde(default = "default_json_ct")]
  pub content_type: String,
  pub body: String,
}

fn default_json_ct() -> String {
  "application/json".to_string()
}

impl ApiResponse {
  pub fn json(status: u16, value: &impl Serialize) -> Self {
    Self {
      status,
      content_type: "application/json".to_string(),
      body: serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string()),
    }
  }

  pub fn ok_json(value: &impl Serialize) -> Self {
    Self::json(200, value)
  }

  pub fn text(status: u16, msg: impl Into<String>) -> Self {
    Self {
      status,
      content_type: "text/plain; charset=utf-8".to_string(),
      body: msg.into(),
    }
  }

  pub fn not_found(msg: impl Into<String>) -> Self {
    Self::text(404, msg)
  }

  pub fn bad_request(msg: impl Into<String>) -> Self {
    Self::text(400, msg)
  }

  pub fn forbidden(msg: impl Into<String>) -> Self {
    Self::text(403, msg)
  }
}

/// Live server metrics snapshot provided by [`crate::Host::read_metrics`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetricsSnapshot {
  pub total_requests: u64,
  pub failed_requests: u64,
  pub active_requests: u64,
  pub active_tunnels: u64,
  pub store_bytes: u64,
  pub uptime_seconds: u64,
  #[serde(default)]
  pub services_up: Vec<String>,
  #[serde(default)]
  pub services_down: Vec<String>,
  /// Tunnel clients currently connected.
  #[serde(default)]
  pub connected_clients: u64,
  /// Proxied requests waiting on a client's answer.
  #[serde(default)]
  pub pending_requests: u64,
  /// Resident memory of the server process; `None` where the platform cannot
  /// say (only Linux reports it).
  #[serde(default)]
  pub rss_bytes: Option<u64>,
  /// Every service entity's availability, `"up"`, `"degraded"` or `"down"`,
  /// keyed by service name (or stable client id), the way uptime keys them.
  #[serde(default)]
  pub services: BTreeMap<String, String>,
}

/// One service entity's availability right now ([`crate::Host::service_availability`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServiceAvailability {
  /// Service name, or the stable client id when the client names none.
  pub name: String,
  /// `"up"`, `"degraded"` or `"down"`.
  pub status: String,
  /// Organization serving it (`None` = master).
  #[serde(default)]
  pub org_id: Option<String>,
}

/// Request sent through a connected client tunnel via [`crate::Host::dispatch_request`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchRequest {
  pub method: String,
  pub uri: String,
  pub host: Option<String>,
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  #[serde(default)]
  pub body_b64: Option<String>,
}

/// Response returned from [`crate::Host::dispatch_request`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchResponse {
  pub status: u16,
  #[serde(default)]
  pub headers: Vec<(String, String)>,
  #[serde(default)]
  pub body_b64: Option<String>,
}

/// What the host hands a module of the server's settings, on load and on
/// every change.
///
/// `config` is the module's own `modules.config.<id>` (null when unset).
/// `sections` holds, for an official module only, the parts of the settings
/// document the catalog assigns to it, keyed by dotted path (`"alerts"`,
/// `"security.token_pinning"`). Nothing else of the settings ever reaches a
/// module.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleSettings {
  #[serde(default)]
  pub config: serde_json::Value,
  #[serde(default)]
  pub sections: BTreeMap<String, serde_json::Value>,
}

impl ModuleSettings {
  /// The section at `path`, deserialized; `Ok(None)` when the host sent none.
  pub fn section<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<Option<T>, String> {
    match self.sections.get(path) {
      None | Some(serde_json::Value::Null) => Ok(None),
      Some(v) => serde_json::from_value(v.clone())
        .map(Some)
        .map_err(|e| format!("invalid `{path}` section: {e}")),
    }
  }

  /// The module's own `modules.config.<id>`, deserialized; the type's default
  /// when it is unset.
  pub fn config<T: serde::de::DeserializeOwned + Default>(&self) -> Result<T, String> {
    if self.config.is_null() {
      return Ok(T::default());
    }
    serde_json::from_value(self.config.clone()).map_err(|e| format!("invalid module config: {e}"))
  }
}

/// A settings envelope carrying only a `config`, the way a third-party
/// module receives one; mostly for tests.
impl From<serde_json::Value> for ModuleSettings {
  fn from(config: serde_json::Value) -> Self {
    ModuleSettings {
      config,
      sections: BTreeMap::new(),
    }
  }
}
