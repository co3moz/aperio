use axum::{
  Json,
  extract::{Query, State},
  http::{HeaderMap, StatusCode},
  response::{IntoResponse, Response},
};
use std::sync::Arc;

use crate::state::AppState;
use crate::store::audit::{self};

/// Parses the shared audit query predicates. Timestamps accept unix seconds
/// or a `YYYY-MM-DD` day (interpreted as UTC midnight, and for `to` as the end
/// of that day so a single-day range includes it).
fn audit_filter_from(params: &std::collections::HashMap<String, String>) -> audit::AuditFilter {
  let day_to_ts = |raw: &str, end_of_day: bool| -> Option<u64> {
    if let Ok(secs) = raw.parse::<u64>() {
      return Some(secs);
    }
    let date = chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()?;
    let time = if end_of_day {
      chrono::NaiveTime::from_hms_opt(23, 59, 59)?
    } else {
      chrono::NaiveTime::MIN
    };
    Some(date.and_time(time).and_utc().timestamp().max(0) as u64)
  };
  let non_empty = |key: &str| {
    params
      .get(key)
      .map(|v| v.trim().to_string())
      .filter(|v| !v.is_empty())
  };
  audit::AuditFilter {
    event: non_empty("event"),
    actor: non_empty("actor"),
    contains: non_empty("q"),
    from_ts: non_empty("from").and_then(|v| day_to_ts(&v, false)),
    to_ts: non_empty("to").and_then(|v| day_to_ts(&v, true)),
  }
}

/// Applies the caller's organization fence to a result set. Kept separate
/// from the search filter on purpose: isolation is not a predicate the caller
/// gets to relax.
fn scoped_to_org(events: Vec<audit::AuditEvent>, org: &Option<String>) -> Vec<audit::AuditEvent> {
  events.into_iter().filter(|e| &e.org_id == org).collect()
}

/// Returns audit events (dashboard), scoped to the caller's effective
/// organization: a named user sees only their org's events, and the master
/// super-admin sees the events of whichever org is selected on their session
/// (`None` = the implicit master org, which also owns server-global events).
///
/// With no query parameters this answers from the in-memory ring, exactly as
/// it always did, so the dashboard's polling view costs nothing extra. Any
/// filter (`event`, `actor`, `q`, `from`, `to`) searches the durable log
/// instead: the active file and every rotated generation, which is the only
/// way to reach beyond the last 200 events.
#[utoipa::path(get, path = "/aperio/api/audit", tag = "dashboard",
  description = "Audit events for the caller's organization. Unfiltered: the recent ring. Filtered: a search over the durable log (audit.jsonl and its rotated generations).",
  params(
    ("event" = Option<String>, Query, description = "Exact event kind, e.g. login_success"),
    ("actor" = Option<String>, Query, description = "Exact actor name"),
    ("q" = Option<String>, Query, description = "Case-insensitive substring of the details, event or actor"),
    ("from" = Option<String>, Query, description = "Inclusive start: unix seconds or YYYY-MM-DD (UTC)"),
    ("to" = Option<String>, Query, description = "Inclusive end: unix seconds or YYYY-MM-DD (UTC, end of day)"),
    ("limit" = Option<usize>, Query, description = "Maximum events returned (default 200, max 5000)")),
  responses((status = 200, description = "Audit events, newest first", body = Vec<audit::AuditEvent>)))]
pub(crate) async fn audit_handler(
  State(state): State<Arc<AppState>>,
  headers: HeaderMap,
  Query(params): Query<std::collections::HashMap<String, String>>,
) -> Json<Vec<audit::AuditEvent>> {
  let org = crate::auth::effective_org(&state, &headers).await;
  let filter = audit_filter_from(&params);
  let limit = params
    .get("limit")
    .and_then(|v| v.parse::<usize>().ok())
    .unwrap_or(200)
    .clamp(1, 5000);
  let log = state.audit.lock().await;
  let events = if filter.is_empty() && !params.contains_key("limit") {
    scoped_to_org(log.recent(), &org)
  } else {
    // The org fence is applied to what the search returns, and the search is
    // asked for more than the limit so that fencing cannot silently shrink a
    // full page; the page is then trimmed to the limit.
    let mut found = scoped_to_org(
      log.search(&filter, limit.saturating_mul(4).min(20_000)),
      &org,
    );
    found.truncate(limit);
    found
  };
  Json(events)
}

/// Exports the same query as CSV, for the auditor who wants the rows in a
/// spreadsheet rather than a browser. Always searches the durable log, since
/// an export of only the last 200 events would be a misleading artifact.
#[utoipa::path(get, path = "/aperio/api/export/audit.csv", tag = "dashboard",
  description = "Audit events matching the same filters as /aperio/api/audit, as CSV, from the durable log.",
  responses((status = 200, description = "CSV export")))]
pub(crate) async fn audit_csv_handler(
  State(state): State<Arc<AppState>>,
  headers: HeaderMap,
  Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
  if crate::auth::dashboard_role(&state, &headers)
    .await
    .is_none()
  {
    return (StatusCode::UNAUTHORIZED, "Authentication required").into_response();
  }
  let org = crate::auth::effective_org(&state, &headers).await;
  let filter = audit_filter_from(&params);
  let limit = params
    .get("limit")
    .and_then(|v| v.parse::<usize>().ok())
    .unwrap_or(5000)
    .clamp(1, 50_000);
  let events = {
    let log = state.audit.lock().await;
    let mut found = scoped_to_org(
      log.search(&filter, limit.saturating_mul(4).min(200_000)),
      &org,
    );
    found.truncate(limit);
    found
  };

  let field = |s: &str| {
    if s.contains([',', '"', '\n', '\r']) {
      format!("\"{}\"", s.replace('"', "\"\""))
    } else {
      s.to_string()
    }
  };
  let mut csv = String::from("timestamp,ts,event,actor,actor_ip,org,details\n");
  for e in &events {
    csv.push_str(&format!(
      "{},{},{},{},{},{},{}\n",
      field(&e.timestamp),
      e.ts,
      field(&e.event),
      field(&e.actor),
      field(&e.actor_ip),
      field(e.org_id.as_deref().unwrap_or("")),
      field(&e.details),
    ));
  }
  (
    StatusCode::OK,
    [
      (
        axum::http::header::CONTENT_TYPE,
        "text/csv; charset=utf-8".to_string(),
      ),
      (
        axum::http::header::CONTENT_DISPOSITION,
        "attachment; filename=\"aperio-audit.csv\"".to_string(),
      ),
    ],
    csv,
  )
    .into_response()
}

/// Verifies the tamper-evident hash chain of the audit log (active file plus
/// rotated generations). Returns `{ok, broken: [{file, line}]}`. Not org-scoped
///, the audit files are server-global, so this is an admin-only integrity
/// check surfaced from the dashboard.
#[utoipa::path(get, path = "/aperio/api/audit/verify", tag = "dashboard",
  description = "Verifies the audit log hash chain across all files; reports any broken line (server admin only).",
  responses(
    (status = 200, description = "Chain verification result", body = serde_json::Value),
    (status = 403, description = "Not the server admin")))]
pub(crate) async fn audit_verify_handler(
  State(state): State<Arc<AppState>>,
  headers: HeaderMap,
) -> Response {
  // The audit files span every organization, so this answers for the whole
  // server and cannot be scoped to a tenant. It is restricted to the master
  // administrator, as its own description always claimed: any viewer, of any
  // organization, could previously call it and learn whether the server-wide
  // log had been tampered with.
  if let Err(resp) = crate::auth::require_server_admin(&state, &headers).await {
    return resp;
  }
  let broken = state.audit.lock().await.verify();
  let broken_json: Vec<serde_json::Value> = broken
    .into_iter()
    .map(|(file, line)| serde_json::json!({"file": file, "line": line}))
    .collect();
  Json(serde_json::json!({
    "ok": broken_json.is_empty(),
    "broken": broken_json,
  }))
  .into_response()
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
