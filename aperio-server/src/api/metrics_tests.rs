//! The metrics endpoint's own contract: which families it renders, that the token
//! is required and accepted in both spellings, and that every list-shaped answer is
//! an array and stays inside the caller's organization.

use super::*;

use crate::settings::{FailoverMode, LbStrategy, ServerConfig};
use crate::state::{
  ClientHandle, ClientPerms, ConnectionState, DurationHistogram, EndpointStats, RequestTimeline,
  RouteTrends, ServerStats, StageStats,
};
use axum::extract::ws::Message;
use axum::http::{HeaderMap, HeaderValue};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, mpsc, watch};

fn test_config(metrics_token: Option<String>) -> ServerConfig {
  ServerConfig {
    dashboard_hostname: None,
    fenced_login: false,
    server_side_targets: Vec::new(),
    token: "test".to_string(),
    gateway_timeout: Duration::from_secs(1),
    gateway_response_timeout: Duration::from_secs(1),
    max_body_size: 1024,
    max_tunnels: 1,
    max_connections_per_service: 16,
    inspector: true,
    access_events: true,
    ip_limit_max: 100.0,
    ip_limit_refill: 1.0,
    visitor_auth: crate::visitor_auth::Policy::default(),
    trust_proxy: false,
    real_ip_header: None,
    trusted_proxies: Vec::new(),
    admin_allowed_ips: Vec::new(),
    secure_cookies: false,
    tls: None,
    default_access: crate::settings::DefaultAccess::Allow,
    metrics_token,
    scaling_enabled: false,
    scaling_allow_http: false,
    scaling_allow_private: false,
    scaling_record_ttl: Duration::from_secs(3600),
    edge_token: None,
    edge_service_url: None,
    edge_entrypoints: Vec::new(),
    edge_cert_resolver: None,
    edge_include_offline: false,
    random_subdomain_suffix: None,
    client_down_threshold: Duration::from_secs(3600),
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
    alert_rules: Default::default(),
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
    cache_persistent_dir: tmp_dir("cache"),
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

fn tmp_dir(kind: &str) -> String {
  // Under the run's own root, like the shared fixtures: this builds a whole
  // state's worth of stores per call, which is a dozen directories a time.
  let dir = crate::test_support::test_temp_root().join(format!(
    "metrics-{}-{}",
    kind,
    uuid::Uuid::new_v4()
  ));
  let _ = std::fs::create_dir_all(&dir);
  dir.to_string_lossy().into_owned()
}

fn build_state(config: ServerConfig) -> Arc<AppState> {
  let (client_connected_tx, _) = watch::channel(false);
  Arc::new(AppState {
    exposes: Mutex::new(crate::expose_manager::ExposeManager::load(&tmp_dir(
      "exposes",
    ))),
    clients: tokio::sync::RwLock::new(HashMap::new()),
    consumers: tokio::sync::Mutex::new(Default::default()),
    stream_counts: Arc::new(std::sync::Mutex::new(HashMap::new())),
    telemetry_tx: tokio::sync::mpsc::channel(1).0,
    pending_messages: Mutex::new(HashMap::new()),
    jwks_cache: Mutex::new(HashMap::new()),
    forward_auth_cache: Mutex::new(HashMap::new()),
    message_metrics: Default::default(),
    client_connected: client_connected_tx,
    connection_state: Mutex::new(ConnectionState {
      connected: false,
      last_disconnect: None,
    }),
    server_start_time: Instant::now(),
    pending_requests: Mutex::new(HashMap::new()),
    stats: Mutex::new(ServerStats {
      total_requests: 7,
      successful_requests: 5,
      failed_requests: 2,
      total_bytes_transferred: 4242,
    }),
    recent_logs: Mutex::new(VecDeque::new()),
    traffic_tx: tokio::sync::broadcast::channel(16).0,
    events_tx: tokio::sync::broadcast::channel(16).0,
    changes_tx: tokio::sync::broadcast::channel(64).0,
    config_store: std::sync::RwLock::new(Arc::new(config.clone())),
    settings_store: Mutex::new(crate::store::settings::SettingsStore::load(&tmp_dir(
      "settings",
    ))),
    started_with: Arc::new(aperio_config::server_settings::ServerSettings::default()),
    data_dir: tmp_dir("data"),
    modules: crate::modules::ModuleHost::new(&Default::default(), &tmp_dir("modules"), &[]),
    dashboard_enabled: true,
    panel_hostnames: std::sync::RwLock::new(Vec::new()),
    shutdown: watch::channel(false).0,
    active_proxied_requests: Arc::new(AtomicUsize::new(0)),
    active_ws_connections: Arc::new(AtomicUsize::new(0)),
    path_rr: Mutex::new(HashMap::new()),
    sessions: Mutex::new(crate::store::sessions::SessionStore::load(&tmp_dir(
      "sessions",
    ))),
    rate_limiter: Mutex::new(HashMap::new()),
    login_lockout: Mutex::new(crate::auth::LockoutTracker::new(5, Duration::from_secs(60))),
    token_rate: Mutex::new(HashMap::new()),
    token_daily_bytes: Mutex::new(HashMap::new()),
    token_seen_ips: Mutex::new(HashMap::new()),
    route_rate: Mutex::new(HashMap::new()),
    active_tunnel_count: AtomicUsize::new(0),
    ws_streams: Mutex::new(HashMap::new()),
    pending_upgrades: Mutex::new(HashMap::new()),
    pending_auth_asks: Mutex::new(HashMap::new()),
    token_store: Mutex::new(crate::store::tokens::TokenStore::load(&tmp_dir("tokens"))),
    admin_key_store: Mutex::new(crate::store::admin_keys::AdminKeyStore::load(&tmp_dir(
      "adminkeys",
    ))),
    inbox_store: Mutex::new(crate::store::inbox::InboxStore::load(&tmp_dir("inbox"))),
    users: Mutex::new(crate::store::users::UserStore::load(&tmp_dir("users"))),
    response_streams: Mutex::new(HashMap::new()),
    captured_requests: Mutex::new(VecDeque::new()),
    audit: Mutex::new(crate::store::audit::AuditLog::load(
      &tmp_dir("audit"),
      10 * 1024 * 1024,
      3,
    )),
    persistent_stats: Mutex::new(crate::store::stats::StatsStore::load(&tmp_dir("stats"))),
    webhook_deliveries: Arc::new(Mutex::new(crate::store::webhooks::DeliveryLog::load(
      &tmp_dir("deliveries"),
    ))),
    scaling_store: Mutex::new(crate::store::scaling::ScalingStore::load(&tmp_dir(
      "scaling",
    ))),
    scaling_runtime: Mutex::new(crate::scaling::ScalingRuntime::default()),
    scaling_calls: crate::scaling::call_semaphore(),
    webhook_store: Mutex::new(crate::store::webhooks::WebhookStore::load(&tmp_dir(
      "hooks",
    ))),
    org_store: Mutex::new(crate::store::orgs::OrgStore::load(&tmp_dir("orgs"))),
    uptime: Mutex::new(crate::store::uptime::UptimeStore::load(&tmp_dir("uptime"))),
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
    cache_inflight: std::sync::Mutex::new(std::collections::HashMap::new()),
    stage_stats: Mutex::new(StageStats::default()),
    endpoint_stats: Mutex::new(EndpointStats::default()),
    route_trends: Mutex::new(RouteTrends::default()),
    activity: Mutex::new(crate::state::Activity::default()),
    maintenance: Mutex::new(std::collections::HashMap::new()),
    access_log: None,
    duration_histogram: DurationHistogram::default(),
    limit_counters: Default::default(),
  })
}

fn mock_client() -> ClientHandle {
  let (tx, _rx) = mpsc::channel::<Message>(1);
  ClientHandle {
    declared_name: None,
    drain_secs: None,
    tx,
    disconnect: Arc::new(tokio::sync::Notify::new()),
    connected_at: Instant::now(),
    client_ip: "127.0.0.1".to_string(),
    declared_client_id: None,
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
      server_side_refused: None,
      policy_conflict: None,
      catch_all: false,
      serves_http: false,
      route_noticed: false,
      server_side_target: None,
      metrics_labels: Vec::new(),
      service_custom_name: None,
      request_count: Arc::new(AtomicU64::new(3)),
      declared_path: None,
      assigned_path: None,
      declared_hostname: None,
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

/// A timeline with only server-measured stages (queue + serve populated),
/// enough to register a route in the stage/endpoint windows.
fn timeline(dispatched_us: u64, total_us: u64) -> RequestTimeline {
  RequestTimeline::assemble(dispatched_us, total_us, total_us + 500, None)
}

async fn body_string(resp: Response) -> String {
  let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
    .await
    .unwrap();
  String::from_utf8(bytes.to_vec()).unwrap()
}

async fn body_json(resp: Response) -> serde_json::Value {
  serde_json::from_str(&body_string(resp).await).unwrap()
}

// ---- metrics_handler --------------------------------------------------------

#[tokio::test]
async fn metrics_no_token_renders_all_families() {
  let state = build_state(test_config(None));
  // A connected client makes the per-client loop emit a labelled line.
  state
    .clients
    .write()
    .await
    .insert("client-1".to_string(), mock_client());
  // Seed per-token / per-hostname persistent counters with a label that
  // exercises every escape branch (backslash, quote, newline).
  {
    let mut ps = state.persistent_stats.lock().await;
    ps.record_request_labeled(
      true,
      100,
      200,
      5,
      Some("a\"b\\c\nd"),
      Some("host\"x\\y\nz"),
      None,
    );
    ps.record_request_labeled(
      false,
      10,
      20,
      3,
      Some("a\"b\\c\nd"),
      Some("host\"x\\y\nz"),
      None,
    );
  }

  let resp = metrics_handler(
    State(state.clone()),
    axum::extract::Query(HashMap::new()),
    HeaderMap::new(),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = body_string(resp).await;

  // Core counter/gauge families.
  assert!(body.contains("aperio_requests_total 7"));
  assert!(body.contains("aperio_requests_success_total 5"));
  assert!(body.contains("aperio_requests_failed_total 2"));
  assert!(body.contains("aperio_bytes_transferred_total 4242"));
  assert!(body.contains("aperio_connected_clients 1"));
  assert!(body.contains("aperio_pending_requests 0"));
  assert!(body.contains("aperio_ws_streams_active 0"));
  assert!(body.contains("aperio_uptime_seconds"));
  assert!(body.contains("aperio_cache_entries{tier=\"memory\"}"));
  assert!(body.contains("aperio_cache_entries{tier=\"persistent\"}"));
  assert!(body.contains("aperio_cache_bytes{tier=\"memory\"}"));
  assert!(body.contains("aperio_cache_hits_total{tier=\"memory\"}"));
  assert!(body.contains("aperio_cache_revalidated_total{tier=\"persistent\"}"));
  // Per-client counter line.
  assert!(body.contains("aperio_client_requests_total{client_id=\"client-1\"} 3"));
  // Labelled families are present (render_labeled non-empty branch).
  assert!(body.contains("aperio_token_requests_total"));
  assert!(body.contains("aperio_hostname_requests_total"));
  // Escaping: the label value contains escaped backslash, quote and newline.
  assert!(body.contains("a\\\"b\\\\c\\nd"));
  assert!(body.contains("host\\\"x\\\\y\\nz"));
}

#[tokio::test]
async fn metrics_token_required_rejects_missing() {
  let state = build_state(test_config(Some("m".to_string())));
  let resp = metrics_handler(
    State(state),
    axum::extract::Query(HashMap::new()),
    HeaderMap::new(),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn metrics_token_via_bearer_header() {
  let state = build_state(test_config(Some("m".to_string())));
  let mut headers = HeaderMap::new();
  headers.insert("authorization", HeaderValue::from_static("Bearer m"));
  let resp = metrics_handler(State(state), axum::extract::Query(HashMap::new()), headers).await;
  assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn metrics_token_via_query_param() {
  let state = build_state(test_config(Some("m".to_string())));
  let mut query = HashMap::new();
  query.insert("token".to_string(), "m".to_string());
  let resp = metrics_handler(State(state), axum::extract::Query(query), HeaderMap::new()).await;
  assert_eq!(resp.status(), StatusCode::OK);
}

// ---- stage_stats_handler ----------------------------------------------------

#[tokio::test]
async fn stage_stats_empty_is_array() {
  let state = build_state(test_config(None));
  let Json(rows) = stage_stats_handler(State(state), HeaderMap::new()).await;
  assert!(rows.is_empty());
}

#[tokio::test]
async fn stage_stats_filters_by_org() {
  let state = build_state(test_config(None));
  {
    let mut s = state.stage_stats.lock().await;
    s.record(Some("mine.example.com"), None, &timeline(100, 5000));
    // A route for a different org must not appear for the org-None caller.
    s.record(
      Some("other.example.com"),
      Some("org-b"),
      &timeline(200, 8000),
    );
  }
  let Json(rows) = stage_stats_handler(State(state), HeaderMap::new()).await;
  assert_eq!(rows.len(), 1);
  assert_eq!(rows[0]["host"], "mine.example.com");
  // Each route carries the seven stage rows.
  assert_eq!(rows[0]["stages"].as_array().unwrap().len(), 7);
}

// ---- slow_endpoints_handler -------------------------------------------------

#[tokio::test]
async fn slow_endpoints_empty_is_array() {
  let state = build_state(test_config(None));
  let Json(rows) = slow_endpoints_handler(State(state), HeaderMap::new()).await;
  assert!(rows.is_empty());
}

#[tokio::test]
async fn slow_endpoints_filters_by_org_and_min_samples() {
  let state = build_state(test_config(None));
  {
    let mut e = state.endpoint_stats.lock().await;
    // Enough samples (>= ENDPOINT_MIN_SAMPLES) to be reported for org None.
    for i in 0..crate::state::ENDPOINT_MIN_SAMPLES {
      e.record(Some("mine.example.com"), "/api", 200, 10 + i as u64, None);
    }
    // One 5xx to bump the error count.
    e.record(Some("mine.example.com"), "/api", 500, 999, None);
    // A different org's endpoint (also enough samples) must be excluded.
    for _ in 0..crate::state::ENDPOINT_MIN_SAMPLES {
      e.record(Some("other.example.com"), "/x", 200, 5, Some("org-b"));
    }
    // Too few samples for org None: excluded despite matching org.
    e.record(Some("sparse.example.com"), "/y", 200, 1, None);
  }
  let Json(rows) = slow_endpoints_handler(State(state), HeaderMap::new()).await;
  assert_eq!(rows.len(), 1);
  assert_eq!(rows[0]["host"], "mine.example.com");
  assert_eq!(rows[0]["path"], "/api");
  assert_eq!(rows[0]["errors"].as_u64().unwrap(), 1);
}

// ---- route_trends_handler ---------------------------------------------------

#[tokio::test]
async fn route_trends_empty_is_array() {
  let state = build_state(test_config(None));
  let Json(rows) = route_trends_handler(State(state), HeaderMap::new()).await;
  assert!(rows.is_empty());
}

#[tokio::test]
async fn route_trends_filters_by_org() {
  let state = build_state(test_config(None));
  let now = crate::store::tokens::now_secs();
  {
    let mut t = state.route_trends.lock().await;
    t.record(Some("mine.example.com"), 200, None, now);
    t.record(Some("mine.example.com"), 503, None, now);
    // Different org, excluded from the org-None view.
    t.record(Some("other.example.com"), 200, Some("org-b"), now);
  }
  let Json(rows) = route_trends_handler(State(state), HeaderMap::new()).await;
  assert_eq!(rows.len(), 1);
  assert_eq!(rows[0]["host"], "mine.example.com");
  assert_eq!(rows[0]["total"].as_u64().unwrap(), 2);
  // One 5xx of two requests → error_rate 0.5.
  assert_eq!(rows[0]["error_rate"].as_f64().unwrap(), 0.5);
}

// ---- bandwidth_handler ------------------------------------------------------

#[tokio::test]
async fn bandwidth_rejects_invalid_unit() {
  let state = build_state(test_config(None));
  let mut params = HashMap::new();
  params.insert("unit".to_string(), "hour".to_string());
  let resp = bandwidth_handler(State(state), HeaderMap::new(), axum::extract::Query(params)).await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn bandwidth_day_default_with_data() {
  let state = build_state(test_config(None));
  {
    let mut ps = state.persistent_stats.lock().await;
    ps.record_request_labeled(true, 111, 222, 4, Some("tok"), Some("h.example.com"), None);
  }
  let resp = bandwidth_handler(
    State(state),
    HeaderMap::new(),
    axum::extract::Query(HashMap::new()),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let json = body_json(resp).await;
  assert_eq!(json["unit"], "day");
  assert_eq!(json["periods"].as_array().unwrap().len(), 14);
  let by_token = json["by_token"].as_array().unwrap();
  assert_eq!(by_token.len(), 1);
  assert_eq!(by_token[0]["label"], "tok");
  // 111 + 222 accumulated across the day bucket.
  assert_eq!(by_token[0]["total_bytes"].as_u64().unwrap(), 333);
  let by_hostname = json["by_hostname"].as_array().unwrap();
  assert_eq!(by_hostname[0]["label"], "h.example.com");
}

#[tokio::test]
async fn bandwidth_month_with_count() {
  let state = build_state(test_config(None));
  {
    let mut ps = state.persistent_stats.lock().await;
    ps.record_request_labeled(true, 5, 5, 1, Some("tok"), Some("h.example.com"), None);
  }
  let mut params = HashMap::new();
  params.insert("unit".to_string(), "month".to_string());
  params.insert("count".to_string(), "3".to_string());
  let resp = bandwidth_handler(State(state), HeaderMap::new(), axum::extract::Query(params)).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let json = body_json(resp).await;
  assert_eq!(json["unit"], "month");
  assert_eq!(json["periods"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn metrics_report_the_messaging_counters() {
  let state = build_state(test_config(None));
  // A subscriber holding two connections for one process: the gauges count
  // the process once and its filters as many times as they exist.
  //
  // The receivers are kept alive deliberately: `mock_client` drops its own,
  // which closes the channel, and a delivery to a closed channel is counted
  // as dropped rather than delivered, which is correct, and not what this
  // test is about.
  let mut keep_alive = Vec::new();
  for (id, filters) in [
    ("conn-1", vec!["deploy/#".to_string()]),
    ("conn-2", vec!["deploy/#".to_string(), "ops/+".to_string()]),
  ] {
    let (tx, rx) = tokio::sync::mpsc::channel::<axum::extract::ws::Message>(8);
    keep_alive.push(rx);
    let mut handle = mock_client();
    handle.tx = tx;
    handle.instance_group = Some("one-process".to_string());
    handle.subscriptions = filters;
    state.clients.write().await.insert(id.to_string(), handle);
  }
  // A connection with no subscription must not count as a subscriber.
  state
    .clients
    .write()
    .await
    .insert("quiet".to_string(), mock_client());

  crate::tunnel::pubsub::publish(
    &state,
    None,
    "deploy/web",
    b"go",
    crate::tunnel::pubsub::Publisher::Server,
    1,
  )
  .await
  .unwrap();

  let resp = metrics_handler(
    State(state.clone()),
    axum::extract::Query(HashMap::new()),
    HeaderMap::new(),
  )
  .await;
  let body = body_string(resp).await;
  assert!(body.contains("aperio_messages_published_total 1"), "{body}");
  assert!(body.contains("aperio_messages_delivered_total 1"), "{body}");
  assert!(body.contains("aperio_messages_dropped_total 0"), "{body}");
  assert!(body.contains("aperio_message_subscribers 1"), "{body}");
  // Two connections of one process asking for `deploy/#` is one subscription,
  // not two: every connection sends the whole set, and counting the copies
  // would report a number nobody asked for.
  assert!(body.contains("aperio_message_subscriptions 2"), "{body}");
  // The QoS 1 delivery is held until it is acknowledged.
  assert!(body.contains("aperio_messages_awaiting_ack 1"), "{body}");
  // Every family carries its HELP and TYPE, or Prometheus rejects the scrape.
  assert!(
    body.contains("# TYPE aperio_messages_published_total counter"),
    "{body}"
  );
  assert!(
    body.contains("# TYPE aperio_message_subscribers gauge"),
    "{body}"
  );
}

#[tokio::test]
async fn a_dropped_delivery_is_counted_because_it_is_the_one_to_alert_on() {
  let state = build_state(test_config(None));
  // A subscriber whose channel is already full: the delivery cannot be
  // written and the client silently misses the message. The counter is how
  // an operator finds out.
  let (tx, _rx) = tokio::sync::mpsc::channel::<axum::extract::ws::Message>(1);
  tx.try_send(axum::extract::ws::Message::Text("occupied".into()))
    .unwrap();
  let mut stuck = mock_client();
  stuck.tx = tx;
  stuck.instance_group = Some("stuck".to_string());
  stuck.subscriptions = vec!["#".to_string()];
  state
    .clients
    .write()
    .await
    .insert("stuck".to_string(), stuck);

  crate::tunnel::pubsub::publish(
    &state,
    None,
    "deploy/web",
    b"go",
    crate::tunnel::pubsub::Publisher::Server,
    0,
  )
  .await
  .unwrap();

  let resp = metrics_handler(
    State(state.clone()),
    axum::extract::Query(HashMap::new()),
    HeaderMap::new(),
  )
  .await;
  let body = body_string(resp).await;
  assert!(body.contains("aperio_messages_dropped_total 1"), "{body}");
  assert!(body.contains("aperio_messages_delivered_total 0"), "{body}");
}

// ----- what the per-client counter is keyed by -----

/// Builds a connection of `process`, carrying one service called `service`
/// with `count` requests behind it.
fn conn_of(process: &str, service: Option<&str>, count: u64) -> ClientHandle {
  let mut c = mock_client();
  c.instance_group = Some(process.to_string());
  c.services[0].service_name = service.map(str::to_string);
  c.services[0].request_count = Arc::new(AtomicU64::new(count));
  c
}

async fn scrape(state: &Arc<AppState>) -> String {
  let resp = metrics_handler(
    State(state.clone()),
    axum::extract::Query(HashMap::new()),
    HeaderMap::new(),
  )
  .await;
  body_string(resp).await
}

/// The label carries the client's own id, not the server's connection id.
///
/// The label is called `client_id` and used to be neither: it was a UUID the
/// server minted per connection, so an operator who set `client_id` and
/// searched their metrics for it found nothing at all.
#[tokio::test]
async fn the_per_client_counter_is_labelled_with_the_clients_own_id() {
  let state = build_state(test_config(None));
  state
    .clients
    .write()
    .await
    .insert("conn-uuid-1".to_string(), conn_of("eu_server_1", None, 5));

  let body = scrape(&state).await;
  assert!(
    body.contains("aperio_client_requests_total{client_id=\"eu_server_1\"} 5"),
    "{body}"
  );
  assert!(
    !body.contains("conn-uuid-1"),
    "the connection id should not appear as a client id:\n{body}"
  );
}

/// The same process across a reconnect keeps one series.
///
/// This is the whole point. The connection id changes every time a client
/// comes back, so labelling by it ended one series and started another from
/// zero, which is not the counter reset `rate()` reads but a different series
/// entirely: "this client's rate over the last hour" could not be asked.
#[tokio::test]
async fn a_reconnect_continues_the_same_series() {
  let state = build_state(test_config(None));
  state
    .clients
    .write()
    .await
    .insert("conn-before".to_string(), conn_of("eu_server_1", None, 7));
  let before = scrape(&state).await;
  assert!(before.contains("aperio_client_requests_total{client_id=\"eu_server_1\"} 7"));

  // The client comes back: a new connection id, the same process.
  {
    let mut clients = state.clients.write().await;
    clients.remove("conn-before");
    clients.insert("conn-after".to_string(), conn_of("eu_server_1", None, 2));
  }
  let after = scrape(&state).await;
  assert!(
    after.contains("aperio_client_requests_total{client_id=\"eu_server_1\"} 2"),
    "the label must not have changed with the connection:\n{after}"
  );
}

/// A process with two services on two connections is two series, not a
/// duplicate.
///
/// Keying by the process is what makes this necessary: those two used to have
/// different connection ids and now share a label, and two samples with the
/// same label set in one scrape is a duplicate Prometheus rejects.
#[tokio::test]
async fn two_services_of_one_process_stay_two_series() {
  let state = build_state(test_config(None));
  {
    let mut clients = state.clients.write().await;
    clients.insert("c1".to_string(), conn_of("eu_server_1", Some("web"), 4));
    clients.insert("c2".to_string(), conn_of("eu_server_1", Some("api"), 6));
  }
  let body = scrape(&state).await;
  assert!(
    body.contains("client_id=\"eu_server_1\"") && body.contains("service=\"web\""),
    "{body}"
  );
  assert!(body.contains("service=\"api\""), "{body}");

  // No two `aperio_client_requests_total` lines share a label set.
  let mut label_sets: Vec<&str> = body
    .lines()
    .filter(|l| l.starts_with("aperio_client_requests_total{"))
    .map(|l| l.rsplit_once(' ').map(|(head, _)| head).unwrap_or(l))
    .collect();
  let total = label_sets.len();
  label_sets.sort_unstable();
  label_sets.dedup();
  assert_eq!(total, label_sets.len(), "duplicate label sets:\n{body}");
}

/// Two connections serving the same named service are summed.
///
/// Parallel connections are one service to the operator, and the old keying
/// reported them as two unrelated clients.
#[tokio::test]
async fn parallel_connections_of_one_service_sum() {
  let state = build_state(test_config(None));
  {
    let mut clients = state.clients.write().await;
    clients.insert("c1".to_string(), conn_of("eu_server_1", Some("web"), 4));
    clients.insert("c2".to_string(), conn_of("eu_server_1", Some("web"), 6));
  }
  let body = scrape(&state).await;
  assert!(
    body.contains("aperio_client_requests_total{client_id=\"eu_server_1\"} 10"),
    "the two connections of one service should be one series of 10:\n{body}"
  );
}

/// A client too old to announce its process keeps the connection id.
#[tokio::test]
async fn a_client_that_announces_no_process_keeps_the_connection_id() {
  let state = build_state(test_config(None));
  let mut c = mock_client();
  c.instance_group = None;
  c.services[0].request_count = Arc::new(AtomicU64::new(9));
  state
    .clients
    .write()
    .await
    .insert("legacy-conn".to_string(), c);

  let body = scrape(&state).await;
  assert!(
    body.contains("aperio_client_requests_total{client_id=\"legacy-conn\"} 9"),
    "{body}"
  );
}

/// The position a nameless service gets follows its connection id, not the
/// order a `HashMap` happened to hand it over in.
///
/// What this pins is the intent, and it is worth saying that it is not a
/// reproduction. Rust seeds a `HashMap` once per process, so two scrapes of
/// one server walk it identically and the unsorted version passes this too;
/// the order can only differ across a restart, where these counters reset
/// anyway. The sort costs nothing and makes the mapping from position to
/// service depend on the services rather than on an allocation order, which
/// is what a label ought to do. Without it, the assertion below is a coin
/// flip that happens to be weighted.
#[tokio::test]
async fn a_nameless_services_position_follows_its_connection_id() {
  let state = build_state(test_config(None));
  {
    let mut clients = state.clients.write().await;
    clients.insert("conn-a".to_string(), conn_of("eu_server_1", None, 4));
    clients.insert("conn-b".to_string(), conn_of("eu_server_1", None, 6));
  }
  let body = scrape(&state).await;
  let line = |service: &str| -> String {
    body
      .lines()
      .find(|l| l.starts_with("aperio_client_requests_total{") && l.contains(service))
      .unwrap_or_else(|| panic!("no line for {service} in:\n{body}"))
      .to_string()
  };
  assert!(
    line("service=\"service_0\"").ends_with(" 4"),
    "conn-a sorts first, so it is service_0:\n{body}"
  );
  assert!(
    line("service=\"service_1\"").ends_with(" 6"),
    "conn-b sorts second:\n{body}"
  );
}
