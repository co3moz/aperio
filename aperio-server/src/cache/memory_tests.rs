//! Pins down in-memory caching, conditional 304 revalidation retention,
//! refresh_revalidated in-place updates, and max_object_bytes bounds.

use super::*;

#[test]
fn expired_entry_with_origin_etag_triggers_needs_revalidate_and_refreshes_in_place() {
  let mut mem = MemoryCache::default();
  let headers = vec![
    ("content-type".into(), "application/json".into()),
    ("etag".into(), "\"v1\"".into()),
    ("cache-control".into(), "max-age=0".into()),
  ];
  assert!(mem.insert(MemInsert {
    key: "app.example.com|/data".into(),
    host: "app.example.com".into(),
    uri: "/data".into(),
    status: 200,
    headers,
    body: axum::body::Bytes::from_static(b"{\"ok\":true}"),
    ttl: Duration::ZERO,
    max_bytes: 1024 * 1024,
    max_object_bytes: 64 * 1024,
    resilient: false,
    revalidate: true,
    swr: Duration::ZERO,
    surrogate_keys: Vec::new(),
    validators: OriginValidators {
      etag: Some("\"v1\"".into()),
      last_modified: None,
    },
  }));

  match mem.lookup("app.example.com|/data", Duration::ZERO, true) {
    MemLookup::NeedsRevalidate { origin_etag, .. } => {
      assert_eq!(origin_etag.as_deref(), Some("\"v1\""));
    }
    _ => panic!("expected NeedsRevalidate"),
  }

  let refreshed = mem
    .refresh_revalidated(
      "app.example.com|/data",
      &[("cache-control".into(), "max-age=60".into())],
      Duration::from_secs(60),
      Duration::ZERO,
    )
    .expect("refresh should succeed");
  assert!(refreshed.revalidated);
  assert_eq!(
    refreshed.body.as_bytes().unwrap().as_ref(),
    b"{\"ok\":true}"
  );

  match mem.lookup("app.example.com|/data", Duration::ZERO, true) {
    MemLookup::Fresh(hit) => {
      assert_eq!(hit.status, 200);
      assert!(!hit.stale);
    }
    _ => panic!("expected Fresh after revalidation"),
  }
}

#[test]
fn object_exceeding_max_object_bytes_is_refused() {
  let mut mem = MemoryCache::default();
  let ok = mem.insert(MemInsert {
    key: "h|/big".into(),
    host: "h".into(),
    uri: "/big".into(),
    status: 200,
    headers: Vec::new(),
    body: vec![7u8; 2048].into(),
    ttl: Duration::from_secs(60),
    max_bytes: 1024 * 1024,
    max_object_bytes: 1024,
    resilient: false,
    revalidate: true,
    swr: Duration::ZERO,
    surrogate_keys: Vec::new(),
    validators: OriginValidators::default(),
  });
  assert!(!ok);
  assert_eq!(mem.stats().entries, 0);
}
