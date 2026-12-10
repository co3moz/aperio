//! The gate's methods that a module decides rather than the server (`jwt`,
//! `forward`): what the module is told about a request, and what its verdict
//! becomes.
//!
//! **A module that is not running refuses.** A method nobody can decide is
//! not an open door: the visitor is turned away with a 503 naming the module,
//! held like any delegated refusal so a share link or another method still
//! gets its chance.

use std::net::IpAddr;
use std::sync::Arc;

use aperio_sdk::types::{GateRequest, GateVerdict};
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;

use crate::state::AppState;
use crate::visitor_auth::DelegatedMethod;

/// The request a delegated method is asked about.
pub(crate) struct Asked<'a> {
  pub(crate) method: &'a axum::http::Method,
  pub(crate) headers: &'a HeaderMap,
  pub(crate) uri: &'a axum::http::Uri,
  pub(crate) host: Option<&'a str>,
  pub(crate) caller_ip: IpAddr,
}

/// What the module answered for method `name`, enforced by `key` (a
/// `modules::guard` key). A module that is not running answers a refusal.
pub(crate) async fn ask(
  state: &Arc<AppState>,
  key: &str,
  name: &str,
  delegated: &DelegatedMethod,
  asked: &Asked<'_>,
  serving_client: Option<String>,
) -> GateVerdict {
  let req = GateRequest {
    method_name: name.to_string(),
    config: delegated.config.clone(),
    declared_by_client: delegated.declared_by_client,
    method: asked.method.as_str().to_string(),
    uri: asked
      .uri
      .path_and_query()
      .map(|p| p.as_str())
      .unwrap_or("/")
      .to_string(),
    host: asked.host.map(str::to_string),
    visitor_ip: asked.caller_ip.to_string(),
    headers: header_pairs(asked.headers),
    serving_client,
  };
  if let Some(verdict) = state.modules.run_gate(key, &req).await {
    return verdict;
  }
  let module = aperio_config::modules::guard_owner(key).unwrap_or("(no module)");
  tracing::warn!(
    "A `{name}` gate on {} needs the `{module}` module, which is not running; refusing",
    asked.host.unwrap_or("-")
  );
  GateVerdict::Deny {
    status: 503,
    headers: Vec::new(),
    body: format!("503 Service Unavailable - this route's access needs the `{module}` module\n"),
  }
}

/// A refusal verdict as the visitor's answer.
pub(crate) fn refusal(status: u16, headers: &[(String, String)], body: String) -> Response {
  let mut builder =
    Response::builder().status(StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN));
  for (name, value) in headers {
    builder = builder.header(name, value);
  }
  builder.body(Body::from(body)).unwrap_or_else(|_| {
    Response::builder()
      .status(StatusCode::FORBIDDEN)
      .body(Body::from("403 Forbidden"))
      .unwrap()
  })
}

/// The visitor's headers as a module may see them: the `Cookie` header with
/// Aperio's own cookies taken out, everything else as sent.
///
/// A credential addressed to Aperio (the dashboard session, a share link,
/// the affinity cookie) is not addressed to whatever decides this method,
/// the same rule the proxy applies before a request reaches a backend.
fn header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
  let mut out = Vec::with_capacity(headers.len());
  for (name, value) in headers {
    let Ok(value) = value.to_str() else {
      continue;
    };
    if name == header::COOKIE {
      let kept = super::cookies_without_aperios(value);
      if !kept.is_empty() {
        out.push((name.as_str().to_string(), kept));
      }
    } else {
      out.push((name.as_str().to_string(), value.to_string()));
    }
  }
  out
}

#[cfg(test)]
#[path = "delegated_tests.rs"]
mod tests;
