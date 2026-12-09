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
  /// Pinning at all: `security.token_pinning`, or a `modules.config` of its
  /// own. Loaded but unconfigured, it pins nothing, as the server never did.
  active: AtomicBool,
}

impl AperioPlugin for GuardPinningModule {
  const ID: &'static str = "guard-pinning";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_CLIENT_DECLARE | CAP_EVENTS | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      require_device_key: AtomicBool::new(false),
      active: AtomicBool::new(false),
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
    let config: PinningSettings = settings.config()?;
    // `security.token_pinning` is the server's switch for this module: on, a
    // client that announces no device key cannot be pinned, so it is refused
    // (fail closed), the way pinning has always behaved.
    let server_requires = settings
      .section::<bool>("security.token_pinning")?
      .unwrap_or(false);
    self.require_device_key.store(
      config.require_device_key || server_requires,
      Ordering::Relaxed,
    );
    self.active.store(
      server_requires || !settings.config.is_null(),
      Ordering::Relaxed,
    );
    Ok(())
  }

  fn on_client_declare(&self, decl: &DeclareView) -> DeclareDecision {
    if !self.active.load(Ordering::Relaxed) {
      return DeclareDecision::Allow;
    }
    let Some(token_id) = decl.token_id.as_deref().filter(|s| !s.is_empty()) else {
      return DeclareDecision::Allow;
    };
    let token_name = decl.token_name.as_deref().unwrap_or(token_id);
    let key_name = format!("pin:{token_id}");
    let presented = decl
      .device_key
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty());

    let refuse = |reason: String| {
      self.host.audit_log(
        decl.org_id.as_deref(),
        "token_pin_mismatch",
        token_name,
        &decl.client_ip,
        &format!("token={token_name} client={}", decl.client_id),
      );
      self.host.emit_event(
        decl.org_id.as_deref(),
        "token_pin_mismatch",
        &serde_json::json!({ "token": token_name, "client_id": decl.client_id }),
      );
      DeclareDecision::Disconnect { reason }
    };

    match (self.host.kv_get(KV_NS, &key_name), presented) {
      (Some(pinned), Some(given)) if pinned == given => DeclareDecision::Allow,
      (Some(_), Some(_)) => refuse(format!(
        "token '{token_name}' is pinned to another device key; unpin it or rotate the token to move machines"
      )),
      (Some(_), None) => refuse(format!(
        "token '{token_name}' is pinned to a device key, but the client announced none"
      )),
      (None, Some(given)) => {
        // A pin that is not written down binds nothing, so a failed write
        // refuses rather than admits: the control must not report itself
        // enabled while holding nothing.
        if self.host.kv_put(KV_NS, &key_name, given) {
          self.host.info(
            "guard-pinning",
            &format!("pinned token '{token_name}' to the connecting device"),
          );
          DeclareDecision::Allow
        } else {
          DeclareDecision::Disconnect {
            reason: format!("could not record the device pin for token '{token_name}'"),
          }
        }
      }
      (None, None) if self.require_device_key.load(Ordering::Relaxed) => refuse(
        "token pinning requires clients to announce a device key (APERIO_DEVICE_KEY)".to_string(),
      ),
      (None, None) => DeclareDecision::Allow,
    }
  }

  /// A rotated secret is a fresh trust anchor and a revoked token has none:
  /// either drops the pin, so the next client to connect with the token pins.
  fn on_event(&self, event: &EventView) {
    if !matches!(event.event.as_str(), "token_rotated" | "token_revoked") {
      return;
    }
    if let Some(id) = event.data.get("id").and_then(|v| v.as_str()) {
      let _ = self.host.kv_delete(KV_NS, &format!("pin:{id}"));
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
