//! Official Aperio dynamic module: `alerts` (threshold alerting, the webhook
//! events `alert_triggered` / `alert_resolved`).
//!
//! Configured by the server's `alerts` settings section, which the host hands
//! this module and no other:
//!
//! - **Error rate** (`alerts.error_rate`, a fraction such as `0.05`, unset =
//!   off): the share of failed proxied requests over a sliding window
//!   (`alerts.window`, default `5m`) crosses the threshold. Windows with fewer
//!   than `alerts.min_requests` (default 20) requests never alert. It resolves
//!   at 80% of the threshold, so a value hovering at the limit cannot flap.
//! - **Client down** (`alerts.client_down`, a duration, unset = off): a
//!   service entity that was seen connected stays down (or disappears) for
//!   longer than the threshold.
//! - **Rules** (`alerts.rules`): one measured quantity, one bound, and how
//!   long the condition must hold; compiled and checked by
//!   `aperio_config::alert_rules`, the same code the server refuses a bad
//!   document with.
//!
//! Evaluated on the host's module tick from its metrics snapshot. Every
//! transition is audited and emitted, so a webhook pointed at
//! `alert_triggered` becomes a pager.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aperio_config::alert_rules::{AlertRules, RuleTracker, Transition};
use aperio_sdk::prelude::*;

/// The built-in thresholds, read from the `alerts` section.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Thresholds {
  /// Failed-request percentage that fires the error-rate alert (0 = off).
  error_rate_pct: f64,
  window: Duration,
  min_requests: u64,
  /// How long a known service may stay down (zero = off).
  client_down: Duration,
}

impl Thresholds {
  fn from_section(alerts: &aperio_config::server_settings::Alerts) -> Self {
    Thresholds {
      error_rate_pct: alerts
        .error_rate
        .filter(|v| *v > 0.0)
        .map(|v| v * 100.0)
        .unwrap_or(0.0),
      window: alerts.window.0.max(Duration::from_secs(1)),
      min_requests: u64::from(alerts.min_requests),
      client_down: alerts
        .client_down
        .filter(|d| !d.is_zero())
        .map(|d| d.0)
        .unwrap_or_default(),
    }
  }
}

/// A cumulative counter sample for the sliding error-rate window.
struct Sample {
  at: Instant,
  total: u64,
  failed: u64,
}

/// Everything the alerting keeps between ticks. Pure: fed a snapshot and a
/// clock, it says which events to send, so it is testable without a host.
#[derive(Default)]
struct Evaluator {
  thresholds: Thresholds,
  rules: AlertRules,
  samples: VecDeque<Sample>,
  error_alert_active: bool,
  /// Per service entity: when it was last seen not down.
  last_ok: HashMap<String, Instant>,
  /// Per service entity: whether a down alert is outstanding.
  down_alerted: HashMap<String, bool>,
  tracker: RuleTracker,
  /// Rule names currently firing, for the module's API.
  firing: Vec<String>,
}

/// The value a rule watches, from the snapshot. `None` where the platform
/// cannot answer, which keeps the rule quiet rather than firing on a zero.
fn read_metric(snap: &MetricsSnapshot, metric: aperio_config::alert_rules::Metric) -> Option<f64> {
  use aperio_config::alert_rules::Metric;
  Some(match metric {
    Metric::ConnectedClients => snap.connected_clients as f64,
    Metric::PendingRequests => snap.pending_requests as f64,
    Metric::StoreBytes => snap.store_bytes as f64,
    Metric::RssBytes => snap.rss_bytes? as f64,
  })
}

impl Evaluator {
  /// The alerts outstanding right now, as the dashboard's overview lists them.
  fn firing_now(&self) -> Vec<serde_json::Value> {
    let entry =
      |alert: &str, detail: String| serde_json::json!({ "alert": alert, "detail": detail });
    let mut out = Vec::new();
    if self.error_alert_active {
      out.push(entry(
        "error_rate",
        format!(
          "failed requests passed {}% over {}s",
          self.thresholds.error_rate_pct,
          self.thresholds.window.as_secs()
        ),
      ));
    }
    let mut down: Vec<&String> = self
      .down_alerted
      .iter()
      .filter(|(_, alerted)| **alerted)
      .map(|(name, _)| name)
      .collect();
    down.sort();
    out.extend(
      down
        .into_iter()
        .map(|name| entry("client_down", name.clone())),
    );
    for rule in self.rules.rules() {
      if self.firing.contains(&rule.name) {
        out.push(entry(
          &rule.name,
          format!(
            "{} {} {}",
            rule.metric.as_str(),
            if rule.above { "above" } else { "below" },
            rule.threshold
          ),
        ));
      }
    }
    out
  }

  /// One beat: the events this snapshot produces, in order.
  fn tick(
    &mut self,
    snap: &MetricsSnapshot,
    now: Instant,
  ) -> Vec<(&'static str, serde_json::Value)> {
    let mut out = Vec::new();

    for rule in self.rules.rules() {
      let Some(value) = read_metric(snap, rule.metric) else {
        continue;
      };
      match self.tracker.observe(rule, value, now) {
        Some(Transition::Fired) => {
          self.firing.retain(|n| n != &rule.name);
          self.firing.push(rule.name.clone());
          out.push((
            "alert_triggered",
            serde_json::json!({
              "kind": rule.name,
              "metric": rule.metric.as_str(),
              "value": value,
              "threshold": rule.threshold,
              "direction": if rule.above { "above" } else { "below" },
              "for_secs": rule.sustain.as_secs(),
            }),
          ));
        }
        Some(Transition::Resolved) => {
          self.firing.retain(|n| n != &rule.name);
          out.push((
            "alert_resolved",
            serde_json::json!({
              "kind": rule.name,
              "metric": rule.metric.as_str(),
              "value": value,
            }),
          ));
        }
        None => {}
      }
    }

    let cfg = self.thresholds;
    if cfg.error_rate_pct > 0.0 {
      self.samples.push_back(Sample {
        at: now,
        total: snap.total_requests,
        failed: snap.failed_requests,
      });
      while self
        .samples
        .front()
        .is_some_and(|s| now.duration_since(s.at) > cfg.window)
      {
        self.samples.pop_front();
      }
      if let (Some(first), Some(last)) = (self.samples.front(), self.samples.back()) {
        let d_total = last.total.saturating_sub(first.total);
        let d_failed = last.failed.saturating_sub(first.failed);
        if d_total >= cfg.min_requests && d_total > 0 {
          let rate = d_failed as f64 / d_total as f64 * 100.0;
          if !self.error_alert_active && rate >= cfg.error_rate_pct {
            self.error_alert_active = true;
            out.push((
              "alert_triggered",
              serde_json::json!({
                "kind": "error_rate",
                "rate_pct": (rate * 10.0).round() / 10.0,
                "threshold_pct": cfg.error_rate_pct,
                "window_secs": cfg.window.as_secs(),
                "failed": d_failed,
                "total": d_total,
              }),
            ));
          } else if self.error_alert_active && rate < cfg.error_rate_pct * 0.8 {
            self.error_alert_active = false;
            out.push((
              "alert_resolved",
              serde_json::json!({
                "kind": "error_rate",
                "rate_pct": (rate * 10.0).round() / 10.0,
              }),
            ));
          }
        }
      }
    }

    if cfg.client_down > Duration::ZERO {
      for (name, status) in &snap.services {
        if status != "down" {
          self.last_ok.insert(name.clone(), now);
        } else {
          self.last_ok.entry(name.clone()).or_insert(now);
        }
      }
      let mut names: Vec<String> = self.last_ok.keys().cloned().collect();
      names.sort();
      for name in names {
        let seen_ok = self.last_ok[&name];
        let currently_ok = snap.services.get(&name).is_some_and(|s| s != "down");
        let alerted = self.down_alerted.get(&name).copied().unwrap_or(false);
        if currently_ok {
          if alerted {
            self.down_alerted.insert(name.clone(), false);
            out.push((
              "alert_resolved",
              serde_json::json!({ "kind": "client_down", "service": name }),
            ));
          }
        } else if !alerted && now.duration_since(seen_ok) >= cfg.client_down {
          self.down_alerted.insert(name.clone(), true);
          out.push((
            "alert_triggered",
            serde_json::json!({
              "kind": "client_down",
              "service": name,
              "down_secs": now.duration_since(seen_ok).as_secs(),
            }),
          ));
        }
      }
      // Forget entities that stayed down for a day past their alert, so
      // decommissioned services do not accumulate forever.
      let forget_after = cfg.client_down + Duration::from_secs(24 * 3600);
      let down_alerted = &mut self.down_alerted;
      self.last_ok.retain(|name, seen_ok| {
        let keep = now.duration_since(*seen_ok) < forget_after;
        if !keep {
          down_alerted.remove(name);
        }
        keep
      });
    }
    out
  }
}

pub struct AlertsModule {
  host: Host,
  eval: Mutex<Evaluator>,
}

impl AperioPlugin for AlertsModule {
  const ID: &'static str = "alerts";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_TICK | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      eval: Mutex::new(Evaluator::default()),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Threshold alerting: error rate, client down and operator rules".to_string(),
      requires: Vec::new(),
      // Configured by the server's `alerts` section; no settings of its own.
      settings_schema: None,
      ui: None,
      ui_slots: vec![UiSlotSpec {
        slot: "overview.widgets".to_string(),
        title: "Active Alerts".to_string(),
        schema: None,
        endpoint: Some("/firing".to_string()),
      }],
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/".to_string(),
          min_role: "viewer".to_string(),
          description: "What alerting is armed and which alerts are firing".to_string(),
        },
        RouteSpec {
          method: "GET".to_string(),
          path: "/firing".to_string(),
          min_role: "viewer".to_string(),
          description: "The alerts firing now, one entry each".to_string(),
        },
      ],
      i18n: std::collections::BTreeMap::from([(
        "tr".to_string(),
        std::collections::BTreeMap::from([(
          "Active Alerts".to_string(),
          "Aktif Alarmlar".to_string(),
        )]),
      )]),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let alerts: aperio_config::server_settings::Alerts =
      settings.section("alerts")?.unwrap_or_default();
    let rules_yaml =
      serde_yaml::to_value(&alerts.rules).map_err(|e| format!("alerts.rules: {e}"))?;
    let rules = aperio_config::alert_rules::from_section(Some(rules_yaml))?;
    for rule in rules.rules() {
      if !rule.metric.readable_here() {
        self.host.warn(
          "alerts",
          &format!(
            "rule '{}' watches {}, which cannot be read on this platform; it will never fire",
            rule.name,
            rule.metric.as_str()
          ),
        );
      }
    }
    let mut eval = self.eval.lock().map_err(|_| "alerts state poisoned")?;
    eval.thresholds = Thresholds::from_section(&alerts);
    eval.rules = rules;
    Ok(())
  }

  fn on_tick(&self, _now_unix_ms: u64) {
    let Some(snap) = self.host.read_metrics() else {
      return;
    };
    let events = match self.eval.lock() {
      Ok(mut eval) => eval.tick(&snap, Instant::now()),
      Err(_) => return,
    };
    for (event, data) in events {
      if event == "alert_triggered" {
        self.host.warn("alerts", &format!("ALERT: {data}"));
      } else {
        self.host.info("alerts", &format!("ALERT RESOLVED: {data}"));
      }
      self
        .host
        .audit_log(None, event, "system", "system", &data.to_string());
      self.host.emit_event(None, event, &data);
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" || !matches!(req.path.as_str(), "" | "/" | "/firing") {
      return ApiResponse::not_found("only GET / and GET /firing are supported");
    }
    // Alerting watches the whole server, so its answer names the services of
    // every organization: the master's to read, not a tenant's.
    if req.org_id.is_some() {
      return ApiResponse::forbidden("alerting is the server's, not an organization's");
    }
    let Ok(eval) = self.eval.lock() else {
      return ApiResponse::text(500, "alerts state poisoned");
    };
    if req.path == "/firing" {
      return ApiResponse::ok_json(&eval.firing_now());
    }
    let rules: Vec<serde_json::Value> = eval
      .rules
      .rules()
      .iter()
      .map(|r| {
        serde_json::json!({
          "name": r.name,
          "metric": r.metric.as_str(),
          "threshold": r.threshold,
          "direction": if r.above { "above" } else { "below" },
          "for_secs": r.sustain.as_secs(),
          "firing": eval.firing.contains(&r.name),
        })
      })
      .collect();
    let t = eval.thresholds;
    ApiResponse::ok_json(&serde_json::json!({
      "error_rate_pct": (t.error_rate_pct > 0.0).then_some(t.error_rate_pct),
      "window_secs": t.window.as_secs(),
      "min_requests": t.min_requests,
      "client_down_secs": (!t.client_down.is_zero()).then_some(t.client_down.as_secs()),
      "error_rate_firing": eval.error_alert_active,
      "services_down_alerted": eval
        .down_alerted
        .iter()
        .filter(|(_, v)| **v)
        .map(|(k, _)| k.clone())
        .collect::<Vec<_>>(),
      "rules": rules,
      "firing_count": eval.firing.len()
        + usize::from(eval.error_alert_active)
        + eval.down_alerted.values().filter(|v| **v).count(),
    }))
  }
}

aperio_export_module!(AlertsModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
