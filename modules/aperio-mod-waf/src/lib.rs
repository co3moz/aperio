//! Official Aperio dynamic module: `waf` (request firewall).
//!
//! Two sets of rules:
//! - its own `modules.config.waf` (method, path regex, header regex, IP and
//!   URI length rules), applied to every proxied request;
//! - every site's `waf` rules from the server's `sites` setting: a deny rule
//!   matching a request under its site answers `403`, a `max_body` rule a
//!   body over its limit `413`. The server validates these when they are
//!   written, refuses a route they cover while this module is not running,
//!   and enforces none of them itself.

use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use aperio_sdk::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
struct WafConfig {
  enabled: bool,
  blocked_methods: Vec<String>,
  blocked_paths: Vec<String>,
  blocked_headers: Vec<String>,
  denied_ips: Vec<String>,
  max_uri_len: usize,
  block_status: u16,
  block_body: String,
}

impl Default for WafConfig {
  fn default() -> Self {
    Self {
      enabled: true,
      blocked_methods: Vec::new(),
      blocked_paths: Vec::new(),
      blocked_headers: Vec::new(),
      denied_ips: Vec::new(),
      max_uri_len: 8192,
      block_status: 403,
      block_body: "Forbidden".to_string(),
    }
  }
}

struct CompiledRules {
  cfg: WafConfig,
  path_regexes: Vec<Regex>,
  header_regexes: Vec<Regex>,
}

impl CompiledRules {
  fn compile(cfg: WafConfig) -> Result<Self, String> {
    let mut path_regexes = Vec::with_capacity(cfg.blocked_paths.len());
    for pat in &cfg.blocked_paths {
      let re = Regex::new(pat).map_err(|e| format!("invalid waf path regex '{pat}': {e}"))?;
      path_regexes.push(re);
    }
    let mut header_regexes = Vec::with_capacity(cfg.blocked_headers.len());
    for pat in &cfg.blocked_headers {
      let re = Regex::new(pat).map_err(|e| format!("invalid waf header regex '{pat}': {e}"))?;
      header_regexes.push(re);
    }
    Ok(Self {
      cfg,
      path_regexes,
      header_regexes,
    })
  }

  fn check(&self, req: &RequestView) -> Option<String> {
    if !self.cfg.enabled {
      return None;
    }
    if self.cfg.max_uri_len > 0 && req.path.len() > self.cfg.max_uri_len {
      return Some(format!(
        "URI length {} exceeds max_uri_len {}",
        req.path.len(),
        self.cfg.max_uri_len
      ));
    }
    if self.cfg.denied_ips.iter().any(|ip| ip == &req.caller_ip) {
      return Some(format!("caller IP {} is denied", req.caller_ip));
    }
    if self
      .cfg
      .blocked_methods
      .iter()
      .any(|m| m.eq_ignore_ascii_case(&req.method))
    {
      return Some(format!("HTTP method {} is blocked", req.method));
    }
    for re in &self.path_regexes {
      if re.is_match(&req.path) {
        return Some(format!("path matched blocked pattern `{}`", re.as_str()));
      }
    }
    for (k, v) in &req.headers {
      let line = format!("{k}: {v}");
      for re in &self.header_regexes {
        if re.is_match(&line) {
          return Some(format!("header matched blocked pattern `{}`", re.as_str()));
        }
      }
    }
    None
  }
}

/// The `waf` rules of every site, most specific site first.
type SiteRules = Vec<(
  aperio_config::site_rules::SiteScope,
  Vec<aperio_config::site_rules::WafRule>,
)>;

pub struct WafModule {
  host: Host,
  rules: RwLock<CompiledRules>,
  sites: RwLock<SiteRules>,
  blocked_count: AtomicU64,
}

/// Compiles the `waf` rules of every site, each described with the site it
/// came from, the way the server names it.
fn compile_sites(sites: &[aperio_config::Site]) -> Result<SiteRules, String> {
  let mut out = Vec::new();
  for scope in aperio_config::site_rules::scopes(sites) {
    let raw = &sites[scope.index];
    if raw.waf.is_empty() {
      continue;
    }
    let shown = scope.shown(raw);
    let mut rules = Vec::with_capacity(raw.waf.len());
    for (j, rule) in raw.waf.iter().enumerate() {
      let mut compiled = aperio_config::site_rules::WafRule::compile(rule, &format!("waf[{j}]"))
        .map_err(|e| format!("{shown}: {e}"))?;
      compiled.desc = format!("{shown} {}", compiled.desc);
      rules.push(compiled);
    }
    out.push((scope, rules));
  }
  Ok(out)
}

impl WafModule {
  /// The first deny rule of a site this request falls under that it trips.
  fn site_deny(&self, req: &RequestView) -> Option<String> {
    let sites = self.sites.read().ok()?;
    sites
      .iter()
      .filter(|(scope, _)| scope.matches(req.host.as_deref(), &req.path))
      .flat_map(|(_, rules)| rules.iter())
      .find(|r| r.denies(&req.method, &req.path, &req.headers))
      .map(|r| r.desc.clone())
  }

  /// The first size rule of a site this request falls under that a body of
  /// `body_len` exceeds.
  fn site_body(&self, req: &RequestView, body_len: usize) -> Option<String> {
    let sites = self.sites.read().ok()?;
    sites
      .iter()
      .filter(|(scope, _)| scope.matches(req.host.as_deref(), &req.path))
      .flat_map(|(_, rules)| rules.iter())
      .find(|r| r.refuses_body(&req.method, &req.path, &req.headers, body_len))
      .map(|r| r.desc.clone())
  }
}

impl AperioPlugin for WafModule {
  const ID: &'static str = "waf";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 =
    CAP_SETTINGS | CAP_REQUEST_PRE | CAP_REQUEST_BODY | CAP_EXPLAIN | CAP_HTTP_API;
  const PRIORITY: i32 = -50;

  fn new(host: Host) -> Self {
    // Its own global rules are off until `modules.config.waf` sets them, so
    // loading the module changes nothing a site's rules do not ask for.
    let compiled = CompiledRules::compile(WafConfig {
      enabled: false,
      ..WafConfig::default()
    })
    .expect("default waf rules");
    Self {
      host,
      rules: RwLock::new(compiled),
      sites: RwLock::new(Vec::new()),
      blocked_count: AtomicU64::new(0),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Lightweight request firewall with IP, method, path, and header regex rules"
        .to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "enabled": { "type": "boolean", "default": true },
          "blocked_methods": { "type": "array", "items": { "type": "string" } },
          "blocked_paths": { "type": "array", "items": { "type": "string" } },
          "blocked_headers": { "type": "array", "items": { "type": "string" } },
          "denied_ips": { "type": "array", "items": { "type": "string" } },
          "max_uri_len": { "type": "integer", "default": 8192 },
          "block_status": { "type": "integer", "default": 403 },
          "block_body": { "type": "string", "default": "Forbidden" }
        }
      })),
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![RouteSpec {
        method: "GET".to_string(),
        path: "/".to_string(),
        min_role: "viewer".to_string(),
        description: "Inspect active WAF rules and total blocked request count".to_string(),
      }],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let sites: Vec<aperio_config::Site> = settings.section("sites")?.unwrap_or_default();
    let site_rules = compile_sites(&sites)?;
    if let Ok(mut guard) = self.sites.write() {
      *guard = site_rules;
    }
    let value = settings.config;
    let cfg: WafConfig = if value.is_null() {
      WafConfig {
        enabled: false,
        ..WafConfig::default()
      }
    } else {
      serde_json::from_value(value).map_err(|e| format!("invalid waf settings: {e}"))?
    };
    let compiled = CompiledRules::compile(cfg)?;
    if let Ok(mut guard) = self.rules.write() {
      *guard = compiled;
    }
    Ok(())
  }

  fn on_request_pre(&self, req: &RequestView) -> RequestDecision {
    let Ok(guard) = self.rules.read() else {
      return RequestDecision::Allow;
    };
    if let Some(reason) = guard.check(req) {
      self.blocked_count.fetch_add(1, Ordering::Relaxed);
      self
        .host
        .debug("waf", &format!("blocked {}: {reason}", req.path));
      return RequestDecision::Deny {
        status: guard.cfg.block_status,
        body: guard.cfg.block_body.clone(),
        headers: Vec::new(),
      };
    }
    drop(guard);
    if let Some(reason) = self.site_deny(req) {
      self.blocked_count.fetch_add(1, Ordering::Relaxed);
      self.host.info("waf", &format!("WAF deny: {reason}"));
      return RequestDecision::Deny {
        status: 403,
        body: "403 Forbidden - Blocked by WAF".to_string(),
        headers: Vec::new(),
      };
    }
    RequestDecision::Allow
  }

  fn on_request_body(&self, req: &RequestView, body_len: u64) -> RequestDecision {
    match self.site_body(req, body_len as usize) {
      Some(reason) => {
        self.blocked_count.fetch_add(1, Ordering::Relaxed);
        self
          .host
          .info("waf", &format!("WAF body-size deny: {reason}"));
        RequestDecision::Deny {
          status: 413,
          body: "413 Payload Too Large - Blocked by WAF".to_string(),
          headers: Vec::new(),
        }
      }
      None => RequestDecision::Allow,
    }
  }

  fn on_explain(&self, input: &ExplainInput) -> Option<ExplainStep> {
    let guard = self.rules.read().ok()?;
    let probe = RequestView {
      method: input.method.clone(),
      host: Some(input.hostname.clone()),
      path: input.path.clone(),
      query: None,
      caller_ip: "0.0.0.0".to_string(),
      headers: Vec::new(),
      content_length: None,
    };
    let blocked = guard.check(&probe);
    drop(guard);
    match blocked.or_else(|| self.site_deny(&probe)) {
      Some(reason) => Some(ExplainStep {
        stage: "waf".to_string(),
        verdict: "deny".to_string(),
        code: "waf_rule_blocked".to_string(),
        detail: reason,
        setting: Some("modules.config.waf".to_string()),
      }),
      None => Some(ExplainStep {
        stage: "waf".to_string(),
        verdict: "pass".to_string(),
        code: "waf_passed".to_string(),
        detail: "no WAF rule matched".to_string(),
        setting: Some("modules.config.waf".to_string()),
      }),
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" {
      return ApiResponse::not_found("only GET / is supported");
    }
    let Ok(guard) = self.rules.read() else {
      return ApiResponse::text(500, "state lock poisoned");
    };
    ApiResponse::ok_json(&serde_json::json!({
      "config": guard.cfg,
      "blocked_total": self.blocked_count.load(Ordering::Relaxed),
    }))
  }
}

aperio_export_module!(WafModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
