//! Cache rules and policies for a service (`cache:` in `aperio.yaml`).
//!
//! A service may enable caching wholesale (`cache: {enabled: true}`), or write
//! path-keyed `rules:` that select storage tier (`memory`, `persistent`,
//! `auto`), query-string key normalization, TTL policy, `Vary` handling,
//! conditional origin revalidation (`If-None-Match` / `304`), and `Range`
//! caching (`full`, `slice`, `off`).
//!
//! Precedence among matching rules is deterministic:
//! 1. Each rule's effective priority is its explicit `priority`, or, when
//!    omitted, the count of non-wildcard characters in its path key (`*` = 0,
//!    `/test` = 5, `/hello` = 6, `/cache/*` = 7, `/cache/a` = 8).
//! 2. Highest effective priority wins.
//! 3. Equal priorities break by declaration order (the earlier rule wins).

use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::units::{ByteSize, Span};

/// Default aligned slice size when `range: {mode: slice}` omits `slice_size`.
pub const DEFAULT_SLICE_SIZE: u64 = 4 * 1024 * 1024;
/// Minimum allowed slice size (`256KB`) so a rule cannot split one file into
/// tens of thousands of tiny origin requests.
pub const MIN_SLICE_SIZE: u64 = 256 * 1024;
/// Maximum allowed slice size (`16MB`) so one slice stays well under tunnel
/// and memory bounds.
pub const MAX_SLICE_SIZE: u64 = 16 * 1024 * 1024;
/// Maximum rules a single service may declare.
pub const MAX_CACHE_RULES: usize = 256;

/// Which storage tier holds cached responses for a service or rule.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum CacheStorage {
  /// In-memory bounded cache (fast, volatile, capped by `cache.max_object_size`).
  #[default]
  Memory,
  /// On-disk persistent cache (survives restarts, supports large streamed files).
  Persistent,
  /// Small responses stay in memory; larger responses spill to persistent disk.
  Auto,
}

/// How query parameters participate in the cache key.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum QueryKeyMode {
  /// Strip known analytics tracking parameters (`utm_*`, `gclid`, `fbclid`, ...).
  #[default]
  Default,
  /// Keep every query parameter as sent.
  All,
  /// Drop the entire query string from the cache key.
  Ignore,
  /// Keep only the query parameters named in `params`.
  Include,
  /// Drop the query parameters named in `params` and keep the rest.
  Exclude,
}

/// Granular query-string cache-key configuration.
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueryKeyOptions {
  /// How query parameters enter the cache key. Default: `default`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["include", "exclude", "ignore"]))]
  pub mode: Option<QueryKeyMode>,
  /// Parameter names used with `include` or `exclude` (case-insensitive).
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  #[schemars(extend("examples" = [["page", "sort", "lang"]]))]
  pub params: Vec<String>,
  /// Sort surviving query parameters alphabetically so `?b=1&a=2` and
  /// `?a=2&b=1` share one cache entry. Default: `false`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub sort: Option<bool>,
}

/// Query-string cache-key policy: either a bare mode (`ignore`, `all`,
/// `default`) or a block with `params` and `sort`.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(untagged)]
pub enum QueryKeyPolicy {
  /// Shorthand mode (`default`, `all`, `ignore`, `include`, `exclude`).
  Mode(QueryKeyMode),
  /// Full options including `params` and `sort`.
  Detailed(QueryKeyOptions),
}

impl Default for QueryKeyPolicy {
  fn default() -> Self {
    QueryKeyPolicy::Mode(QueryKeyMode::Default)
  }
}

impl QueryKeyPolicy {
  /// Resolved mode, parameter list, and sort flag.
  pub fn resolved(&self) -> (QueryKeyMode, &[String], bool) {
    match self {
      QueryKeyPolicy::Mode(m) => (*m, &[], false),
      QueryKeyPolicy::Detailed(o) => (
        o.mode.unwrap_or_default(),
        o.params.as_slice(),
        o.sort.unwrap_or(false),
      ),
    }
  }
}

/// How the server decides the cache lifetime (edge TTL) of a response.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum TtlMode {
  /// Honor the origin's `Cache-Control` (`s-maxage` / `max-age`), clamped by
  /// `min` and `max`. Responses without one are not cached.
  #[default]
  RespectOrigin,
  /// Honor the origin's `Cache-Control` when present; fall back to `status`
  /// or `default` when the origin omits one.
  Default,
  /// Use `status` or `default` regardless of the origin's `max-age` /
  /// `s-maxage`. `no-store`, `private` and `Set-Cookie` are still refused.
  Override,
  /// Bypass caching unless the response status matches an entry in `status`.
  BypassByDefault,
}

/// Edge and browser TTL rules for a cache rule.
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TtlPolicy {
  /// How origin `Cache-Control` interacts with configured TTLs. Default:
  /// `respect-origin`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["respect-origin", "default", "override"]))]
  pub mode: Option<TtlMode>,
  /// Default edge TTL used by `default` and `override` modes.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["1h", "7d"]))]
  pub default: Option<Span>,
  /// Lower bound applied to resolved edge TTLs.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["30s"]))]
  pub min: Option<Span>,
  /// Upper bound applied to resolved edge TTLs.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["24h"]))]
  pub max: Option<Span>,
  /// Per-status edge TTL overrides, keyed by exact code (`"200"`, `"404"`)
  /// or class (`"2xx"`, `"4xx"`). `0s` disables caching for that status.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  #[schemars(extend("examples" = [{"200": "6h", "404": "1m"}]))]
  pub status: BTreeMap<String, Span>,
  /// Optional `Cache-Control: max-age=...` sent to browsers, independent of
  /// the edge TTL. Unset keeps the origin's header.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["5m"]))]
  pub browser: Option<Span>,
}

impl TtlPolicy {
  /// Looks up a configured status-specific TTL: exact status code first
  /// (`"200"`), then status class (`"2xx"`).
  pub fn status_ttl(&self, status: u16) -> Option<Span> {
    let exact = status.to_string();
    if let Some(span) = self.status.get(&exact) {
      return Some(*span);
    }
    let class = format!("{}xx", status / 100);
    self.status.get(&class).copied()
  }
}

/// Default action for `Vary` headers not listed in `vary.headers`.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum VaryDefault {
  /// Do not cache a response whose `Vary` names an unlisted header.
  #[default]
  Bypass,
  /// Ignore unlisted `Vary` headers when keying the cache.
  Ignore,
}

/// How one named header in a response's `Vary` list is keyed.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum VaryAction {
  /// Refuse to cache responses varying on this header.
  #[default]
  Bypass,
  /// Ignore this header in `Vary`.
  Ignore,
  /// Include the visitor's header value directly in the cache key.
  Include,
  /// Normalize the visitor's header value against `values` to avoid key
  /// fragmentation (e.g. `Accept-Language` or `Accept`).
  Normalize,
}

/// Rule for one header inside `vary.headers`.
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VaryHeaderRule {
  /// Action taken when the response varies on this header.
  #[schemars(extend("examples" = ["normalize", "include", "ignore"]))]
  pub action: VaryAction,
  /// Allowed canonical values when `action` is `normalize`.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  #[schemars(extend("examples" = [["en", "tr", "de"]]))]
  pub values: Vec<String>,
}

/// How `Vary` response headers affect cache eligibility and keying.
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VaryPolicy {
  /// What to do when a response's `Vary` mentions a header not in `headers`.
  /// Default: `bypass`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["bypass", "ignore"]))]
  pub default: Option<VaryDefault>,
  /// Per-header handling rules, keyed by header name (case-insensitive).
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  #[schemars(extend("examples" = [{"accept-language": {"action": "normalize", "values": ["en", "tr"]}}]))]
  pub headers: BTreeMap<String, VaryHeaderRule>,
}

/// How HTTP `Range` requests interact with the cache.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
pub enum RangeMode {
  /// Cache the full entity and answer `Range` requests with `206` straight
  /// from memory or disk.
  #[default]
  Full,
  /// Aligned range-slice caching: split requests into fixed-size aligned
  /// chunks (`slice_size`, default `4MB`) cached and revalidated independently
  /// on disk. A file whose origin does not support `Range` is downloaded and
  /// stored whole instead, and visitors' ranges are cut from it.
  Slice,
  /// Requests carrying a `Range` header bypass the cache.
  Off,
}

/// Granular `Range` caching configuration.
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RangeOptions {
  /// Range strategy: `full`, `slice` or `off`. Default: `full`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["full", "slice", "off"]))]
  pub mode: Option<RangeMode>,
  /// Aligned chunk size when `mode` is `slice`. Clamped to `256KB`..`16MB`.
  /// Default: `4MB`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["4MB", "8MB"]))]
  pub slice_size: Option<ByteSize>,
}

/// Range handling policy: a bare mode (`full`, `slice`, `off`) or a block with
/// `slice_size`.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(untagged)]
pub enum RangePolicy {
  /// Shorthand mode (`full`, `slice`, `off`).
  Mode(RangeMode),
  /// Full options including `slice_size`.
  Detailed(RangeOptions),
}

impl Default for RangePolicy {
  fn default() -> Self {
    RangePolicy::Mode(RangeMode::Full)
  }
}

impl RangePolicy {
  /// Resolved mode and clamped slice size in bytes.
  pub fn resolved(&self) -> (RangeMode, u64) {
    match self {
      RangePolicy::Mode(m) => (*m, DEFAULT_SLICE_SIZE),
      RangePolicy::Detailed(o) => {
        let size = o
          .slice_size
          .map(|b| b.0.clamp(MIN_SLICE_SIZE, MAX_SLICE_SIZE))
          .unwrap_or(DEFAULT_SLICE_SIZE);
        (o.mode.unwrap_or_default(), size)
      }
    }
  }
}

/// Optional request-header condition inside a [`CacheRule`].
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeaderMatch {
  /// Header value must equal this (case-insensitive).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["application/json"]))]
  pub equals: Option<String>,
  /// Header value must contain this substring (case-insensitive).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["Android"]))]
  pub contains: Option<String>,
  /// `true` requires the header to be present; `false` requires it to be absent.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [false]))]
  pub present: Option<bool>,
}

impl HeaderMatch {
  /// True when the visitor request's value for this header satisfies the rule.
  pub fn matches(&self, value: Option<&str>) -> bool {
    if let Some(want_present) = self.present
      && value.is_some() != want_present
    {
      return false;
    }
    if let Some(ref eq) = self.equals {
      let Some(v) = value else {
        return false;
      };
      if !v.trim().eq_ignore_ascii_case(eq.trim()) {
        return false;
      }
    }
    if let Some(ref sub) = self.contains {
      let Some(v) = value else {
        return false;
      };
      if !v.to_ascii_lowercase().contains(&sub.to_ascii_lowercase()) {
        return false;
      }
    }
    true
  }
}

/// One path-keyed cache rule under `cache.rules`.
#[derive(Deserialize, Serialize, Default, Debug, Clone, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CacheRule {
  /// Explicit priority overriding the automatic path-key length score. Higher
  /// wins; equal priorities break by declaration order.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [100]))]
  pub priority: Option<u32>,
  /// `true` caches matching requests; `false` bypasses the cache. Default:
  /// `true`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true, false]))]
  pub enabled: Option<bool>,
  /// Storage tier for matched responses: `memory`, `persistent`, or `auto`.
  /// Unset inherits the service's `cache.storage`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["persistent", "memory", "auto"]))]
  pub storage: Option<CacheStorage>,
  /// Serve stale cached responses while no healthy client is connected. Unset
  /// inherits the service's `cache.offline`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub offline: Option<bool>,
  /// Send conditional `If-None-Match` / `If-Modified-Since` requests to the
  /// origin when an entry carrying an origin validator expires, refreshing it
  /// on `304 Not Modified` without re-transferring the body. Unset inherits
  /// the service's `cache.revalidate` (default `true`).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub revalidate: Option<bool>,
  /// Allow caching even when the request carries a `Cookie` header. The
  /// `Cookie` header is stripped from cache-fill requests to the origin so
  /// personalized responses cannot enter the shared cache; responses carrying
  /// `Set-Cookie` are still never cached. Default: `false`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub ignore_cookies: Option<bool>,
  /// Narrow the match to specific file extensions (case-insensitive, without
  /// or with leading dot, e.g. `["mp4", "tar", "gz"]`).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [["mp4", "mov", "m4v"]]))]
  pub extensions: Option<Vec<String>>,
  /// HTTP methods this rule covers (subset of `GET`, `HEAD`). Default:
  /// `["GET", "HEAD"]`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [["GET", "HEAD"]]))]
  pub methods: Option<Vec<String>>,
  /// Additional request-header conditions that must all match.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  #[schemars(extend("examples" = [{"x-preview": {"present": false}}]))]
  pub headers: BTreeMap<String, HeaderMatch>,
  /// Require the request URI to have (`true`) or omit (`false`) a query string.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [false]))]
  pub query_present: Option<bool>,
  /// How query parameters participate in the cache key.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["ignore", {"mode": "include", "params": ["page", "sort"], "sort": true}]))]
  pub query: Option<QueryKeyPolicy>,
  /// Edge and browser TTL rules.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [{"mode": "default", "default": "1h", "status": {"200": "6h"}}]))]
  pub ttl: Option<TtlPolicy>,
  /// How response `Vary` headers are handled.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [{"default": "bypass", "headers": {"accept-encoding": {"action": "include"}}}]))]
  pub vary: Option<VaryPolicy>,
  /// How HTTP `Range` requests are served and cached (`full`, `slice`, `off`).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["full", {"mode": "slice", "slice_size": "4MB"}]))]
  pub range: Option<RangePolicy>,
}

/// The server-side response cache, as far as one service is concerned. The
/// server has to have `cache.enabled` for any of it to do something, and
/// `cache.persistent.enabled` for rules using persistent disk storage.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceCache {
  /// Let the server cache this service's GET/HEAD responses when no more
  /// specific rule under `rules:` matches. Default: `false`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub enabled: Option<bool>,
  /// Keep serving this service's cached responses (marked, even past their
  /// lifetime) while no healthy client is connected, instead of failing with
  /// 504. Default: `false`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub offline: Option<bool>,
  /// Default storage tier when a rule does not name one: `memory`,
  /// `persistent`, or `auto`. Default: `memory`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = ["memory", "persistent", "auto"]))]
  pub storage: Option<CacheStorage>,
  /// Revalidate expired entries carrying an origin `ETag` or `Last-Modified`
  /// via conditional `GET` (`304 Not Modified`) instead of downloading the
  /// full body again. Default: `true`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  #[schemars(extend("examples" = [true]))]
  pub revalidate: Option<bool>,
  /// Path-keyed cache rules (`'*'`, `'/cache/*'`, `'/blobs/**'`). Matching
  /// rules are ranked by `priority` (defaulting to the path key's non-wildcard
  /// character count), with ties broken by declaration order.
  #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
  #[schemars(extend("x-env" = "whole", "examples" = [{
    "*": {"enabled": false},
    "/blobs/**": {"enabled": true, "storage": "persistent", "query": "ignore"}
  }]))]
  pub rules: IndexMap<String, CacheRule>,
}

impl ServiceCache {
  /// True when caching can be active for at least one route of this service:
  /// either the service default is enabled, or at least one rule enables it.
  pub fn is_active(&self) -> bool {
    self.enabled.unwrap_or(false) || self.rules.values().any(|r| r.enabled.unwrap_or(true))
  }

  /// True when the service default or any rule asks for persistent disk
  /// storage (`persistent` or `auto`).
  pub fn uses_persistent(&self) -> bool {
    let want = |s: CacheStorage| matches!(s, CacheStorage::Persistent | CacheStorage::Auto);
    if self.enabled.unwrap_or(false) && self.storage.is_some_and(want) {
      return true;
    }
    self
      .rules
      .values()
      .any(|r| r.enabled.unwrap_or(true) && r.storage.or(self.storage).is_some_and(want))
  }

  /// True when the service default or any rule asks for offline serve-stale.
  pub fn uses_offline(&self) -> bool {
    self.offline.unwrap_or(false) || self.rules.values().any(|r| r.offline.unwrap_or(false))
  }

  /// Validates the cache block and every rule under it.
  pub fn validate(&self) -> Result<(), String> {
    if self.rules.len() > MAX_CACHE_RULES {
      return Err(format!(
        "cache.rules has {} entries (maximum is {MAX_CACHE_RULES})",
        self.rules.len()
      ));
    }
    for (pattern, rule) in &self.rules {
      if pattern.trim().is_empty() {
        return Err("cache.rules contains an empty path key".to_string());
      }
      if let Some(methods) = &rule.methods {
        for m in methods {
          let upper = m.trim().to_ascii_uppercase();
          if !matches!(upper.as_str(), "GET" | "HEAD") {
            return Err(format!(
              "cache.rules['{pattern}'].methods: `{m}` is not cacheable (only GET and HEAD)"
            ));
          }
        }
      }
      if let Some(ttl) = &rule.ttl {
        if let (Some(min), Some(max)) = (ttl.min, ttl.max)
          && min > max
        {
          return Err(format!(
            "cache.rules['{pattern}'].ttl: min ({min}) exceeds max ({max})"
          ));
        }
        for key in ttl.status.keys() {
          if !valid_status_key(key) {
            return Err(format!(
              "cache.rules['{pattern}'].ttl.status: `{key}` is not a status code (write e.g. \"200\", \"404\", or \"2xx\")"
            ));
          }
        }
      }
      if let Some(RangePolicy::Detailed(opts)) = &rule.range
        && let Some(sz) = opts.slice_size
        && (sz.0 < MIN_SLICE_SIZE || sz.0 > MAX_SLICE_SIZE)
      {
        return Err(format!(
          "cache.rules['{pattern}'].range.slice_size: {sz} must be between 256KB and 16MB"
        ));
      }
    }
    Ok(())
  }

  /// Evaluates the rules against an incoming request and returns the effective
  /// cache settings that govern it.
  pub fn resolve<'a, F>(
    &'a self,
    method: &str,
    uri: &str,
    header_lookup: F,
  ) -> ResolvedCacheRule<'a>
  where
    F: Fn(&str) -> Option<&'a str>,
  {
    let (path, query) = match uri.split_once('?') {
      Some((p, q)) => (p, Some(q)),
      None => (uri, None),
    };
    let ext = path_extension(path);
    let method_upper = method.to_ascii_uppercase();

    let mut best: Option<(u32, usize, &'a str, &'a CacheRule)> = None;
    for (idx, (pattern, rule)) in self.rules.iter().enumerate() {
      if !path_glob_matches(pattern, path) {
        continue;
      }
      if let Some(ref methods) = rule.methods {
        if !methods
          .iter()
          .any(|m| m.trim().eq_ignore_ascii_case(&method_upper))
        {
          continue;
        }
      } else if !matches!(method_upper.as_str(), "GET" | "HEAD") {
        continue;
      }
      if let Some(want_query) = rule.query_present
        && query.is_some_and(|q| !q.is_empty()) != want_query
      {
        continue;
      }
      if let Some(ref exts) = rule.extensions {
        let Some(ref actual_ext) = ext else {
          continue;
        };
        if !exts.iter().any(|e| {
          e.trim()
            .trim_start_matches('.')
            .eq_ignore_ascii_case(actual_ext)
        }) {
          continue;
        }
      }
      let headers_ok = rule
        .headers
        .iter()
        .all(|(name, matcher)| matcher.matches(header_lookup(name)));
      if !headers_ok {
        continue;
      }

      let prio = effective_priority(pattern, rule.priority);
      let wins = match best {
        None => true,
        Some((best_prio, best_idx, _, _)) => {
          prio > best_prio || (prio == best_prio && idx < best_idx)
        }
      };
      if wins {
        best = Some((prio, idx, pattern.as_str(), rule));
      }
    }

    let default_storage = self.storage.unwrap_or_default();
    let default_offline = self.offline.unwrap_or(false);
    let default_revalidate = self.revalidate.unwrap_or(true);

    match best {
      Some((priority, _, pattern, rule)) => ResolvedCacheRule {
        matched_pattern: Some(pattern),
        priority,
        enabled: rule.enabled.unwrap_or(true),
        storage: rule.storage.unwrap_or(default_storage),
        offline: rule.offline.unwrap_or(default_offline),
        revalidate: rule.revalidate.unwrap_or(default_revalidate),
        ignore_cookies: rule.ignore_cookies.unwrap_or(false),
        query: rule.query.as_ref(),
        ttl: rule.ttl.as_ref(),
        vary: rule.vary.as_ref(),
        range: rule.range.as_ref(),
      },
      None => ResolvedCacheRule {
        matched_pattern: None,
        priority: 0,
        enabled: self.enabled.unwrap_or(false) && matches!(method_upper.as_str(), "GET" | "HEAD"),
        storage: default_storage,
        offline: default_offline,
        revalidate: default_revalidate,
        ignore_cookies: false,
        query: None,
        ttl: None,
        vary: None,
        range: None,
      },
    }
  }
}

/// The effective cache policy for one concrete request after rule resolution.
#[derive(Debug, Clone)]
pub struct ResolvedCacheRule<'a> {
  /// The winning path key from `cache.rules`, or `None` when the service-level
  /// default applied.
  pub matched_pattern: Option<&'a str>,
  /// Effective priority of the winning rule (0 when no rule matched).
  pub priority: u32,
  /// Whether caching is enabled for this request.
  pub enabled: bool,
  /// Storage tier (`memory`, `persistent`, or `auto`).
  pub storage: CacheStorage,
  /// Whether serve-stale on client outage is enabled.
  pub offline: bool,
  /// Whether conditional origin revalidation (`If-None-Match` / `304`) is on.
  pub revalidate: bool,
  /// Whether incoming `Cookie` headers are ignored (and stripped on origin fill).
  pub ignore_cookies: bool,
  /// Query-string key policy (`None` = `QueryKeyMode::Default`).
  pub query: Option<&'a QueryKeyPolicy>,
  /// Edge/browser TTL policy (`None` = `TtlMode::RespectOrigin`).
  pub ttl: Option<&'a TtlPolicy>,
  /// Vary handling policy (`None` = bypass on any `Vary`).
  pub vary: Option<&'a VaryPolicy>,
  /// Range handling policy (`None` = `RangeMode::Full`).
  pub range: Option<&'a RangePolicy>,
}

/// Default priority of a path key when no explicit `priority:` is written: the
/// count of non-wildcard characters in the pattern.
pub fn default_priority(pattern: &str) -> u32 {
  pattern.chars().filter(|&c| c != '*').count() as u32
}

/// Effective priority of one rule: explicit override when given, otherwise its
/// path key's [`default_priority`].
pub fn effective_priority(pattern: &str, explicit: Option<u32>) -> u32 {
  explicit.unwrap_or_else(|| default_priority(pattern))
}

/// Wildcard path matcher where `*` (and `**`) matches zero or more characters
/// (including `/`), matching CDN/Cloudflare URL wildcard semantics in O(n*m)
/// time with zero recursion or backtracking blowups.
pub fn path_glob_matches(pattern: &str, path: &str) -> bool {
  let p = pattern.as_bytes();
  let s = path.as_bytes();
  let (mut pi, mut si) = (0usize, 0usize);
  let mut star_pi: Option<usize> = None;
  let mut star_si: usize = 0;

  while si < s.len() {
    if pi < p.len() && p[pi] == b'*' {
      // Collapse consecutive `*` (e.g. `**`).
      while pi < p.len() && p[pi] == b'*' {
        pi += 1;
      }
      star_pi = Some(pi);
      star_si = si;
    } else if pi < p.len() && p[pi] == s[si] {
      pi += 1;
      si += 1;
    } else if let Some(sp) = star_pi {
      star_si += 1;
      si = star_si;
      pi = sp;
    } else {
      return false;
    }
  }
  while pi < p.len() && p[pi] == b'*' {
    pi += 1;
  }
  pi == p.len()
}

/// Extracts the lowercase file extension from a URL path's last segment (e.g.
/// `/videos/demo.MP4` -> `Some("mp4")`, `/dir.v1/file` -> `None`).
pub fn path_extension(path: &str) -> Option<String> {
  let last_segment = path.rsplit('/').next()?;
  let (_, ext) = last_segment.rsplit_once('.')?;
  if ext.is_empty() || ext.len() > 32 {
    return None;
  }
  Some(ext.to_ascii_lowercase())
}

fn valid_status_key(key: &str) -> bool {
  if let Ok(code) = key.parse::<u16>() {
    return (100..=599).contains(&code);
  }
  let bytes = key.as_bytes();
  bytes.len() == 3
    && (b'1'..=b'5').contains(&bytes[0])
    && bytes[1].eq_ignore_ascii_case(&b'x')
    && bytes[2].eq_ignore_ascii_case(&b'x')
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
