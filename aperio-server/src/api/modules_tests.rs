//! The host's side of what modules ask it, through the real libraries: here,
//! that a tenant may only put into maintenance the hostnames its organization
//! may act on, which the `maintenance` module learns from `scope_allows`.

use super::*;

fn post(org: Option<&str>, hostname: &str) -> ApiRequest {
  ApiRequest {
    method: "POST".to_string(),
    path: "/".to_string(),
    query: BTreeMap::new(),
    org_id: org.map(str::to_string),
    role: "admin".to_string(),
    actor: "tester".to_string(),
    caller_ip: "127.0.0.1".to_string(),
    body: Some(serde_json::json!({ "hostname": hostname, "enabled": true }).to_string()),
    headers: Vec::new(),
  }
}

async fn call(state: &Arc<AppState>, req: ApiRequest) -> u16 {
  let modules = state.modules.clone();
  tokio::task::spawn_blocking(move || {
    modules
      .handle_api("maintenance", req, std::time::Duration::from_secs(10))
      .map(|r| r.status)
      .unwrap_or(0)
  })
  .await
  .unwrap()
}

#[tokio::test]
async fn a_tenant_may_only_put_its_own_hostnames_into_maintenance() {
  let state = Arc::new(crate::test_support::test_state());
  state.modules.attach_state(&state);
  if !crate::test_support::ensure_maintenance_module(&state) {
    return;
  }
  let fenced = state
    .org_store
    .lock()
    .await
    .create("acme", vec!["*.acme.example".to_string()], None)
    .unwrap()
    .id;
  let unfenced = state
    .org_store
    .lock()
    .await
    .create("loose", Vec::new(), None)
    .unwrap()
    .id;

  // The master may flag any hostname nothing else serves.
  assert_eq!(call(&state, post(None, "app.example.com")).await, 200);
  assert!(state.maintenance_for(Some("app.example.com")).is_some());
  // A fenced tenant may flag what its fence covers, and nothing else.
  assert_eq!(
    call(&state, post(Some(&fenced), "x.acme.example")).await,
    200
  );
  assert_eq!(
    call(&state, post(Some(&fenced), "other.example.com")).await,
    403
  );
  // An unfenced tenant needs a client of its own serving the hostname.
  assert_eq!(
    call(&state, post(Some(&unfenced), "y.example.com")).await,
    403
  );
}
