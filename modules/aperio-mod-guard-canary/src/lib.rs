//! Official Aperio dynamic module: `guard-canary` (canary honeypot token
//! tripping, audit logging, and event alerts).

use std::sync::atomic::{AtomicU64, Ordering};

use aperio_sdk::prelude::*;

pub struct GuardCanaryModule {
  host: Host,
  trips: AtomicU64,
}

impl AperioPlugin for GuardCanaryModule {
  const ID: &'static str = "guard-canary";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_CLIENT_DECLARE | CAP_HTTP_API;
  const PRIORITY: i32 = -100;

  fn new(host: Host) -> Self {
    Self {
      host,
      trips: AtomicU64::new(0),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Canary honeypot token detection, audit logging, and alert emission".to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![RouteSpec {
        method: "GET".to_string(),
        path: "/".to_string(),
        min_role: "admin".to_string(),
        description: "Return total canary token trips recorded since startup".to_string(),
      }],
      i18n: Default::default(),
    }
  }

  fn on_client_declare(&self, decl: &DeclareView) -> DeclareDecision {
    if !decl.canary_token {
      return DeclareDecision::Allow;
    }
    self.trips.fetch_add(1, Ordering::Relaxed);
    let token_label = decl
      .token_name
      .as_deref()
      .or(decl.token_id.as_deref())
      .unwrap_or("canary");
    self.host.audit_log(
      decl.org_id.as_deref(),
      "canary.tripped",
      token_label,
      &decl.client_ip,
      &format!(
        "canary token '{token_label}' used by client '{}' from {}",
        decl.client_id, decl.client_ip
      ),
    );
    self.host.emit_event(
      decl.org_id.as_deref(),
      "canary_tripped",
      &serde_json::json!({
        "token_id": decl.token_id,
        "token_name": decl.token_name,
        "client_id": decl.client_id,
        "client_ip": decl.client_ip,
      }),
    );
    DeclareDecision::Veto {
      reason: "canary token cannot serve traffic".to_string(),
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    if req.method != "GET" {
      return ApiResponse::not_found("only GET / is supported");
    }
    ApiResponse::ok_json(&serde_json::json!({
      "trips_total": self.trips.load(Ordering::Relaxed),
    }))
  }
}

aperio_export_module!(GuardCanaryModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
