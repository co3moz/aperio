//! Official Aperio dynamic module: `rate-limit` (per-visitor-IP token bucket
//! rate limiting).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct RateLimitSettings {
  burst: f64,
  per_second: f64,
  exempt_ips: Vec<String>,
  retry_after_secs: u64,
}

impl Default for RateLimitSettings {
  fn default() -> Self {
    Self {
      burst: 100.0,
      per_second: 10.0,
      exempt_ips: Vec::new(),
      retry_after_secs: 1,
    }
  }
}

struct Bucket {
  tokens: f64,
  last: Instant,
}

pub struct RateLimitModule {
  _host: Host,
  settings: RwLock<RateLimitSettings>,
  buckets: Mutex<HashMap<String, Bucket>>,
  rejected: AtomicU64,
}

impl AperioPlugin for RateLimitModule {
  const ID: &'static str = "rate-limit";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_PRE | CAP_HTTP_API;
  const PRIORITY: i32 = -40;

  fn new(host: Host) -> Self {
    Self {
      _host: host,
      settings: RwLock::new(RateLimitSettings::default()),
      buckets: Mutex::new(HashMap::new()),
      rejected: AtomicU64::new(0),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Per-IP token bucket rate limiting with Retry-After responses".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "burst": { "type": "number", "default": 100.0 },
          "per_second": { "type": "number", "default": 10.0 },
          "exempt_ips": { "type": "array", "items": { "type": "string" } },
          "retry_after_secs": { "type": "integer", "default": 1 }
        }
      })),
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![RouteSpec {
        method: "GET".to_string(),
        path: "/".to_string(),
        min_role: "viewer".to_string(),
        description: "Inspect active rate-limit settings and rejection counter".to_string(),
      }],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let parsed: RateLimitSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid rate-limit settings: {e}"))?;
    if let Ok(mut guard) = self.settings.write() {
      *guard = parsed;
    }
    Ok(())
  }

  fn on_request_pre(&self, req: &RequestView) -> RequestDecision {
    let cfg = self.settings.read().map(|g| g.clone()).unwrap_or_default();
    if cfg.per_second <= 0.0 || cfg.burst <= 0.0 {
      return RequestDecision::Allow;
    }
    if cfg.exempt_ips.iter().any(|ip| ip == &req.caller_ip) {
      return RequestDecision::Allow;
    }

    let now = Instant::now();
    let Ok(mut map) = self.buckets.lock() else {
      return RequestDecision::Allow;
    };
    if map.len() > 16_384 {
      map.retain(|_, b| now.duration_since(b.last).as_secs() < 120);
    }
    let bucket = map.entry(req.caller_ip.clone()).or_insert_with(|| Bucket {
      tokens: cfg.burst,
      last: now,
    });
    let elapsed = now.duration_since(bucket.last).as_secs_f64();
    bucket.tokens = (bucket.tokens + elapsed * cfg.per_second).min(cfg.burst);
    bucket.last = now;
    if bucket.tokens >= 1.0 {
      bucket.tokens -= 1.0;
      RequestDecision::Allow
    } else {
      self.rejected.fetch_add(1, Ordering::Relaxed);
      RequestDecision::Deny {
        status: 429,
        body: "Too Many Requests".to_string(),
        headers: vec![("Retry-After".to_string(), cfg.retry_after_secs.to_string())],
      }
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" {
      return ApiResponse::not_found("only GET / is supported");
    }
    let cfg = self.settings.read().map(|g| g.clone()).unwrap_or_default();
    let tracked = self.buckets.lock().map(|m| m.len()).unwrap_or(0);
    ApiResponse::ok_json(&serde_json::json!({
      "config": cfg,
      "tracked_ips": tracked,
      "rejected_total": self.rejected.load(Ordering::Relaxed),
    }))
  }
}

aperio_export_module!(RateLimitModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
