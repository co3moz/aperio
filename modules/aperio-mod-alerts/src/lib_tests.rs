//! Unit tests for the `aperio-mod-alerts` dynamic module.

use super::*;

#[test]
fn metric_sampling_and_comparisons_work() {
  let snap = MetricsSnapshot {
    total_requests: 100,
    failed_requests: 10,
    active_requests: 5,
    active_tunnels: 3,
    store_bytes: 4096,
    uptime_seconds: 60,
    services_up: vec!["api".to_string()],
    services_down: vec!["worker".to_string()],
  };
  assert_eq!(sample_metric(&snap, "error_rate_pct"), Some(10.0));
  assert_eq!(sample_metric(&snap, "services_down"), Some(1.0));
  assert!(evaluate(10.0, ">=", 10.0));
  assert!(!evaluate(10.0, ">", 10.0));
}

#[test]
fn settings_load_rules_into_state() {
  let host = Host::from_raw(std::ptr::null());
  let module = AlertsModule::new(host);
  module
    .on_settings(
      serde_json::json!({
        "rules": [
          { "id": "err", "metric": "error_rate_pct", "op": ">", "threshold": 5.0 }
        ]
      })
      .into(),
    )
    .expect("valid rules");
  let resp = module.handle_api(ApiRequest {
    method: "GET".to_string(),
    path: "/".to_string(),
    query: Default::default(),
    org_id: None,
    role: "viewer".to_string(),
    actor: "test".to_string(),
    caller_ip: "127.0.0.1".to_string(),
    body: None,
  });
  assert_eq!(resp.status, 200);
  assert!(resp.body.contains("\"err\""));
}
