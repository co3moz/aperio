//! The edge integration's two public paths, kept where edges are configured
//! to find them and handed to the `edge` module, which answers both.
//!
//! Registered outside the dashboard session middleware: the edge proxy holds
//! only `edge.token`, which the module checks, and the endpoints must work
//! with the dashboard disabled. Without the module they answer 404, the same
//! as an edge integration that is not configured.

use axum::{
  extract::{ConnectInfo, Query, State},
  http::HeaderMap,
  response::Response,
};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use crate::state::AppState;

#[utoipa::path(get, path = "/aperio/api/edge/ask", tag = "public",
  description = "Answers 200 when the hostname is currently served, 404 otherwise. Matches Caddy's on-demand TLS `ask` contract. Requires edge.token. Served by the `edge` module.",
  params(
    ("domain" = String, Query, description = "Hostname to check"),
    ("token" = Option<String>, Query, description = "Edge token (alternative to the Authorization header)")
  ),
  responses(
    (status = 200, description = "The hostname is served"),
    (status = 400, description = "Missing or malformed domain"),
    (status = 401, description = "Missing/invalid edge token"),
    (status = 404, description = "Not served (or the feature or its module is off)")))]
pub(crate) async fn edge_ask_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Query(query): Query<BTreeMap<String, String>>,
  headers: HeaderMap,
) -> Response {
  crate::api::modules::public_module_api(&state, "edge", "/ask", query, &headers, addr).await
}

#[utoipa::path(get, path = "/aperio/api/edge/traefik", tag = "public",
  description = "Traefik dynamic configuration: one router per served hostname, pointing at this server. For Traefik's HTTP provider. Requires edge.token and edge.service_url. Served by the `edge` module.",
  params(("token" = Option<String>, Query, description = "Edge token (alternative to the Authorization header)")),
  responses(
    (status = 200, description = "Traefik dynamic configuration", body = serde_json::Value),
    (status = 401, description = "Missing/invalid edge token"),
    (status = 404, description = "The feature or its module is off"),
    (status = 503, description = "edge.service_url is not configured")))]
pub(crate) async fn edge_traefik_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  Query(query): Query<BTreeMap<String, String>>,
  headers: HeaderMap,
) -> Response {
  crate::api::modules::public_module_api(&state, "edge", "/traefik", query, &headers, addr).await
}

#[cfg(test)]
#[path = "edge_tests.rs"]
mod tests;
