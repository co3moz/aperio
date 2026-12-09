//! Unit tests for `aperio-mod-waf`.

use super::*;

#[test]
fn waf_blocks_matching_path_and_allows_clean_requests() {
  let host = Host::from_raw(std::ptr::null());
  let m = WafModule::new(host);
  m.on_settings(
    serde_json::json!({
      "blocked_paths": ["^/wp-admin", "\\.env$"],
      "blocked_methods": ["TRACE"],
      "denied_ips": ["198.51.100.4"]
    })
    .into(),
  )
  .unwrap();

  let ok_req = RequestView {
    method: "GET".to_string(),
    host: Some("app.example.com".to_string()),
    path: "/api/health".to_string(),
    query: None,
    caller_ip: "203.0.113.10".to_string(),
    headers: Vec::new(),
    content_length: None,
  };
  assert_eq!(m.on_request_pre(&ok_req), RequestDecision::Allow);

  let bad_req = RequestView {
    path: "/.env".to_string(),
    ..ok_req
  };
  assert!(matches!(
    m.on_request_pre(&bad_req),
    RequestDecision::Deny { status: 403, .. }
  ));
}

fn with_sites(yaml: &str) -> WafModule {
  let m = WafModule::new(Host::from_raw(std::ptr::null()));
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

fn req(host: &str, method: &str, path: &str) -> RequestView {
  RequestView {
    method: method.to_string(),
    host: Some(host.to_string()),
    path: path.to_string(),
    query: None,
    caller_ip: "203.0.113.1".to_string(),
    headers: Vec::new(),
    content_length: None,
  }
}

#[test]
fn every_matching_sites_rules_apply_and_name_their_site() {
  let m = with_sites(
    "- hostname: \"*\"\n  waf: [{path: \"^/wp-admin\"}]\n- hostname: app.example.com\n  waf: [{path: \"^/admin\", methods: [POST]}]\n",
  );
  // The hostname's own rule.
  let reason = m
    .site_deny(&req("app.example.com", "POST", "/admin"))
    .unwrap();
  assert!(reason.starts_with("sites[1] (app.example.com)"), "{reason}");
  // The rule every hostname gets still applies to it.
  assert!(
    m.site_deny(&req("app.example.com", "GET", "/wp-admin/x"))
      .is_some()
  );
  // Another hostname gets only the shared rule.
  assert!(
    m.site_deny(&req("other.example.com", "POST", "/admin"))
      .is_none()
  );
  assert!(matches!(
    m.on_request_pre(&req("app.example.com", "POST", "/admin")),
    RequestDecision::Deny { status: 403, .. }
  ));
}

#[test]
fn a_size_rule_is_only_checked_against_a_body() {
  let m = with_sites("- hostname: app.example.com\n  waf: [{path: \"^/upload\", max_body: 100}]\n");
  let r = req("app.example.com", "POST", "/upload");
  assert!(matches!(m.on_request_pre(&r), RequestDecision::Allow));
  assert!(matches!(m.on_request_body(&r, 100), RequestDecision::Allow));
  assert!(matches!(
    m.on_request_body(&r, 101),
    RequestDecision::Deny { status: 413, .. }
  ));
}

#[test]
fn a_site_rule_that_cannot_work_is_refused_by_name() {
  let m = WafModule::new(Host::from_raw(std::ptr::null()));
  let mut sections = std::collections::BTreeMap::new();
  sections.insert(
    "sites".to_string(),
    serde_json::json!([{ "hostname": "app.example.com", "waf": [{ "path": "(" }] }]),
  );
  let err = m
    .on_settings(ModuleSettings {
      config: serde_json::Value::Null,
      sections,
    })
    .unwrap_err();
  assert!(err.contains("sites[0] (app.example.com)"), "{err}");
}
