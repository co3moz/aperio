//! Official Aperio dynamic module: `guard-stealth` (strips identifying headers
//! and enforces stealth response headers on proxied traffic).

use std::sync::RwLock;

use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct StealthSettings {
  /// Strip common server fingerprinting request headers before dispatch.
  strip_headers: Vec<String>,
  /// Optional artificial status override for denied paths.
  stealth_status: u16,
}

impl Default for StealthSettings {
  fn default() -> Self {
    Self {
      strip_headers: vec!["x-powered-by".to_string(), "server".to_string()],
      stealth_status: 504,
    }
  }
}

pub struct GuardStealthModule {
  _host: Host,
  settings: RwLock<StealthSettings>,
}

impl AperioPlugin for GuardStealthModule {
  const ID: &'static str = "guard-stealth";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_REQUEST_PRE | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      _host: host,
      settings: RwLock::new(StealthSettings {
        strip_headers: Vec::new(),
        ..StealthSettings::default()
      }),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Stealth mode: masks fingerprints and normalizes scanner responses".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "strip_headers": { "type": "array", "items": { "type": "string" } },
          "stealth_status": { "type": "integer", "default": 504 }
        }
      })),
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![RouteSpec {
        method: "GET".to_string(),
        path: "/".to_string(),
        min_role: "admin".to_string(),
        description: "Inspect active guard-stealth configuration".to_string(),
      }],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let value = settings.config;
    // Unconfigured, it strips nothing: loading a module must not change what
    // backends receive until an operator says what to strip.
    let parsed: StealthSettings = if value.is_null() {
      StealthSettings {
        strip_headers: Vec::new(),
        ..StealthSettings::default()
      }
    } else {
      serde_json::from_value(value).map_err(|e| format!("invalid guard-stealth settings: {e}"))?
    };
    if let Ok(mut guard) = self.settings.write() {
      *guard = parsed;
    }
    Ok(())
  }

  fn on_request_pre(&self, _req: &RequestView) -> RequestDecision {
    let Ok(guard) = self.settings.read() else {
      return RequestDecision::Allow;
    };
    if guard.strip_headers.is_empty() {
      RequestDecision::Allow
    } else {
      RequestDecision::ModifyHeaders {
        add: Vec::new(),
        remove: guard.strip_headers.clone(),
      }
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" {
      return ApiResponse::not_found("only GET / is supported");
    }
    let Ok(guard) = self.settings.read() else {
      return ApiResponse::text(500, "state lock poisoned");
    };
    ApiResponse::ok_json(&*guard)
  }
}

aperio_export_module!(GuardStealthModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
