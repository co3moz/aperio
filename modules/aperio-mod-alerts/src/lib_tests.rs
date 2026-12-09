//! What the alerting has to get right, on a clock the tests control: the
//! error rate over its window with its minimum and its 80% resolve point, a
//! service that stays down past the threshold, operator rules, and that the
//! module reads all of it from the server's `alerts` section.

use super::*;

fn snap(total: u64, failed: u64) -> MetricsSnapshot {
  MetricsSnapshot {
    total_requests: total,
    failed_requests: failed,
    ..Default::default()
  }
}

fn kinds(events: &[(&'static str, serde_json::Value)]) -> Vec<(String, String)> {
  events
    .iter()
    .map(|(e, d)| (e.to_string(), d["kind"].as_str().unwrap_or("").to_string()))
    .collect()
}

#[test]
fn error_rate_fires_past_its_minimum_and_resolves_at_eighty_percent() {
  let mut eval = Evaluator {
    thresholds: Thresholds {
      error_rate_pct: 10.0,
      window: Duration::from_secs(300),
      min_requests: 20,
      client_down: Duration::ZERO,
    },
    ..Default::default()
  };
  let t0 = Instant::now();
  assert!(eval.tick(&snap(0, 0), t0).is_empty());
  // Ten failures out of ten: a rate, but under the minimum, so nothing.
  assert!(
    eval
      .tick(&snap(10, 10), t0 + Duration::from_secs(15))
      .is_empty()
  );
  // 30 requests, 15 failed: 50%, fires once.
  let ev = eval.tick(&snap(30, 15), t0 + Duration::from_secs(30));
  assert_eq!(
    kinds(&ev),
    vec![("alert_triggered".into(), "error_rate".into())]
  );
  assert!(
    eval
      .tick(&snap(40, 25), t0 + Duration::from_secs(45))
      .is_empty()
  );
  // Old samples age out of the window. 9% over it is under the threshold
  // but not under 80% of it, so it does not resolve yet.
  assert!(
    eval
      .tick(&snap(1000, 100), t0 + Duration::from_secs(400))
      .is_empty()
  );
  let ev = eval.tick(&snap(1100, 109), t0 + Duration::from_secs(415));
  assert!(ev.is_empty(), "{ev:?}");
  // Then a clean stretch resolves it.
  let ev = eval.tick(&snap(1300, 109), t0 + Duration::from_secs(430));
  assert_eq!(
    kinds(&ev),
    vec![("alert_resolved".into(), "error_rate".into())]
  );
}

#[test]
fn a_service_down_past_the_threshold_alerts_once_and_resolves() {
  let mut eval = Evaluator {
    thresholds: Thresholds {
      client_down: Duration::from_secs(60),
      ..Default::default()
    },
    ..Default::default()
  };
  let with = |status: &str| MetricsSnapshot {
    services: [("api".to_string(), status.to_string())].into(),
    ..Default::default()
  };
  let t0 = Instant::now();
  assert!(eval.tick(&with("up"), t0).is_empty());
  assert!(
    eval
      .tick(&with("down"), t0 + Duration::from_secs(30))
      .is_empty()
  );
  let ev = eval.tick(&with("down"), t0 + Duration::from_secs(61));
  assert_eq!(
    kinds(&ev),
    vec![("alert_triggered".into(), "client_down".into())]
  );
  assert!(
    eval
      .tick(&with("down"), t0 + Duration::from_secs(90))
      .is_empty()
  );
  // A degraded service is connected, which is not down.
  let ev = eval.tick(&with("degraded"), t0 + Duration::from_secs(120));
  assert_eq!(
    kinds(&ev),
    vec![("alert_resolved".into(), "client_down".into())]
  );
}

#[test]
fn the_module_reads_its_section_and_fires_an_operator_rule() {
  let module = AlertsModule::new(Host::from_raw(std::ptr::null()));
  let mut sections = std::collections::BTreeMap::new();
  sections.insert(
    "alerts".to_string(),
    serde_json::json!({
      "error_rate": 0.05,
      "rules": [{ "name": "disk-filling", "metric": "store_bytes", "above": 1000 }]
    }),
  );
  module
    .on_settings(ModuleSettings {
      config: serde_json::Value::Null,
      sections,
    })
    .expect("a valid section");
  {
    let eval = module.eval.lock().unwrap();
    assert_eq!(eval.thresholds.error_rate_pct, 5.0);
    assert_eq!(eval.rules.rules().len(), 1);
  }
  let big = MetricsSnapshot {
    store_bytes: 5000,
    ..Default::default()
  };
  let ev = module.eval.lock().unwrap().tick(&big, Instant::now());
  assert_eq!(
    kinds(&ev),
    vec![("alert_triggered".into(), "disk-filling".into())]
  );

  // A rule that does not compile is refused, naming it.
  let mut bad = std::collections::BTreeMap::new();
  bad.insert(
    "alerts".to_string(),
    serde_json::json!({ "rules": [{ "name": "x", "metric": "nope", "above": 1 }] }),
  );
  let err = module
    .on_settings(ModuleSettings {
      config: serde_json::Value::Null,
      sections: bad,
    })
    .unwrap_err();
  assert!(err.contains("nope"), "{err}");
}
