//! Turning a cached entry back into a visitor response: a fresh hit, a stale
//! one and what marks it as stale, and that a resilient entry still answers
//! when its client has gone and the posture is closed.

use super::super::proxy_tests::*;
use super::*;
use crate::test_support::*;
use std::sync::Arc;

// --- cache_hit_response ------------------------------------------------------

fn hit(
  status: u16,
  headers: Vec<(String, String)>,
  body: &[u8],
  stale: bool,
) -> crate::cache::CacheHit {
  crate::cache::CacheHit {
    status,
    headers,
    body: crate::cache::CacheBody::Memory(body.to_vec().into()),
    age_secs: 3,
    stale,
    tier: crate::cache::CacheTier::Memory,
    revalidated: false,
  }
}

#[test]
fn cache_hit_full_body() {
  let (status, bytes, resp) =
    cache_hit_response(hit(200, vec![], b"hello world", false), &HeaderMap::new());
  assert_eq!(status, 200);
  assert_eq!(bytes, 11);
  assert_eq!(resp.headers().get("x-aperio-cache").unwrap(), "hit");
  assert_eq!(resp.headers().get("accept-ranges").unwrap(), "bytes");
}

#[test]
fn cache_hit_stale_marker() {
  let (_, _, resp) = cache_hit_response(hit(200, vec![], b"body", true), &HeaderMap::new());
  assert_eq!(resp.headers().get("x-aperio-stale").unwrap(), "true");
}

#[test]
fn cache_hit_not_modified() {
  // A 304 keeps only cache-metadata headers; entity headers (content-type) are
  // dropped, and a stale content-length is never copied.
  let headers = vec![
    ("etag".to_string(), "\"v1\"".to_string()),
    ("cache-control".to_string(), "max-age=60".to_string()),
    ("content-type".to_string(), "text/plain".to_string()),
    ("content-length".to_string(), "4".to_string()),
  ];
  let mut req = HeaderMap::new();
  req.insert("if-none-match", HeaderValue::from_static("\"v1\""));
  let (status, bytes, resp) = cache_hit_response(hit(200, headers, b"body", false), &req);
  assert_eq!(status, 304);
  assert_eq!(bytes, 0);
  assert!(resp.headers().get("cache-control").is_some());
  assert!(resp.headers().get("content-type").is_none());
}

#[test]
fn cache_hit_skips_stale_content_length() {
  let headers = vec![
    ("content-length".to_string(), "999".to_string()),
    ("x-test".to_string(), "1".to_string()),
  ];
  let (status, _bytes, resp) =
    cache_hit_response(hit(200, headers, b"hello world", false), &HeaderMap::new());
  assert_eq!(status, 200);
  // The stale content-length is not copied verbatim; hyper derives the real one.
  assert_eq!(resp.headers().get("x-test").unwrap(), "1");
}

#[test]
fn cache_hit_range_partial() {
  let mut req = HeaderMap::new();
  req.insert("range", HeaderValue::from_static("bytes=0-4"));
  let (status, bytes, resp) = cache_hit_response(hit(200, vec![], b"hello world", false), &req);
  assert_eq!(status, 206);
  assert_eq!(bytes, 5);
  assert_eq!(resp.headers().get("content-range").unwrap(), "bytes 0-4/11");
}

#[test]
fn cache_hit_range_unsatisfiable() {
  let mut req = HeaderMap::new();
  req.insert("range", HeaderValue::from_static("bytes=100-200"));
  let (status, _bytes, resp) = cache_hit_response(hit(200, vec![], b"hello world", false), &req);
  assert_eq!(status, 416);
  assert_eq!(resp.headers().get("content-range").unwrap(), "bytes */11");
}

#[test]
fn cache_hit_if_range_mismatch_serves_full() {
  // An If-Range validator that no longer matches degrades to the full 200.
  let headers = vec![("etag".to_string(), "\"v2\"".to_string())];
  let mut req = HeaderMap::new();
  req.insert("range", HeaderValue::from_static("bytes=0-4"));
  req.insert("if-range", HeaderValue::from_static("\"stale\""));
  let (status, bytes, _resp) = cache_hit_response(hit(200, headers, b"hello world", false), &req);
  assert_eq!(status, 200);
  assert_eq!(bytes, 11);
}

// --- stale_cache_response ----------------------------------------------------

#[tokio::test]
async fn stale_cache_serves_resilient_entry() {
  let mut cfg = test_config();
  cfg.cache_enabled = true;
  cfg.cache_max_stale = 3600;
  let state = Arc::new(test_state_with(cfg));
  // A resilient entry that has already expired but is within the stale window.
  state.response_cache.lock().await.insert(
    crate::cache::cache_key(None, "/x"),
    200,
    vec![("content-type".to_string(), "text/plain".to_string())],
    b"stale-body".to_vec().into(),
    std::time::Duration::from_secs(0),
    64 * 1024 * 1024,
    true, // resilient
    std::time::Duration::from_secs(0),
    Vec::new(),
  );
  let resp = stale_cache_response(
    &state,
    "GET",
    "/x",
    &HeaderMap::new(),
    std::time::Instant::now(),
  )
  .await;
  let resp = resp.expect("resilient stale entry should serve");
  assert_eq!(resp.headers().get("x-aperio-cache").unwrap(), "hit");

  // A non-cacheable method never serves stale.
  assert!(
    stale_cache_response(
      &state,
      "POST",
      "/x",
      &HeaderMap::new(),
      std::time::Instant::now()
    )
    .await
    .is_none()
  );
}

// --- #119: a resilient entry under the closed posture ------------------------

/// A resilient cached answer survives its client under the closed posture.
///
/// This is the deterministic form of `planned_features.md` #119, which spent
/// six passes as an intermittent e2e failure because reproducing it needed the
/// request to arrive in exactly the state below and the suite only sometimes
/// arranged that. Driven directly it is not intermittent at all.
///
/// The state: `default_access: deny`, a route with a resilient entry in the
/// cache, and no client serving it. Nothing declares the route open, so the
/// visitor gate answers `Undeclared`, and that answer is a 504. Returning it
/// makes `resilience: true` do nothing in the one condition it exists for,
/// since a resilient entry is only ever consulted once the client is gone.
///
/// The entry is itself the declaration: `get_for_outage` hands back nothing
/// for a key whose client never asked for serve-stale, so admitting it here
/// cannot disclose a route the posture is meant to hide.
#[tokio::test]
async fn a_resilient_entry_outlives_its_client_under_the_closed_posture() {
  let mut cfg = crate::test_support::test_config();
  cfg.cache_enabled = true;
  cfg.cache_max_stale = 3600;
  cfg.default_access = crate::settings::DefaultAccess::Deny;
  let state = Arc::new(crate::test_support::test_state_with(cfg));

  // Stored as a client with `resilience: true` would have stored it, then
  // expired. No client is connected, which is the whole point.
  state.response_cache.lock().await.insert(
    crate::cache::cache_key(Some("resilient.example"), "/data"),
    200,
    vec![("content-type".to_string(), "text/plain".to_string())],
    axum::body::Bytes::from_static(b"cached body"),
    std::time::Duration::from_millis(1),
    64 * 1024 * 1024,
    true,
    std::time::Duration::ZERO,
    Vec::new(),
  );
  tokio::time::sleep(std::time::Duration::from_millis(20)).await;

  let mut req = get("/data");
  req.headers_mut().insert(
    "host",
    axum::http::HeaderValue::from_static("resilient.example"),
  );
  let resp = run(state.clone(), req).await;

  assert_eq!(
    resp.status(),
    axum::http::StatusCode::OK,
    "the stale entry answers instead of the posture's stealth 504"
  );
  assert_eq!(
    resp
      .headers()
      .get("x-aperio-stale")
      .map(|v| v.to_str().unwrap()),
    Some("true"),
    "and it says it is stale"
  );
}

/// The same request without a resilient entry still gets the posture's answer.
///
/// Without this the fix above would read as "the closed posture does not apply
/// to cacheable routes", which is not what it says. A key nothing stored, or
/// one stored by a client that never asked for serve-stale, stays hidden.
#[tokio::test]
async fn a_route_with_no_resilient_entry_still_gets_the_stealth_refusal() {
  let mut cfg = crate::test_support::test_config();
  cfg.cache_enabled = true;
  cfg.cache_max_stale = 3600;
  cfg.default_access = crate::settings::DefaultAccess::Deny;
  let state = Arc::new(crate::test_support::test_state_with(cfg));

  // Present, expired, and *not* resilient: the client never asked.
  state.response_cache.lock().await.insert(
    crate::cache::cache_key(Some("plain.example"), "/data"),
    200,
    vec![],
    axum::body::Bytes::from_static(b"cached body"),
    std::time::Duration::from_millis(1),
    64 * 1024 * 1024,
    false,
    std::time::Duration::ZERO,
    Vec::new(),
  );
  tokio::time::sleep(std::time::Duration::from_millis(20)).await;

  let mut req = get("/data");
  req.headers_mut().insert(
    "host",
    axum::http::HeaderValue::from_static("plain.example"),
  );
  let resp = run(state, req).await;
  assert_eq!(resp.status(), axum::http::StatusCode::GATEWAY_TIMEOUT);
}

/// A failure is charged to the service that failed, across a reorder.
///
/// The dispatch captures which service it chose, the timeout fires up to
/// thirty seconds later, and any heartbeat in between can rebuild the
/// connection's service list: `match_declarations` is built to survive a
/// client reordering its `services:` block, so indexes move. Charging by
/// index then ejects a healthy neighbour and leaves the failing service
/// serving, which is the worst of both and reports nothing.
#[tokio::test]
async fn an_ejection_follows_the_service_it_belongs_to_not_its_old_index() {
  let mut cfg = crate::test_support::test_config();
  cfg.outlier_ejection = true;
  cfg.outlier_max_failures = 1;
  cfg.outlier_window = std::time::Duration::from_secs(60);
  cfg.outlier_eject = std::time::Duration::from_secs(60);
  let state = Arc::new(crate::test_support::test_state_with(cfg));

  {
    let mut handle = crate::test_support::mock_client(None, None);
    handle.sole_mut().service_name = Some("api".to_string());
    let mut web = crate::state::ServiceState::newly_declared(Default::default());
    web.service_name = Some("web".to_string());
    handle.services.push(web);
    state.clients.write().await.insert("c1".to_string(), handle);
  }

  // The dispatch chose "web", which was index 1. A heartbeat then reordered
  // the list, exactly as a client editing its config produces.
  {
    let mut clients = state.clients.write().await;
    clients.get_mut("c1").unwrap().services.reverse();
  }

  record_outlier_failure(&state, "c1", Some("web")).await;

  let now = Instant::now();
  let clients = state.clients.read().await;
  let handle = clients.get("c1").unwrap();
  let web = handle
    .services
    .iter()
    .find(|s| s.service_name.as_deref() == Some("web"))
    .unwrap();
  let api = handle
    .services
    .iter()
    .find(|s| s.service_name.as_deref() == Some("api"))
    .unwrap();
  assert!(
    web.is_ejected(now),
    "the service that failed is the one ejected"
  );
  assert!(!api.is_ejected(now), "and its neighbour is left serving");
}

fn temp_disk_cache_dir(label: &str) -> std::path::PathBuf {
  let dir = std::env::temp_dir().join(format!(
    "aperio-proxy-cache-{label}-{}",
    uuid::Uuid::new_v4()
  ));
  let _ = std::fs::create_dir_all(&dir);
  dir
}

#[tokio::test]
async fn streamed_large_response_tees_to_persistent_disk_and_serves_range_and_head() {
  use http_body_util::BodyExt;

  let dir = temp_disk_cache_dir("stream-tee");
  let mut cfg = test_config();
  cfg.cache_enabled = true;
  cfg.cache_persistent_enabled = true;
  cfg.cache_persistent_dir = dir.to_string_lossy().to_string();
  let state = Arc::new(test_state_with(cfg));
  state
    .response_cache
    .lock()
    .await
    .ensure_disk(dir.clone())
    .unwrap();

  // Stream 128 KiB (well above the 32 KiB tunnel streaming threshold) in 16 KiB chunks.
  let full_payload: Vec<u8> = (0..(128 * 1024)).map(|i| (i % 251) as u8).collect();
  let (tx, rx) = tokio::sync::mpsc::channel(8);
  let payload_clone = full_payload.clone();
  tokio::spawn(async move {
    for chunk in payload_clone.chunks(16 * 1024) {
      let _ = tx
        .send(Ok(BodyFrame::Data(axum::body::Bytes::copy_from_slice(
          chunk,
        ))))
        .await;
    }
  });

  let cache_key = crate::cache::cache_key(Some("blobs.example.com"), "/big.bin");
  let ctx = ResolvedRequestCache {
    cache_key: cache_key.clone(),
    host: Some("blobs.example.com".to_string()),
    uri_str: "/big.bin".to_string(),
    head_only: false,
    storage: CacheStorage::Persistent,
    offline: true,
    revalidate: true,
    ignore_cookies: false,
    ttl: None,
    vary: None,
    range: None,
    revalidation: None,
    visitor_headers: HeaderMap::new(),
  };
  let resp_headers = vec![
    (
      "content-type".to_string(),
      "application/octet-stream".to_string(),
    ),
    (
      "cache-control".to_string(),
      "public, max-age=300".to_string(),
    ),
    ("etag".to_string(), "\"origin-blob-v1\"".to_string()),
  ];

  let body =
    wrap_stream_with_cache_tee(state.clone(), Some(ctx), 200, &resp_headers, rx, None, None).await;
  let collected = body.collect().await.unwrap().to_bytes();
  assert_eq!(collected.as_ref(), full_payload.as_slice());

  // The streamed response is now stored in the persistent disk tier.
  let lookup = state.response_cache.lock().await.lookup_tiered(
    &cache_key,
    CacheStorage::Persistent,
    Duration::from_secs(3600),
    Duration::from_secs(3600),
    true,
  );
  let crate::cache::TieredLookup::Fresh(hit) = lookup else {
    panic!("expected Fresh persistent disk hit after streaming tee");
  };
  assert_eq!(hit.tier, CacheTier::Persistent);

  // Range request served straight from the disk lease.
  let mut range_req = HeaderMap::new();
  range_req.insert("range", HeaderValue::from_static("bytes=1000-1999"));
  let (status, len, resp) = cache_hit_response_with(hit, &range_req, false, None);
  assert_eq!(status, 206);
  assert_eq!(len, 1000);
  assert_eq!(resp.headers().get("x-aperio-cache").unwrap(), "hit");
  assert_eq!(
    resp.headers().get("x-aperio-cache-tier").unwrap(),
    "persistent"
  );
  assert_eq!(
    resp.headers().get("content-range").unwrap(),
    "bytes 1000-1999/131072"
  );
  assert_eq!(resp.headers().get("content-length").unwrap(), "1000");
  let partial_bytes = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(partial_bytes.as_ref(), &full_payload[1000..2000]);

  // HEAD request served from the cached disk entry with exact Content-Length and empty body.
  let crate::cache::TieredLookup::Fresh(hit2) = state.response_cache.lock().await.lookup_tiered(
    &cache_key,
    CacheStorage::Persistent,
    Duration::from_secs(3600),
    Duration::from_secs(3600),
    true,
  ) else {
    panic!("expected second Fresh hit");
  };
  let (head_status, head_bytes, head_resp) =
    cache_hit_response_with(hit2, &HeaderMap::new(), true, None);
  assert_eq!(head_status, 200);
  assert_eq!(head_bytes, 0);
  assert_eq!(head_resp.headers().get("content-length").unwrap(), "131072");
  let head_body = head_resp.into_body().collect().await.unwrap().to_bytes();
  assert!(head_body.is_empty());

  let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn conditional_304_revalidation_refreshes_disk_entry_in_place() {
  use http_body_util::BodyExt;

  let dir = temp_disk_cache_dir("reval-304");
  let mut cfg = test_config();
  cfg.cache_enabled = true;
  cfg.cache_persistent_enabled = true;
  cfg.cache_persistent_dir = dir.to_string_lossy().to_string();
  let state = Arc::new(test_state_with(cfg));
  state
    .response_cache
    .lock()
    .await
    .ensure_disk(dir.clone())
    .unwrap();

  let cache_key = crate::cache::cache_key(Some("blobs.example.com"), "/dataset.tar");
  let ctx = ResolvedRequestCache {
    cache_key: cache_key.clone(),
    host: Some("blobs.example.com".to_string()),
    uri_str: "/dataset.tar".to_string(),
    head_only: false,
    storage: CacheStorage::Persistent,
    offline: false,
    revalidate: true,
    ignore_cookies: false,
    ttl: None,
    vary: None,
    range: None,
    revalidation: None,
    visitor_headers: HeaderMap::new(),
  };

  // Store an entry with `Cache-Control: no-cache` + origin ETag (RFC 9111:
  // ttl = 0s, immediately eligible for conditional 304 revalidation).
  let body_bytes = axum::body::Bytes::from_static(b"large-dataset-content-payload");
  let orig_headers = vec![
    ("content-type".to_string(), "application/x-tar".to_string()),
    ("cache-control".to_string(), "no-cache".to_string()),
    ("etag".to_string(), "\"v42\"".to_string()),
  ];
  assert!(store_buffered_response(&state, &ctx, 200, &orig_headers, &body_bytes).await);

  // Next lookup asks for conditional revalidation with the origin ETag.
  let lookup = state.response_cache.lock().await.lookup_tiered(
    &cache_key,
    CacheStorage::Persistent,
    Duration::from_secs(0),
    Duration::from_secs(3600),
    true,
  );
  let crate::cache::TieredLookup::NeedsRevalidate {
    tier,
    origin_etag,
    origin_last_modified,
  } = lookup
  else {
    panic!("expected NeedsRevalidate for no-cache entry with ETag");
  };
  assert_eq!(tier, CacheTier::Persistent);
  assert_eq!(origin_etag.as_deref(), Some("\"v42\""));

  // Apply revalidation headers to outbound origin request.
  let rev = RevalidationCtx {
    tier,
    origin_etag,
    origin_last_modified,
  };
  let mut outbound = vec![
    ("if-none-match".to_string(), "\"visitor-old\"".to_string()),
    ("accept".to_string(), "*/*".to_string()),
  ];
  apply_revalidation_headers(&mut outbound, &rev);
  assert!(
    outbound
      .iter()
      .any(|(k, v)| k == "if-none-match" && v == "\"v42\"")
  );
  assert!(
    !outbound
      .iter()
      .any(|(k, v)| k == "if-none-match" && v == "\"visitor-old\"")
  );

  // Origin replies 304 with a fresh 5-minute TTL (zero body transfer!).
  let res_304_headers = vec![
    (
      "cache-control".to_string(),
      "public, max-age=300".to_string(),
    ),
    ("etag".to_string(), "\"v42\"".to_string()),
  ];
  let refreshed = handle_origin_304(&state, &ctx, &rev, &res_304_headers)
    .await
    .expect("304 should refresh stored disk entry in-place");
  assert!(refreshed.revalidated);
  let (status, len, resp) = cache_hit_response_with(refreshed, &HeaderMap::new(), false, None);
  assert_eq!(status, 200);
  assert_eq!(len, body_bytes.len() as u64);
  assert_eq!(resp.headers().get("x-aperio-cache").unwrap(), "revalidated");
  assert_eq!(
    resp.headers().get("content-type").unwrap(),
    "application/x-tar"
  );
  let served = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(served, body_bytes);

  // Following lookup is now Fresh straight from disk!
  let lookup2 = state.response_cache.lock().await.lookup_tiered(
    &cache_key,
    CacheStorage::Persistent,
    Duration::from_secs(0),
    Duration::from_secs(3600),
    true,
  );
  assert!(matches!(lookup2, crate::cache::TieredLookup::Fresh(_)));

  // Background sweep helper runs cleanly without panicking.
  let swept = crate::server::background::cache_sweep_tick_once(&state).await;
  assert_eq!(swept, 0);

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_request_cache_honors_path_priority_ignore_cookies_and_range_off() {
  let yaml = r#"
enabled: false
rules:
  '*':
    enabled: false
  '/cache/*':
    enabled: true
    storage: memory
  '/blobs/**':
    enabled: true
    storage: persistent
    ignore_cookies: true
    range: off
    ttl:
      mode: default
      default: 1h
      browser: 10m
  '/slices/*':
    enabled: true
    range: slice
"#;
  let policy: ServiceCache = serde_yaml::from_str(yaml).unwrap();
  let mut cfg = test_config();
  cfg.cache_enabled = true;
  let state = test_state_with(cfg);

  let (tx, _rx) = tokio::sync::mpsc::channel(1);
  let selected = SelectedClient {
    id: "c1".to_string(),
    tx,
    request_count: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    inflight_limiter: None,
    token_name: None,
    token_id: None,
    org_id: Some("acme".to_string()),
    instance_id: None,
    cache: true,
    cache_policy: Some(policy),
    server_side_target: None,
    resilience: false,
    capture: false,
    max_request_body: None,
    response_timeout: None,
    webhook_inbox: false,
    service_name: Some("svc".to_string()),
    service_custom_name: None,
  };

  // Unmatched path hits '*' rule (enabled: false).
  assert!(
    resolve_request_cache(
      &state,
      &selected,
      "GET",
      "/private/x",
      "/private/x",
      Some("app.example.com"),
      &HeaderMap::new(),
      None,
    )
    .is_none()
  );

  // /blobs/** allows Cookie when ignore_cookies is true, isolates tenant org,
  // and picks persistent storage + browser TTL.
  let mut with_cookie = HeaderMap::new();
  with_cookie.insert("cookie", HeaderValue::from_static("sid=abc"));
  let resolved = resolve_request_cache(
    &state,
    &selected,
    "GET",
    "/blobs/archive.bin",
    "/blobs/archive.bin",
    Some("app.example.com"),
    &with_cookie,
    None,
  )
  .expect("blobs rule with ignore_cookies should accept request with Cookie");
  assert_eq!(resolved.storage, CacheStorage::Persistent);
  assert!(resolved.ignore_cookies);
  assert!(resolved.cache_key.starts_with("acme@app.example.com|"));
  assert_eq!(
    resolved.browser_ttl().map(|s| s.0),
    Some(Duration::from_secs(600))
  );

  // A slice rule that names no storage still has the disk for large files.
  let sliced = resolve_request_cache(
    &state,
    &selected,
    "GET",
    "/slices/movie.bin",
    "/slices/movie.bin",
    Some("app.example.com"),
    &HeaderMap::new(),
    None,
  )
  .expect("the slices rule caches");
  assert_eq!(sliced.storage, CacheStorage::Auto);

  // Authorization is NEVER cached even with ignore_cookies: true.
  let mut with_auth = with_cookie.clone();
  with_auth.insert("authorization", HeaderValue::from_static("Bearer secret"));
  assert!(
    resolve_request_cache(
      &state,
      &selected,
      "GET",
      "/blobs/archive.bin",
      "/blobs/archive.bin",
      Some("app.example.com"),
      &with_auth,
      None,
    )
    .is_none()
  );

  // range: off bypasses cache when Range header is present.
  let mut with_range = HeaderMap::new();
  with_range.insert("range", HeaderValue::from_static("bytes=0-10"));
  assert!(
    resolve_request_cache(
      &state,
      &selected,
      "GET",
      "/blobs/archive.bin",
      "/blobs/archive.bin",
      Some("app.example.com"),
      &with_range,
      None,
    )
    .is_none()
  );
}
