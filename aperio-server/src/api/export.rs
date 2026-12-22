//! Dump export/import (`GET /aperio/api/export`, `POST /aperio/api/import`).
//!
//! The dump is a single JSON document rebuilding a server's persisted state
//! on another instance or after an upgrade gone wrong. Being a *logical*
//! dump, it survives schema changes that a raw `aperio.db` copy would not:
//! unknown fields are dropped, missing ones take their defaults.
//!
//! **The caller chooses what travels.** `?include=` names the sections;
//! omitted, it means the configuration that rebuilds a deployment (the
//! settings, tokens, webhooks, users, organizations, autoscaling, exposes).
//!
//! **The same document is what `aperio-server apply` and `APERIO_INIT_FILE`
//! take**, in yaml or json, so a deployment kept in a repository is an export
//! with the sections it wants to own. The rest of what the store holds,
//! the statistics, the uptime history, the recent activity rings, the webhook
//! inbox and the admin keys,
//! is there for the asking: it is a migration's history, and refusing to
//! carry it only means someone copies `aperio.db` and loses the schema
//! tolerance that is the point of this format.
//!
//! **Organizations gate the rest.** Every record here carries an `org_id`,
//! and without the `organizations` section those rows would land on a server
//! where their organization does not exist. Leave it out and only master's
//! rows travel, statistics included, rather than orphans.
//!
//! Never included, in either direction: sessions (everyone signs in again),
//! and the audit log, which is a tamper-evident chain in its own file and
//! would stop being evidence the moment it could be imported.
//! Admin-only in both directions; an import *replaces* the stores.

use axum::{
  Json,
  extract::{ConnectInfo, Query, State},
  http::{HeaderMap, StatusCode},
  response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::info;

use crate::routing::extract_client_ip;
use crate::state::AppState;
use crate::store::orgs::Organization;
use crate::store::tokens::ApiToken;
use crate::store::users::User;
use crate::store::webhooks::Webhook;

/// The dump format version this build writes and accepts.
const FORMAT_VERSION: u32 = 1;

/// One selectable part of a dump. The name is the JSON key it writes, which
/// is also what `?include=` takes, so there is one spelling to know.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Section {
  Tokens,
  Webhooks,
  Users,
  Organizations,
  Scaling,
  Settings,
  Statistics,
  Uptime,
  Inbox,
  AdminKeys,
  Activity,
  Exposes,
}

impl Section {
  pub(crate) fn key(self) -> &'static str {
    match self {
      Section::Tokens => "tokens",
      Section::Webhooks => "webhooks",
      Section::Users => "users",
      Section::Organizations => "organizations",
      Section::Scaling => "scaling",
      Section::Settings => "settings",
      Section::Statistics => "statistics",
      Section::Uptime => "uptime",
      Section::Inbox => "inbox",
      Section::AdminKeys => "admin_keys",
      Section::Activity => "activity",
      Section::Exposes => "exposes",
    }
  }

  /// In the dump when `include` is not given. The six that rebuild a
  /// deployment, which is what this endpoint wrote before it could be asked
  /// for anything else: an existing script must keep getting them.
  fn on_by_default(self) -> bool {
    !matches!(
      self,
      Section::Statistics
        | Section::Uptime
        | Section::Inbox
        | Section::AdminKeys
        | Section::Activity
    )
  }
}

pub(crate) const ALL_SECTIONS: [Section; 12] = [
  Section::Tokens,
  Section::Webhooks,
  Section::Users,
  Section::Organizations,
  Section::Scaling,
  Section::Settings,
  Section::Statistics,
  Section::Uptime,
  Section::Inbox,
  Section::AdminKeys,
  Section::Activity,
  Section::Exposes,
];

/// `?include=tokens,users`. Absent means the default set; an empty value
/// means the same, since a dump of nothing is never what was meant.
#[derive(Deserialize, Default)]
pub(crate) struct ExportQuery {
  include: Option<String>,
}

/// The sections `include` asks for, and the names it got wrong.
fn requested(include: Option<&str>) -> (Vec<Section>, Vec<String>) {
  let Some(raw) = include.map(str::trim).filter(|s| !s.is_empty()) else {
    return (
      ALL_SECTIONS
        .into_iter()
        .filter(|s| s.on_by_default())
        .collect(),
      Vec::new(),
    );
  };
  let mut chosen = Vec::new();
  let mut unknown = Vec::new();
  for name in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
    match ALL_SECTIONS
      .into_iter()
      .find(|s| s.key().eq_ignore_ascii_case(name))
    {
      Some(section) if !chosen.contains(&section) => chosen.push(section),
      Some(_) => {}
      None => unknown.push(name.to_string()),
    }
  }
  (chosen, unknown)
}

/// Returns the selected sections of the dump as a downloadable JSON document.
#[utoipa::path(get, path = "/aperio/api/export", tag = "dashboard",
  description = "Downloads a logical dump. ?include= names the sections (tokens, webhooks, users, organizations, scaling, settings, statistics, uptime, activity, inbox, admin_keys, exposes); omitted, the configuration sections: settings, tokens, webhooks, users, organizations, scaling and API-owned exposes. Admin only.",
  params(("include" = Option<String>, Query, description = "Comma-separated section names; omitted = the configuration sections")),
  responses((status = 200, description = "The dump document", body = serde_json::Value), (status = 400, description = "Unknown section name")))]
pub(crate) async fn export_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  headers: HeaderMap,
  Query(query): Query<ExportQuery>,
) -> Response {
  // The dump spans every organization's tokens, users, webhooks, and orgs,
  // a whole-server backup, restricted to the holder of `*` Admin.
  if let Err(resp) = require_every_organization(&state, &headers).await {
    return resp;
  }
  let (sections, unknown) = requested(query.include.as_deref());
  if !unknown.is_empty() {
    // Silently dropping a misspelled section would hand back a dump missing
    // exactly what was asked for, which is the one failure a backup must not
    // have.
    return (
      StatusCode::BAD_REQUEST,
      format!(
        "Unknown section(s): {}. Known: {}",
        unknown.join(", "),
        ALL_SECTIONS
          .iter()
          .map(|s| s.key())
          .collect::<Vec<_>>()
          .join(", ")
      ),
    )
      .into_response();
  }
  // Charged here rather than at the top of the handler: this reads every
  // table in the store, so it is priced well above a page view, and a request
  // that was never going to be served should not pay for it. Auth and the
  // argument checks come first and answer 401 or 400 for free.
  let caller_ip = crate::routing::extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  );
  if !state
    .check_rate_limit_cost(caller_ip, crate::state::RateCost::Expensive)
    .await
  {
    return (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests").into_response();
  }
  let wants = |section: Section| sections.contains(&section);
  // Without the organizations themselves, a child org's rows would arrive
  // pointing at an organization that does not exist on the target. Only
  // master's travel.
  let orgs_included = wants(Section::Organizations);
  let keep = |org_id: &Option<String>| orgs_included || org_id.is_none();

  let actor_ip = extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  )
  .to_string();
  let mut dump = serde_json::Map::new();
  dump.insert("format_version".into(), FORMAT_VERSION.into());
  dump.insert(
    "exported_at".into(),
    chrono::Local::now().to_rfc3339().into(),
  );
  dump.insert("server_version".into(), env!("CARGO_PKG_VERSION").into());
  dump.insert(
    "sections".into(),
    sections
      .iter()
      .map(|s| serde_json::Value::from(s.key()))
      .collect::<Vec<_>>()
      .into(),
  );

  let mut put = |section: Section, value: serde_json::Value| {
    dump.insert(section.key().to_string(), value);
  };
  let mut counts: Vec<String> = Vec::new();

  if wants(Section::Exposes) {
    let manager = state.exposes.lock().await;
    if manager.store.load_error.is_some() {
      return (
        StatusCode::CONFLICT,
        "Expose store requires recovery; refusing an incomplete backup",
      )
        .into_response();
    }
    let mut document = manager.store.document.clone();
    document
      .resources
      .retain(|r| orgs_included || r.spec.org_id == "master");
    document
      .policies
      .retain(|p| orgs_included || p.org_id == "master");
    counts.push(format!("exposes={}", document.resources.len()));
    put(
      Section::Exposes,
      serde_json::to_value(document).expect("serializable expose document"),
    );
  }
  if wants(Section::Tokens) {
    let rows: Vec<_> = state
      .token_store
      .lock()
      .await
      .list()
      .iter()
      .filter(|t| keep(&t.org_id))
      .cloned()
      .collect();
    counts.push(format!("tokens={}", rows.len()));
    put(
      Section::Tokens,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::Webhooks) {
    // The webhooks module's definitions, in the record format a dump keeps.
    let rows: Vec<Webhook> = state
      .modules
      .module_kv_list(
        crate::store::webhooks::MODULE,
        crate::store::webhooks::HOOK_PREFIX,
      )
      .into_iter()
      .filter_map(|(_, json)| serde_json::from_str(&json).ok())
      .filter(|w: &Webhook| keep(&w.org_id))
      .collect();
    counts.push(format!("webhooks={}", rows.len()));
    put(
      Section::Webhooks,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::Users) {
    let rows: Vec<_> = state
      .users
      .lock()
      .await
      .list()
      .iter()
      .filter(|u| keep(&u.org_id))
      .cloned()
      .collect();
    counts.push(format!("users={}", rows.len()));
    put(
      Section::Users,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::Organizations) {
    let rows = state.org_store.lock().await.list().to_vec();
    counts.push(format!("organizations={}", rows.len()));
    put(
      Section::Organizations,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::Scaling) {
    let rows: Vec<_> = state
      .scaling_store
      .lock()
      .await
      .list()
      .iter()
      .filter(|r| keep(&r.org_id))
      .cloned()
      .collect();
    counts.push(format!("scaling={}", rows.len()));
    put(
      Section::Scaling,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::Settings) {
    put(Section::Settings, crate::live::current().minimal());
  }
  if wants(Section::Statistics) {
    let mut stats = state.persistent_stats.lock().await.export();
    if !orgs_included {
      // The global aggregate stays: it is this server's own total, not any
      // organization's. Only the per-org slices are dropped.
      stats
        .by_org
        .retain(|id, _| id == crate::store::stats::MASTER_ORG_KEY);
    }
    counts.push(format!("statistics_orgs={}", stats.by_org.len()));
    put(
      Section::Statistics,
      serde_json::to_value(stats).unwrap_or_default(),
    );
  }
  if wants(Section::Uptime) {
    // The `analytics` module's history; none without the module.
    let rows: std::collections::HashMap<String, crate::store::uptime::EntityUptime> = state
      .modules
      .query(
        "analytics",
        "analytics.uptime_export",
        &serde_json::Value::Null,
      )
      .and_then(|v| {
        serde_json::from_value::<
          std::collections::HashMap<String, crate::store::uptime::EntityUptime>,
        >(v)
        .ok()
      })
      .unwrap_or_default()
      .into_iter()
      .filter(|(_, e)| keep(&e.org_id))
      .collect();
    counts.push(format!("uptime={}", rows.len()));
    put(
      Section::Uptime,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::Activity) {
    // The two coarse rings behind the chart's long views. Kept out of the
    // default set for the same reason the statistics are: it is history, not
    // what rebuilds a deployment. Carrying it means a restored server's
    // two-hour and one-day charts still show what the source served rather
    // than starting blank.
    let mut rings = state.activity.lock().await.export();
    if !orgs_included {
      rings.retain_master_only();
    }
    counts.push(format!("activity={}", rings.len()));
    put(
      Section::Activity,
      serde_json::to_value(rings).unwrap_or_default(),
    );
  }
  if wants(Section::Inbox) {
    // The inbox module's entries, oldest first, in the record format a dump
    // has always carried.
    let mut rows: Vec<crate::store::inbox::InboxEntry> = state
      .modules
      .module_kv_list(crate::store::inbox::MODULE, crate::store::inbox::KEY_PREFIX)
      .into_iter()
      .filter_map(|(_, v)| serde_json::from_str(&v).ok())
      .filter(|e: &crate::store::inbox::InboxEntry| keep(&e.org_id))
      .collect();
    rows.reverse();
    counts.push(format!("inbox={}", rows.len()));
    put(
      Section::Inbox,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }
  if wants(Section::AdminKeys) {
    let rows: Vec<_> = state
      .admin_key_store
      .lock()
      .await
      .list()
      .iter()
      .filter(|k| keep(&k.org_id))
      .cloned()
      .collect();
    counts.push(format!("admin_keys={}", rows.len()));
    put(
      Section::AdminKeys,
      serde_json::to_value(rows).unwrap_or_default(),
    );
  }

  state
    .audit(
      "export_created",
      &state.session_actor(&headers).await,
      &actor_ip,
      &counts.join(" "),
    )
    .await;

  (
    StatusCode::OK,
    [
      ("content-type", "application/json".to_string()),
      (
        "content-disposition",
        format!(
          "attachment; filename=\"aperio-export-{}.json\"",
          chrono::Local::now().format("%Y%m%d-%H%M%S")
        ),
      ),
    ],
    serde_json::to_string_pretty(&serde_json::Value::Object(dump)).unwrap_or_default(),
  )
    .into_response()
}

/// A dump document accepted by the import endpoint, `aperio-server apply`
/// and `APERIO_INIT_FILE`. Sections are optional: a missing section leaves
/// that store untouched. An unknown section is an error, so a misspelled one
/// is never a part of the document that silently did nothing.
#[derive(Deserialize, Default, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportDump {
  /// The document format; `1`, the only one there is, when left out.
  #[serde(default = "format_version")]
  pub(crate) format_version: u32,
  /// What an export says about itself: when it was taken, by which version,
  /// with which sections. Read and ignored, so an export imports back as it
  /// was written.
  #[serde(default, rename = "exported_at")]
  pub(crate) _exported_at: Option<String>,
  #[serde(default, rename = "server_version")]
  pub(crate) _server_version: Option<String>,
  #[serde(default, rename = "sections")]
  pub(crate) _sections: Option<Vec<String>>,
  /// The server's settings, as `GET /aperio/api/settings` returns them.
  #[schema(value_type = Option<serde_json::Value>)]
  pub(crate) settings: Option<aperio_config::server_settings::ServerSettings>,
  /// API-owned desired rules and port policies; transient sessions are excluded.
  #[schema(value_type = Option<serde_json::Value>)]
  pub(crate) exposes: Option<crate::store::exposes::ExposeDocument>,
  pub(crate) tokens: Option<Vec<ApiToken>>,
  pub(crate) webhooks: Option<Vec<Webhook>>,
  /// Dashboard user records; the full stored shape (hashes, TOTP, passkeys).
  #[schema(value_type = Option<Vec<serde_json::Value>>)]
  pub(crate) users: Option<Vec<User>>,
  pub(crate) organizations: Option<Vec<Organization>>,
  /// Autoscaling records, keyed by the bind they protect.
  pub(crate) scaling: Option<Vec<crate::store::scaling::ScalingRecord>>,
  /// Counters and per-period buckets, global plus one slice per organization.
  #[schema(value_type = Option<serde_json::Value>)]
  pub(crate) statistics: Option<crate::store::stats::PersistedStats>,
  /// Availability history, keyed by the entity it tracks.
  #[schema(value_type = Option<serde_json::Value>)]
  pub(crate) uptime: Option<std::collections::HashMap<String, crate::store::uptime::EntityUptime>>,
  /// The coarse activity rings, the two-hour and one-day request volume.
  #[schema(value_type = Option<serde_json::Value>)]
  pub(crate) activity: Option<crate::state::PersistedActivity>,
  /// Captured inbound webhooks.
  #[schema(value_type = Option<Vec<serde_json::Value>>)]
  pub(crate) inbox: Option<Vec<crate::store::inbox::InboxEntry>>,
  /// Programmatic admin keys (hashes only, like every credential here).
  #[schema(value_type = Option<Vec<serde_json::Value>>)]
  pub(crate) admin_keys: Option<Vec<crate::store::admin_keys::AdminKey>>,
}

fn format_version() -> u32 {
  FORMAT_VERSION
}

/// Why a document was not applied, as the response the API answers with.
pub(crate) struct ApplyFailure {
  pub(crate) status: StatusCode,
  pub(crate) body: serde_json::Value,
}

impl std::fmt::Display for ApplyFailure {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self.body.get("error").and_then(|e| e.as_str()) {
      Some(e) => write!(f, "{e}"),
      None => write!(f, "{}", self.body),
    }
  }
}

fn failure(status: StatusCode, body: serde_json::Value) -> ApplyFailure {
  ApplyFailure { status, body }
}

/// A dump reads every organization's tokens, users and keys, and an import
/// writes them back, grants included, so both are the server admin's alone:
/// anyone less could read tenants they may not open, or hand themselves `*`.
#[allow(clippy::result_large_err)] // see api/tokens.rs
async fn require_every_organization(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
  crate::auth::require_server_admin(state, headers).await
}

/// Applies a dump: each present section *replaces* the corresponding store.
#[utoipa::path(post, path = "/aperio/api/import", tag = "dashboard",
  description = "Applies a dump created by /aperio/api/export; every section present in the document replaces its store, a missing one leaves it untouched (admin only).",
  request_body = ImportDump,
  responses((status = 200, description = "Import applied", body = serde_json::Value), (status = 400, description = "Invalid dump"), (status = 500, description = "A section could not be persisted", body = serde_json::Value)))]
pub(crate) async fn import_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  headers: HeaderMap,
  Json(dump): Json<ImportDump>,
) -> Response {
  // Import replaces every organization's stores, `*` Admin only.
  if let Err(resp) = require_every_organization(&state, &headers).await {
    return resp;
  }
  if dump.format_version != FORMAT_VERSION {
    return (
      StatusCode::BAD_REQUEST,
      format!(
        "Unsupported format_version {} (this server reads version {})",
        dump.format_version, FORMAT_VERSION
      ),
    )
      .into_response();
  }
  // The settings it carries are a settings change like any other, and a
  // security-relevant one takes the same recent sign-in here as it does on
  // the settings endpoint, or the import would be the way around it.
  if let Some(settings) = &dump.settings {
    let changed = crate::live::current().changed_paths(settings);
    if let Err(resp) = super::settings::authorize_change(&state, &headers, &changed).await {
      return resp;
    }
  }
  // Charged here rather than at the top of the handler: this rewrites every
  // table in the store, so it is priced well above a page view, and a request
  // that was never going to be served should not pay for it. Auth and the
  // argument checks come first and answer 401 or 400 for free.
  let caller_ip = crate::routing::extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  );
  if !state
    .check_rate_limit_cost(caller_ip, crate::state::RateCost::Expensive)
    .await
  {
    return (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests").into_response();
  }
  let actor_ip = extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  )
  .to_string();
  // The dump may replace the caller's user row or admin key. Keep the audit
  // identity from the credential that was authorized to start the import.
  let actor = state.session_actor(&headers).await;

  let counts = match apply_document(&state, dump).await {
    Ok(counts) => counts,
    Err(failure) => return (failure.status, Json(failure.body)).into_response(),
  };

  let summary = counts
    .iter()
    .map(|(k, v)| format!("{}={}", k, v))
    .collect::<Vec<_>>()
    .join(" ");
  info!("Dump imported ({})", summary);
  state
    .audit("import_applied", &actor, &actor_ip, &summary)
    .await;
  state
    .emit_event("import_applied", serde_json::Value::Object(counts.clone()))
    .await;

  (
    StatusCode::OK,
    Json(serde_json::json!({"imported": counts})),
  )
    .into_response()
}

/// Applies a document to the server: every section present replaces its
/// store, the settings first so a document they refuse changes nothing.
/// What the API import, `APERIO_INIT_FILE` and `aperio-server apply` share;
/// the callers do their own authorization.
pub(crate) async fn apply_document(
  state: &Arc<AppState>,
  dump: ImportDump,
) -> Result<serde_json::Map<String, serde_json::Value>, ApplyFailure> {
  if dump.format_version != FORMAT_VERSION {
    return Err(failure(
      StatusCode::BAD_REQUEST,
      serde_json::json!({"error": format!(
        "Unsupported format_version {} (this server reads version {})",
        dump.format_version, FORMAT_VERSION
      )}),
    ));
  }
  // Preflight expose sockets before changing any other section. The final
  // apply rechecks them: this is an availability probe, not a reservation
  // across the independent store transactions used by the existing dump API.
  if let Some(document) = &dump.exposes {
    let known: std::collections::HashSet<String> = if let Some(orgs) = &dump.organizations {
      orgs.iter().map(|o| o.id.clone()).collect()
    } else {
      state
        .org_store
        .lock()
        .await
        .list()
        .iter()
        .map(|o| o.id.clone())
        .collect()
    };
    if document
      .resources
      .iter()
      .any(|r| r.spec.org_id != "master" && !known.contains(&r.spec.org_id))
      || document
        .policies
        .iter()
        .any(|p| p.org_id != "master" && !known.contains(&p.org_id))
    {
      return Err(failure(
        StatusCode::BAD_REQUEST,
        serde_json::json!({"error": "Expose backup references an organization absent from the destination dump"}),
      ));
    }
    let manager = state.exposes.lock().await;
    if manager.store.load_error.is_some() {
      return Err(failure(
        StatusCode::CONFLICT,
        serde_json::json!({"error": "Expose store requires recovery before importing"}),
      ));
    }
    if let Err(error) = manager.preview(document) {
      return Err(failure(
        StatusCode::CONFLICT,
        serde_json::json!({"failed_section":"exposes", "error":error, "imported":{}}),
      ));
    }
  }

  let mut counts = serde_json::Map::new();
  // Settings first: they can fail validation, and a rejected document
  // should change nothing at all. Their count is the settings that moved.
  if let Some(settings) = dump.settings {
    match super::settings::apply_settings(state, settings).await {
      Ok(applied) => {
        counts.insert("settings".into(), applied.changed.len().into());
      }
      Err(msg) => {
        return Err(failure(
          StatusCode::BAD_REQUEST,
          serde_json::json!({"failed_section": "settings", "error": msg, "imported": {}}),
        ));
      }
    }
  }

  // Imports persist one section at a time. Report the failed section and any
  // sections already applied instead of claiming the whole dump succeeded.
  macro_rules! imported {
    ($section:literal, $result:expr) => {
      match $result {
        Ok(value) => value,
        Err(_) => {
          return Err(failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({
              "error": format!("Failed to persist imported {}", $section),
              "failed_section": $section,
              "imported": counts,
            }),
          ));
        }
      }
    };
  }

  if let Some(tokens) = dump.tokens {
    let n = imported!("tokens", state.token_store.lock().await.import(tokens));
    counts.insert("tokens".into(), n.into());
  }
  if let Some(webhooks) = dump.webhooks {
    // Restored into the webhooks module's storage.
    let rows: Vec<(String, String)> = webhooks
      .iter()
      .filter_map(|w| {
        serde_json::to_string(w)
          .ok()
          .map(|json| (crate::store::webhooks::hook_key(&w.id), json))
      })
      .collect();
    let written = state.modules.module_kv_replace(
      crate::store::webhooks::MODULE,
      crate::store::webhooks::HOOK_PREFIX,
      &rows,
    );
    let n = imported!(
      "webhooks",
      if written {
        Ok(rows.len())
      } else {
        Err(crate::store::NotWritten::NotPersisted)
      }
    );
    counts.insert("webhooks".into(), n.into());
  }
  if let Some(users) = dump.users {
    // A replaced row must not inherit a previous row's live session. If the
    // import removes a named user, its old session would otherwise look like
    // a legacy OIDC identity and regain the role recorded at login. Revoke
    // named sessions after a successful import, including OIDC sessions that
    // could otherwise acquire an imported row with the same name.
    let n = imported!("users", state.users.lock().await.import(users));
    // A visitor's single sign-on session carries an email as its username
    // too, but no user row stands behind it, so the import replaces nothing
    // it could have borrowed; it stays, checked against its gate's allowlist
    // on every request as before.
    state
      .sessions
      .lock()
      .await
      .retain(|info| info.username.is_none() || info.sso_issuer.is_some());
    counts.insert("users".into(), n.into());
  }
  if let Some(scaling) = dump.scaling {
    let n = imported!("scaling", state.scaling_store.lock().await.import(scaling));
    counts.insert("scaling".into(), n.into());
  }
  if let Some(organizations) = dump.organizations {
    let n = imported!(
      "organizations",
      state.org_store.lock().await.import(organizations)
    );
    state.apply_panel_hostnames().await;
    counts.insert("organizations".into(), n.into());
  }
  if let Some(document) = dump.exposes {
    let n = document.resources.len();
    if let Err(error) = state
      .exposes
      .lock()
      .await
      .replace(state, document, false)
      .await
    {
      return Err(failure(
        StatusCode::CONFLICT,
        serde_json::json!({"failed_section":"exposes", "error":error, "imported":counts}),
      ));
    }
    counts.insert("exposes".into(), n.into());
  }
  if let Some(statistics) = dump.statistics {
    let orgs = statistics.by_org.len();
    imported!(
      "statistics",
      state.persistent_stats.lock().await.import(statistics)
    );
    counts.insert("statistics_orgs".into(), orgs.into());
  }
  if let Some(activity) = dump.activity {
    let now = crate::store::tokens::now_secs();
    let n = state.activity.lock().await.import(activity, now);
    counts.insert("activity".into(), n.into());
  }
  if let Some(uptime) = dump.uptime {
    // Handed to the `analytics` module, which writes it at once.
    let answer = state.modules.query(
      "analytics",
      "analytics.uptime_import",
      &serde_json::to_value(&uptime).unwrap_or_default(),
    );
    let n = imported!(
      "uptime",
      match answer.and_then(|v| v.get("imported").and_then(|n| n.as_u64())) {
        Some(n) => Ok(n as usize),
        None => Err(crate::store::NotWritten::NotPersisted),
      }
    );
    counts.insert("uptime".into(), n.into());
  }
  if let Some(mut inbox) = dump.inbox {
    // Restored into the inbox module's storage, newest `MAX_ENTRIES` kept.
    inbox.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    if inbox.len() > crate::store::inbox::MAX_ENTRIES {
      inbox.drain(..inbox.len() - crate::store::inbox::MAX_ENTRIES);
    }
    let rows: Vec<(String, String)> = inbox
      .iter()
      .filter_map(|e| {
        serde_json::to_string(e)
          .ok()
          .map(|json| (crate::store::inbox::module_key(e), json))
      })
      .collect();
    let written = state.modules.module_kv_replace(
      crate::store::inbox::MODULE,
      crate::store::inbox::KEY_PREFIX,
      &rows,
    );
    let n = imported!(
      "inbox",
      if written {
        Ok(rows.len())
      } else {
        Err(crate::store::NotWritten::NotPersisted)
      }
    );
    counts.insert("inbox".into(), n.into());
  }
  if let Some(admin_keys) = dump.admin_keys {
    let n = imported!(
      "admin_keys",
      state.admin_key_store.lock().await.import(admin_keys)
    );
    counts.insert("admin_keys".into(), n.into());
  }

  Ok(counts)
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
