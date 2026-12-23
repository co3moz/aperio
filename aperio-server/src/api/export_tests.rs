//! Tests for the configuration dump export/import dashboard API.

use super::*;
use crate::store::tokens::TokenSpec;
use crate::store::users::Role;
use crate::test_support::*;
use aperio_config::server_settings::ServerSettings;
use axum::extract::{ConnectInfo, Query, State};

/// The default section set (what `?include=` unset means).
fn all() -> Query<ExportQuery> {
  Query(ExportQuery { include: None })
}

/// `?include=<names>`.
fn include(names: &str) -> Query<ExportQuery> {
  Query(ExportQuery {
    include: Some(names.to_string()),
  })
}

fn import_dump(
  format_version: u32,
  tokens: Option<Vec<ApiToken>>,
  webhooks: Option<Vec<Webhook>>,
  users: Option<Vec<User>>,
  organizations: Option<Vec<Organization>>,
  settings: Option<ServerSettings>,
) -> Json<ImportDump> {
  Json(ImportDump {
    exposes: None,
    format_version,
    tokens,
    webhooks,
    users,
    settings,
    organizations,
    scaling: None,
    statistics: None,
    uptime: None,
    activity: None,
    inbox: None,
    admin_keys: None,
    ..Default::default()
  })
}

// ---- export_handler ----

#[tokio::test]
async fn export_requires_authentication() {
  let state = Arc::new(test_state());
  let resp = export_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    all(),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn export_forbidden_for_non_master_admin() {
  let state = Arc::new(test_state());
  let token = seed_session(&state, Role::Viewer, Some("bob"), None).await;
  let resp = export_handler(
    State(state),
    ConnectInfo(test_peer()),
    cookie_headers(&token),
    all(),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn export_empty_state_returns_dump() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let resp = export_handler(State(state), ConnectInfo(test_peer()), headers, all()).await;
  assert_eq!(resp.status(), StatusCode::OK);

  // Headers: JSON content-type and an attachment filename.
  let headers = resp.headers();
  assert_eq!(headers["content-type"], "application/json");
  let cd = headers["content-disposition"].to_str().unwrap();
  assert!(
    cd.starts_with("attachment; filename=\"aperio-export-"),
    "{cd}"
  );
  assert!(cd.ends_with(".json\""), "{cd}");

  let body = json_body(resp).await;
  assert_eq!(body["format_version"], FORMAT_VERSION);
  assert_eq!(body["server_version"], env!("CARGO_PKG_VERSION"));
  assert!(body["exported_at"].is_string());
  assert_eq!(body["tokens"].as_array().unwrap().len(), 0);
  assert_eq!(body["webhooks"].as_array().unwrap().len(), 0);
  assert_eq!(body["users"].as_array().unwrap().len(), 0);
  assert_eq!(body["organizations"].as_array().unwrap().len(), 0);
  assert!(body["settings"].is_object());
}

#[tokio::test]
async fn export_includes_seeded_data() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  // Seed an organization so the dump has a non-empty section.
  state
    .org_store
    .lock()
    .await
    .create("acme", Vec::new(), None)
    .unwrap();

  let resp = export_handler(State(state), ConnectInfo(test_peer()), headers, all()).await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = json_body(resp).await;
  let orgs = body["organizations"].as_array().unwrap();
  assert_eq!(orgs.len(), 1);
  assert_eq!(orgs[0]["name"], "acme");
}

// ---- import_handler ----

#[tokio::test]
async fn import_requires_authentication() {
  let state = Arc::new(test_state());
  let resp = import_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    import_dump(FORMAT_VERSION, None, None, None, None, None),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn import_forbidden_for_non_master_admin() {
  let state = Arc::new(test_state());
  let token = seed_session(&state, Role::Viewer, Some("bob"), None).await;
  let resp = import_handler(
    State(state),
    ConnectInfo(test_peer()),
    cookie_headers(&token),
    import_dump(FORMAT_VERSION, None, None, None, None, None),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn import_rejects_unsupported_format_version() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let resp = import_handler(
    State(state),
    ConnectInfo(test_peer()),
    headers,
    import_dump(FORMAT_VERSION + 1, None, None, None, None, None),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
  let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
    .await
    .unwrap();
  let text = String::from_utf8(bytes.to_vec()).unwrap();
  assert!(text.contains("Unsupported format_version"), "{text}");
}

#[tokio::test]
async fn import_rejects_settings_the_server_cannot_honour() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let settings = ServerSettings::from_yaml(
    "limits:
  tunnels: 4
cache:
  size: 0
",
  )
  .unwrap();
  let resp = import_handler(
    State(state),
    ConnectInfo(test_peer()),
    headers,
    import_dump(FORMAT_VERSION, None, None, None, None, Some(settings)),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
  let body = json_body(resp).await;
  assert_eq!(body["failed_section"], "settings");
  assert!(
    body["error"].as_str().unwrap().starts_with("cache.size"),
    "{body}"
  );
  assert_eq!(
    crate::live::current().limits.tunnels,
    ServerSettings::default().limits.tunnels,
    "a refused document changes nothing"
  );
}

#[tokio::test]
async fn import_no_sections_is_ok_with_empty_counts() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let resp = import_handler(
    State(state),
    ConnectInfo(test_peer()),
    headers,
    import_dump(FORMAT_VERSION, None, None, None, None, None),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = json_body(resp).await;
  assert_eq!(body["imported"].as_object().unwrap().len(), 0);
}

#[tokio::test]
async fn importing_users_revokes_sessions_bound_to_old_user_rows() {
  let state = Arc::new(test_state());
  let user = state
    .users
    .lock()
    .await
    .create("old-admin", "long-password", Role::Admin, None)
    .unwrap();
  let token = seed_session(&state, Role::Admin, Some(&user.username), None).await;
  assert!(
    crate::auth::resolve_caller(&state, &cookie_headers(&token))
      .await
      .is_some()
  );

  let response = import_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    admin_headers(&state).await,
    import_dump(FORMAT_VERSION, None, None, Some(Vec::new()), None, None),
  )
  .await;
  assert_eq!(response.status(), StatusCode::OK);
  assert!(state.sessions.lock().await.get(&token).is_none());
  assert!(
    crate::auth::resolve_caller(&state, &cookie_headers(&token))
      .await
      .is_none()
  );
}

#[tokio::test]
async fn import_all_sections_applies_and_reports_counts() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  // Valid settings plus every store section (empty vectors still exercise
  // each `if let Some(..)` import branch and record a count key).
  let settings = ServerSettings::from_yaml(
    "limits:
  tunnels: 4
",
  )
  .unwrap();
  let resp = import_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    headers,
    import_dump(
      FORMAT_VERSION,
      Some(Vec::new()),
      Some(Vec::new()),
      Some(Vec::new()),
      Some(Vec::new()),
      Some(settings),
    ),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = json_body(resp).await;
  let imported = body["imported"].as_object().unwrap();
  assert_eq!(imported["tokens"], 0);
  assert_eq!(imported["webhooks"], 0);
  assert_eq!(imported["users"], 0);
  assert_eq!(imported["organizations"], 0);
  assert_eq!(imported["settings"], 1, "one setting moved");
  assert_eq!(crate::live::current().limits.tunnels, 4);
  assert_eq!(state.config().max_tunnels, 4);
}

// ---- Section selection ----

#[tokio::test]
async fn the_default_dump_is_the_configuration_sections() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let body =
    json_body(export_handler(State(state), ConnectInfo(test_peer()), headers, all()).await).await;
  // What this endpoint always wrote, so a script that predates `include`
  // keeps getting it.
  for key in [
    "tokens",
    "webhooks",
    "users",
    "organizations",
    "scaling",
    "settings",
  ] {
    assert!(!body[key].is_null(), "{key} missing from the default dump");
  }
  // And what it did not: history is opt-in.
  for key in ["statistics", "uptime", "activity", "inbox", "admin_keys"] {
    assert!(body[key].is_null(), "{key} should be opt-in");
  }
}

#[tokio::test]
async fn include_selects_exactly_what_was_asked_for() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let body = json_body(
    export_handler(
      State(state),
      ConnectInfo(test_peer()),
      headers,
      include("statistics, uptime"),
    )
    .await,
  )
  .await;
  assert!(body["statistics"].is_object());
  assert!(body["uptime"].is_object());
  assert!(body["tokens"].is_null());
  assert_eq!(
    body["sections"].as_array().unwrap().len(),
    2,
    "the dump says what it holds"
  );
}

#[tokio::test]
async fn a_misspelled_section_is_refused_rather_than_dropped() {
  // Silently ignoring it would hand back a backup missing exactly the thing
  // that was asked for, which is the one way a backup must not fail.
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let resp = export_handler(
    State(state),
    ConnectInfo(test_peer()),
    headers,
    include("tokens,statistic"),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
  let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
    .await
    .unwrap();
  let text = String::from_utf8(bytes.to_vec()).unwrap();
  assert!(text.contains("statistic"), "{text}");
  assert!(text.contains("statistics"), "names the known ones: {text}");
}

#[tokio::test]
async fn without_organizations_only_masters_rows_travel() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  let org = state
    .org_store
    .lock()
    .await
    .create("acme", Vec::new(), None)
    .unwrap()
    .id;
  {
    let mut tokens = state.token_store.lock().await;
    tokens
      .create(TokenSpec {
        name: "master-one".into(),
        ..Default::default()
      })
      .expect("the test store can be written to");
    tokens
      .create(TokenSpec {
        name: "acme-one".into(),
        org_id: Some(org.clone()),
        ..Default::default()
      })
      .expect("the test store can be written to");
  }
  state
    .persistent_stats
    .lock()
    .await
    .record_request(true, 1, 2, 3, Some(&org));

  // Without the organizations section, a child org's rows would land on a
  // server where that organization does not exist.
  let body = json_body(
    export_handler(
      State(state.clone()),
      ConnectInfo(test_peer()),
      headers.clone(),
      include("tokens,statistics"),
    )
    .await,
  )
  .await;
  let tokens = body["tokens"].as_array().unwrap();
  assert_eq!(tokens.len(), 1);
  assert_eq!(tokens[0]["name"], "master-one");
  assert!(
    body["statistics"]["by_org"][&org].is_null(),
    "the org's slice went with it"
  );
  // The global aggregate is this server's own total, not an organization's,
  // so it stays.
  assert_eq!(body["statistics"]["total_requests"], 1);

  // Ask for the organizations too and everything travels.
  let body = json_body(
    export_handler(
      State(state),
      ConnectInfo(test_peer()),
      headers,
      include("tokens,statistics,organizations"),
    )
    .await,
  )
  .await;
  assert_eq!(body["tokens"].as_array().unwrap().len(), 2);
  assert!(body["statistics"]["by_org"][&org].is_object());
}

#[tokio::test]
async fn a_dump_of_history_imports_back() {
  let state = Arc::new(test_state());
  let headers = admin_headers(&state).await;
  state
    .persistent_stats
    .lock()
    .await
    .record_request(true, 10, 20, 30, None);
  let exported = json_body(
    export_handler(
      State(state.clone()),
      ConnectInfo(test_peer()),
      headers.clone(),
      include("statistics"),
    )
    .await,
  )
  .await;

  // A fresh server reads it back and has the history.
  let target = Arc::new(test_state());
  let target_headers = admin_headers(&target).await;
  let dump: ImportDump = serde_json::from_value(exported).unwrap();
  let resp = import_handler(
    State(target.clone()),
    ConnectInfo(test_peer()),
    target_headers,
    Json(dump),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  assert_eq!(target.persistent_stats.lock().await.lifetime_requests(), 1);
}

#[tokio::test]
async fn expose_rules_and_policies_round_trip_through_a_scoped_dump() {
  use aperio_config::{
    expose::{
      ExposeLimits, ExposeListener, ExposeProtocol, ExposeResource, ExposeSource, ExposeSpec,
    },
    expose_policy::{ExposeAllocation, ExposePolicy},
  };

  let source = Arc::new(test_state());
  let source_headers = admin_headers(&source).await;
  let resource = ExposeResource {
    id: "expose-backup-test".into(),
    revision: 4,
    source: ExposeSource::Api,
    spec: ExposeSpec {
      org_id: "master".into(),
      tunnel: "offline_target".into(),
      listener: ExposeListener {
        address: "127.0.0.1".parse().unwrap(),
        port: 24080,
        protocol: ExposeProtocol::Tcp,
      },
      enabled: false,
      limits: ExposeLimits::defaults(ExposeProtocol::Tcp),
      allowed_ips: vec!["192.0.2.0/24".into()],
      advertised_host: Some("edge.example.test".into()),
      declared_by: None,
    },
  };
  let policy = ExposePolicy {
    org_id: "master".into(),
    revision: 2,
    allocations: vec![ExposeAllocation {
      address: "127.0.0.1".parse().unwrap(),
      protocol: ExposeProtocol::Tcp,
      first_port: 24080,
      last_port: 24089,
    }],
    reserved: vec![],
    max_rules: 3,
    max_tcp_connections: 30,
    max_udp_sessions: 40,
    ingress_bytes_per_second: 50_000,
    egress_bytes_per_second: 60_000,
  };
  {
    let mut manager = source.exposes.lock().await;
    let mut document = manager.store.document.clone();
    document.resources.push(resource.clone());
    document.policies.push(policy.clone());
    manager.replace(&source, document, false).await.unwrap();
  }

  let exported = json_body(
    export_handler(
      State(source),
      ConnectInfo(test_peer()),
      source_headers,
      include("exposes"),
    )
    .await,
  )
  .await;
  assert_eq!(exported["exposes"]["resources"][0]["id"], resource.id);
  assert_eq!(
    exported["exposes"]["policies"][0]["revision"],
    policy.revision
  );

  let target = Arc::new(test_state());
  let response = import_handler(
    State(target.clone()),
    ConnectInfo(test_peer()),
    admin_headers(&target).await,
    Json(serde_json::from_value(exported).unwrap()),
  )
  .await;
  assert_eq!(response.status(), StatusCode::OK);
  let manager = target.exposes.lock().await;
  assert_eq!(manager.store.document.resources, [resource]);
  assert_eq!(manager.store.document.policies, [policy]);
}

/// A minimal inbox row for the history-section tests.
fn inbox_entry(id: &str) -> crate::store::inbox::InboxEntry {
  crate::store::inbox::InboxEntry {
    id: id.to_string(),
    timestamp: chrono::Local::now().to_rfc3339(),
    method: "POST".to_string(),
    uri: "/hook".to_string(),
    host: None,
    headers: Vec::new(),
    body: None,
    body_truncated: false,
    status: 200,
    service: None,
    org_id: None,
  }
}

#[tokio::test]
async fn the_history_sections_travel_and_stay_org_fenced() {
  // The three history sections nobody exports until a migration: uptime,
  // inbox and admin keys. Each carries an org_id, so leaving organizations
  // out of the dump must drop the tenant rows, not orphan them.
  let state = Arc::new(test_state());
  state.modules.attach_state(&state);
  if !crate::test_support::ensure_analytics_module(&state) {
    return;
  }
  let headers = admin_headers(&state).await;
  let org = state
    .org_store
    .lock()
    .await
    .create("acme", Vec::new(), None)
    .unwrap()
    .id;
  {
    let mut live = std::collections::HashMap::new();
    live.insert(
      "host:master.example".to_string(),
      (crate::store::uptime::Availability::Up, None),
    );
    live.insert(
      "host:acme.example".to_string(),
      (crate::store::uptime::Availability::Up, Some(org.clone())),
    );
    let entities: std::collections::HashMap<String, serde_json::Value> = live
      .into_iter()
      .map(
        |(name, (_, org)): (String, (crate::store::uptime::Availability, Option<String>))| {
          (
            name,
            serde_json::json!({"status": "up", "last_seen": 1, "org_id": org, "days": {}}),
          )
        },
      )
      .collect();
    state.modules.query(
      "analytics",
      "analytics.uptime_import",
      &serde_json::to_value(entities).unwrap(),
    );
  }
  {
    // The inbox is the `inbox` module's storage; a dump reads it from there.
    let mut master_row = inbox_entry("m1");
    master_row.org_id = None;
    let mut org_row = inbox_entry("a1");
    org_row.org_id = Some(org.clone());
    let rows: Vec<(String, String)> = [master_row, org_row]
      .iter()
      .map(|e| {
        (
          crate::store::inbox::module_key(e),
          serde_json::to_string(e).unwrap(),
        )
      })
      .collect();
    assert!(state.modules.module_kv_replace("inbox", "e:", &rows));
  }
  {
    let mut keys = state.admin_key_store.lock().await;
    keys.create(
      "master-key".into(),
      Role::Admin,
      crate::store::grants::GrantOrg::Master,
      None,
    );
    keys.create(
      "acme-key".into(),
      Role::Admin,
      crate::store::grants::GrantOrg::Child(org.clone()),
      None,
    );
  }

  // With organizations: both sides of every section travel.
  let full = json_body(
    export_handler(
      State(state.clone()),
      ConnectInfo(test_peer()),
      headers.clone(),
      include("organizations,uptime,inbox,admin_keys"),
    )
    .await,
  )
  .await;
  assert_eq!(full["uptime"].as_object().unwrap().len(), 2);
  assert_eq!(full["inbox"].as_array().unwrap().len(), 2);
  assert_eq!(full["admin_keys"].as_array().unwrap().len(), 2);

  // Without them: only master's rows.
  let fenced = json_body(
    export_handler(
      State(state.clone()),
      ConnectInfo(test_peer()),
      headers,
      include("uptime,inbox,admin_keys"),
    )
    .await,
  )
  .await;
  assert_eq!(fenced["uptime"].as_object().unwrap().len(), 1);
  assert_eq!(fenced["inbox"].as_array().unwrap().len(), 1);
  assert_eq!(fenced["admin_keys"].as_array().unwrap().len(), 1);

  // And a fresh server imports the full dump back, every section applied.
  let target = Arc::new(test_state());
  target.modules.attach_state(&target);
  assert!(crate::test_support::ensure_analytics_module(&target));
  let target_headers = admin_headers(&target).await;
  let dump: ImportDump = serde_json::from_value(full).unwrap();
  let resp = import_handler(
    State(target.clone()),
    ConnectInfo(test_peer()),
    target_headers,
    Json(dump),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let restored = target
    .modules
    .query(
      "analytics",
      "analytics.uptime_export",
      &serde_json::Value::Null,
    )
    .unwrap();
  assert_eq!(restored.as_object().unwrap().len(), 2);
  assert_eq!(target.modules.module_kv_list("inbox", "e:").len(), 2);
  assert_eq!(target.admin_key_store.lock().await.list().len(), 2);
}

#[tokio::test]
async fn the_activity_rings_travel_with_a_dump() {
  // They are history, like the statistics and the uptime beside them, and a
  // restore that carries those and not this leaves the two-hour and one-day
  // charts blank on a server whose every other number came across.
  let state = Arc::new(test_state());
  let now = crate::store::tokens::now_secs();
  {
    let mut activity = state.activity.lock().await;
    activity.record(None, false, now);
    activity.record(None, true, now);
    activity.record(Some("acme"), false, now);
  }
  let headers = admin_headers(&state).await;
  let body = json_body(
    export_handler(
      State(state.clone()),
      ConnectInfo(test_peer()),
      headers,
      include("activity, organizations"),
    )
    .await,
  )
  .await;
  assert!(body["activity"].is_object(), "got {body}");

  // Into a server that has served nothing.
  let target = Arc::new(test_state());
  let dump: ImportDump = serde_json::from_value(body).unwrap();
  let headers = admin_headers(&target).await;
  let resp = import_handler(
    State(target.clone()),
    ConnectInfo(test_peer()),
    headers,
    Json(dump),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);

  let restored = target.activity.lock().await;
  let totals = |org: Option<&str>| {
    restored
      .series(org, crate::state::ActivityRange::TwoHours, now)
      .iter()
      .map(|b| b.total)
      .sum::<u32>()
  };
  assert_eq!(totals(None), 2, "master's traffic came across");
  assert_eq!(totals(Some("acme")), 1, "and the organization's did too");
  // The fine ring is deliberately not carried: fifteen minutes of five-second
  // slices is the view of *right now*, which a dump cannot hold.
  assert_eq!(
    restored
      .series(None, crate::state::ActivityRange::Quarter, now)
      .iter()
      .map(|b| b.total)
      .sum::<u32>(),
    0
  );
}

#[tokio::test]
async fn import_write_failure_is_not_reported_as_applied_and_preserves_tokens() {
  let state = Arc::new(test_state());
  let dir = test_temp_root().join(format!("api-import-failure-{}", uuid::Uuid::new_v4()));
  let mut store = crate::store::tokens::TokenStore::load(dir.to_str().unwrap());
  let (_, secret) = store
    .create(TokenSpec {
      name: "original".into(),
      ..Default::default()
    })
    .unwrap();
  *state.token_store.lock().await = store;
  let db = rusqlite::Connection::open(dir.join("aperio.db")).unwrap();
  db.execute_batch("CREATE TRIGGER refuse_import BEFORE DELETE ON tokens BEGIN SELECT RAISE(FAIL, 'write failure'); END;").unwrap();
  let headers = admin_headers(&state).await;
  let response = import_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    headers,
    import_dump(FORMAT_VERSION, Some(vec![]), None, None, None, None),
  )
  .await;
  assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
  let body = json_body(response).await;
  assert_eq!(body["failed_section"], "tokens");
  assert_eq!(body["imported"], serde_json::json!({}));
  assert!(state.token_store.lock().await.verify(&secret).is_some());
  assert!(
    crate::store::tokens::TokenStore::load(dir.to_str().unwrap())
      .verify(&secret)
      .is_some()
  );
  drop(db);
  drop(state);
  let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_dump_either_way_takes_every_organization() {
  // A named master Admin administers master: an import would write a `*`
  // grant for it and an export would read tenants it cannot open.
  let state = Arc::new(test_state());
  state
    .users
    .lock()
    .await
    .create("root", "long-password", Role::Admin, None)
    .unwrap();
  let token = seed_session(&state, Role::Viewer, Some("root"), None).await;
  assert!(!crate::auth::is_server_admin(&state, &cookie_headers(&token)).await);
  let resp = export_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    cookie_headers(&token),
    all(),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
  let resp = import_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    cookie_headers(&token),
    import_dump(FORMAT_VERSION, None, None, None, None, None),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
  // The built-in account holds `*`.
  let resp = export_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    admin_headers(&state).await,
    all(),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn importing_users_leaves_a_visitors_single_sign_on_session_standing() {
  // The session carries an email as its username, but no user row stands
  // behind it, so the import replaces nothing it could have borrowed.
  let state = Arc::new(test_state());
  let token = uuid::Uuid::new_v4().to_string();
  let now = crate::store::sessions::now_secs();
  state.sessions.lock().await.insert(
    &token,
    crate::state::SessionInfo {
      expires_at: now + 600,
      created_at: now,
      ip: None,
      user_agent: None,
      plane: crate::store::sessions::Plane::Visitor,
      scope_host: Some("app.example.com".to_string()),
      username: Some("ada@example.com".to_string()),
      role: Role::Viewer,
      selected_org: None,
      bound_org: None,
      login_host: Some("app.example.com".to_string()),
      sso_issuer: Some("https://id.example.com".to_string()),
    },
  );
  let named = seed_session(&state, Role::Admin, Some("someone"), None).await;

  let response = import_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    admin_headers(&state).await,
    import_dump(FORMAT_VERSION, None, None, Some(Vec::new()), None, None),
  )
  .await;
  assert_eq!(response.status(), StatusCode::OK);
  let sessions = state.sessions.lock().await;
  assert!(
    sessions.get(&token).is_some(),
    "the visitor stays signed in"
  );
  assert!(sessions.get(&named).is_none(), "a named session is revoked");
}

/// An imported organization brings its panel with it, working when the
/// import answers rather than after the next restart.
#[tokio::test]
async fn an_imported_organizations_panel_works_at_once() {
  let source = test_state();
  let organizations = {
    let mut orgs = source.org_store.lock().await;
    let org = orgs
      .create("acme", vec!["*.acme.com".to_string()], None)
      .unwrap();
    orgs
      .set_panel_hostname(&org.id, Some("aperio.acme.com".to_string()))
      .unwrap();
    orgs.list().to_vec()
  };
  let state = Arc::new(test_state());
  let Json(dump) = import_dump(FORMAT_VERSION, None, None, None, Some(organizations), None);
  assert!(apply_document(&state, dump).await.is_ok());
  assert!(state.is_panel_hostname("aperio.acme.com"));
}
