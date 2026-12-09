//! Unit tests for `aperio-mod-rate-limit`.

use super::*;

#[test]
fn token_bucket_exhausts_and_returns_429() {
  let host = Host::from_raw(std::ptr::null());
  let m = RateLimitModule::new(host);
  m.on_settings(
    serde_json::json!({
      "burst": 2.0,
      "per_second": 0.1
    })
    .into(),
  )
  .unwrap();

  let req = RequestView {
    method: "GET".to_string(),
    host: Some("app.example.com".to_string()),
    path: "/".to_string(),
    query: None,
    caller_ip: "203.0.113.2".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert_eq!(m.on_request_pre(&req), RequestDecision::Allow);
  assert_eq!(m.on_request_pre(&req), RequestDecision::Allow);
  assert!(matches!(
    m.on_request_pre(&req),
    RequestDecision::Deny { status: 429, .. }
  ));
}

fn with_sites(yaml: &str) -> RateLimitModule {
  let m = RateLimitModule::new(Host::from_raw(std::ptr::null()));
  let sites: serde_json::Value = serde_yaml::from_str(yaml).unwrap();
  let mut sections = std::collections::BTreeMap::new();
  sections.insert("sites".to_string(), sites);
  m.on_settings(ModuleSettings {
    config: serde_json::Value::Null,
    sections,
  })
  .unwrap();
  m
}

#[test]
fn a_route_bucket_admits_its_burst_and_refills_by_elapsed_time() {
  let m = with_sites("- hostname: \"*\"\n  path: /upload\n  rate_limit: {rps: 1, burst: 2}\n");
  let t0 = Instant::now();
  assert!(m.route_allows(None, "/upload", "POST", t0));
  assert!(m.route_allows(None, "/upload", "POST", t0));
  assert!(!m.route_allows(None, "/upload", "POST", t0), "burst spent");
  assert!(
    m.route_allows(None, "/upload", "POST", t0 + Duration::from_secs(1)),
    "one token back"
  );
  assert!(
    m.route_allows(None, "/other", "POST", t0),
    "another path is not covered"
  );
}

#[test]
fn a_route_limit_counts_only_its_methods_and_a_missing_burst_is_one_seconds_worth() {
  let m =
    with_sites("- hostname: \"*\"\n  path: /upload\n  rate_limit: {rps: 2, methods: [post]}\n");
  let t0 = Instant::now();
  assert!(m.route_allows(None, "/upload", "POST", t0));
  assert!(m.route_allows(None, "/upload", "POST", t0));
  assert!(!m.route_allows(None, "/upload", "POST", t0));
  for _ in 0..5 {
    assert!(
      m.route_allows(None, "/upload", "GET", t0),
      "GET is not counted"
    );
  }
}

#[test]
fn the_narrower_sites_limit_wins_and_answers_like_the_server_did() {
  let m = with_sites(
    "- hostname: \"*\"\n  rate_limit: {rps: 100}\n- hostname: a.local\n  path: /x\n  rate_limit: {rps: 1, burst: 1}\n",
  );
  let req = |host: &str| RequestView {
    method: "GET".to_string(),
    host: Some(host.to_string()),
    path: "/x".to_string(),
    query: None,
    caller_ip: "203.0.113.9".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert_eq!(
    m.on_request_admitted(&req("a.local")),
    RequestDecision::Allow
  );
  let RequestDecision::Deny {
    status,
    headers,
    body,
  } = m.on_request_admitted(&req("a.local"))
  else {
    panic!("the narrow bucket is spent");
  };
  assert_eq!(status, 429);
  assert!(body.starts_with("429 Too Many Requests - per-site rate limit"));
  assert!(headers.contains(&(
    "x-aperio-limit".to_string(),
    "route; setting=sites".to_string()
  )));
  // Another hostname falls under the broad site only.
  assert_eq!(
    m.on_request_admitted(&req("b.local")),
    RequestDecision::Allow
  );
}

#[test]
fn without_its_own_config_the_module_adds_no_per_visitor_limit() {
  let m = RateLimitModule::new(Host::from_raw(std::ptr::null()));
  m.on_settings(ModuleSettings::default()).unwrap();
  let req = RequestView {
    method: "GET".to_string(),
    host: None,
    path: "/".to_string(),
    query: None,
    caller_ip: "203.0.113.2".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  for _ in 0..500 {
    assert_eq!(m.on_request_pre(&req), RequestDecision::Allow);
  }
}
