//! Tests for aligned range-slice caching: single-slice caching, multi-slice
//! assembly (partial and full GET), per-slice `304 Not Modified` revalidation,
//! ETag consistency purging when the object changes on the origin, and `200 OK`
//! graceful fallback when the origin does not support `Range`.

use super::*;
use crate::test_support::*;
use http_body_util::BodyExt;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_slice_dir(label: &str) -> std::path::PathBuf {
  let dir = std::env::temp_dir().join(format!(
    "aperio-slice-cache-{label}-{}",
    uuid::Uuid::new_v4()
  ));
  let _ = std::fs::create_dir_all(&dir);
  dir
}

struct MockOrigin {
  body: Vec<u8>,
  etag: String,
  cache_control: String,
  support_range: bool,
  origin_fetches: Arc<AtomicUsize>,
  origin_304s: Arc<AtomicUsize>,
}

/// Spawns a fake tunnel client task that handles `TunnelMessage::Request`
/// frames sent on `client_rx` and replies via `state.pending_requests`.
fn spawn_mock_tunnel_origin(
  state: Arc<AppState>,
  mut client_rx: tokio::sync::mpsc::Receiver<Message>,
  origin: Arc<std::sync::Mutex<MockOrigin>>,
) {
  tokio::spawn(async move {
    while let Some(msg) = client_rx.recv().await {
      let Message::Text(text) = msg else { continue };
      let Ok(TunnelMessage::Request { id, headers, .. }) =
        serde_json::from_str::<TunnelMessage>(&text)
      else {
        continue;
      };
      let resp = {
        let o = origin.lock().unwrap();
        o.origin_fetches.fetch_add(1, Ordering::SeqCst);
        let inm = headers
          .iter()
          .find(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
          .map(|(_, v)| v.clone());
        if inm.as_deref() == Some(o.etag.as_str()) {
          o.origin_304s.fetch_add(1, Ordering::SeqCst);
          TunnelResponse {
            status: 304,
            headers: vec![
              ("etag".to_string(), o.etag.clone()),
              ("cache-control".to_string(), o.cache_control.clone()),
            ],
            body: None,
            body_raw: None,
            trailers: None,
            stream_rx: None,
            timings: None,
          }
        } else if !o.support_range {
          TunnelResponse {
            status: 200,
            headers: vec![
              (
                "content-type".to_string(),
                "application/octet-stream".to_string(),
              ),
              ("etag".to_string(), o.etag.clone()),
              ("cache-control".to_string(), o.cache_control.clone()),
            ],
            body: None,
            body_raw: Some(axum::body::Bytes::from(o.body.clone())),
            trailers: None,
            stream_rx: None,
            timings: None,
          }
        } else {
          let range = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("bytes=0-0");
          let total = o.body.len() as u64;
          match crate::cache::evaluate_range(range, total) {
            crate::cache::RangeOutcome::Partial(start, end) => {
              let slice = o.body[start as usize..=end as usize].to_vec();
              TunnelResponse {
                status: 206,
                headers: vec![
                  (
                    "content-type".to_string(),
                    "application/octet-stream".to_string(),
                  ),
                  ("etag".to_string(), o.etag.clone()),
                  ("cache-control".to_string(), o.cache_control.clone()),
                  (
                    "content-range".to_string(),
                    format!("bytes {start}-{end}/{total}"),
                  ),
                ],
                body: None,
                body_raw: Some(axum::body::Bytes::from(slice)),
                trailers: None,
                stream_rx: None,
                timings: None,
              }
            }
            _ => TunnelResponse {
              status: 416,
              headers: vec![("content-range".to_string(), format!("bytes */{total}"))],
              body: None,
              body_raw: None,
              trailers: None,
              stream_rx: None,
              timings: None,
            },
          }
        }
      };
      if let Some(pending) = state.pending_requests.lock().await.remove(&id) {
        let _ = pending.tx.send(resp);
      }
    }
  });
}

async fn setup_slice_harness(
  label: &str,
  origin: Arc<std::sync::Mutex<MockOrigin>>,
) -> (
  std::path::PathBuf,
  Arc<AppState>,
  SelectedClient,
  ResolvedRequestCache,
) {
  let (dir, state, selected, ctx, rx) = slice_fixture(label, |_| {}).await;
  spawn_mock_tunnel_origin(state.clone(), rx, origin);
  (dir, state, selected, ctx)
}

/// A server with a disk tier, a connected client and one cacheable request,
/// and what arrives at that client for the test to answer.
pub(super) async fn slice_fixture(
  label: &str,
  configure: impl FnOnce(&mut crate::settings::ServerConfig),
) -> (
  std::path::PathBuf,
  Arc<AppState>,
  SelectedClient,
  ResolvedRequestCache,
  tokio::sync::mpsc::Receiver<Message>,
) {
  let dir = temp_slice_dir(label);
  let mut cfg = test_config();
  cfg.cache_enabled = true;
  cfg.cache_persistent_enabled = true;
  cfg.cache_persistent_dir = dir.to_string_lossy().to_string();
  configure(&mut cfg);
  let state = Arc::new(test_state_with(cfg));
  state
    .response_cache
    .lock()
    .await
    .ensure_disk(dir.clone())
    .unwrap();

  let (tx, rx) = tokio::sync::mpsc::channel(32);

  let selected = SelectedClient {
    id: "c1".to_string(),
    tx,
    request_count: Arc::new(AtomicU64::new(0)),
    inflight_limiter: None,
    token_name: None,
    token_id: None,
    org_id: None,
    instance_id: None,
    cache: true,
    cache_policy: None,
    server_side_target: None,
    resilience: false,
    capture: false,
    max_request_body: None,
    response_timeout: None,
    webhook_inbox: false,
    service_name: Some("blobs".to_string()),
    service_custom_name: None,
  };

  let cache_key = crate::cache::cache_key(Some("blobs.example.com"), "/video.bin");
  let ctx = ResolvedRequestCache {
    cache_key,
    host: Some("blobs.example.com".to_string()),
    uri_str: "/video.bin".to_string(),
    head_only: false,
    storage: aperio_config::CacheStorage::Persistent,
    offline: false,
    revalidate: true,
    ignore_cookies: false,
    ttl: None,
    vary: None,
    range: None,
    revalidation: None,
    visitor_headers: HeaderMap::new(),
  };

  (dir, state, selected, ctx, rx)
}

#[test]
fn parse_content_range_and_visitor_range_edge_cases() {
  assert_eq!(parse_content_range("bytes 0-99/1000"), Some((0, 99, 1000)));
  assert_eq!(parse_content_range("bytes 0-99/*"), None);
  assert_eq!(parse_content_range("bytes 100-50/1000"), None);
  assert_eq!(parse_content_range("bytes 0-1000/1000"), None);

  let mut hdrs = HeaderMap::new();
  assert_eq!(parse_visitor_range(&hdrs), Some(VisitorRange::Full));
  hdrs.insert("range", HeaderValue::from_static("bytes=10-20"));
  assert_eq!(
    parse_visitor_range(&hdrs),
    Some(VisitorRange::Explicit {
      start: 10,
      end: Some(20)
    })
  );
  hdrs.insert("range", HeaderValue::from_static("bytes=-50"));
  assert_eq!(parse_visitor_range(&hdrs), Some(VisitorRange::Suffix(50)));
  hdrs.insert("range", HeaderValue::from_static("bytes=0-10, 20-30"));
  assert_eq!(parse_visitor_range(&hdrs), None);
}

#[tokio::test]
async fn sliced_multi_range_and_full_get_assemble_across_multiple_slices() {
  // 2500-byte object split into 1000-byte aligned slices (3 slices: 0..999, 1000..1999, 2000..2499).
  let payload: Vec<u8> = (0..2500).map(|i| (i % 251) as u8).collect();
  let fetches = Arc::new(AtomicUsize::new(0));
  let origin = Arc::new(std::sync::Mutex::new(MockOrigin {
    body: payload.clone(),
    etag: "\"v1\"".to_string(),
    cache_control: "public, max-age=300".to_string(),
    support_range: true,
    origin_fetches: fetches.clone(),
    origin_304s: Arc::new(AtomicUsize::new(0)),
  }));
  let (dir, state, selected, ctx) = setup_slice_harness("multi", origin).await;

  // Request spanning middle of slice 0 into slice 2 (bytes 500..2199).
  let mut req = HeaderMap::new();
  req.insert("range", HeaderValue::from_static("bytes=500-2199"));
  let SliceOutcome::Served(resp) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &req,
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
  assert_eq!(
    resp.headers().get("content-range").unwrap(),
    "bytes 500-2199/2500"
  );
  assert_eq!(resp.headers().get("content-length").unwrap(), "1700");
  let body = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(body.as_ref(), &payload[500..2200]);
  assert_eq!(fetches.load(Ordering::SeqCst), 3);

  // Full GET (no Range) now assembles all 3 slices straight from disk with 0 origin fetches!
  let SliceOutcome::Served(full_resp) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &HeaderMap::new(),
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  assert_eq!(full_resp.status(), StatusCode::OK);
  assert_eq!(full_resp.headers().get("x-aperio-cache").unwrap(), "hit");
  assert_eq!(full_resp.headers().get("content-length").unwrap(), "2500");
  let full_body = full_resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(full_body.as_ref(), payload.as_slice());
  assert_eq!(
    fetches.load(Ordering::SeqCst),
    3,
    "zero additional origin calls"
  );

  let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sliced_expired_slice_revalidates_via_304_with_zero_body_transfer() {
  let payload: Vec<u8> = (0..1500).map(|i| (i % 199) as u8).collect();
  let fetches = Arc::new(AtomicUsize::new(0));
  let reval_304s = Arc::new(AtomicUsize::new(0));
  let origin = Arc::new(std::sync::Mutex::new(MockOrigin {
    body: payload.clone(),
    etag: "\"slice-v1\"".to_string(),
    // `no-cache` + ETag stores with ttl=0 so next read triggers 304 validation.
    cache_control: "no-cache".to_string(),
    support_range: true,
    origin_fetches: fetches.clone(),
    origin_304s: reval_304s.clone(),
  }));
  let (dir, state, selected, ctx) = setup_slice_harness("reval304", origin.clone()).await;

  let mut req = HeaderMap::new();
  req.insert("range", HeaderValue::from_static("bytes=0-499"));
  let SliceOutcome::Served(resp1) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &req,
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  assert_eq!(resp1.headers().get("x-aperio-cache").unwrap(), "miss");
  let b1 = resp1.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(b1.as_ref(), &payload[0..500]);

  // Now origin advertises max-age=300 on 304.
  origin.lock().unwrap().cache_control = "public, max-age=300".to_string();

  let SliceOutcome::Served(resp2) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &req,
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  assert_eq!(
    resp2.headers().get("x-aperio-cache").unwrap(),
    "revalidated"
  );
  assert_eq!(reval_304s.load(Ordering::SeqCst), 1);
  let b2 = resp2.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(b2.as_ref(), &payload[0..500]);

  let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sliced_etag_mismatch_purges_sibling_slices_and_aborts_mixed_stream() {
  let payload_v1: Vec<u8> = vec![b'A'; 2000];
  let payload_v2: Vec<u8> = vec![b'B'; 2000];
  let origin = Arc::new(std::sync::Mutex::new(MockOrigin {
    body: payload_v1.clone(),
    etag: "\"v1\"".to_string(),
    cache_control: "public, max-age=300".to_string(),
    support_range: true,
    origin_fetches: Arc::new(AtomicUsize::new(0)),
    origin_304s: Arc::new(AtomicUsize::new(0)),
  }));
  let (dir, state, selected, ctx) = setup_slice_harness("etag-change", origin.clone()).await;

  // Prime ONLY slice 0 under ETag "v1".
  let mut req0 = HeaderMap::new();
  req0.insert("range", HeaderValue::from_static("bytes=0-999"));
  let SliceOutcome::Served(r0) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &req0,
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  let _ = r0.into_body().collect().await.unwrap();

  // Origin updates file to v2 with a different ETag!
  {
    let mut o = origin.lock().unwrap();
    o.body = payload_v2.clone();
    o.etag = "\"v2\"".to_string();
  }

  // Requesting the full file reads slice 0 from cache ("v1"), then fetches
  // slice 1 from origin ("v2"): mismatch MUST abort stream and purge slice 0!
  let SliceOutcome::Served(mixed) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &HeaderMap::new(),
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  assert!(
    mixed.into_body().collect().await.is_err(),
    "stream must abort rather than mixing v1 and v2 bytes"
  );

  // Subsequent full GET sees sibling slices were purged and serves pure v2!
  let SliceOutcome::Served(fresh_v2) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &HeaderMap::new(),
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served");
  };
  let b_v2 = fresh_v2.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(b_v2.as_ref(), payload_v2.as_slice());

  let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sliced_origin_200_falls_back_gracefully_without_double_fetch() {
  let payload = b"origin-without-range-support".to_vec();
  let fetches = Arc::new(AtomicUsize::new(0));
  let origin = Arc::new(std::sync::Mutex::new(MockOrigin {
    body: payload.clone(),
    etag: "\"no-range\"".to_string(),
    cache_control: "public, max-age=300".to_string(),
    support_range: false,
    origin_fetches: fetches.clone(),
    origin_304s: Arc::new(AtomicUsize::new(0)),
  }));
  let (dir, state, selected, ctx) = setup_slice_harness("fallback200", origin).await;

  let SliceOutcome::Served(resp) = try_serve_sliced(
    &state,
    &selected,
    &ctx,
    1000,
    &HeaderMap::new(),
    "GET",
    "/video.bin",
    "/video.bin",
    Some("blobs.example.com"),
    None,
    Instant::now(),
  )
  .await
  else {
    panic!("expected Served fallback 200");
  };
  assert_eq!(resp.status(), StatusCode::OK);
  let body = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(body.as_ref(), payload.as_slice());
  assert_eq!(fetches.load(Ordering::SeqCst), 1, "no double origin fetch");

  // Full object was stored in persistent disk cache under parent key!
  let lookup = state.response_cache.lock().await.lookup_tiered(
    &ctx.cache_key,
    aperio_config::CacheStorage::Persistent,
    Duration::from_secs(0),
    Duration::from_secs(3600),
    true,
  );
  assert!(matches!(lookup, crate::cache::TieredLookup::Fresh(_)));

  // And the next request is left to the full-object path, which serves it,
  // instead of asking the origin for a slice it is known not to cut.
  let mut ranged = HeaderMap::new();
  ranged.insert("range", HeaderValue::from_static("bytes=0-5"));
  for headers in [HeaderMap::new(), ranged] {
    let outcome = try_serve_sliced(
      &state,
      &selected,
      &ctx,
      1000,
      &headers,
      "GET",
      "/video.bin",
      "/video.bin",
      Some("blobs.example.com"),
      None,
      Instant::now(),
    )
    .await;
    assert!(matches!(outcome, SliceOutcome::Fallback));
  }
  assert_eq!(
    fetches.load(Ordering::SeqCst),
    1,
    "served from the disk tier"
  );

  let _ = std::fs::remove_dir_all(&dir);
}
