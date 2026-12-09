//! Official Aperio dynamic module: `waf` (request firewall: method, path
//! regex, header regex, IP denylist, and URI length rules).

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

pub struct WafModule {
  host: Host,
  rules: RwLock<CompiledRules>,
  blocked_count: AtomicU64,
}

impl AperioPlugin for WafModule {
  const ID: &'static str = "waf";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_PRE | CAP_EXPLAIN | CAP_HTTP_API;
  const PRIORITY: i32 = -50;

  fn new(host: Host) -> Self {
    let compiled = CompiledRules::compile(WafConfig::default()).expect("default waf rules");
    Self {
      host,
      rules: RwLock::new(compiled),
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
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let cfg: WafConfig =
      serde_json::from_value(value).map_err(|e| format!("invalid waf settings: {e}"))?;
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
    RequestDecision::Allow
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
    match guard.check(&probe) {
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
