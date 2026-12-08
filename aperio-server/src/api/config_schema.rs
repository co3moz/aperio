//! The `aperio.yaml` / `aperio-server.yaml` JSON Schemas, served to the
//! dashboard's configuration builder at
//! `GET /aperio/api/config/schema/{kind}`.
//!
//! The same documents `aperio-client` writes into `schemas/` at build time and
//! `aperio-server --print-schema` prints, derived from the shared
//! `aperio-config` types. Serving them rather than bundling a copy into the
//! dashboard is what keeps the builder honest: it describes the settings the
//! *running* server understands, so a field cannot quietly outlive or predate
//! the binary it is configuring.

use std::sync::Arc;

use axum::{
  Json,
  extract::{Path, State},
  http::StatusCode,
  response::{IntoResponse, Response},
};

use crate::state::AppState;

/// Returns the requested configuration schema: `client` for `aperio.yaml`,
/// `server` for `aperio-server.yaml`.
#[utoipa::path(get, path = "/aperio/api/config/schema/{kind}", tag = "dashboard",
  description = "JSON Schema of a configuration file, for editors and the dashboard's config builder.",
  params(("kind" = String, Path, description = "client, server, expose or expose-policy")),
  responses(
    (status = 200, description = "JSON Schema document", body = serde_json::Value),
    (status = 404, description = "Unknown schema kind")))]
pub(crate) async fn config_schema_handler(
  State(state): State<Arc<AppState>>,
  Path(kind): Path<String>,
) -> Response {
  let normalized = kind.trim().to_ascii_lowercase();
  let schema = match normalized.as_str() {
    "client" => aperio_config::schema_json(),
    "server" => aperio_config::server_schema_json(),
    "expose" => aperio_config::expose_schema_json(),
    "expose-policy" => aperio_config::expose_policy_schema_json(),
    _ => return (StatusCode::NOT_FOUND, "Unknown schema kind").into_response(),
  };
  match serde_json::from_str::<serde_json::Value>(&schema) {
    Ok(mut value) => {
      if normalized == "server" {
        let dyn_schemas = state.modules.dynamic_settings_schemas();
        if !dyn_schemas.is_empty()
          && let Some(props) = value
            .pointer_mut("/properties/modules/properties/config")
            .and_then(|v| v.as_object_mut())
        {
          let mut mod_props = serde_json::Map::new();
          for (id, s) in dyn_schemas {
            mod_props.insert(id, s);
          }
          props.insert(
            "properties".to_string(),
            serde_json::Value::Object(mod_props),
          );
        }
      }
      Json(value).into_response()
    }
    Err(e) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      format!("schema is not valid JSON: {e}"),
    )
      .into_response(),
  }
}

#[cfg(test)]
#[path = "config_schema_tests.rs"]
mod tests;
