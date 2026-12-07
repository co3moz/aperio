//! Pins down path-keyed cache rules, wildcard matching, length-based priority
//! with explicit override and declaration-order tie-breaking, and validation.

use super::*;

#[test]
fn path_glob_matches_exact_and_wildcards() {
  assert!(path_glob_matches("*", "/"));
  assert!(path_glob_matches("*", "/anything/at/all"));
  assert!(path_glob_matches("/test", "/test"));
  assert!(!path_glob_matches("/test", "/test/"));
  assert!(!path_glob_matches("/test", "/testing"));
  assert!(path_glob_matches("/cache/*", "/cache/"));
  assert!(path_glob_matches("/cache/*", "/cache/app.js"));
  assert!(path_glob_matches("/cache/*", "/cache/sub/deep/video.mp4"));
  assert!(path_glob_matches("/blobs/**", "/blobs/2026/archive.tar.gz"));
  assert!(path_glob_matches("/assets/*.png", "/assets/logo.png"));
  assert!(path_glob_matches("/assets/*.png", "/assets/img/logo.png"));
  assert!(!path_glob_matches("/assets/*.png", "/assets/logo.jpg"));
}

#[test]
fn priority_defaults_to_non_wildcard_length_and_can_be_overridden() {
  assert_eq!(default_priority("*"), 0);
  assert_eq!(default_priority("/test"), 5);
  assert_eq!(default_priority("/hello"), 6);
  assert_eq!(default_priority("/cache/*"), 7);
  assert_eq!(default_priority("/cache/**"), 7);
  assert_eq!(default_priority("/cache/a"), 8);
  assert_eq!(effective_priority("/test", None), 5);
  assert_eq!(effective_priority("/test", Some(8)), 8);
}

#[test]
fn longer_path_key_wins_by_default_and_explicit_priority_overrides() {
  let yaml = r#"
enabled: false
rules:
  '*':
    enabled: false
  '/cache/*':
    enabled: true
    storage: memory
  '/cache/blobs/*':
    enabled: true
    storage: persistent
"#;
  let cfg: ServiceCache = serde_yaml::from_str(yaml).unwrap();
  assert!(cfg.is_active());
  assert!(cfg.uses_persistent());

  let r1 = cfg.resolve("GET", "/other", |_| None);
  assert_eq!(r1.matched_pattern, Some("*"));
  assert!(!r1.enabled);

  let r2 = cfg.resolve("GET", "/cache/index.js", |_| None);
  assert_eq!(r2.matched_pattern, Some("/cache/*"));
  assert!(r2.enabled);
  assert_eq!(r2.storage, CacheStorage::Memory);

  let r3 = cfg.resolve("GET", "/cache/blobs/big.bin", |_| None);
  assert_eq!(r3.matched_pattern, Some("/cache/blobs/*"));
  assert_eq!(r3.storage, CacheStorage::Persistent);

  // Explicit priority on a shorter pattern overrides a longer pattern.
  let yaml_override = r#"
rules:
  '/cache/*':
    priority: 50
    enabled: false
  '/cache/blobs/*':
    enabled: true
    storage: persistent
"#;
  let cfg2: ServiceCache = serde_yaml::from_str(yaml_override).unwrap();
  let r4 = cfg2.resolve("GET", "/cache/blobs/big.bin", |_| None);
  assert_eq!(r4.matched_pattern, Some("/cache/*"));
  assert_eq!(r4.priority, 50);
  assert!(!r4.enabled);
}

#[test]
fn equal_priority_ties_break_by_declaration_order() {
  // Both keys have 6 non-wildcard chars (`/a/*/z` and `/a/b/*`), both match
  // `/a/b/z`, so the first declared rule wins.
  let yaml = r#"
rules:
  '/a/*/z':
    storage: persistent
  '/a/b/*':
    storage: memory
"#;
  let cfg: ServiceCache = serde_yaml::from_str(yaml).unwrap();
  let r = cfg.resolve("GET", "/a/b/z", |_| None);
  assert_eq!(r.matched_pattern, Some("/a/*/z"));
  assert_eq!(r.storage, CacheStorage::Persistent);
}

#[test]
fn extensions_headers_and_query_present_narrow_rule_matching() {
  let yaml = r#"
rules:
  '/media/*':
    extensions: ['mp4', '.webm']
    headers:
      x-bypass: { present: false }
    query_present: false
    storage: persistent
    range: { mode: slice, slice_size: 4MB }
"#;
  let cfg: ServiceCache = serde_yaml::from_str(yaml).unwrap();
  assert!(cfg.validate().is_ok());

  let hit = cfg.resolve("GET", "/media/clip.MP4", |_| None);
  assert_eq!(hit.matched_pattern, Some("/media/*"));
  assert!(hit.enabled);
  assert_eq!(
    hit.range.map(RangePolicy::resolved),
    Some((RangeMode::Slice, 4 * 1024 * 1024))
  );

  // Wrong extension does not match.
  let miss_ext = cfg.resolve("GET", "/media/poster.jpg", |_| None);
  assert_eq!(miss_ext.matched_pattern, None);
  assert!(!miss_ext.enabled);

  // Bypass header present disqualifies the rule.
  let miss_hdr = cfg.resolve("GET", "/media/clip.mp4", |h| {
    h.eq_ignore_ascii_case("x-bypass").then_some("1")
  });
  assert_eq!(miss_hdr.matched_pattern, None);

  // Query present disqualifies `query_present: false`.
  let miss_q = cfg.resolve("GET", "/media/clip.mp4?token=1", |_| None);
  assert_eq!(miss_q.matched_pattern, None);
}

#[test]
fn validation_rejects_invalid_methods_status_and_slice_sizes() {
  let bad_method: ServiceCache =
    serde_yaml::from_str("rules:\n  '*':\n    methods: ['POST']\n").unwrap();
  assert!(bad_method.validate().is_err());

  let bad_status: ServiceCache =
    serde_yaml::from_str("rules:\n  '*':\n    ttl:\n      status: { '999': 1m }\n").unwrap();
  assert!(bad_status.validate().is_err());

  let bad_slice: ServiceCache =
    serde_yaml::from_str("rules:\n  '*':\n    range: { mode: slice, slice_size: 64KB }\n").unwrap();
  assert!(bad_slice.validate().is_err());

  let bad_bounds: ServiceCache =
    serde_yaml::from_str("rules:\n  '*':\n    ttl: { min: 10m, max: 1m }\n").unwrap();
  assert!(bad_bounds.validate().is_err());
}

#[test]
fn ttl_status_lookup_prefers_exact_code_over_class() {
  let ttl: TtlPolicy =
    serde_yaml::from_str("status:\n  '2xx': 1h\n  '200': 6h\n  '404': 30s\n").unwrap();
  assert_eq!(ttl.status_ttl(200), Some(Span::secs(6 * 3600)));
  assert_eq!(ttl.status_ttl(206), Some(Span::secs(3600)));
  assert_eq!(ttl.status_ttl(404), Some(Span::secs(30)));
  assert_eq!(ttl.status_ttl(500), None);
}
