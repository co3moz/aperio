//! Official Aperio dynamic module: `alerts` (metric threshold evaluator and
//! hysteresis-aware alert emitter).

use std::collections::BTreeMap;
use std::sync::RwLock;

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRule {
  pub id: String,
  /// Metric name: `total_requests`, `failed_requests`, `active_requests`,
  /// `active_tunnels`, `store_bytes`, `error_rate_pct`, or `services_down`.
  pub metric: String,
  /// Comparison operator: `>`, `>=`, `<`, `<=`, `==`.
  #[serde(default = "default_op")]
  pub op: String,
  pub threshold: f64,
  #[serde(default)]
  pub message: Option<String>,
}

fn default_op() -> String {
  ">".to_string()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct AlertsSettings {
  rules: Vec<AlertRule>,
}

#[derive(Debug, Clone, Serialize)]
struct RuleStatus {
  id: String,
  metric: String,
  op: String,
  threshold: f64,
  firing: bool,
  last_value: Option<f64>,
}

struct AlertState {
  rules: Vec<AlertRule>,
  firing: BTreeMap<String, bool>,
  last_value: BTreeMap<String, f64>,
}

pub struct AlertsModule {
  host: Host,
  state: RwLock<AlertState>,
}

fn sample_metric(snapshot: &MetricsSnapshot, metric: &str) -> Option<f64> {
  match metric {
    "total_requests" => Some(snapshot.total_requests as f64),
    "failed_requests" => Some(snapshot.failed_requests as f64),
    "active_requests" => Some(snapshot.active_requests as f64),
    "active_tunnels" => Some(snapshot.active_tunnels as f64),
    "store_bytes" => Some(snapshot.store_bytes as f64),
    "uptime_seconds" => Some(snapshot.uptime_seconds as f64),
    "services_down" => Some(snapshot.services_down.len() as f64),
    "services_up" => Some(snapshot.services_up.len() as f64),
    "error_rate_pct" => {
      if snapshot.total_requests == 0 {
        Some(0.0)
      } else {
        Some((snapshot.failed_requests as f64 / snapshot.total_requests as f64) * 100.0)
      }
    }
    _ => None,
  }
}

fn evaluate(value: f64, op: &str, threshold: f64) -> bool {
  match op {
    ">" => value > threshold,
    ">=" => value >= threshold,
    "<" => value < threshold,
    "<=" => value <= threshold,
    "==" => (value - threshold).abs() < f64::EPSILON,
    _ => value > threshold,
  }
}

impl AperioPlugin for AlertsModule {
  const ID: &'static str = "alerts";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_TICK | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      state: RwLock::new(AlertState {
        rules: Vec::new(),
        firing: BTreeMap::new(),
        last_value: BTreeMap::new(),
      }),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Threshold-based alert rules evaluator with firing/resolved transitions"
        .to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "rules": {
            "type": "array",
            "description": "Alert rules evaluated on every host tick",
            "items": {
              "type": "object",
              "required": ["id", "metric", "threshold"],
              "properties": {
                "id": { "type": "string" },
                "metric": { "type": "string" },
                "op": { "type": "string", "enum": [">", ">=", "<", "<=", "=="], "default": ">" },
                "threshold": { "type": "number" },
                "message": { "type": "string" }
              }
            }
          }
        }
      })),
      ui: None,
      ui_slots: vec![UiSlotSpec {
        slot: "overview.widgets".to_string(),
        title: "Active Alerts".to_string(),
        schema: None,
        endpoint: Some("/".to_string()),
      }],
      routes: vec![RouteSpec {
        method: "GET".to_string(),
        path: "/".to_string(),
        min_role: "viewer".to_string(),
        description: "List configured alert rules and their current firing status".to_string(),
      }],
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
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let parsed: AlertsSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid alerts settings: {e}"))?;
    if let Ok(mut guard) = self.state.write() {
      guard.rules = parsed.rules;
      let ids: std::collections::HashSet<String> =
        guard.rules.iter().map(|r| r.id.clone()).collect();
      guard.firing.retain(|k, _| ids.contains(k));
      guard.last_value.retain(|k, _| ids.contains(k));
    }
    Ok(())
  }

  fn on_tick(&self, _now_unix_ms: u64) {
    let Some(metrics) = self.host.read_metrics() else {
      return;
    };
    let mut transitions: Vec<(String, bool, f64, AlertRule)> = Vec::new();
    if let Ok(mut guard) = self.state.write() {
      let rules = guard.rules.clone();
      for rule in rules {
        let Some(val) = sample_metric(&metrics, &rule.metric) else {
          continue;
        };
        guard.last_value.insert(rule.id.clone(), val);
        let now_firing = evaluate(val, &rule.op, rule.threshold);
        let prev = guard.firing.get(&rule.id).copied().unwrap_or(false);
        if now_firing != prev {
          guard.firing.insert(rule.id.clone(), now_firing);
          transitions.push((rule.id.clone(), now_firing, val, rule));
        }
      }
    }
    for (id, firing, val, rule) in transitions {
      let event = if firing {
        "alert_triggered"
      } else {
        "alert_resolved"
      };
      self.host.emit_event(
        None,
        event,
        &serde_json::json!({
          "rule_id": id,
          "metric": rule.metric,
          "op": rule.op,
          "threshold": rule.threshold,
          "value": val,
          "message": rule.message.unwrap_or_else(|| format!("{} {} {}", rule.metric, rule.op, rule.threshold)),
        }),
      );
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" {
      return ApiResponse::not_found("only GET / is supported");
    }
    let guard = match self.state.read() {
      Ok(g) => g,
      Err(_) => return ApiResponse::text(500, "state lock poisoned"),
    };
    let statuses: Vec<RuleStatus> = guard
      .rules
      .iter()
      .map(|r| RuleStatus {
        id: r.id.clone(),
        metric: r.metric.clone(),
        op: r.op.clone(),
        threshold: r.threshold,
        firing: guard.firing.get(&r.id).copied().unwrap_or(false),
        last_value: guard.last_value.get(&r.id).copied(),
      })
      .collect();
    ApiResponse::ok_json(&serde_json::json!({
      "rules": statuses,
      "firing_count": statuses.iter().filter(|s| s.firing).count(),
    }))
  }
}

aperio_export_module!(AlertsModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
