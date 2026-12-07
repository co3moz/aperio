//! Pins down TTL modes, RFC 9111 `no-cache` + validator storage, 304 header
//! merging, ignore_cookies request gating, and 64-bit byte range evaluation.

use super::*;
use aperio_config::units::Span;
use axum::http::{HeaderMap, HeaderValue};
use std::collections::BTreeMap;

#[test]
fn ttl_modes_cover_respect_default_override_and_bypass() {
  let no_cc = vec![("content-type".into(), "application/octet-stream".into())];
  let short_cc = vec![("cache-control".into(), "public, max-age=30".into())];
  let private_cc = vec![("cache-control".into(), "private, max-age=300".into())];
  let set_cookie = vec![
    ("cache-control".into(), "public, max-age=300".into()),
    ("set-cookie".into(), "sid=abc".into()),
  ];

  // Default mode falls back when origin omits Cache-Control, respects when present.
  let def_policy = TtlPolicy {
    mode: Some(TtlMode::Default),
    default: Some(Span::secs(3600)),
    ..Default::default()
  };
  assert_eq!(
    evaluate_response_cacheability(200, &no_cc, Some(&def_policy), None, true, Duration::ZERO),
    ResponseCacheDecision::Store {
      ttl: Duration::from_secs(3600),
      swr: Duration::ZERO,
      must_revalidate: false,
    }
  );
  assert_eq!(
    evaluate_response_cacheability(
      200,
      &short_cc,
      Some(&def_policy),
      None,
      true,
      Duration::ZERO
    ),
    ResponseCacheDecision::Store {
      ttl: Duration::from_secs(30),
      swr: Duration::ZERO,
      must_revalidate: false,
    }
  );

  // Override mode replaces origin max-age, but still refuses private & Set-Cookie.
  let ov_policy = TtlPolicy {
    mode: Some(TtlMode::Override),
    default: Some(Span::secs(7200)),
    ..Default::default()
  };
  assert_eq!(
    evaluate_response_cacheability(200, &short_cc, Some(&ov_policy), None, true, Duration::ZERO),
    ResponseCacheDecision::Store {
      ttl: Duration::from_secs(7200),
      swr: Duration::ZERO,
      must_revalidate: false,
    }
  );
  assert_eq!(
    evaluate_response_cacheability(
      200,
      &private_cc,
      Some(&ov_policy),
      None,
      true,
      Duration::ZERO
    ),
    ResponseCacheDecision::Bypass
  );
  assert_eq!(
    evaluate_response_cacheability(
      200,
      &set_cookie,
      Some(&ov_policy),
      None,
      true,
      Duration::ZERO
    ),
    ResponseCacheDecision::Bypass
  );

  // BypassByDefault caches only explicitly listed statuses.
  let mut status_map = BTreeMap::new();
  status_map.insert("200".into(), Span::secs(600));
  let bbd = TtlPolicy {
    mode: Some(TtlMode::BypassByDefault),
    status: status_map,
    ..Default::default()
  };
  assert_eq!(
    evaluate_response_cacheability(200, &no_cc, Some(&bbd), None, true, Duration::ZERO),
    ResponseCacheDecision::Store {
      ttl: Duration::from_secs(600),
      swr: Duration::ZERO,
      must_revalidate: false,
    }
  );
  assert_eq!(
    evaluate_response_cacheability(404, &no_cc, Some(&bbd), None, true, Duration::from_secs(60)),
    ResponseCacheDecision::Bypass
  );
}

#[test]
fn no_cache_with_origin_etag_stores_as_must_revalidate_when_enabled() {
  let headers = vec![
    ("cache-control".into(), "no-cache".into()),
    ("etag".into(), "\"v42\"".into()),
  ];
  assert_eq!(
    evaluate_response_cacheability(200, &headers, None, None, true, Duration::ZERO),
    ResponseCacheDecision::Store {
      ttl: Duration::ZERO,
      swr: Duration::ZERO,
      must_revalidate: true,
    }
  );
  // Disabled revalidate or missing validator -> bypass.
  assert_eq!(
    evaluate_response_cacheability(200, &headers, None, None, false, Duration::ZERO),
    ResponseCacheDecision::Bypass
  );
  let no_val = vec![("cache-control".into(), "no-cache".into())];
  assert_eq!(
    evaluate_response_cacheability(200, &no_val, None, None, true, Duration::ZERO),
    ResponseCacheDecision::Bypass
  );
}

#[test]
fn merge_304_updates_metadata_and_keeps_entity_headers() {
  let stored = vec![
    ("content-type".into(), "application/octet-stream".into()),
    ("etag".into(), "\"v1\"".into()),
    ("cache-control".into(), "max-age=60".into()),
  ];
  let res_304 = vec![
    ("etag".into(), "\"v1\"".into()),
    ("cache-control".into(), "max-age=3600".into()),
    ("date".into(), "Mon, 07 Dec 2026 12:00:00 GMT".into()),
  ];
  let merged = merge_revalidated_headers(&stored, &res_304);
  assert!(
    merged
      .iter()
      .any(|(k, v)| k == "content-type" && v == "application/octet-stream")
  );
  assert!(
    merged
      .iter()
      .any(|(k, v)| k == "cache-control" && v == "max-age=3600")
  );
  assert!(
    !merged
      .iter()
      .any(|(k, v)| k == "cache-control" && v == "max-age=60")
  );
  assert!(merged.iter().any(|(k, _)| k == "date"));
}

#[test]
fn ignore_cookies_allows_cookie_but_never_authorization() {
  let mut h = HeaderMap::new();
  h.insert("cookie", HeaderValue::from_static("session=abc"));
  assert!(!request_cacheable_with_rule("GET", &h, false));
  assert!(request_cacheable_with_rule("GET", &h, true));
  assert!(request_cacheable_with_rule("HEAD", &h, true));

  h.insert("authorization", HeaderValue::from_static("Bearer secret"));
  assert!(!request_cacheable_with_rule("GET", &h, true));
}
