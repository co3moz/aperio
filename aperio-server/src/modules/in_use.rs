//! What a settings document asks of the official modules, for the lines the
//! server logs about a module that is off.
//!
//! A module that is off fails in one of two ways, and an operator needs to be
//! told which. Most of them just do nothing: their settings are kept and
//! nobody acts on them. A few enforce a setting for the server (their
//! `guards` in the catalog), and there the server refuses what the setting
//! covers instead of letting it through unenforced. One `waf` rule on
//! `hostname: "*"` with the `waf` module off is a `503` on every route.

use aperio_config::modules::{OFFICIAL_MODULES, guard};
use aperio_config::server_settings::ServerSettings;
use aperio_config::{Access, ServerAccess};

/// The official modules whose own settings are written in `server` while no
/// `modules:` list names them, and which do nothing until one does. A module
/// the server refuses traffic for the want of is not among them: see
/// [`guards_in_use`].
pub(crate) fn configured_but_unnamed(
  server: &ServerSettings,
  named: impl Fn(&str) -> bool,
) -> Vec<&'static str> {
  let doc = server.to_value();
  let defaults = ServerSettings::default().to_value();
  let own = |doc: &serde_json::Value, path: &str| {
    doc
      .pointer(&format!("/{}", path.replace('.', "/")))
      .cloned()
      .unwrap_or(serde_json::Value::Null)
  };
  let guards = guards_in_use(server);
  // The windows sit on the sites, a section `maintenance` reads and does not
  // own, so its catalog entry does not say when they are in use.
  let has_windows = server.sites.iter().any(|s| !s.maintenance.is_empty());
  OFFICIAL_MODULES
    .iter()
    .filter(|m| !named(m.id))
    .filter(|m| !m.guards.iter().any(|g| guards.contains(g)))
    .filter(|m| {
      (m.id == "maintenance" && has_windows)
        || m
          .settings_sections
          .iter()
          .any(|path| own(&doc, path) != own(&defaults, path))
    })
    .map(|m| m.id)
    .collect()
}

/// The guarded settings (`aperio_config::modules::guard`) `server` uses. What
/// each covers is refused while the module that enforces it is not running.
///
/// The document's own: a gate a client declares for its service is known when
/// it connects, not here.
pub(crate) fn guards_in_use(server: &ServerSettings) -> Vec<&'static str> {
  let gated_by = |method: &str| {
    let server_wide = match &server.access {
      ServerAccess::Declared(access) => Some(access),
      ServerAccess::Aperio | ServerAccess::Deny => None,
    };
    server_wide
      .into_iter()
      .chain(server.sites.iter().filter_map(|s| s.access.as_ref()))
      .any(|access| uses_method(access, method))
  };
  [
    (
      guard::SITES_WAF,
      server.sites.iter().any(|s| !s.waf.is_empty()),
    ),
    (
      guard::SITES_RATE_LIMIT,
      server.sites.iter().any(|s| s.rate_limit.is_some()),
    ),
    (guard::TOKEN_PINNING, server.security.token_pinning),
    (guard::ACCESS_JWT, gated_by("jwt")),
    (guard::ACCESS_FORWARD, gated_by("forward")),
  ]
  .into_iter()
  .filter_map(|(key, used)| used.then_some(key))
  .collect()
}

fn uses_method(access: &Access, method: &str) -> bool {
  let is = |m: &str| m.trim().eq_ignore_ascii_case(method);
  match access {
    Access::Public => false,
    Access::One(spec) => is(&spec.method),
    Access::Any(specs) => specs.iter().any(|s| is(&s.method)),
  }
}

/// What the server does about a guarded setting while its module is off.
pub(crate) fn refusal(guard_key: &str) -> &'static str {
  match guard_key {
    guard::SITES_WAF => {
      "every route under a site with `waf` rules answers 503 (all of them, for a site on `*`)"
    }
    guard::SITES_RATE_LIMIT => {
      "every route under a site with a `rate_limit` answers 503 (all of them, for a site on `*`)"
    }
    guard::TOKEN_PINNING => {
      "`security.token_pinning` cannot be held, and clients connecting with a dynamic token are refused"
    }
    guard::ACCESS_JWT => "every route whose `access` is `method: jwt` answers 503",
    guard::ACCESS_FORWARD => "every route whose `access` is `method: forward` answers 503",
    _ => "what it enforces is refused",
  }
}

#[cfg(test)]
#[path = "in_use_tests.rs"]
mod tests;
