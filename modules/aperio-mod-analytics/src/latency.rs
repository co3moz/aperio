//! The rolling per-route windows behind the latency views: stage timings
//! with an anomaly verdict, the slowest endpoints by p95, and minute-bucketed
//! status trends. In memory only, bounded by caps so a churn of hostnames
//! cannot grow them on a long-lived server.

use aperio_sdk::STAGE_KEYS;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;

/// Rolling per-stage latency window for one route (hostname), feeding the
/// stage-statistics API: mean and standard deviation per stage plus an
/// anomaly verdict for the most recent sample. In-memory only.
pub struct StageWindow {
  /// Recent samples, one array of per-stage µs durations each (None =
  /// stage not measured for that request).
  samples: std::collections::VecDeque<[Option<u64>; 7]>,
  /// Organization serving this route (`None` = master); the dashboard filters
  /// the per-stage view to the caller's org.
  pub org_id: Option<String>,
  /// When a sample was last recorded for this route, used to evict the
  /// least-recently-used route when the route cap is hit (bounds memory
  /// under hostname churn, e.g. random preview subdomains).
  last_recorded: Instant,
}

/// Samples kept per route.
const STAGE_WINDOW_CAP: usize = 500;
/// Minimum samples before anomaly verdicts are emitted.
const STAGE_MIN_SAMPLES: usize = 20;
/// Distinct routes tracked; the least-recently-used route is evicted past
/// this so a churn of hostnames cannot grow the map without bound.
pub const STAGE_ROUTE_CAP: usize = 256;

impl StageWindow {
  fn new(org_id: Option<String>) -> Self {
    StageWindow {
      samples: std::collections::VecDeque::new(),
      org_id,
      last_recorded: Instant::now(),
    }
  }

  /// Extracts per-stage durations from a timeline and records them.
  /// Adds one request's stage durations (µs, [`STAGE_KEYS`] order).
  pub fn record(&mut self, stages: &[Option<u64>]) {
    let mut sample = [None; 7];
    for (slot, value) in sample.iter_mut().zip(stages) {
      *slot = *value;
    }
    if self.samples.len() >= STAGE_WINDOW_CAP {
      self.samples.pop_front();
    }
    self.samples.push_back(sample);
    self.last_recorded = Instant::now();
  }

  /// Per-stage statistics of the window. A stage's latest sample is
  /// anomalous when it sits more than three standard deviations above the
  /// mean of a big-enough window.
  pub fn stats(&self) -> Vec<StageRow> {
    (0..STAGE_KEYS.len())
      .map(|i| {
        let values: Vec<u64> = self.samples.iter().filter_map(|s| s[i]).collect();
        let count = values.len();
        if count == 0 {
          return StageRow {
            stage: STAGE_KEYS[i],
            count: 0,
            mean: 0.0,
            stddev: 0.0,
            last: None,
            anomalous: false,
          };
        }
        let mean = values.iter().sum::<u64>() as f64 / count as f64;
        let var = values
          .iter()
          .map(|v| {
            let d = *v as f64 - mean;
            d * d
          })
          .sum::<f64>()
          / count as f64;
        let stddev = var.sqrt();
        let last = self.samples.back().and_then(|s| s[i]);
        let anomalous = count >= STAGE_MIN_SAMPLES
          && last.is_some_and(|l| l as f64 > mean + 3.0 * stddev && l as f64 > mean * 1.5);
        StageRow {
          stage: STAGE_KEYS[i],
          count,
          mean,
          stddev,
          last,
          anomalous,
        }
      })
      .collect()
  }
}

/// One stage's statistics over the rolling window.
pub struct StageRow {
  pub stage: &'static str,
  pub count: usize,
  pub mean: f64,
  pub stddev: f64,
  pub last: Option<u64>,
  pub anomalous: bool,
}

/// All routes' stage windows, keyed by request hostname (or `*`).
#[derive(Default)]
pub struct StageStats {
  pub routes: std::collections::HashMap<String, StageWindow>,
}

impl StageStats {
  pub fn record(&mut self, host: Option<&str>, org: Option<&str>, stages: &[Option<u64>]) {
    let key = host.unwrap_or("*").to_string();
    // Bound the number of tracked routes: evict the least-recently-used one
    // before admitting a new route past the cap, so a churn of distinct
    // hostnames (wildcard/preview subdomains) cannot grow the map without
    // bound. Only runs when at capacity and a genuinely new route arrives.
    if !self.routes.contains_key(&key)
      && self.routes.len() >= STAGE_ROUTE_CAP
      && let Some(lru) = self
        .routes
        .iter()
        .min_by_key(|(_, w)| w.last_recorded)
        .map(|(k, _)| k.clone())
    {
      self.routes.remove(&lru);
    }
    let window = self
      .routes
      .entry(key)
      .or_insert_with(|| StageWindow::new(org.map(str::to_string)));
    // A route is served by one org; keep its label current.
    window.org_id = org.map(str::to_string);
    window.record(stages);
  }
}

/// Rolling latency window for one endpoint (`host|path`), feeding the
/// slowest-endpoints report. In-memory only, like the stage windows.
pub struct EndpointWindow {
  /// Durations (ms) of the most recent requests, insertion order.
  durations: std::collections::VecDeque<u64>,
  /// Lifetime request count for this endpoint since server start.
  pub count: u64,
  /// Lifetime 5xx/error count since server start.
  pub errors: u64,
  /// Organization serving this endpoint (`None` = master).
  pub org_id: Option<String>,
}

/// Samples kept per endpoint.
const ENDPOINT_WINDOW_CAP: usize = 200;
/// Distinct endpoints tracked; overflow folds into `__other`.
const ENDPOINT_KEY_CAP: usize = 300;
/// Endpoints with fewer recent samples than this are left out of the report.
pub const ENDPOINT_MIN_SAMPLES: usize = 5;

impl EndpointWindow {
  /// Latency summary over the recent window: (avg, p50, p95, max) in ms.
  pub fn summary(&self) -> (f64, u64, u64, u64) {
    if self.durations.is_empty() {
      return (0.0, 0, 0, 0);
    }
    let mut sorted: Vec<u64> = self.durations.iter().copied().collect();
    sorted.sort_unstable();
    let avg = sorted.iter().sum::<u64>() as f64 / sorted.len() as f64;
    let pick =
      |p: f64| sorted[((p * (sorted.len() - 1) as f64).round() as usize).min(sorted.len() - 1)];
    (avg, pick(0.50), pick(0.95), *sorted.last().unwrap_or(&0))
  }

  /// Recent samples in the window.
  pub fn samples(&self) -> usize {
    self.durations.len()
  }
}

/// All endpoints' latency windows, keyed `host|path` (path without query).
#[derive(Default)]
pub struct EndpointStats {
  pub endpoints: std::collections::HashMap<String, EndpointWindow>,
}

impl EndpointStats {
  /// Records one served request for the slowest-endpoints report.
  pub fn record(
    &mut self,
    host: Option<&str>,
    path: &str,
    status: u16,
    duration_ms: u64,
    org: Option<&str>,
  ) {
    let key = format!("{}|{}", host.unwrap_or("*"), path);
    let key = if self.endpoints.contains_key(&key) || self.endpoints.len() < ENDPOINT_KEY_CAP {
      key
    } else {
      "__other|__other".to_string()
    };
    let w = self.endpoints.entry(key).or_insert_with(|| EndpointWindow {
      durations: std::collections::VecDeque::new(),
      count: 0,
      errors: 0,
      org_id: org.map(str::to_string),
    });
    // A route is served by one org; keep its label current.
    w.org_id = org.map(str::to_string);
    if w.durations.len() >= ENDPOINT_WINDOW_CAP {
      w.durations.pop_front();
    }
    w.durations.push_back(duration_ms);
    w.count += 1;
    if status >= 500 {
      w.errors += 1;
    }
  }
}

/// One one-minute status-class bucket of a route's traffic.
#[derive(Clone, Copy, Default, Serialize)]
pub struct RouteTrendBucket {
  /// Minute index (unix seconds / 60) this bucket covers.
  pub minute: u64,
  pub total: u32,
  pub s2xx: u32,
  pub s3xx: u32,
  pub s4xx: u32,
  pub s5xx: u32,
}

/// Rolling minute-bucketed status trend for one route (hostname).
pub struct RouteTrend {
  buckets: VecDeque<RouteTrendBucket>,
  /// Organization serving this route (`None` = master).
  pub org_id: Option<String>,
}

/// Minute buckets kept per route.
const ROUTE_TREND_MINUTES: usize = 60;
/// Distinct routes tracked (overflow is simply not trended).
const ROUTE_TREND_CAP: usize = 100;

impl RouteTrend {
  /// The last `minutes` buckets ending at `now_minute`, gaps zero-filled,
  /// chronological. Feeds the dashboard sparklines directly.
  pub fn series(&self, minutes: usize, now_minute: u64) -> Vec<RouteTrendBucket> {
    // Defensive: never let a large `minutes` underflow the start minute (a
    // debug panic / release wrap). The window can't extend before minute 0.
    let start = (now_minute + 1).saturating_sub(minutes as u64);
    (0..minutes)
      .map(|i| {
        let minute = start + i as u64;
        self
          .buckets
          .iter()
          .find(|b| b.minute == minute)
          .copied()
          .unwrap_or(RouteTrendBucket {
            minute,
            ..Default::default()
          })
      })
      .collect()
  }
}

/// All routes' status trends, keyed by request hostname (or `*`).
#[derive(Default)]
pub struct RouteTrends {
  pub routes: HashMap<String, RouteTrend>,
}

impl RouteTrends {
  /// Records one served request into its route's current minute bucket.
  pub fn record(&mut self, host: Option<&str>, status: u16, org: Option<&str>, now: u64) {
    let key = host.unwrap_or("*").to_string();
    if !self.routes.contains_key(&key) && self.routes.len() >= ROUTE_TREND_CAP {
      return;
    }
    let trend = self.routes.entry(key).or_insert_with(|| RouteTrend {
      buckets: VecDeque::new(),
      org_id: org.map(str::to_string),
    });
    trend.org_id = org.map(str::to_string);
    let minute = now / 60;
    if trend.buckets.back().map(|b| b.minute) != Some(minute) {
      if trend.buckets.len() >= ROUTE_TREND_MINUTES {
        trend.buckets.pop_front();
      }
      trend.buckets.push_back(RouteTrendBucket {
        minute,
        ..Default::default()
      });
    }
    let b = trend.buckets.back_mut().expect("bucket just ensured");
    b.total += 1;
    match status {
      200..=299 => b.s2xx += 1,
      300..=399 => b.s3xx += 1,
      400..=499 => b.s4xx += 1,
      _ => b.s5xx += 1,
    }
  }
}

/// The stage report for `org`: one row per route, sorted by host.
pub fn stage_report(stats: &StageStats, org: Option<&str>) -> Vec<serde_json::Value> {
  let mut routes: Vec<serde_json::Value> = stats
    .routes
    .iter()
    .filter(|(_, window)| window.org_id.as_deref() == org)
    .map(|(host, window)| {
      let stages: Vec<serde_json::Value> = window
        .stats()
        .into_iter()
        .map(|row| {
          serde_json::json!({
            "stage": row.stage,
            "count": row.count,
            "mean_us": row.mean.round() as u64,
            "stddev_us": row.stddev.round() as u64,
            "last_us": row.last,
            "anomalous": row.anomalous,
          })
        })
        .collect();
      serde_json::json!({ "host": host, "stages": stages })
    })
    .collect();
  routes.sort_by(|a, b| a["host"].as_str().cmp(&b["host"].as_str()));
  routes
}

/// The slowest endpoints of `org` by p95, worst first, at most 20.
pub fn slow_report(stats: &EndpointStats, org: Option<&str>) -> Vec<serde_json::Value> {
  const TOP_N: usize = 20;
  let mut rows: Vec<serde_json::Value> = stats
    .endpoints
    .iter()
    .filter(|(_, w)| w.org_id.as_deref() == org && w.samples() >= ENDPOINT_MIN_SAMPLES)
    .map(|(key, w)| {
      let (host, path) = key.split_once('|').unwrap_or(("*", key));
      let (avg, p50, p95, max) = w.summary();
      serde_json::json!({
        "host": host,
        "path": path,
        "samples": w.samples(),
        "count": w.count,
        "errors": w.errors,
        "avg_ms": avg.round() as u64,
        "p50_ms": p50,
        "p95_ms": p95,
        "max_ms": max,
      })
    })
    .collect();
  rows.sort_by(|a, b| {
    b["p95_ms"]
      .as_u64()
      .cmp(&a["p95_ms"].as_u64())
      .then(b["avg_ms"].as_u64().cmp(&a["avg_ms"].as_u64()))
  });
  rows.truncate(TOP_N);
  rows
}

/// Every route of `org` with traffic in the last 30 minutes, busiest first.
pub fn trend_report(
  trends: &RouteTrends,
  org: Option<&str>,
  now_minute: u64,
) -> Vec<serde_json::Value> {
  const WINDOW_MINUTES: usize = 30;
  let mut routes: Vec<serde_json::Value> = trends
    .routes
    .iter()
    .filter(|(_, t)| t.org_id.as_deref() == org)
    .map(|(host, trend)| {
      let series = trend.series(WINDOW_MINUTES, now_minute);
      let (mut total, mut errors) = (0u64, 0u64);
      let buckets: Vec<serde_json::Value> = series
        .iter()
        .map(|b| {
          total += b.total as u64;
          errors += b.s5xx as u64;
          serde_json::json!({
            "total": b.total,
            "s2xx": b.s2xx,
            "s3xx": b.s3xx,
            "s4xx": b.s4xx,
            "s5xx": b.s5xx,
          })
        })
        .collect();
      let error_rate = if total > 0 {
        errors as f64 / total as f64
      } else {
        0.0
      };
      serde_json::json!({
        "host": host,
        "total": total,
        "error_rate": (error_rate * 1000.0).round() / 1000.0,
        "buckets": buckets,
      })
    })
    .filter(|r| r["total"].as_u64().unwrap_or(0) > 0)
    .collect();
  routes.sort_by(|a, b| b["total"].as_u64().cmp(&a["total"].as_u64()));
  routes
}

#[cfg(test)]
#[path = "latency_tests.rs"]
mod tests;
