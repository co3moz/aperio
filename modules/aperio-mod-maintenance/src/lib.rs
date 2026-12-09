//! Official Aperio dynamic module: `maintenance` (maintenance mode).
//!
//! A hostname is in maintenance when an operator switches it on, or when a
//! site's `maintenance` window is running. While it is, every request for it
//! answers `503` with the site's `pages.maintenance` (its `{reason}` and
//! `{until}` filled in) or a plain-text page, and a `Retry-After` that is
//! truthful when the end is known.
//!
//! Switches live in memory, as they always have: a restart clears them. One
//! is a hostname, a `*.example.com` subdomain wildcard, a partial label like
//! `*-pi.example.com`, or `*` (master only). A tenant may only switch
//! hostnames its organization may act on, which the host decides
//! (`scope_allows`).
//!
//! The host asks it through `on_query`:
//! - `maintenance.respond {host}` returns the 503 to answer, or null;
//! - `maintenance.active {host}` says whether a hostname is down, for the
//!   autoscaler and the explainer;
//! - `maintenance.forget_org {org}` drops a deleted organization's switches;
//! - `maintenance.put {pattern, org, reason, until, actor}` sets a switch as
//!   given, with no checks: for the host, which has done its own (and for the
//!   server's tests, which set expired and owned switches directly).
//!
//! The dashboard reads and writes `GET /` and `POST /` under
//! `/aperio/api/modules/maintenance`.

use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use aperio_config::maintenance_window::Window;
use aperio_config::site_rules::{SiteScope, normalize_org_hostname_pattern, pattern_matches_host};
use aperio_sdk::prelude::*;
use serde::{Deserialize, Serialize};

/// The longest switch a `ttl_seconds` may ask for: a year.
const MAX_TTL_SECS: u64 = 365 * 24 * 3600;
/// `Retry-After` when the end of a switch is not known.
const RETRY_AFTER_FALLBACK: u64 = 300;

fn now_secs() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_secs())
    .unwrap_or(0)
}

/// One switch: who owns it, why it is up, and when it ends.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Flag {
  /// Owning organization (`None` = master).
  pub org: Option<String>,
  pub reason: Option<String>,
  /// Unix second it lifts at; `None` = until switched off.
  pub until: Option<u64>,
  pub since: u64,
  /// Who switched it on, or `schedule` for a window.
  pub actor: String,
}

impl Flag {
  fn expired(&self, now: u64) -> bool {
    self.until.is_some_and(|end| now >= end)
  }

  fn retry_after(&self, now: u64) -> Option<u64> {
    self.until.map(|end| end.saturating_sub(now).max(1))
  }
}

/// The 503 to answer: status, body and headers.
pub type Answer = (u16, String, Vec<(String, String)>);

/// A hostname-wide site's maintenance windows and page.
struct SiteMaintenance {
  scope: SiteScope,
  windows: Vec<Window>,
  page: Option<String>,
}

#[derive(Deserialize)]
struct SetRequest {
  hostname: String,
  enabled: bool,
  #[serde(default)]
  reason: Option<String>,
  #[serde(default)]
  ttl_seconds: Option<u64>,
}

pub struct MaintenanceModule {
  host: Host,
  flags: Mutex<HashMap<String, Flag>>,
  sites: RwLock<Vec<SiteMaintenance>>,
}

impl MaintenanceModule {
  /// The hostname-wide sites that match `host`, most specific first.
  fn hostwide<'a>(
    sites: &'a [SiteMaintenance],
    host: Option<&'a str>,
  ) -> impl Iterator<Item = &'a SiteMaintenance> {
    sites
      .iter()
      .filter(move |s| s.scope.path.is_none() && s.scope.matches(host, "/"))
  }

  /// The switch or window in force for `host`, if any. A running window
  /// comes first; an expired switch simply does not match.
  pub fn flag_for(&self, host: Option<&str>, now: u64) -> Option<Flag> {
    if let Ok(sites) = self.sites.read() {
      for site in Self::hostwide(&sites, host) {
        for window in &site.windows {
          if let Some(until) = window.active_until(now) {
            return Some(Flag {
              org: None,
              reason: window.reason.clone(),
              until: Some(until),
              since: now,
              actor: "schedule".to_string(),
            });
          }
        }
      }
    }
    let flags = self.flags.lock().ok()?;
    flags
      .iter()
      .filter(|(_, flag)| !flag.expired(now))
      .find(|(pattern, _)| {
        pattern.as_str() == "*"
          || host.is_some_and(|h| {
            pattern.as_str() == h || (pattern.contains('*') && pattern_matches_host(pattern, h))
          })
      })
      .map(|(_, flag)| flag.clone())
  }

  /// The 503 for `host` while it is in maintenance: status, body, headers.
  pub fn respond(&self, host: Option<&str>, now: u64) -> Option<Answer> {
    let flag = self.flag_for(host, now)?;
    let reason = flag.reason.clone().unwrap_or_default();
    let until = flag
      .until
      .and_then(|end| chrono::DateTime::from_timestamp(end as i64, 0))
      .map(|t| t.to_rfc3339())
      .unwrap_or_default();
    let page = self
      .sites
      .read()
      .ok()
      .and_then(|sites| Self::hostwide(&sites, host).find_map(|s| s.page.clone()));
    let retry = flag.retry_after(now).unwrap_or(RETRY_AFTER_FALLBACK);
    let mut headers = vec![("retry-after".to_string(), retry.to_string())];
    let body = match page {
      Some(html) => {
        headers.push((
          "content-type".to_string(),
          "text/html; charset=utf-8".to_string(),
        ));
        html.replace("{reason}", &reason).replace("{until}", &until)
      }
      None => {
        let mut text =
          "503 Service Unavailable - This site is temporarily down for maintenance".to_string();
        if !reason.is_empty() {
          text.push_str("\n\n");
          text.push_str(&reason);
        }
        if !until.is_empty() {
          text.push_str("\n\nExpected back at ");
          text.push_str(&until);
        }
        text.push('\n');
        text
      }
    };
    Some((503, body, headers))
  }

  fn list(&self, org: Option<&str>, now: u64) -> Vec<serde_json::Value> {
    let Ok(mut flags) = self.flags.lock() else {
      return Vec::new();
    };
    flags.retain(|_, flag| !flag.expired(now));
    let mut list: Vec<(String, Flag)> = flags
      .iter()
      .filter(|(_, flag)| flag.org.as_deref() == org)
      .map(|(h, f)| (h.clone(), f.clone()))
      .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
      .into_iter()
      .map(|(hostname, f)| {
        serde_json::json!({
          "hostname": hostname,
          "reason": f.reason,
          "until": f.until,
          "since": f.since,
          "actor": f.actor,
        })
      })
      .collect()
  }

  /// Switches maintenance on or off, the way the server's own handler did.
  pub fn set(&self, req: &ApiRequest, now: u64) -> ApiResponse {
    let Some(body) = req.body.as_deref() else {
      return ApiResponse::text(400, "a JSON body is required");
    };
    let payload: SetRequest = match serde_json::from_str(body) {
      Ok(p) => p,
      Err(e) => return ApiResponse::text(400, format!("invalid request: {e}")),
    };
    let raw = payload.hostname.trim();
    let Some(hostname) = normalize_org_hostname_pattern(raw) else {
      return ApiResponse::text(400, format!("Invalid hostname: {raw}"));
    };
    let org = req.org_id.clone();
    if hostname == "*" && org.is_some() {
      return ApiResponse::forbidden("the * wildcard is reserved for the master organization");
    }
    if payload.enabled && hostname != "*" && !self.host.scope_allows(org.as_deref(), &hostname) {
      return ApiResponse::forbidden("that hostname is not served by your organization");
    }
    let reason = payload
      .reason
      .as_deref()
      .map(str::trim)
      .filter(|r| !r.is_empty())
      .map(|r| r.chars().take(200).collect::<String>());
    let ttl = payload.ttl_seconds.filter(|t| *t > 0);
    if ttl.is_some_and(|t| t > MAX_TTL_SECS) {
      return ApiResponse::text(
        400,
        format!(
          "ttl_seconds must be at most {MAX_TTL_SECS} (a year); omit it for an open-ended flag"
        ),
      );
    }
    let changed = {
      let Ok(mut flags) = self.flags.lock() else {
        return ApiResponse::text(500, "maintenance state poisoned");
      };
      flags.retain(|_, flag| !flag.expired(now));
      if payload.enabled {
        let flag = Flag {
          org: org.clone(),
          reason: reason.clone(),
          until: ttl.map(|t| now + t),
          since: now,
          actor: req.actor.clone(),
        };
        match flags.insert(hostname.clone(), flag.clone()) {
          Some(before) => before.reason != flag.reason || before.until != flag.until,
          None => true,
        }
      } else {
        let mine = flags.get(&hostname).is_some_and(|f| f.org == org);
        if mine || org.is_none() {
          flags.remove(&hostname).is_some()
        } else {
          false
        }
      }
    };
    if changed {
      let event = if payload.enabled {
        "maintenance_on"
      } else {
        "maintenance_off"
      };
      self.host.info(
        "maintenance",
        &format!(
          "Maintenance mode {} for {hostname}{}{}",
          if payload.enabled {
            "enabled"
          } else {
            "disabled"
          },
          reason
            .as_deref()
            .map(|r| format!(" ({r})"))
            .unwrap_or_default(),
          ttl.map(|t| format!(" for {t}s")).unwrap_or_default(),
        ),
      );
      self.host.audit_log(
        org.as_deref(),
        event,
        &req.actor,
        &req.caller_ip,
        &format!(
          "hostname={hostname}{}{}",
          reason
            .as_deref()
            .map(|r| format!(" reason={r}"))
            .unwrap_or_default(),
          ttl.map(|t| format!(" ttl={t}s")).unwrap_or_default(),
        ),
      );
      self.host.emit_event(
        org.as_deref(),
        event,
        &serde_json::json!({
          "hostname": hostname,
          "reason": reason,
          "until": ttl.map(|t| now + t),
        }),
      );
      self.host.notify_changed(org.as_deref(), "maintenance");
    }
    ApiResponse::ok_json(&serde_json::json!({ "status": "ok" }))
  }

  /// Drops the switches a deleted organization owned: nothing else could
  /// clear them, and the hostname would answer 503 until a restart.
  pub fn forget_org(&self, org: &str) -> usize {
    let Ok(mut flags) = self.flags.lock() else {
      return 0;
    };
    let before = flags.len();
    flags.retain(|_, flag| flag.org.as_deref() != Some(org));
    before - flags.len()
  }
}

impl AperioPlugin for MaintenanceModule {
  const ID: &'static str = "maintenance";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_QUERY | CAP_HTTP_API;

  fn new(host: Host) -> Self {
    Self {
      host,
      flags: Mutex::new(HashMap::new()),
      sites: RwLock::new(Vec::new()),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Maintenance mode by hand or on a schedule, with its 503 page".to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: vec![
        RouteSpec {
          method: "GET".to_string(),
          path: "/".to_string(),
          min_role: "viewer".to_string(),
          description: "The caller's organization's maintenance switches".to_string(),
        },
        RouteSpec {
          method: "POST".to_string(),
          path: "/".to_string(),
          min_role: "operator".to_string(),
          description: "Switch maintenance on or off for a hostname or pattern".to_string(),
        },
      ],
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let sites: Vec<aperio_config::Site> = settings.section("sites")?.unwrap_or_default();
    let mut compiled = Vec::new();
    for scope in aperio_config::site_rules::scopes(&sites) {
      let raw = &sites[scope.index];
      let page = raw.pages.as_ref().and_then(|p| p.maintenance.clone());
      if raw.maintenance.is_empty() && page.is_none() {
        continue;
      }
      let shown = scope.shown(raw);
      let windows = raw
        .maintenance
        .iter()
        .enumerate()
        .map(|(j, w)| {
          Window::compile(w, &format!("maintenance[{j}]")).map_err(|e| format!("{shown}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
      compiled.push(SiteMaintenance {
        scope,
        windows,
        page,
      });
    }
    if let Ok(mut guard) = self.sites.write() {
      *guard = compiled;
    }
    Ok(())
  }

  fn on_query(&self, name: &str, input: &serde_json::Value) -> Option<serde_json::Value> {
    let host = input.get("host").and_then(|v| v.as_str());
    let now = now_secs();
    match name {
      "maintenance.respond" => Some(match self.respond(host, now) {
        Some((status, body, headers)) => {
          serde_json::json!({ "status": status, "body": body, "headers": headers })
        }
        None => serde_json::Value::Null,
      }),
      "maintenance.active" => Some(match self.flag_for(host, now) {
        Some(flag) => serde_json::json!({
          "active": true,
          "reason": flag.reason,
          "until": flag.until,
          "actor": flag.actor,
        }),
        None => serde_json::json!({ "active": false }),
      }),
      "maintenance.put" => {
        let pattern = input.get("pattern").and_then(|v| v.as_str())?.to_string();
        let text = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let flag = Flag {
          org: text("org"),
          reason: text("reason"),
          until: input.get("until").and_then(|v| v.as_u64()),
          since: input.get("since").and_then(|v| v.as_u64()).unwrap_or(now),
          actor: text("actor").unwrap_or_else(|| "aperio".to_string()),
        };
        let mut flags = self.flags.lock().ok()?;
        flags.insert(pattern, flag);
        Some(serde_json::json!({ "ok": true }))
      }
      "maintenance.forget_org" => {
        let org = input.get("org").and_then(|v| v.as_str())?;
        Some(serde_json::json!({ "cleared": self.forget_org(org) }))
      }
      _ => None,
    }
  }

  fn handle_api(&self, req: ApiRequest) -> ApiResponse {
    let now = now_secs();
    match (req.method.as_str(), req.path.trim_matches('/')) {
      ("GET", "") => ApiResponse::ok_json(&self.list(req.org_id.as_deref(), now)),
      ("POST", "") => self.set(&req, now),
      _ => ApiResponse::not_found("unknown maintenance endpoint"),
    }
  }
}

aperio_export_module!(MaintenanceModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
