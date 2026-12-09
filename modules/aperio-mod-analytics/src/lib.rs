//! Official Aperio dynamic module: `analytics` (latency views and uptime).
//!
//! Builds, from every request a client answers (`on_request_post`), rolling
//! per-route stage timings with an anomaly verdict, the slowest endpoints by
//! p95 and minute-bucketed status trends; and keeps each service entity's
//! availability history from the host's metrics snapshot, every
//! `uptime.tick`, in its KV row `uptime`.
//!
//! The API is under `/aperio/api/modules/analytics`: `GET /stage-stats`,
//! `GET /slow-endpoints`, `GET /route-trends` and `GET /uptime`, each scoped
//! to the caller's organization. The host asks it, by query, to forget a
//! purged hostname and to export or import the uptime history of a dump.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aperio_config::server_settings::Uptime;
use aperio_sdk::prelude::*;

pub mod latency;
pub mod uptime;

use latency::{EndpointStats, RouteTrends, StageStats};
use uptime::{Availability, EntityUptime, UptimeStore};

const KV_NS: &str = "analytics";
const UPTIME_KEY: &str = "uptime";
/// How often a dirty uptime history is written, at most.
const SAVE_EVERY: Duration = Duration::from_secs(60);

fn now_secs() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_secs())
    .unwrap_or(0)
}

/// The path of a request URI, without its query.
fn path_of(uri: &str) -> &str {
  uri.split('?').next().unwrap_or(uri)
}

/// The entities the host observes, as the uptime store takes them.
pub fn live_entities(
  rows: Vec<ServiceAvailability>,
) -> HashMap<String, (Availability, Option<String>)> {
  rows
    .into_iter()
    .map(|r| {
      let status = match r.status.as_str() {
        "up" => Availability::Up,
        "degraded" => Availability::Degraded,
        _ => Availability::Down,
      };
      (r.name, (status, r.org_id))
    })
    .collect()
}

pub struct AnalyticsModule {
  host: Host,
  /// Read from storage on first use, not in `new`: the host hands the module
  /// the history an earlier release kept after loading it.
  stages: Mutex<StageStats>,
  endpoints: Mutex<EndpointStats>,
  trends: Mutex<RouteTrends>,
  uptime: Arc<Mutex<UptimeStore>>,
  tick: Arc<RwLock<Duration>>,
  /// The uptime ticker, stopped and joined when the module is dropped.
  workers: Arc<Workers>,
}

impl AnalyticsModule {
  /// The uptime history, read from storage the first time it is needed.
  fn uptime(
    host: Host,
    store: &Mutex<UptimeStore>,
  ) -> Option<std::sync::MutexGuard<'_, UptimeStore>> {
    let mut guard = store.lock().ok()?;
    if !guard.loaded {
      *guard = UptimeStore::from_json(host.kv_get(KV_NS, UPTIME_KEY).as_deref());
    }
    Some(guard)
  }

  fn save_uptime(host: Host, store: &Mutex<UptimeStore>) {
    let Ok(mut guard) = store.lock() else {
      return;
    };
    if !guard.dirty {
      return;
    }
    match serde_json::to_string(&guard.entities) {
      Ok(json) if host.kv_put(KV_NS, UPTIME_KEY, &json) => guard.dirty = false,
      _ => host.warn("analytics", "could not save the uptime history"),
    }
  }

  /// Observes availability every `uptime.tick` and saves at most every
  /// [`SAVE_EVERY`], until the module stops.
  fn start_ticker(&self) {
    let host = self.host;
    let store = self.uptime.clone();
    let tick = self.tick.clone();
    let workers = self.workers.clone();
    self.workers.spawn(move || {
      // Wakes at least every second so a changed `uptime.tick` applies at
      // once rather than after the old interval runs out.
      // The first observation comes at the first wake: uptime accrues from
      // the moment the server is up.
      let mut last_tick: Option<std::time::Instant> = None;
      let mut last_save = std::time::Instant::now();
      loop {
        let every = tick.read().map(|d| *d).unwrap_or(Duration::from_secs(10));
        if !workers.sleep(every.min(Duration::from_secs(1))) {
          break;
        }
        if last_tick.is_some_and(|t| t.elapsed() < every) {
          continue;
        }
        last_tick = Some(std::time::Instant::now());
        let live = live_entities(host.service_availability());
        if let Some(mut guard) = Self::uptime(host, &store) {
          guard.tick(now_secs(), live);
        }
        if last_save.elapsed() >= SAVE_EVERY {
          Self::save_uptime(host, &store);
          last_save = std::time::Instant::now();
        }
      }
    });
  }
}

impl Drop for AnalyticsModule {
  fn drop(&mut self) {
    self.workers.stop_and_join();
    Self::save_uptime(self.host, &self.uptime);
  }
}

impl AperioPlugin for AnalyticsModule {
  const ID: &'static str = "analytics";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_POST | CAP_HTTP_API | CAP_QUERY;

  fn new(host: Host) -> Self {
    let module = Self {
      host,
      stages: Mutex::new(StageStats::default()),
      endpoints: Mutex::new(EndpointStats::default()),
      trends: Mutex::new(RouteTrends::default()),
      uptime: Arc::new(Mutex::new(UptimeStore::default())),
      tick: Arc::new(RwLock::new(Uptime::default().tick.0)),
      workers: Arc::new(Workers::default()),
    };
    module.start_ticker();
    module
  }

  fn manifest(&self) -> Manifest {
    let route = |path: &str, description: &str| RouteSpec {
      method: "GET".to_string(),
      path: path.to_string(),
      min_role: "viewer".to_string(),
      description: description.to_string(),
    };
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Stage latency, slowest endpoints, route trends and the uptime history"
        .to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        route(
          "/stage-stats",
          "Rolling per-stage latency per route, with anomaly verdicts",
        ),
        route("/slow-endpoints", "Slowest endpoints by recent p95"),
        route(
          "/route-trends",
          "Per-route status trend over the last 30 minutes",
        ),
        route(
          "/uptime",
          "Availability per service entity, today / 7 days / 30 days",
        ),
      ],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let section: Uptime = settings.section("uptime")?.unwrap_or_default();
    if let Ok(mut guard) = self.tick.write() {
      *guard = section.tick.0.max(Duration::from_secs(1));
    }
    Ok(())
  }

  fn on_request_post(&self, tx: &TxView) {
    let host = tx.host.as_deref();
    let org = tx.org_id.as_deref();
    if !tx.stages.is_empty()
      && let Ok(mut stages) = self.stages.lock()
    {
      stages.record(host, org, &tx.stages);
    }
    if let Ok(mut endpoints) = self.endpoints.lock() {
      endpoints.record(host, path_of(&tx.uri), tx.status, tx.duration_ms, org);
    }
    if let Ok(mut trends) = self.trends.lock() {
      trends.record(host, tx.status, org, now_secs());
    }
  }

  fn on_query(&self, name: &str, input: &serde_json::Value) -> Option<serde_json::Value> {
    match name {
      // A purged hostname leaves the stage windows too.
      "analytics.forget_host" => {
        let host = input.get("host")?.as_str()?;
        let removed = self
          .stages
          .lock()
          .ok()
          .and_then(|mut s| s.routes.remove(host))
          .is_some();
        Some(serde_json::json!({ "removed": usize::from(removed) }))
      }
      "analytics.uptime_export" => {
        let guard = Self::uptime(self.host, &self.uptime)?;
        serde_json::to_value(&guard.entities).ok()
      }
      // A dump's history replaces this one and is written at once.
      "analytics.uptime_import" => {
        let entities: HashMap<String, EntityUptime> = serde_json::from_value(input.clone()).ok()?;
        let json = serde_json::to_string(&entities).ok()?;
        if !self.host.kv_put(KV_NS, UPTIME_KEY, &json) {
          return Some(serde_json::json!({ "error": "not written" }));
        }
        let mut guard = self.uptime.lock().ok()?;
        let count = entities.len();
        guard.entities = entities;
        guard.dirty = false;
        guard.loaded = true;
        Some(serde_json::json!({ "imported": count }))
      }
      _ => None,
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" {
      return ApiResponse::not_found("unknown analytics endpoint");
    }
    let org = req.org_id.as_deref();
    let rows = match req.path.trim_matches('/') {
      "stage-stats" => self
        .stages
        .lock()
        .map(|s| latency::stage_report(&s, org))
        .unwrap_or_default(),
      "slow-endpoints" => self
        .endpoints
        .lock()
        .map(|e| latency::slow_report(&e, org))
        .unwrap_or_default(),
      "route-trends" => self
        .trends
        .lock()
        .map(|t| latency::trend_report(&t, org, now_secs() / 60))
        .unwrap_or_default(),
      "uptime" => Self::uptime(self.host, &self.uptime)
        .map(|u| uptime::report(&u, org, now_secs()))
        .unwrap_or_default(),
      _ => return ApiResponse::not_found("unknown analytics endpoint"),
    };
    ApiResponse::ok_json(&rows)
  }
}

aperio_export_module!(AnalyticsModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
