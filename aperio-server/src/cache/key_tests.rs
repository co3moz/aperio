//! Pins down cache-key construction, query-string policies (default, all,
//! ignore, include, exclude, sort), and Vary fingerprinting/validation.

use super::*;
use aperio_config::{QueryKeyOptions, VaryHeaderRule};
use axum::http::{HeaderMap, HeaderValue};
use std::collections::BTreeMap;

#[test]
fn query_policies_shape_keys_as_configured() {
  let uri = "/items?b=2&utm_source=x&a=1&debug=true";

  // Default strips tracking params only.
  assert_eq!(
    normalize_uri_with_policy(uri, None),
    "/items?b=2&a=1&debug=true"
  );

  // Ignore strips entire query.
  assert_eq!(
    normalize_uri_with_policy(uri, Some(&QueryKeyPolicy::Mode(QueryKeyMode::Ignore))),
    "/items"
  );

  // All keeps everything verbatim.
  assert_eq!(
    normalize_uri_with_policy(uri, Some(&QueryKeyPolicy::Mode(QueryKeyMode::All))),
    uri
  );

  // Include + sort canonicalizes parameter order.
  let inc = QueryKeyPolicy::Detailed(QueryKeyOptions {
    mode: Some(QueryKeyMode::Include),
    params: vec!["a".into(), "b".into()],
    sort: Some(true),
  });
  assert_eq!(normalize_uri_with_policy(uri, Some(&inc)), "/items?a=1&b=2");

  // Exclude drops listed params.
  let exc = QueryKeyPolicy::Detailed(QueryKeyOptions {
    mode: Some(QueryKeyMode::Exclude),
    params: vec!["debug".into(), "utm_source".into()],
    sort: Some(true),
  });
  assert_eq!(normalize_uri_with_policy(uri, Some(&exc)), "/items?a=1&b=2");
}

#[test]
fn vary_fingerprint_normalizes_accept_language_and_includes_encoding() {
  let mut headers_map = BTreeMap::new();
  headers_map.insert(
    "accept-language".to_string(),
    VaryHeaderRule {
      action: VaryAction::Normalize,
      values: vec!["en".into(), "tr".into(), "de".into()],
    },
  );
  headers_map.insert(
    "accept-encoding".to_string(),
    VaryHeaderRule {
      action: VaryAction::Include,
      values: Vec::new(),
    },
  );
  let policy = VaryPolicy {
    default: Some(VaryDefault::Bypass),
    headers: headers_map,
  };

  let mut req = HeaderMap::new();
  req.insert(
    "accept-language",
    HeaderValue::from_static("fr-FR,fr;q=0.9,tr-TR;q=0.8,en;q=0.5"),
  );
  req.insert("accept-encoding", HeaderValue::from_static("gzip, br"));

  let fp = vary_lookup_fingerprint(&req, Some(&policy));
  assert_eq!(
    fp.as_deref(),
    Some("accept-encoding=gzip, br&accept-language=tr")
  );

  // Response Vary naming covered headers is allowed; unlisted header is bypassed; `*` is always bypassed.
  assert!(response_vary_allowed(
    &[("Vary".into(), "Accept-Language, Accept-Encoding".into())],
    Some(&policy)
  ));
  assert!(!response_vary_allowed(
    &[("Vary".into(), "Accept-Language, User-Agent".into())],
    Some(&policy)
  ));
  assert!(!response_vary_allowed(
    &[("Vary".into(), "*".into())],
    Some(&policy)
  ));
}

#[test]
fn build_cache_key_isolates_orgs_hosts_and_vary() {
  let k1 = build_cache_key(
    Some("org1"),
    Some("App.Example.COM"),
    "/a?x=1",
    None,
    Some("lang=tr"),
  );
  let k2 = build_cache_key(
    Some("org2"),
    Some("app.example.com"),
    "/a?x=1",
    None,
    Some("lang=tr"),
  );
  assert_ne!(k1, k2);
  assert_eq!(k1, "org1@app.example.com|/a?x=1|v:lang=tr");
}
