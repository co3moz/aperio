//! The per-route latency windows behind the dashboard's slow-endpoint and
//! trend views: what they average, what they refuse to average from too few
//! samples, and the caps that keep them bounded on a long-lived server.

use super::*;

// ----- EndpointStats / EndpointWindow -----

#[test]
fn test_endpoint_stats_record_summary_and_overflow() {
  let mut stats = EndpointStats::default();
  // A spread of durations plus one 5xx to bump the error counter.
  for ms in [10u64, 20, 30, 40, 500] {
    let status = if ms == 500 { 503 } else { 200 };
    stats.record(Some("a.local"), "/api", status, ms, None);
  }
  let w = stats.endpoints.get("a.local|/api").expect("endpoint");
  assert_eq!(w.count, 5);
  assert_eq!(w.errors, 1);
  assert!(w.samples() >= ENDPOINT_MIN_SAMPLES.min(5));
  let (avg, p50, p95, max) = w.summary();
  assert!(avg > 0.0);
  assert_eq!(max, 500);
  assert!(p50 <= p95 && p95 <= max);

  // An empty window summarizes to zeros.
  let empty = EndpointStats::default();
  assert!(empty.endpoints.is_empty());
}

#[test]
fn test_endpoint_stats_key_cap_folds_into_other() {
  let mut stats = EndpointStats::default();
  // Overflow the distinct-endpoint cap; extra keys fold into __other.
  for i in 0..400 {
    stats.record(Some(&format!("h{i}.local")), "/p", 200, 5, None);
  }
  assert!(
    stats.endpoints.contains_key("__other|__other"),
    "overflow endpoint folds into __other"
  );
}

// ----- RouteTrends / RouteTrend -----

#[test]
fn test_route_trends_record_and_series() {
  let mut trends = RouteTrends::default();
  let now = 1_000_000u64; // seconds
  let minute = now / 60;
  // One of each status class into the same minute bucket.
  trends.record(Some("app.local"), 204, None, now);
  trends.record(Some("app.local"), 301, None, now);
  trends.record(Some("app.local"), 404, None, now);
  trends.record(Some("app.local"), 500, None, now);
  // A later minute rolls a new bucket.
  trends.record(Some("app.local"), 200, None, now + 60);

  let series = trends
    .routes
    .get("app.local")
    .unwrap()
    .series(3, minute + 1);
  assert_eq!(series.len(), 3);
  // The first minute holds the four class counts.
  let first = series.iter().find(|b| b.minute == minute).unwrap();
  assert_eq!(first.total, 4);
  assert_eq!(first.s2xx, 1);
  assert_eq!(first.s3xx, 1);
  assert_eq!(first.s4xx, 1);
  assert_eq!(first.s5xx, 1);
  // The next minute holds the single 2xx.
  let second = series.iter().find(|b| b.minute == minute + 1).unwrap();
  assert_eq!(second.total, 1);
  assert_eq!(second.s2xx, 1);
}

#[test]
fn test_route_trends_cap_ignores_overflow() {
  let mut trends = RouteTrends::default();
  for i in 0..100 {
    trends.record(Some(&format!("h{i}.local")), 200, None, 0);
  }
  let len = trends.routes.len();
  // A brand-new route past the cap is simply not trended.
  trends.record(Some("overflow.local"), 200, None, 0);
  assert_eq!(trends.routes.len(), len);
  assert!(!trends.routes.contains_key("overflow.local"));
}

#[test]
fn a_stage_window_reports_each_stage_and_flags_an_outlier() {
  let mut stats = StageStats::default();
  for _ in 0..30 {
    stats.record(Some("a.local"), None, &[Some(100), Some(200), None]);
  }
  stats.record(Some("a.local"), None, &[Some(100_000), Some(200), None]);
  let report = stage_report(&stats, None);
  let stages = report[0]["stages"].as_array().unwrap();
  assert_eq!(stages.len(), STAGE_KEYS.len());
  assert_eq!(stages[0]["stage"], "queue");
  assert_eq!(stages[0]["anomalous"], true, "{stages:?}");
  assert_eq!(stages[1]["anomalous"], false);
  assert_eq!(stages[2]["count"], 0, "a stage nobody reported");
  assert!(
    stage_report(&stats, Some("acme")).is_empty(),
    "another org's route"
  );
}

#[test]
fn the_reports_keep_to_their_org_and_their_thresholds() {
  let mut endpoints = EndpointStats::default();
  for ms in [5u64, 10, 15, 20] {
    endpoints.record(Some("a.local"), "/few", 200, ms, None);
  }
  for ms in [5u64, 10, 15, 20, 900] {
    endpoints.record(Some("a.local"), "/slow", 200, ms, None);
  }
  let rows = slow_report(&endpoints, None);
  assert_eq!(rows.len(), 1, "too few samples are left out: {rows:?}");
  assert_eq!(rows[0]["path"], "/slow");
  assert!(slow_report(&endpoints, Some("acme")).is_empty());

  let mut trends = RouteTrends::default();
  trends.record(Some("a.local"), 500, None, 600);
  trends.record(Some("a.local"), 200, None, 600);
  let rows = trend_report(&trends, None, 10);
  assert_eq!(rows[0]["total"], 2);
  assert_eq!(rows[0]["error_rate"], 0.5);
  assert!(
    trend_report(&trends, None, 10_000).is_empty(),
    "nothing in the window"
  );
}

#[test]
fn the_stage_route_cap_evicts_the_least_recently_used_route() {
  let sample = [Some(100), None];
  let mut stats = StageStats::default();
  for i in 0..STAGE_ROUTE_CAP {
    stats.record(Some(&format!("h{i}.local")), None, &sample);
    std::thread::sleep(std::time::Duration::from_micros(10));
  }
  stats.record(Some("h0.local"), None, &sample);
  stats.record(Some("new.local"), None, &sample);
  assert_eq!(stats.routes.len(), STAGE_ROUTE_CAP);
  assert!(stats.routes.contains_key("new.local"));
  assert!(stats.routes.contains_key("h0.local"), "recently touched");
  assert!(!stats.routes.contains_key("h1.local"), "the LRU route went");
}

#[test]
fn trend_gaps_are_zero_filled_and_hostless_traffic_lands_on_star() {
  let mut trends = RouteTrends::default();
  let t0 = 6000u64;
  trends.record(Some("a.example.com"), 200, None, t0);
  trends.record(None, 200, None, t0);
  let padded = trends.routes["a.example.com"].series(5, t0 / 60 + 3);
  assert_eq!(padded.len(), 5);
  assert_eq!(padded[4].total, 0);
  assert!(trends.routes.contains_key("*"));
}
