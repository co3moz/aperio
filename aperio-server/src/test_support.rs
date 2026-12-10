//! Shared fixtures for the server unit tests: a fully-populated [`AppState`]
//! backed by throwaway temp-dir stores, a mock tunnel client, and helpers to
//! forge authenticated dashboard requests (session cookie / master token).
//!
//! Only compiled under `cfg(test)`. Individual `*_tests.rs` modules pull what
//! they need with `use crate::test_support::*`.
#![allow(dead_code)]

use crate::settings::{FailoverMode, LbStrategy, ServerConfig};
use crate::state::{
  AppState, ClientHandle, ClientPerms, ConnectionState, DurationHistogram, ServerStats,
  SessionInfo, TunnelResponse,
};
use crate::store::audit::AuditLog;
use crate::store::sessions::SessionStore;
use crate::store::stats::StatsStore;
use crate::store::tokens::TokenStore;
use crate::store::users::Role;
use axum::extract::ws::Message;
use axum::http::{HeaderMap, HeaderValue};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, mpsc, watch};

/// Serializes every test that touches process-global configuration state: the
/// `APERIO_*` environment the boot settings are read from, and files written
/// into the working directory.
///
/// A plain mutex, held for the length of the test. It replaces nine copies of
/// a hand-rolled lock file that broke any lock older than thirty seconds,
/// which, under a fully parallel run, is a lock a *live* test can be holding.
/// When that fired, two tests edited the same environment at once and one of
/// them failed for reasons that were nowhere in its own code. Everything that
/// needs this lives in one test binary, so a file was never the right shape
/// for it in the first place.
///
/// Poisoning is recovered rather than propagated: one panicking test should
/// fail alone, not turn every later test into a second failure.
///
/// Acquiring also resets this thread's live settings document to the
/// defaults. The document is per thread in a test build (see [`crate::live`]),
/// so this is only hygiene for a test that reuses its thread.
pub(crate) fn config_lock() -> std::sync::MutexGuard<'static, ()> {
  static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
  let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  crate::live::reset();
  guard
}

/// Generous health threshold so mock clients (which never ping) stay eligible.
pub(crate) const TEST_THRESHOLD: Duration = Duration::from_secs(3600);

/// A throwaway store directory, under one root per test process.
///
/// Every fixture used to make its own directory directly under the system
/// temp dir and nothing ever removed them: a state fixture is a dozen stores,
/// a run of this suite is a thousand tests, and the leftovers of a day's work
/// filled a disk, which then surfaced as a test failing for something that
/// had nothing to do with it. Now a run leaves exactly one directory, and the
/// next run sweeps the ones before it.
fn tmp(prefix: &str) -> String {
  let dir = test_temp_root().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
  let _ = std::fs::create_dir_all(&dir);
  dir.to_string_lossy().into_owned()
}

/// This process's temp root, created once, and the sweep of older ones.
///
/// Kept rather than deleted at the end: the harness has no reliable hook for
/// "the last test finished", and the most recent run's files are the ones
/// worth having when something failed. Anything older than an hour is another
/// run's, and goes, including the dirs individual test modules still make
/// directly under the temp dir, which is why the sweep matches every
/// `aperio-` name rather than only this one.
pub(crate) fn test_temp_root() -> std::path::PathBuf {
  static ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
  ROOT
    .get_or_init(|| {
      let base = std::env::temp_dir();
      let root = base.join(format!("aperio-test-{}", std::process::id()));
      let _ = std::fs::create_dir_all(&root);
      if let Ok(entries) = std::fs::read_dir(&base) {
        for entry in entries.flatten() {
          let name = entry.file_name();
          let name = name.to_string_lossy();
          if !name.starts_with("aperio-") || entry.path() == root {
            continue;
          }
          let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 3600);
          if stale {
            let _ = std::fs::remove_dir_all(entry.path());
          }
        }
      }
      root
    })
    .clone()
}

pub(crate) fn test_user_store() -> crate::store::users::UserStore {
  crate::store::users::UserStore::load(&tmp("users"))
}
pub(crate) fn test_token_store() -> TokenStore {
  TokenStore::load(&tmp("store"))
}
pub(crate) fn test_admin_key_store() -> crate::store::admin_keys::AdminKeyStore {
  crate::store::admin_keys::AdminKeyStore::load(&tmp("adminkeys"))
}
pub(crate) fn test_audit_log() -> AuditLog {
  AuditLog::load(&tmp("audit"), 10 * 1024 * 1024, 3)
}
pub(crate) fn test_stats_store() -> StatsStore {
  StatsStore::load(&tmp("stats"))
}
pub(crate) fn test_scaling_store() -> crate::store::scaling::ScalingStore {
  crate::store::scaling::ScalingStore::load(&tmp("scaling"))
}
pub(crate) fn test_org_store() -> crate::store::orgs::OrgStore {
  crate::store::orgs::OrgStore::load(&tmp("orgs"))
}
pub(crate) fn test_session_store() -> SessionStore {
  SessionStore::load(&tmp("sessions"))
}

/// A minimal, fully-populated server config suitable for unit tests. Token is
/// `"test"`; rate limiting is generous; auth and TLS features are off.
pub(crate) fn test_config() -> ServerConfig {
  ServerConfig {
    dashboard_hostname: None,
    fenced_login: false,
    server_side_targets: Vec::new(),
    token: "test".to_string(),
    gateway_timeout: Duration::from_secs(1),
    gateway_response_timeout: Duration::from_secs(1),
    max_body_size: 1024 * 1024,
    max_tunnels: 8,
    max_connections_per_service: 16,
    inspector: true,
    access_events: true,
    ip_limit_max: 1000.0,
    ip_limit_refill: 100.0,
    visitor_auth: crate::visitor_auth::Policy::default(),
    trust_proxy: false,
    real_ip_header: None,
    trusted_proxies: Vec::new(),
    admin_allowed_ips: Vec::new(),
    secure_cookies: false,
    tls: None,
    default_access: crate::settings::DefaultAccess::Allow,
    metrics_token: None,
    scaling_enabled: false,
    scaling_allow_http: false,
    scaling_allow_private: false,
    scaling_record_ttl: Duration::from_secs(3600),
    random_subdomain_suffix: None,
    client_down_threshold: TEST_THRESHOLD,
    tunnel_compression: false,
    lb_strategy: LbStrategy::RoundRobin,
    failover_mode: FailoverMode::Fail,
    failover_max_jumps: 2,
    failover_window: Duration::from_secs(15),
    failover_all_methods: false,
    retry_on_5xx: false,
    retry_statuses: Vec::new(),
    outlier_ejection: false,
    outlier_max_failures: 5,
    outlier_window: Duration::from_secs(30),
    outlier_eject: Duration::from_secs(30),
    cache_enabled: false,
    max_concurrent_requests: 100,
    max_ws_connections: 10_000,
    login_lockout_threshold: 5,
    login_lockout_secs: 60,
    audit_max_size: 10 * 1024 * 1024,
    audit_max_files: 3,
    ui_language: "en".to_string(),
    sites: Default::default(),
    denied_ips: Default::default(),
    identity_headers: false,
    visitor_identity_headers: false,
    access_log_sample_rate: 1.0,
    alternate_servers: Vec::new(),
    max_streams_per_ip: 0,
    otel_bridge: false,
    shutdown_drain: None,
    shutdown_drain_auto: false,
    shutdown_timeout: 10,
    request_id_enabled: true,
    request_id_header: "x-request-id".to_string(),
    request_id_trust_inbound: false,
    token_pinning: false,
    preview_noindex: false,
    cache_max_bytes: 64 * 1024 * 1024,
    cache_max_object_bytes: 4 * 1024 * 1024,
    cache_max_stale: 3600,
    cache_lock_timeout: Duration::from_secs(5),
    cache_persistent_enabled: false,
    cache_persistent_dir: test_temp_root()
      .join(format!("cache-{}", uuid::Uuid::new_v4()))
      .to_string_lossy()
      .into_owned(),
    cache_persistent_max_bytes: 2 * 1024 * 1024 * 1024,
    cache_persistent_max_file_bytes: 512 * 1024 * 1024,
    cache_persistent_revalidate_retention: 7 * 86_400,
    cache_persistent_evict_interval: Duration::from_secs(60),
    stream_min_throughput: 0,
    stream_pause_bytes: 2 * 1024 * 1024,
    stream_resume_bytes: 512 * 1024,
    stream_backlog_limit: 16 * 1024 * 1024,
    outbound_policy: Default::default(),
  }
}

/// A full [`AppState`] with the given config and fresh throwaway stores.
pub(crate) fn test_state_with(config: ServerConfig) -> AppState {
  let settings_dir = test_temp_root()
    .join(format!("settings-{}", uuid::Uuid::new_v4()))
    .to_string_lossy()
    .into_owned();
  let (client_connected_tx, _) = watch::channel(false);
  // Receiver dropped on purpose: with no collector task, every telemetry
  // try_send fails Closed and the caller records inline, which keeps unit
  // tests synchronous (assert right after the call, nothing in flight).
  let (telemetry_tx, _) = tokio::sync::mpsc::channel(1);
  AppState {
    telemetry_tx,
    clients: tokio::sync::RwLock::new(HashMap::new()),
    consumers: tokio::sync::Mutex::new(Default::default()),
    stream_counts: Arc::new(std::sync::Mutex::new(HashMap::new())),
    pending_messages: Mutex::new(HashMap::new()),
    message_metrics: Default::default(),
    client_connected: client_connected_tx,
    connection_state: Mutex::new(ConnectionState {
      connected: false,
      last_disconnect: None,
    }),
    server_start_time: Instant::now(),
    pending_requests: Mutex::new(HashMap::new()),
    stats: Mutex::new(ServerStats {
      total_requests: 0,
      successful_requests: 0,
      failed_requests: 0,
      total_bytes_transferred: 0,
    }),
    recent_logs: Mutex::new(VecDeque::new()),
    traffic_tx: tokio::sync::broadcast::channel(16).0,
    events_tx: tokio::sync::broadcast::channel(16).0,
    changes_tx: tokio::sync::broadcast::channel(64).0,
    config_store: std::sync::RwLock::new(Arc::new(config)),
    settings_store: Mutex::new(crate::store::settings::SettingsStore::load(&settings_dir)),
    started_with: Arc::new(aperio_config::server_settings::ServerSettings::default()),
    data_dir: settings_dir.clone(),
    modules: crate::modules::ModuleHost::new(&Default::default(), &settings_dir),
    exposes: Mutex::new(crate::expose_manager::ExposeManager::load(
      &test_temp_root()
        .join(format!("exposes-{}", uuid::Uuid::new_v4()))
        .to_string_lossy(),
    )),
    dashboard_enabled: true,
    panel_hostnames: std::sync::RwLock::new(Vec::new()),
    shutdown: watch::channel(false).0,
    active_proxied_requests: Arc::new(AtomicUsize::new(0)),
    active_ws_connections: Arc::new(AtomicUsize::new(0)),
    path_rr: Mutex::new(HashMap::new()),
    sessions: Mutex::new(test_session_store()),
    rate_limiter: Mutex::new(HashMap::new()),
    login_lockout: Mutex::new(crate::auth::LockoutTracker::new(5, Duration::from_secs(60))),
    token_rate: Mutex::new(HashMap::new()),
    token_daily_bytes: Mutex::new(HashMap::new()),
    token_seen_ips: Mutex::new(HashMap::new()),
    active_tunnel_count: AtomicUsize::new(0),
    ws_streams: Mutex::new(HashMap::new()),
    pending_upgrades: Mutex::new(HashMap::new()),
    pending_auth_asks: Mutex::new(HashMap::new()),
    token_store: Mutex::new(test_token_store()),
    admin_key_store: Mutex::new(test_admin_key_store()),
    users: Mutex::new(test_user_store()),
    response_streams: Mutex::new(HashMap::new()),
    captured_requests: Mutex::new(VecDeque::new()),
    audit: Mutex::new(test_audit_log()),
    persistent_stats: Mutex::new(test_stats_store()),
    scaling_store: Mutex::new(crate::test_support::test_scaling_store()),
    scaling_runtime: Mutex::new(crate::scaling::ScalingRuntime::default()),
    scaling_calls: crate::scaling::call_semaphore(),
    org_store: Mutex::new(test_org_store()),
    webauthn: None,
    webauthn_ceremonies: Mutex::new(crate::webauthn::WebauthnCeremonies::default()),
    oidc: None,
    org_oidc: Mutex::new(HashMap::new()),
    oidc_states: Mutex::new(HashMap::new()),
    sso_runtimes: Mutex::new(HashMap::new()),
    sso_states: Mutex::new(HashMap::new()),
    tcp_streams: Mutex::new(HashMap::new()),
    udp_streams: Mutex::new(HashMap::new()),
    response_cache: Mutex::new(crate::cache::ResponseCache::default()),
    cache_inflight: std::sync::Mutex::new(HashMap::new()),
    activity: Mutex::new(crate::state::Activity::default()),
    access_log: None,
    duration_histogram: DurationHistogram::default(),
    limit_counters: Default::default(),
  }
}

/// A full [`AppState`] with the default [`test_config`].
pub(crate) fn test_state() -> AppState {
  test_state_with(test_config())
}

/// A mock tunnel client handle (master perms, admin enabled, healthy).
pub(crate) fn mock_client(hostname_bind: Option<&str>, path_bind: Option<&str>) -> ClientHandle {
  let (tx, _rx) = mpsc::channel::<Message>(1);
  ClientHandle {
    declared_name: None,
    drain_secs: None,
    tx,
    disconnect: Arc::new(tokio::sync::Notify::new()),
    frame_codec: Default::default(),
    connected_at: Instant::now(),
    client_ip: "127.0.0.1".to_string(),
    declared_client_id: None,
    // An established client has sent its first heartbeat: a mock with no
    // binds represents one that declared "serve any host", not one still in
    // the connect-to-first-Ping window (`awaiting_declaration`).
    last_ping_at: Some(Instant::now()),
    perms: ClientPerms::master(),
    draining: false,
    client_version: None,
    client_protocol: None,
    cpu_percent: None,
    rss_bytes: None,
    rtt_ms: None,
    jitter_ms: None,
    reconnects: None,
    reported_instance_id: None,
    instance_group: None,
    subscriptions: Vec::new(),
    services: vec![crate::state::ServiceState {
      server_side_target: None,
      server_side_refused: None,
      policy_conflict: None,
      // A mock that names no hostname stands for a client serving every
      // hostname, which since 0.13.0 has to be said: `hostname: "*"`.
      catch_all: hostname_bind.is_none(),
      serves_http: false,
      route_noticed: false,
      metrics_labels: Vec::new(),
      service_custom_name: None,
      request_count: Arc::new(AtomicU64::new(0)),
      declared_path: path_bind.map(|s| s.to_string()),
      assigned_path: None,
      declared_hostname: hostname_bind.map(|s| s.to_string()),
      declared_hostnames: Vec::new(),
      assigned_hostnames: Vec::new(),
      random_hostname: None,
      capture: true,
      connections: None,
      connections_min: None,
      connections_max: None,
      config_notes: Vec::new(),
      max_concurrent: None,
      max_concurrent_ceiling: None,
      inflight_limiter: None,
      admin_enabled: true,
      tcp_enabled: false,
      backend_healthy: true,
      backend_probed: true,
      priority: 0,
      bandwidth_bps: Arc::new(AtomicU64::new(0)),
      service_name: None,
      public: false,
      public_denied_warned: false,
      visitor_auth: None,
      visitor_auth_policy: None,
      visitor_auth_denied_warned: false,
      ungated_warned: false,
      allowed_ips: Vec::new(),
      allowed_ips_invalid_warned: false,
      scaling_invalid_warned: false,
      tunnels: Vec::new(),
      cache: false,
      cache_policy: None,
      cache_ignored_warned: false,
      persistent_cache_ignored_warned: false,
      notices_sent: Default::default(),
      resilience: false,
      max_request_body: None,
      response_timeout: None,
      webhook_inbox: false,
      denied: None,
      recent_failures: VecDeque::new(),
      ejected_until: None,
    }],
  }
}

/// Seeds a dashboard session with the given role/username/org and returns the
/// raw session token (set it as `aperio_session=<token>` in the Cookie header).
pub(crate) async fn seed_session(
  state: &AppState,
  role: Role,
  username: Option<&str>,
  org: Option<String>,
) -> String {
  let token = uuid::Uuid::new_v4().to_string();
  let now = crate::store::sessions::now_secs();
  state.sessions.lock().await.insert(
    &token,
    SessionInfo {
      plane: crate::store::sessions::Plane::Admin,
      expires_at: now + 86400,
      created_at: now,
      ip: Some("127.0.0.1".to_string()),
      user_agent: None,
      scope_host: None,
      username: username.map(|u| u.to_string()),
      role,
      selected_org: org,
      bound_org: None,
      login_host: None,
      sso_issuer: None,
    },
  );
  token
}

/// A Cookie header carrying the given session token.
pub(crate) fn cookie_headers(token: &str) -> HeaderMap {
  let mut h = HeaderMap::new();
  h.insert(
    "cookie",
    HeaderValue::from_str(&format!("aperio_session={token}")).unwrap(),
  );
  h
}

/// Seeds a master-admin session (built-in admin, no named user, master org)
/// and returns its Cookie header.
pub(crate) async fn admin_headers(state: &AppState) -> HeaderMap {
  let token = seed_session(state, Role::Admin, None, None).await;
  // Under the name this configuration issues: with `secure_cookies` on, only
  // the `__Host-` cookie is read, and a plain one is not the caller's own.
  let name = crate::auth::session_cookie_name(state.config().secure_cookies);
  let mut h = HeaderMap::new();
  h.insert(
    "cookie",
    HeaderValue::from_str(&format!("{name}={token}")).unwrap(),
  );
  h
}

/// A header map carrying the master bearer token (`test`).
pub(crate) fn master_token_headers() -> HeaderMap {
  let mut h = HeaderMap::new();
  h.insert("authorization", HeaderValue::from_static("Bearer test"));
  h
}

/// A localhost `ConnectInfo` peer address for handlers that require one.
pub(crate) fn test_peer() -> std::net::SocketAddr {
  std::net::SocketAddr::from(([127, 0, 0, 1], 40000))
}

/// Decodes a JSON response body into a `serde_json::Value`.
pub(crate) async fn json_body(resp: axum::response::Response) -> serde_json::Value {
  let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
    .await
    .unwrap();
  serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
}

/// A no-op tunnel response for handlers that need a [`TunnelResponse`].
pub(crate) fn ok_tunnel_response() -> TunnelResponse {
  TunnelResponse {
    status: 200,
    headers: Vec::new(),
    body: None,
    body_raw: None,
    trailers: None,
    stream_rx: None,
    timings: None,
  }
}

/// Reads a frame the server sent a client as the message it carries.
///
/// Relay payloads and buffered request bodies travel as tagged binary frames,
/// so a test that inspects what reached a client reads both shapes through
/// here: a binary frame comes back as the JSON variant it stands for, with
/// its bytes base64-encoded, so assertions stay about the message.
pub(crate) fn sent_message(msg: &Message) -> Option<crate::protocol::TunnelMessage> {
  use crate::protocol::{
    FRAME_REQUEST_FULL, FRAME_REQUEST_FULL_ZLIB, FRAME_TCP_DATA, FRAME_UDP_DATAGRAM,
    FRAME_WS_DATA_BIN, TunnelMessage, decode_binary_frame, inflate_payload, split_full_response,
  };
  use base64::prelude::*;
  match msg {
    Message::Text(text) => serde_json::from_str(text).ok(),
    Message::Binary(bytes) => {
      let (tag, id, payload) = decode_binary_frame(bytes)?;
      let (stream_id, data) = (id.to_string(), BASE64_STANDARD.encode(payload));
      match tag {
        FRAME_TCP_DATA => Some(TunnelMessage::TcpData { stream_id, data }),
        FRAME_UDP_DATAGRAM => Some(TunnelMessage::UdpDatagram { stream_id, data }),
        FRAME_WS_DATA_BIN => Some(TunnelMessage::WsData {
          stream_id,
          data,
          is_text: false,
        }),
        FRAME_REQUEST_FULL | FRAME_REQUEST_FULL_ZLIB => {
          let inflated;
          let payload = if tag == FRAME_REQUEST_FULL_ZLIB {
            inflated = inflate_payload(payload, 64 << 20)?;
            &inflated[..]
          } else {
            payload
          };
          let (json, body) = split_full_response(payload)?;
          match serde_json::from_str(json).ok()? {
            TunnelMessage::Request {
              service,
              id,
              method,
              uri,
              headers,
              ..
            } => Some(TunnelMessage::Request {
              service,
              id,
              method,
              uri,
              headers,
              body: Some(BASE64_STANDARD.encode(body)),
            }),
            other => Some(other),
          }
        }
        _ => None,
      }
    }
    _ => None,
  }
}

/// The gate a single `user:password` compiles to, the shape most proxy tests
/// put in front of a route.
pub(crate) fn basic_gate(credential: &str) -> crate::visitor_auth::Policy {
  crate::visitor_auth::Policy::compile(&aperio_config::AuthSetting::Credentials(
    credential.to_string(),
  ))
}

/// A `sites` list written as yaml, compiled. A refusal panics: a test's
/// sites are meant to be valid.
pub(crate) fn sites(yaml: &str) -> crate::sites::Sites {
  let raw: Vec<aperio_config::Site> =
    serde_yaml::from_str(yaml).unwrap_or_else(|e| panic!("sites: {e}"));
  crate::sites::Sites::compile(&raw).unwrap_or_else(|e| panic!("sites: {e}"))
}

/// Loads the official `maintenance` module into `state` if it is not
/// running yet; `false` when its library is skipped on purpose.
/// Loads the real `analytics` module into `state`; `false` when its library
/// is skipped on purpose.
pub(crate) fn ensure_analytics_module(state: &AppState) -> bool {
  if state.modules.has_dynamic_module("analytics") {
    return true;
  }
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_analytics") else {
    return false;
  };
  state
    .modules
    .load_dynamic_file(&path, true)
    .expect("load analytics");
  true
}

/// Loads the real `webhooks` module into `state`; `false` when its library is
/// skipped on purpose.
pub(crate) fn ensure_webhooks_module(state: &AppState) -> bool {
  if state.modules.has_dynamic_module("webhooks") {
    return true;
  }
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_webhooks") else {
    return false;
  };
  state
    .modules
    .load_dynamic_file(&path, true)
    .expect("load webhooks");
  true
}

/// Loads the real `auth-jwt` module into `state`; `false` when its library
/// is skipped on purpose.
pub(crate) fn ensure_auth_jwt_module(state: &AppState) -> bool {
  if state.modules.has_dynamic_module("auth-jwt") {
    return true;
  }
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_auth_jwt") else {
    return false;
  };
  state
    .modules
    .load_dynamic_file(&path, true)
    .expect("load auth-jwt");
  true
}

/// Loads the real `auth-forward` module into `state`; `false` when its
/// library is skipped on purpose.
pub(crate) fn ensure_auth_forward_module(state: &AppState) -> bool {
  if state.modules.has_dynamic_module("auth-forward") {
    return true;
  }
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_auth_forward") else {
    return false;
  };
  state
    .modules
    .load_dynamic_file(&path, true)
    .expect("load auth-forward");
  true
}

pub(crate) fn ensure_maintenance_module(state: &AppState) -> bool {
  if state.modules.has_dynamic_module("maintenance") {
    return true;
  }
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_maintenance") else {
    return false;
  };
  state
    .modules
    .load_dynamic_file(&path, true)
    .expect("load maintenance");
  true
}

/// Puts `pattern` into maintenance through the `maintenance` module, loading
/// it first; `false` when its library is skipped on purpose. `flag` may set
/// `org`, `reason`, `until`, `actor`.
pub(crate) fn put_in_maintenance(
  state: &AppState,
  pattern: &str,
  mut flag: serde_json::Value,
) -> bool {
  if !ensure_maintenance_module(state) {
    return false;
  }
  flag["pattern"] = serde_json::Value::String(pattern.to_string());
  state
    .modules
    .query("maintenance", "maintenance.put", &flag)
    .is_some()
}
