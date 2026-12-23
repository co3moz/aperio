//! Official module catalog, dependency resolution, and server `modules`
//! configuration.
//!
//! Every optional or default-enabled capability of `aperio-server` is registered
//! here under a stable kebab-case identifier so the server, CLI, client
//! handshake, and dashboard all share one source of truth.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// WebSocket upgrade response header listing active server modules (`id@version`).
pub const MODULES_HEADER: &str = "x-aperio-modules";

/// WebSocket upgrade request header listing modules a client requires (`id` or `id?`).
pub const REQUIRE_MODULES_HEADER: &str = "x-aperio-require-modules";

/// Header a refusal carries when a limit caused it, as `<limit>; setting=<key>`.
pub const LIMIT_HEADER: &str = "x-aperio-limit";

/// What a client answers a WebSocket upgrade with, under [`LIMIT_HEADER`],
/// when the service has as many open as its `limits.websockets` allows.
pub const SERVICE_WEBSOCKETS_LIMIT: &str = "service-websockets; setting=service.limits.websockets";

/// Activation tier of an official module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleTier {
  /// Shipped and enabled by default in Base installations; can be disabled in
  /// production for zero overhead.
  DefaultEnabled,
  /// Disabled by default; installed or enabled explicitly, or placed in the
  /// `on_demand` pool.
  Optional,
}

/// Static catalog entry for one official Aperio server module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleCatalogEntry {
  pub id: &'static str,
  pub category: &'static str,
  pub tier: ModuleTier,
  pub requires: &'static [&'static str],
  pub description: &'static str,
  pub settings_sections: &'static [&'static str],
  /// Settings this module reads but does not own: handed to it with its own
  /// sections, never pruned from the schema when it is inactive, because the
  /// feature that owns them still needs them.
  pub reads: &'static [&'static str],
  /// Settings this module enforces. While one of them is in use and the
  /// module is not running, the server refuses what the setting covers
  /// instead of letting it through unenforced. The server asks by setting,
  /// through [`guard_owner`], and names no module itself.
  pub guards: &'static [&'static str],
}

/// The official modules: each one a library of its own under `modules/`,
/// none of them part of the server. What the server itself does (tunnels,
/// routing, TLS, logins, the cache, the audit trail...) is a built-in feature,
/// listed in [`BUILT_IN_FEATURES`] for the ids that were once catalog entries.
pub const OFFICIAL_MODULES: &[ModuleCatalogEntry] = &[
  ModuleCatalogEntry {
    id: "compression",
    category: "transport",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Per-message zlib compression for tunnel frames",
    settings_sections: &["advanced.compression"],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "maintenance",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Manual maintenance mode switch and recurring timezone maintenance schedules",
    settings_sections: &[],
    reads: &["sites"],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "waf",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Request firewall: every site's `waf` rules and its own global rules",
    settings_sections: &[],
    reads: &["sites"],
    guards: &[guard::SITES_WAF],
  },
  ModuleCatalogEntry {
    id: "guard-pinning",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Trust-on-first-use device key token pinning",
    settings_sections: &["security.token_pinning"],
    reads: &[],
    guards: &[guard::TOKEN_PINNING],
  },
  ModuleCatalogEntry {
    id: "guard-canary",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Canary decoy tokens, token expiry early warnings, and new-IP detection",
    settings_sections: &["security.token_expiry_warning"],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "guard-stealth",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Stealth 504 response masking for closed and IP-fenced routes",
    settings_sections: &[],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "rate-limit",
    category: "traffic",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Per-site route rate limits (`sites[].rate_limit`) and an optional extra per-visitor bucket",
    settings_sections: &[],
    reads: &["sites"],
    guards: &[guard::SITES_RATE_LIMIT],
  },
  ModuleCatalogEntry {
    id: "quotas",
    category: "traffic",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Per-token RPS/daily quotas, per-organization monthly quotas, and client bandwidth pacing",
    settings_sections: &[],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "analytics",
    category: "observability",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Stage latency stats, slow endpoints, route trends, and uptime SLA",
    settings_sections: &["uptime"],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "alerts",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Built-in threshold alerts and operator-defined alert rules DSL",
    settings_sections: &["alerts"],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "webhooks",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Outbound signed webhook delivery with retries and delivery log",
    settings_sections: &["webhooks"],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "inbox",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Inbound webhook persistence, inspection, and refire",
    settings_sections: &[],
    reads: &["inspector.redact", "retention.captures"],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "edge",
    category: "infrastructure",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Traefik dynamic configuration and edge ask endpoints",
    settings_sections: &["edge"],
    reads: &[],
    guards: &[],
  },
  ModuleCatalogEntry {
    id: "auth-jwt",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Visitor JWTs verified against a JWKS URL or an HS256 secret (`method: jwt`)",
    settings_sections: &["security.jwks"],
    reads: &[],
    guards: &[guard::ACCESS_JWT],
  },
  ModuleCatalogEntry {
    id: "auth-forward",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Visitor auth delegated to an endpoint, server-side or on a client's network (`method: forward`)",
    settings_sections: &[],
    reads: &[],
    guards: &[guard::ACCESS_FORWARD],
  },
];

/// Settings a module enforces, as [`ModuleCatalogEntry::guards`] names them
/// and the server asks [`guard_owner`] about them.
pub mod guard {
  /// A site's `waf` rules.
  pub const SITES_WAF: &str = "sites.waf";
  /// A site's `rate_limit` buckets.
  pub const SITES_RATE_LIMIT: &str = "sites.rate_limit";
  /// `security.token_pinning`.
  pub const TOKEN_PINNING: &str = "security.token_pinning";
  /// A `jwt` method in any `access:` block, the server's, a site's, or one a
  /// client declares.
  pub const ACCESS_JWT: &str = "access.jwt";
  /// A `forward` method in any `access:` block.
  pub const ACCESS_FORWARD: &str = "access.forward";
}

/// The module that enforces setting `key` (see [`ModuleCatalogEntry::guards`]).
pub fn guard_owner(key: &str) -> Option<&'static str> {
  OFFICIAL_MODULES
    .iter()
    .find(|m| m.guards.contains(&key))
    .map(|m| m.id)
}

/// Ids that name a built-in feature of the server rather than a module. Each
/// was a catalog entry once; a settings document or a client that still names
/// one is told it is part of the server and needs no module.
pub const BUILT_IN_FEATURES: &[&str] = &[
  // The share cookie is the visitor gate's: every gate branch reads it, the
  // `bearer` query form mints it, and it is signed with a key derived from
  // the server's master token, which no module may hold.
  "share-links",
  "tunnels",
  "inspector",
  "stats",
  "topology",
  "exposes",
  "exposes-policy",
  "server-side",
  "preview",
  "alt-servers",
  "resilience-tuning",
  "sites",
  "canary",
  "tls",
  "auth-oidc",
  "auth-passkeys",
  "auth-totp",
  "guard-strict",
  "guard-outbound",
  "cache",
  "logging-audit",
  "otel",
  "pubsub",
  "scaling",
  "ops-data",
];

/// True when `id` names a built-in feature rather than a module.
pub fn is_built_in_feature(id: &str) -> bool {
  BUILT_IN_FEATURES.contains(&id.trim())
}

/// Looks up an official module entry by id.
pub fn find_module(id: &str) -> Option<&'static ModuleCatalogEntry> {
  let needle = id.trim();
  OFFICIAL_MODULES.iter().find(|m| m.id == needle)
}

/// Returns all default-enabled module identifiers.
pub fn default_enabled_modules() -> Vec<String> {
  OFFICIAL_MODULES
    .iter()
    .filter(|m| m.tier == ModuleTier::DefaultEnabled)
    .map(|m| m.id.to_string())
    .collect()
}

/// Returns all official module identifiers.
pub fn all_official_module_ids() -> Vec<String> {
  OFFICIAL_MODULES.iter().map(|m| m.id.to_string()).collect()
}

/// Resolves module names and their dependencies in topological order so
/// required modules always precede dependents.
pub fn resolve_with_dependencies(specs: &[String]) -> Result<Vec<String>, String> {
  resolve_in(OFFICIAL_MODULES, specs)
}

/// [`resolve_with_dependencies`] over any catalog, so the ordering can be
/// checked against one that has dependencies to order.
pub fn resolve_in(catalog: &[ModuleCatalogEntry], specs: &[String]) -> Result<Vec<String>, String> {
  let mut expanded = Vec::new();
  for raw in specs {
    let token = raw.trim();
    if token.is_empty() {
      continue;
    }
    if token.starts_with('@') {
      return Err(format!(
        "module packs (`{token}`) are not supported; list module IDs directly"
      ));
    }
    expanded.push(token.to_string());
  }

  let mut resolved = Vec::new();
  let mut visited = BTreeSet::new();
  let mut visiting = BTreeSet::new();

  fn visit(
    catalog: &[ModuleCatalogEntry],
    id: &str,
    visited: &mut BTreeSet<String>,
    visiting: &mut BTreeSet<String>,
    resolved: &mut Vec<String>,
  ) -> Result<(), String> {
    if visited.contains(id) {
      return Ok(());
    }
    if !visiting.insert(id.to_string()) {
      return Err(format!("circular module dependency involving `{id}`"));
    }
    if let Some(entry) = catalog.iter().find(|m| m.id == id) {
      for dep in entry.requires {
        visit(catalog, dep, visited, visiting, resolved)?;
      }
    }
    visiting.remove(id);
    visited.insert(id.to_string());
    resolved.push(id.to_string());
    Ok(())
  }

  for id in &expanded {
    visit(catalog, id, &mut visited, &mut visiting, &mut resolved)?;
  }
  Ok(resolved)
}

/// Parses one client `requires:` entry (`"waf"` -> required `true`, `"inbox?"`
/// or `"inbox?optional"` -> optional `false`).
pub fn parse_require_spec(raw: &str) -> (String, bool) {
  let trimmed = raw.trim();
  if let Some(id) = trimmed
    .strip_suffix("?optional")
    .or_else(|| trimmed.strip_suffix('?'))
  {
    (id.trim().to_string(), false)
  } else {
    (trimmed.to_string(), true)
  }
}

/// The module ids in a [`MODULES_HEADER`] value, which lists `id@version`.
pub fn active_module_ids(header: &str) -> BTreeSet<&str> {
  header
    .split(',')
    .filter_map(|entry| entry.split('@').next())
    .map(str::trim)
    .filter(|id| !id.is_empty())
    .collect()
}

/// The modules a client's `requires` asks for as optional and the server is
/// not running, given the [`MODULES_HEADER`] it answered with. A server that
/// runs none sends no header, and a feature built into the server is no
/// module to miss.
pub fn inactive_optional_modules(requires: &[String], header: Option<&str>) -> Vec<String> {
  let active = active_module_ids(header.unwrap_or_default());
  requires
    .iter()
    .map(|raw| parse_require_spec(raw))
    .filter(|(id, required)| !required && !id.is_empty())
    .map(|(id, _)| id)
    .filter(|id| !is_built_in_feature(id) && !active.contains(id.as_str()))
    .collect()
}

/// Server settings block controlling active, on-demand, and disabled modules
/// as well as per-module configuration for dynamic `.dll`/`.so`/`.dylib` plugins.
#[derive(Deserialize, Serialize, Debug, Clone, Default, PartialEq, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ModulesSettings {
  /// Modules to run. With no list, only the libraries installed in
  /// `modules.dir` run: the official modules that come with the container
  /// image and the packages stay off until this or `on_demand` names them.
  #[schemars(extend("examples" = [["waf", "alerts"]]))]
  pub enabled: Vec<String>,
  /// Pre-approved module identifiers loaded lazily the first time an authorized
  /// client requests them via `requires:`.
  #[schemars(extend("examples" = [["inbox", "maintenance"]]))]
  pub on_demand: Vec<String>,
  /// Module identifiers explicitly disabled.
  #[schemars(extend("examples" = [["guard-stealth"]]))]
  pub disabled: Vec<String>,
  /// Directory holding the `.dll`/`.so`/`.dylib` module libraries you
  /// installed yourself, asked before the ones that came with the server.
  /// Unset uses `<data_dir>/modules`. Read at startup.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["./data/modules"]))]
  pub dir: Option<String>,
  /// Skip the integrity checks on dynamic module libraries, for local
  /// development only. Default `false`. Without it, a library needs a matching
  /// `<file>.sha256` sidecar (which `aperio-server module install` writes) and
  /// is refused when it, or its directory, is writable by every user. The
  /// sidecar catches a truncated or swapped copy; it is not a signature, since
  /// whoever can write the modules directory can write both files. That
  /// directory is the trust boundary: keep it writable only by the server's
  /// administrator.
  pub allow_unsigned: bool,
  /// Per-module dynamic configuration documents keyed by module id, passed to
  /// loaded modules via `on_settings`.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  #[schemars(extend("examples" = [{"inbox": {"max_entries": 500}}]))]
  pub config: BTreeMap<String, serde_json::Value>,
}

impl ModulesSettings {
  /// True when `id` is explicitly listed under `disabled`.
  pub fn is_explicitly_disabled(&self, id: &str) -> bool {
    self.disabled.iter().any(|d| d.trim() == id)
  }

  /// True when `id` is approved for lazy on-demand activation.
  pub fn is_on_demand(&self, id: &str) -> bool {
    self.on_demand.iter().any(|d| d.trim() == id)
  }
}

#[cfg(test)]
#[path = "modules_tests.rs"]
mod tests;
