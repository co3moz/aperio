//! What maintenance mode has to get right on its own: which switch or window
//! covers a hostname (exact, `*.domain`, partial label, `*`), the 503 it
//! answers with its page and `Retry-After`, expiry, and dropping a deleted
//! organization's switches. The API's organization scoping is the host's
//! and is tested in the server, through the real library.

use super::*;

fn module() -> MaintenanceModule {
  MaintenanceModule::new(Host::from_raw(std::ptr::null()))
}

fn switch(m: &MaintenanceModule, pattern: &str, flag: Flag) {
  m.flags.lock().unwrap().insert(pattern.to_string(), flag);
}

fn with_sites(m: &MaintenanceModule, yaml: &str) {
  let mut sections = std::collections::BTreeMap::new();
  sections.insert(
    "sites".to_string(),
    serde_yaml::from_str::<serde_json::Value>(yaml).unwrap(),
  );
  m.on_settings(ModuleSettings {
    config: serde_json::Value::Null,
    sections,
  })
  .unwrap();
}

#[test]
fn a_switch_covers_its_hostname_its_subdomains_or_everything() {
  let m = module();
  switch(&m, "app.example.com", Flag::default());
  switch(&m, "*.robogon.com", Flag::default());
  switch(&m, "*-pi.lab.net", Flag::default());
  let now = 1_000;
  assert!(m.flag_for(Some("app.example.com"), now).is_some());
  assert!(m.flag_for(Some("other.example.com"), now).is_none());
  assert!(m.flag_for(Some("x.robogon.com"), now).is_some());
  assert!(m.flag_for(Some("robogon.com"), now).is_none());
  assert!(m.flag_for(Some("kitchen-pi.lab.net"), now).is_some());
  assert!(m.flag_for(Some("a.kitchen-pi.lab.net"), now).is_none());
  switch(&m, "*", Flag::default());
  assert!(m.flag_for(Some("anything.at.all"), now).is_some());
}

#[test]
fn an_expired_switch_stops_applying() {
  let m = module();
  switch(
    &m,
    "app.example.com",
    Flag {
      until: Some(100),
      ..Flag::default()
    },
  );
  assert!(m.flag_for(Some("app.example.com"), 99).is_some());
  assert!(m.flag_for(Some("app.example.com"), 100).is_none());
}

#[test]
fn the_503_says_why_and_until_when_with_a_truthful_retry_after() {
  let m = module();
  switch(
    &m,
    "app.example.com",
    Flag {
      reason: Some("db upgrade".to_string()),
      until: Some(1_000),
      ..Flag::default()
    },
  );
  let (status, body, headers) = m.respond(Some("app.example.com"), 400).unwrap();
  assert_eq!(status, 503);
  assert!(body.contains("db upgrade"), "{body}");
  assert!(body.contains("Expected back at"), "{body}");
  assert!(headers.contains(&("retry-after".to_string(), "600".to_string())));

  // Open-ended: the fixed fallback, which promises nothing in particular.
  switch(&m, "b.example.com", Flag::default());
  let (_, _, headers) = m.respond(Some("b.example.com"), 400).unwrap();
  assert!(headers.contains(&("retry-after".to_string(), "300".to_string())));
  assert!(m.respond(Some("c.example.com"), 400).is_none());
}

#[test]
fn a_sites_page_and_window_answer_for_its_hostname() {
  let m = module();
  with_sites(
    &m,
    "- hostname: app.example.com\n  pages:\n    maintenance: \"<h1>Back soon: {reason}</h1>\"\n  maintenance:\n    - {from: \"00:00\", to: \"23:59\", reason: nightly}\n",
  );
  let (status, body, headers) = m.respond(Some("app.example.com"), 1_700_000_000).unwrap();
  assert_eq!(status, 503);
  assert_eq!(body, "<h1>Back soon: nightly</h1>");
  assert!(
    headers
      .iter()
      .any(|(k, v)| k == "content-type" && v.starts_with("text/html"))
  );
  assert_eq!(
    m.flag_for(Some("app.example.com"), 1_700_000_000)
      .unwrap()
      .actor,
    "schedule"
  );
  assert!(
    m.respond(Some("other.example.com"), 1_700_000_000)
      .is_none()
  );
}

#[test]
fn a_deleted_organizations_switches_are_dropped_and_others_kept() {
  let m = module();
  switch(
    &m,
    "a.acme.com",
    Flag {
      org: Some("acme".to_string()),
      ..Flag::default()
    },
  );
  switch(&m, "master.example.com", Flag::default());
  assert_eq!(m.forget_org("acme"), 1);
  assert!(m.flag_for(Some("a.acme.com"), 1).is_none());
  assert!(m.flag_for(Some("master.example.com"), 1).is_some());
}

#[test]
fn the_query_answers_the_host_asks() {
  let m = module();
  switch(&m, "app.example.com", Flag::default());
  let active = m
    .on_query(
      "maintenance.active",
      &serde_json::json!({ "host": "app.example.com" }),
    )
    .unwrap();
  assert_eq!(active["active"], true);
  let respond = m
    .on_query(
      "maintenance.respond",
      &serde_json::json!({ "host": "app.example.com" }),
    )
    .unwrap();
  assert_eq!(respond["status"], 503);
  let none = m
    .on_query(
      "maintenance.respond",
      &serde_json::json!({ "host": "other" }),
    )
    .unwrap();
  assert!(none.is_null());
  assert!(
    m.on_query("something.else", &serde_json::Value::Null)
      .is_none()
  );
}

#[test]
fn the_api_refuses_a_bad_pattern_the_master_wildcard_and_an_absurd_window() {
  let m = module();
  let req = |org: Option<&str>, body: serde_json::Value| ApiRequest {
    method: "POST".to_string(),
    path: "/".to_string(),
    query: Default::default(),
    org_id: org.map(str::to_string),
    role: "admin".to_string(),
    actor: "tester".to_string(),
    caller_ip: "127.0.0.1".to_string(),
    body: Some(body.to_string()),
    headers: Vec::new(),
  };
  let bad = m.handle_api(req(
    None,
    serde_json::json!({ "hostname": "not a host", "enabled": true }),
  ));
  assert_eq!(bad.status, 400);
  let tenant_star = m.handle_api(req(
    Some("acme"),
    serde_json::json!({ "hostname": "*", "enabled": true }),
  ));
  assert_eq!(tenant_star.status, 403);
  let absurd = m.handle_api(req(
    None,
    serde_json::json!({ "hostname": "*", "enabled": true, "ttl_seconds": MAX_TTL_SECS + 1 }),
  ));
  assert_eq!(absurd.status, 400);
  // The master's `*` needs no scope check.
  let ok = m.handle_api(req(
    None,
    serde_json::json!({ "hostname": "*", "enabled": true, "reason": "deploy" }),
  ));
  assert_eq!(ok.status, 200);
  assert!(m.flag_for(Some("x.y"), now_secs()).is_some());
  let list = m.handle_api(ApiRequest {
    method: "GET".to_string(),
    body: None,
    ..req(None, serde_json::Value::Null)
  });
  assert!(list.body.contains("\"deploy\""), "{}", list.body);
  // Switching it off again.
  let off = m.handle_api(req(
    None,
    serde_json::json!({ "hostname": "*", "enabled": false }),
  ));
  assert_eq!(off.status, 200);
  assert!(m.flag_for(Some("x.y"), now_secs()).is_none());
}

#[test]
fn every_matching_sites_window_applies_and_the_broader_page_fills_in() {
  let m = module();
  with_sites(
    &m,
    "- hostname: \"*\"\n  pages: {maintenance: \"<h1>later</h1>\"}\n  maintenance:\n    - {from: \"02:00\", to: \"04:00\", reason: everyone}\n- hostname: app.example.com\n  maintenance:\n    - {from: \"12:00\", to: \"13:00\", reason: app}\n",
  );
  let utc = |h: u32, mi: u32| {
    chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
      .unwrap()
      .and_hms_opt(h, mi, 0)
      .unwrap()
      .and_utc()
      .timestamp() as u64
  };
  let night = m.flag_for(Some("app.example.com"), utc(3, 0)).unwrap();
  assert_eq!(
    night.reason.as_deref(),
    Some("everyone"),
    "the `*` window is the app's too"
  );
  let noon = m.flag_for(Some("app.example.com"), utc(12, 30)).unwrap();
  assert_eq!(noon.reason.as_deref(), Some("app"));
  assert!(m.flag_for(Some("other.test"), utc(12, 30)).is_none());
  // The app site sets no page of its own; the broader one answers.
  let (_, body, _) = m.respond(Some("app.example.com"), utc(12, 30)).unwrap();
  assert_eq!(body, "<h1>later</h1>");
}
