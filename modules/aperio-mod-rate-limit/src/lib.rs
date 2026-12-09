//! Official Aperio dynamic module: `rate-limit`.
//!
//! - **Site route limits**: every site's `rate_limit` from the server's
//!   `sites` setting, one token bucket per site that every visitor of the
//!   matched hostname and path shares, counted after the visitor gate and the
//!   server's admission let a request through. The most specific matching site
//!   whose `methods` count the request decides; over its budget the answer is
//!   `429` with `x-aperio-limit: route; setting=sites`. The server validates
//!   these, refuses a route they cover while this module is not running, and
//!   enforces none of them itself.
//! - **An extra per-visitor bucket** (`modules.config.rate-limit`), only when
//!   configured. The server's own per-IP admission (`limits.ip_rate`) is not
//!   this module's: it guards logins and the admin API too.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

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

/// A bucket untouched for ten minutes is full again, so it can go.
const BUCKET_IDLE: Duration = Duration::from_secs(600);
/// Route buckets kept before idle ones are swept on the request path.
const ROUTE_MAP_GC_THRESHOLD: usize = 1000;

/// One site's `rate_limit`, compiled.
#[derive(Clone, Debug)]
struct RouteLimit {
  scope: aperio_config::site_rules::SiteScope,
  rps: f64,
  burst: f64,
  /// Uppercased methods the limit counts; None = every method.
  methods: Option<Vec<String>>,
  /// The bucket's name: the site's position and match, so two sites never
  /// share one and an unchanged site keeps its bucket across a change
  /// elsewhere.
  key: String,
}

impl RouteLimit {
  fn counts(&self, method: &str) -> bool {
    self
      .methods
      .as_ref()
      .is_none_or(|list| list.iter().any(|m| m.eq_ignore_ascii_case(method)))
  }
}

/// The `rate_limit` of every site that has one, most specific site first.
fn compile_routes(sites: &[aperio_config::Site]) -> Vec<RouteLimit> {
  aperio_config::site_rules::scopes(sites)
    .into_iter()
    .filter_map(|scope| {
      let rl = sites[scope.index].rate_limit.as_ref()?;
      let methods: Option<Vec<String>> = rl
        .methods
        .as_ref()
        .map(|m| m.iter().map(|s| s.trim().to_ascii_uppercase()).collect());
      let key = format!(
        "site#{}:{}:{}:{}",
        scope.index,
        scope.hostname,
        scope.path.as_deref().unwrap_or("*"),
        methods
          .as_ref()
          .map(|m| m.join(","))
          .unwrap_or_else(|| "*".to_string())
      );
      Some(RouteLimit {
        rps: rl.rps,
        // Floored at one token: a burst below one can never pay for a
        // request, and the site would answer 429 to everything.
        burst: rl.burst.unwrap_or(rl.rps).max(1.0),
        methods,
        key,
        scope,
      })
    })
    .collect()
}

/// Takes one token from `bucket`, refilled at `rps` up to `burst` since it
/// was last touched; `false` when there is none to take.
fn spend(bucket: &mut Bucket, now: Instant, rps: f64, burst: f64) -> bool {
  let elapsed = now.duration_since(bucket.last).as_secs_f64();
  bucket.tokens = (bucket.tokens + elapsed * rps).min(burst);
  bucket.last = now;
  if bucket.tokens < 1.0 {
    return false;
  }
  bucket.tokens -= 1.0;
  true
}

pub struct RateLimitModule {
  _host: Host,
  /// The extra per-visitor bucket; `None` unless configured.
  settings: RwLock<Option<RateLimitSettings>>,
  buckets: Mutex<HashMap<String, Bucket>>,
  routes: RwLock<Vec<RouteLimit>>,
  route_buckets: Mutex<HashMap<String, Bucket>>,
  rejected: AtomicU64,
}

impl RateLimitModule {
  /// Spends from the route bucket of the most specific site whose limit
  /// counts this request; `false` when that bucket is empty.
  fn route_allows(&self, host: Option<&str>, path: &str, method: &str, now: Instant) -> bool {
    let Ok(routes) = self.routes.read() else {
      return true;
    };
    let Some(limit) = routes
      .iter()
      .filter(|r| r.scope.matches(host, path))
      .find(|r| r.counts(method))
    else {
      return true;
    };
    let Ok(mut buckets) = self.route_buckets.lock() else {
      return true;
    };
    if buckets.len() > ROUTE_MAP_GC_THRESHOLD {
      buckets.retain(|_, b| now.duration_since(b.last) < BUCKET_IDLE);
    }
    let bucket = buckets.entry(limit.key.clone()).or_insert(Bucket {
      tokens: limit.burst,
      last: now,
    });
    spend(bucket, now, limit.rps, limit.burst)
  }
}

impl AperioPlugin for RateLimitModule {
  const ID: &'static str = "rate-limit";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_PRE | CAP_REQUEST_ADMITTED | CAP_HTTP_API;
  const PRIORITY: i32 = -40;

  fn new(host: Host) -> Self {
    Self {
      _host: host,
      settings: RwLock::new(None),
      buckets: Mutex::new(HashMap::new()),
      routes: RwLock::new(Vec::new()),
      route_buckets: Mutex::new(HashMap::new()),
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
    let sites: Vec<aperio_config::Site> = settings.section("sites")?.unwrap_or_default();
    if let Ok(mut guard) = self.routes.write() {
      *guard = compile_routes(&sites);
    }
    let value = settings.config;
    let parsed: Option<RateLimitSettings> = if value.is_null() {
      None
    } else {
      Some(serde_json::from_value(value).map_err(|e| format!("invalid rate-limit settings: {e}"))?)
    };
    if let Ok(mut guard) = self.settings.write() {
      *guard = parsed;
    }
    Ok(())
  }

  fn on_request_admitted(&self, req: &RequestView) -> RequestDecision {
    if self.route_allows(req.host.as_deref(), &req.path, &req.method, Instant::now()) {
      return RequestDecision::Allow;
    }
    self.rejected.fetch_add(1, Ordering::Relaxed);
    RequestDecision::Deny {
      status: 429,
      body: "429 Too Many Requests - per-site rate limit (a site's rate_limit matched this hostname and path)\n".to_string(),
      headers: vec![
        ("x-aperio-limit".to_string(), "route; setting=sites".to_string()),
        ("Retry-After".to_string(), "1".to_string()),
      ],
    }
  }

  fn on_request_pre(&self, req: &RequestView) -> RequestDecision {
    let Some(cfg) = self.settings.read().ok().and_then(|g| g.clone()) else {
      return RequestDecision::Allow;
    };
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
    let cfg = self.settings.read().ok().and_then(|g| g.clone());
    let tracked = self.buckets.lock().map(|m| m.len()).unwrap_or(0);
    let routes: Vec<serde_json::Value> = self
      .routes
      .read()
      .map(|r| {
        r.iter()
          .map(|l| serde_json::json!({ "site": l.key, "rps": l.rps, "burst": l.burst }))
          .collect()
      })
      .unwrap_or_default();
    ApiResponse::ok_json(&serde_json::json!({
      "config": cfg,
      "routes": routes,
      "tracked_ips": tracked,
      "rejected_total": self.rejected.load(Ordering::Relaxed),
    }))
  }
}

aperio_export_module!(RateLimitModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
