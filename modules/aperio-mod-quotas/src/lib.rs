//! Official Aperio dynamic module: `quotas` (per-hostname/organization
//! request counter & quota enforcement).

use std::collections::BTreeMap;
use std::sync::RwLock;

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct QuotasSettings {
  /// Maximum requests allowed per host before answering 429 (0 = unlimited).
  host_request_limits: BTreeMap<String, u64>,
}

pub struct QuotasModule {
  _host: Host,
  settings: RwLock<QuotasSettings>,
  usage: RwLock<BTreeMap<String, u64>>,
}

impl AperioPlugin for QuotasModule {
  const ID: &'static str = "quotas";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_PRE | CAP_HTTP_API;
  const PRIORITY: i32 = -30;

  fn new(host: Host) -> Self {
    Self {
      _host: host,
      settings: RwLock::new(QuotasSettings::default()),
      usage: RwLock::new(BTreeMap::new()),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Per-organization and per-hostname request quota accounting".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "host_request_limits": {
            "type": "object",
            "additionalProperties": { "type": "integer", "minimum": 0 }
          }
        }
      })),
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/".to_string(),
          min_role: "viewer".to_string(),
          description: "List active quota limits and current counters".to_string(),
        },
        RouteSpec {
          method: "POST".to_string(),
          path: "/reset".to_string(),
          min_role: "admin".to_string(),
          description: "Reset in-memory quota counters".to_string(),
        },
      ],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let parsed: QuotasSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid quotas settings: {e}"))?;
    if let Ok(mut guard) = self.settings.write() {
      *guard = parsed;
    }
    Ok(())
  }

  fn on_request_pre(&self, req: &RequestView) -> RequestDecision {
    let Some(host) = req.host.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
      return RequestDecision::Allow;
    };
    let limit = self
      .settings
      .read()
      .ok()
      .and_then(|s| s.host_request_limits.get(host).copied())
      .unwrap_or(0);
    if limit == 0 {
      return RequestDecision::Allow;
    }
    if let Ok(mut counts) = self.usage.write() {
      let entry = counts.entry(host.to_string()).or_insert(0);
      if *entry >= limit {
        return RequestDecision::Deny {
          status: 429,
          body: "Quota Exceeded".to_string(),
          headers: Vec::new(),
        };
      }
      *entry += 1;
    }
    RequestDecision::Allow
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    let trimmed = req.path.trim_matches('/');
    match (req.method.as_str(), trimmed) {
      ("GET", "") => {
        let cfg = self.settings.read().map(|g| g.clone()).unwrap_or_default();
        let usage = self.usage.read().map(|g| g.clone()).unwrap_or_default();
        ApiResponse::ok_json(&serde_json::json!({
          "limits": cfg.host_request_limits,
          "usage": usage,
        }))
      }
      ("POST", "reset") => {
        if req.role != "admin" {
          return ApiResponse::forbidden("admin role required");
        }
        if let Ok(mut u) = self.usage.write() {
          u.clear();
        }
        ApiResponse::ok_json(&serde_json::json!({ "reset": true }))
      }
      _ => ApiResponse::not_found("unknown quotas endpoint"),
    }
  }
}

aperio_export_module!(QuotasModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
