//! That the schema endpoint serves both documents and nothing else, so an editor
//! pointed at it cannot be handed something that is not a schema.

use super::*;
use axum::body::to_bytes;

async fn body_json(resp: Response) -> serde_json::Value {
  let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
  serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn serves_both_schemas_and_rejects_anything_else() {
  let state = Arc::new(crate::test_support::test_state());
  // The client schema describes aperio.yaml...
  let resp = config_schema_handler(State(state.clone()), Path("client".to_string())).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let doc = body_json(resp).await;
  assert!(doc["properties"]["services"].is_object(), "{doc}");
  assert!(doc["properties"]["defaults"].is_object());

  // ...and the server's settings document. The two must not be the same
  // document, which a copy-paste slip in the match arms would produce.
  let resp = config_schema_handler(State(state.clone()), Path("SERVER".to_string())).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let server = body_json(resp).await;
  assert!(server["properties"]["limits"].is_object(), "{server}");
  assert!(server["properties"]["target"].is_null());

  // Unknown kinds 404 rather than falling back to one of them.
  let resp = config_schema_handler(State(state), Path("nonsense".to_string())).await;
  assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn server_schema_omits_settings_of_inactive_modules_until_enabled() {
  let state = Arc::new(crate::test_support::test_state());

  // Disable `analytics` (top-level `uptime`) and `compression` (nested under
  // `advanced`).
  let disabled = aperio_config::ModulesSettings {
    disabled: vec!["analytics".to_string(), "compression".to_string()],
    ..Default::default()
  };
  state.modules.apply_modules(&disabled);

  let resp = config_schema_handler(State(state.clone()), Path("server".to_string())).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let doc = body_json(resp).await;
  assert!(
    doc["properties"]["uptime"].is_null(),
    "an inactive module's section must not leak into the server schema"
  );
  // A built-in feature's settings are always there.
  assert!(doc["properties"]["cache"].is_object());
  assert!(
    doc["$defs"]["Advanced"]["properties"]["compression"].is_null(),
    "inactive compression module must not leak into nested Advanced schema"
  );
  // Core settings stay present.
  assert!(doc["properties"]["limits"].is_object());
  assert!(doc["$defs"]["Advanced"]["properties"]["stream"].is_object());

  // Re-enabling both modules immediately restores their settings in the schema.
  state
    .modules
    .apply_modules(&aperio_config::ModulesSettings {
      enabled: disabled.disabled.clone(),
      ..Default::default()
    });
  let resp = config_schema_handler(State(state), Path("server".to_string())).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let restored = body_json(resp).await;
  assert!(restored["properties"]["uptime"].is_object());
  assert!(restored["$defs"]["Advanced"]["properties"]["compression"].is_object());
}
