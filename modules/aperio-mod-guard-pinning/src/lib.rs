//! Official Aperio dynamic module: `guard-pinning` (Trust-On-First-Use device
//! key pinning for tunnel tokens).

use std::sync::atomic::{AtomicBool, Ordering};

use aperio_sdk::prelude::*;
use serde::Deserialize;

const KV_NS: &str = "guard-pinning";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PinningSettings {
  /// When true, tokens without any announced `device_key` are also refused.
  require_device_key: bool,
}

pub struct GuardPinningModule {
  host: Host,
  require_device_key: AtomicBool,
}

impl AperioPlugin for GuardPinningModule {
  const ID: &'static str = "guard-pinning";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_CLIENT_DECLARE | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      require_device_key: AtomicBool::new(false),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Trust-on-first-use device key pinning for tunnel tokens".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "require_device_key": {
            "type": "boolean",
            "default": false,
            "description": "Reject clients that do not present a device key"
          }
        }
      })),
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/".to_string(),
          min_role: "admin".to_string(),
          description: "List pinned token-to-device-key bindings".to_string(),
        },
        RouteSpec {
          method: "DELETE".to_string(),
          path: "/{token_id}".to_string(),
          min_role: "admin".to_string(),
          description: "Clear the pinned device key for a token so a new machine may pin it"
            .to_string(),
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
    let parsed: PinningSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid guard-pinning settings: {e}"))?;
    self
      .require_device_key
      .store(parsed.require_device_key, Ordering::Relaxed);
    Ok(())
  }

  fn on_client_declare(&self, decl: &DeclareView) -> DeclareDecision {
    let Some(token_id) = decl.token_id.as_deref().filter(|s| !s.is_empty()) else {
      return DeclareDecision::Allow;
    };
    let key_name = format!("pin:{token_id}");
    let presented = decl
      .device_key
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty());

    match (self.host.kv_get(KV_NS, &key_name), presented) {
      (Some(pinned), Some(given)) if pinned == given => DeclareDecision::Allow,
      (Some(_pinned), Some(_given)) => {
        self.host.audit_log(
          decl.org_id.as_deref(),
          "guard_pinning.mismatch",
          decl.token_name.as_deref().unwrap_or(token_id),
          &decl.client_ip,
          &format!("device key mismatch for token {token_id}"),
        );
        DeclareDecision::Veto {
          reason: format!(
            "token '{token_id}' is pinned to another device key; unpin it first to move machines"
          ),
        }
      }
      (Some(_pinned), None) => DeclareDecision::Veto {
        reason: format!("token '{token_id}' is pinned to a device key, but client announced none"),
      },
      (None, Some(given)) => {
        let _ = self.host.kv_put(KV_NS, &key_name, given);
        DeclareDecision::Allow
      }
      (None, None) => {
        if self.require_device_key.load(Ordering::Relaxed) {
          DeclareDecision::Veto {
            reason: "guard-pinning requires clients to present a device key".to_string(),
          }
        } else {
          DeclareDecision::Allow
        }
      }
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.role != "admin" {
      return ApiResponse::forbidden("admin role required");
    }
    let trimmed = req.path.trim_matches('/');
    match (req.method.as_str(), trimmed) {
      ("GET", "") => {
        let pins = self.host.kv_list(KV_NS, "pin:", 500);
        ApiResponse::ok_json(&pins)
      }
      ("DELETE", token_id) if !token_id.is_empty() && !token_id.contains('/') => {
        let _ = self.host.kv_delete(KV_NS, &format!("pin:{token_id}"));
        self.host.audit_log(
          req.org_id.as_deref(),
          "guard_pinning.unpin",
          &req.actor,
          &req.caller_ip,
          &format!("unpinned token {token_id}"),
        );
        ApiResponse::ok_json(&serde_json::json!({ "unpinned": token_id }))
      }
      _ => ApiResponse::not_found("unknown guard-pinning endpoint"),
    }
  }
}

aperio_export_module!(GuardPinningModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
