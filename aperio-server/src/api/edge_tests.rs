//! The edge paths through the real `edge` library: they answer 404 without
//! the module, and with it the module's answers reach the edge, with the
//! hostname inventory the host gives it.

use super::*;
use crate::test_support::*;
use axum::http::StatusCode;

fn peer() -> ConnectInfo<SocketAddr> {
  ConnectInfo("127.0.0.1:1".parse().unwrap())
}

fn bearer(token: &str) -> HeaderMap {
  let mut h = HeaderMap::new();
  h.insert("authorization", format!("Bearer {token}").parse().unwrap());
  h
}

fn query(pairs: &[(&str, &str)]) -> Query<BTreeMap<String, String>> {
  Query(
    pairs
      .iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect(),
  )
}

#[tokio::test]
async fn without_the_edge_module_the_paths_answer_404() {
  let state = Arc::new(test_state());
  let resp = edge_ask_handler(
    State(state),
    peer(),
    query(&[("domain", "a.example.com")]),
    bearer("t"),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_edge_module_answers_ask_from_the_hosts_inventory() {
  let state = Arc::new(test_state());
  state.modules.attach_state(&state);
  let Some(path) = crate::modules::tests::compiled_cdylib("aperio_mod_edge") else {
    return;
  };
  state.modules.load_dynamic_file(&path, true).unwrap();
  let mut settings = aperio_config::server_settings::ServerSettings::default();
  settings.edge.token = Some("t0k".to_string());
  state.modules.apply_settings(&settings);
  state
    .clients
    .write()
    .await
    .insert("c1".to_string(), mock_client(Some("app.example.com"), None));

  let ask = |domain: &'static str, token: &'static str| {
    let state = state.clone();
    async move {
      edge_ask_handler(
        State(state),
        peer(),
        query(&[("domain", domain)]),
        bearer(token),
      )
      .await
      .status()
    }
  };
  assert_eq!(ask("app.example.com", "t0k").await, StatusCode::OK);
  assert_eq!(ask("other.example.com", "t0k").await, StatusCode::NOT_FOUND);
  assert_eq!(
    ask("app.example.com", "wrong").await,
    StatusCode::UNAUTHORIZED
  );
}

#[tokio::test]
async fn served_hostnames_are_sorted_deduped_and_include_offline_only_on_request() {
  let state = Arc::new(test_state());
  {
    let mut clients = state.clients.write().await;
    clients.insert("c1".to_string(), mock_client(Some("b.example.com"), None));
    clients.insert("c2".to_string(), mock_client(Some("a.example.com"), None));
    clients.insert("c3".to_string(), mock_client(Some("a.example.com"), None));
  }
  state
    .token_store
    .lock()
    .await
    .create(crate::store::tokens::TokenSpec {
      name: "offline".to_string(),
      hostnames: vec!["c.example.com".to_string(), "*".to_string()],
      ..Default::default()
    })
    .unwrap();
  let live = crate::modules::host_api::served_hostnames(&state, false).await;
  assert_eq!(live, vec!["a.example.com", "b.example.com"]);
  let all = crate::modules::host_api::served_hostnames(&state, true).await;
  assert_eq!(all, vec!["a.example.com", "b.example.com", "c.example.com"]);
}

/// A panel hostname serves the dashboard with no client behind it. Built-in
/// ACME obtains a certificate for one; the edge was never told it exists, so
/// Traefik had no router for it and Caddy refused it a certificate.
#[tokio::test]
async fn panel_hostnames_are_served_with_no_client_behind_them() {
  let mut config = test_config();
  config.dashboard_hostname = Some("panel.example.com".to_string());
  let mut state = test_state_with(config);
  {
    let mut orgs = state.org_store.lock().await;
    let org = orgs
      .create("acme", vec!["*.acme.com".to_string()], None)
      .unwrap();
    orgs
      .set_panel_hostname(&org.id, Some("aperio.acme.com".to_string()))
      .unwrap();
  }
  state.refresh_panel_hostnames().await;
  let served = crate::modules::host_api::served_hostnames(&state, false).await;
  assert_eq!(served, vec!["aperio.acme.com", "panel.example.com"]);

  // With the dashboard off there is nothing at the root of either.
  state.dashboard_enabled = false;
  let served = crate::modules::host_api::served_hostnames(&state, false).await;
  assert!(served.is_empty(), "{served:?}");
}
