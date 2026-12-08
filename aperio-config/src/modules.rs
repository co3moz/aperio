//! Official module catalog, meta-packs, dependency resolution, and server
//! `modules` configuration.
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
}

/// Named bundle expanding to a curated list of official modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetaPack {
  pub name: &'static str,
  pub description: &'static str,
  pub modules: &'static [&'static str],
}

/// Complete catalog of official Aperio server modules (4 default-enabled + 30 optional).
pub const OFFICIAL_MODULES: &[ModuleCatalogEntry] = &[
  // --- Default-Enabled Modules (Tier 2) ---
  ModuleCatalogEntry {
    id: "tunnels",
    category: "transport",
    tier: ModuleTier::DefaultEnabled,
    requires: &[],
    description: "Private TCP and UDP peer tunnels (`aperio-client bind`)",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "inspector",
    category: "observability",
    tier: ModuleTier::DefaultEnabled,
    requires: &[],
    description: "Live traffic stream, request inspector, and replay",
    settings_sections: &["inspector"],
  },
  ModuleCatalogEntry {
    id: "stats",
    category: "observability",
    tier: ModuleTier::DefaultEnabled,
    requires: &[],
    description: "Persistent traffic statistics, history charts, and CSV export",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "topology",
    category: "observability",
    tier: ModuleTier::DefaultEnabled,
    requires: &[],
    description: "Live route, client, and backend topology graph",
    settings_sections: &[],
  },
  // --- Optional Modules: Transport & Routing ---
  ModuleCatalogEntry {
    id: "compression",
    category: "transport",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Per-message zlib compression for tunnel frames",
    settings_sections: &["advanced.compression"],
  },
  ModuleCatalogEntry {
    id: "exposes",
    category: "transport",
    tier: ModuleTier::Optional,
    requires: &["tunnels"],
    description: "Managed public TCP and UDP port listeners",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "exposes-policy",
    category: "transport",
    tier: ModuleTier::Optional,
    requires: &["exposes"],
    description: "Per-organization port allocations, reserved ports, and TCP/UDP bandwidth limits",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "server-side",
    category: "transport",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Direct server-side target proxying (`server_side: true`)",
    settings_sections: &["security.server_side_targets"],
  },
  ModuleCatalogEntry {
    id: "preview",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Random subdomains, preview noindex, and ephemeral tunnel provisioning API",
    settings_sections: &["routing.random_subdomain", "routing.preview_noindex"],
  },
  ModuleCatalogEntry {
    id: "alt-servers",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Alternate control-plane server failover list announced to clients",
    settings_sections: &["routing.alternate_servers"],
  },
  ModuleCatalogEntry {
    id: "resilience-tuning",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Fine-grained failover and outlier ejection overrides beyond the resilience profile",
    settings_sections: &["resilience.failover", "resilience.outlier"],
  },
  ModuleCatalogEntry {
    id: "sites",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Static site answers: redirects, fixed responses, fallbacks, and custom error pages",
    settings_sections: &["sites"],
  },
  ModuleCatalogEntry {
    id: "canary",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Weighted and header-based canary traffic splitting",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "maintenance",
    category: "routing",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Manual maintenance mode switch and recurring timezone maintenance schedules",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "tls",
    category: "infrastructure",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Built-in HTTPS listener, PEM hot-reload, and Let's Encrypt ACME TLS-ALPN-01",
    settings_sections: &["tls"],
  },
  // --- Optional Modules: Identity & Sharing ---
  ModuleCatalogEntry {
    id: "auth-oidc",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Dashboard OIDC, per-org OIDC, visitor SSO gate, fenced login, and org panels",
    settings_sections: &["oidc", "dashboard.fenced_login", "dashboard.hostname"],
  },
  ModuleCatalogEntry {
    id: "auth-passkeys",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "WebAuthn passkey sign-in for dashboard users",
    settings_sections: &["dashboard.webauthn"],
  },
  ModuleCatalogEntry {
    id: "auth-totp",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "TOTP two-factor authentication and recovery codes",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "auth-jwt",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Visitor JWT gate with JWKS and HMAC verification",
    settings_sections: &["security.jwks"],
  },
  ModuleCatalogEntry {
    id: "auth-forward",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Visitor forward authentication (server-side and via-client over tunnel)",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "share-links",
    category: "identity",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Signed temporary share links granting gate-free visitor access",
    settings_sections: &[],
  },
  // --- Optional Modules: Guards & WAF ---
  ModuleCatalogEntry {
    id: "waf",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Regex WAF rules, global denied IPs, and per-service visitor IP allowlists",
    settings_sections: &["security.denied_ips"],
  },
  ModuleCatalogEntry {
    id: "guard-pinning",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Trust-on-first-use device key token pinning",
    settings_sections: &["security.token_pinning"],
  },
  ModuleCatalogEntry {
    id: "guard-canary",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Canary decoy tokens, token expiry early warnings, and new-IP detection",
    settings_sections: &["security.token_expiry_warning"],
  },
  ModuleCatalogEntry {
    id: "guard-stealth",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Stealth 504 response masking for closed and IP-fenced routes",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "guard-strict",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Strict posture: allow_public gate, multi-client agreement, login lockout, re-auth, admin IP fence",
    settings_sections: &["security.login_lockout", "security.admin_allowed_ips"],
  },
  ModuleCatalogEntry {
    id: "guard-outbound",
    category: "security",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Outbound SSRF allowlist, private IP blocking, and callback HTTP proxy",
    settings_sections: &["outbound"],
  },
  // --- Optional Modules: Rate Limits, Quotas & Cache ---
  ModuleCatalogEntry {
    id: "rate-limit",
    category: "traffic",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Per-visitor IP rate limit, per-site rate limit, streams-per-IP, and adaptive concurrency",
    settings_sections: &["limits.ip_rate", "limits.streams_per_ip"],
  },
  ModuleCatalogEntry {
    id: "quotas",
    category: "traffic",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Per-token RPS/daily quotas, per-organization monthly quotas, and client bandwidth pacing",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "cache",
    category: "traffic",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Two-tier memory and disk HTTP response cache, path rules, Vary, Range slices, and 304 revalidation",
    settings_sections: &["cache"],
  },
  // --- Optional Modules: Observability, Events & Automation ---
  ModuleCatalogEntry {
    id: "analytics",
    category: "observability",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Stage latency stats, slow endpoints, route trends, bandwidth breakdown, and uptime SLA",
    settings_sections: &["uptime"],
  },
  ModuleCatalogEntry {
    id: "logging-audit",
    category: "observability",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "JSONL file access log and tamper-evident audit hash chain verification",
    settings_sections: &["logging", "audit"],
  },
  ModuleCatalogEntry {
    id: "otel",
    category: "observability",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "OpenTelemetry trace export and client OTLP tunnel bridge",
    settings_sections: &["otel"],
  },
  ModuleCatalogEntry {
    id: "alerts",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Built-in threshold alerts and operator-defined alert rules DSL",
    settings_sections: &["alerts"],
  },
  ModuleCatalogEntry {
    id: "webhooks",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Outbound signed webhook delivery with retries and delivery log",
    settings_sections: &["webhooks"],
  },
  ModuleCatalogEntry {
    id: "inbox",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Inbound webhook persistence, inspection, and refire",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "pubsub",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Client-to-client topic messaging over the tunnel WebSocket",
    settings_sections: &[],
  },
  ModuleCatalogEntry {
    id: "scaling",
    category: "automation",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Autoscaling and scale-to-zero webhook orchestration",
    settings_sections: &["scaling"],
  },
  ModuleCatalogEntry {
    id: "edge",
    category: "infrastructure",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Traefik dynamic configuration and edge ask endpoints",
    settings_sections: &["edge"],
  },
  ModuleCatalogEntry {
    id: "ops-data",
    category: "infrastructure",
    tier: ModuleTier::Optional,
    requires: &[],
    description: "Scheduled encrypted database backups, retention pruning, and GDPR purge",
    settings_sections: &["backup", "retention"],
  },
];

/// Curated meta-packs for single-command module setup.
pub const META_PACKS: &[MetaPack] = &[
  MetaPack {
    name: "@starter",
    description: "Default modules bundled with Base: tunnels, inspector, stats, topology",
    modules: &["tunnels", "inspector", "stats", "topology"],
  },
  MetaPack {
    name: "@minimal-prod",
    description: "Lean production edge: built-in TLS, rate limiting, and WAF",
    modules: &["tls", "rate-limit", "waf"],
  },
  MetaPack {
    name: "@hardened",
    description: "Zero-trust security posture: WAF, pinning, canary, stealth, strict policy, outbound",
    modules: &[
      "waf",
      "guard-pinning",
      "guard-canary",
      "guard-stealth",
      "guard-strict",
      "guard-outbound",
    ],
  },
  MetaPack {
    name: "@enterprise-auth",
    description: "Enterprise identity suite: OIDC/SSO, passkeys, TOTP, JWT, and forward auth",
    modules: &[
      "auth-oidc",
      "auth-passkeys",
      "auth-totp",
      "auth-jwt",
      "auth-forward",
    ],
  },
  MetaPack {
    name: "@saas",
    description: "Multi-tenant SaaS operations: rate limiting, quotas, public exposes, and backups",
    modules: &[
      "rate-limit",
      "quotas",
      "exposes",
      "exposes-policy",
      "ops-data",
    ],
  },
  MetaPack {
    name: "@observability",
    description: "Full observability and alerting: analytics, audit chain, OTel, alerts, webhooks",
    modules: &["analytics", "logging-audit", "otel", "alerts", "webhooks"],
  },
];

/// Looks up an official module entry by id.
pub fn find_module(id: &str) -> Option<&'static ModuleCatalogEntry> {
  let needle = id.trim();
  OFFICIAL_MODULES.iter().find(|m| m.id == needle)
}

/// Looks up a meta-pack by name (with or without leading `@`).
pub fn find_meta_pack(name: &str) -> Option<&'static MetaPack> {
  let trimmed = name.trim();
  let with_at = if trimmed.starts_with('@') {
    trimmed.to_string()
  } else {
    format!("@{trimmed}")
  };
  META_PACKS.iter().find(|p| p.name == with_at)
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

/// Expands module names and `@meta-pack` aliases, resolving dependencies in
/// topological order so required modules always precede dependents.
pub fn resolve_with_dependencies(specs: &[String]) -> Result<Vec<String>, String> {
  let mut expanded = Vec::new();
  for raw in specs {
    let token = raw.trim();
    if token.is_empty() {
      continue;
    }
    if token == "@full" {
      for m in OFFICIAL_MODULES {
        expanded.push(m.id.to_string());
      }
      continue;
    }
    if token.starts_with('@') {
      let pack =
        find_meta_pack(token).ok_or_else(|| format!("unknown module meta-pack `{token}`"))?;
      for id in pack.modules {
        expanded.push((*id).to_string());
      }
    } else {
      expanded.push(token.to_string());
    }
  }

  let mut resolved = Vec::new();
  let mut visited = BTreeSet::new();
  let mut visiting = BTreeSet::new();

  fn visit(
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
    if let Some(entry) = find_module(id) {
      for dep in entry.requires {
        visit(dep, visited, visiting, resolved)?;
      }
    }
    visiting.remove(id);
    visited.insert(id.to_string());
    resolved.push(id.to_string());
    Ok(())
  }

  for id in &expanded {
    visit(id, &mut visited, &mut visiting, &mut resolved)?;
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

/// Server settings block controlling active, on-demand, and disabled modules
/// as well as per-module configuration for dynamic `.dll`/`.so`/`.dylib` plugins.
#[derive(Deserialize, Serialize, Debug, Clone, Default, PartialEq, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ModulesSettings {
  /// Module identifiers or `@meta-pack` names enabled at startup, in addition
  /// to the default-enabled starter modules.
  #[schemars(extend("examples" = [["waf", "alerts", "@hardened"]]))]
  pub enabled: Vec<String>,
  /// Pre-approved module identifiers loaded lazily the first time an authorized
  /// client requests them via `requires:`.
  #[schemars(extend("examples" = [["inbox", "cache"]]))]
  pub on_demand: Vec<String>,
  /// Module identifiers explicitly disabled (including default-enabled ones
  /// such as `inspector` or `topology` in lean production deployments).
  #[schemars(extend("examples" = [["inspector", "topology"]]))]
  pub disabled: Vec<String>,
  /// Directory holding dynamic `.dll`/`.so`/`.dylib` module binaries. Unset
  /// uses `<data_dir>/modules`. Read at startup.
  #[serde(skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["./data/modules"]))]
  pub dir: Option<String>,
  /// Allow loading unsigned third-party dynamic module libraries (intended for
  /// local development). Default `false`.
  pub allow_unsigned: bool,
  /// Per-module dynamic configuration documents keyed by module id, passed to
  /// loaded modules via `on_settings`.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  #[schemars(extend("examples" = [{"inbox": {"max_entries": 500}}]))]
  pub config: BTreeMap<String, serde_json::Value>,
}

impl ModulesSettings {
  /// Computes the effective set of enabled module ids, applying `@meta-packs`,
  /// dependency resolution, and explicit `disabled` exclusions.
  ///
  /// When `enabled` is empty and `disabled` is empty, all official modules
  /// remain available for backward-compatible configurations unless a module is
  /// explicitly disabled or placed in `on_demand` only.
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
