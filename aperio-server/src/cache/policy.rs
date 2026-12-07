//! HTTP caching semantics: request/response eligibility, TTL resolution,
//! origin validator extraction, `304 Not Modified` header merging, and byte
//! range evaluation.

use aperio_config::{TtlMode, TtlPolicy, VaryPolicy};
use std::time::Duration;

use super::key::response_vary_allowed;

/// Origin-supplied cache validators stored separately from Aperio's
/// synthesized `"ap-..."` ETag so conditional origin revalidation only ever
/// sends validators the backend itself recognizes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OriginValidators {
  pub(crate) etag: Option<String>,
  pub(crate) last_modified: Option<String>,
}

impl OriginValidators {
  pub(crate) fn is_empty(&self) -> bool {
    self.etag.is_none() && self.last_modified.is_none()
  }
}

/// Extracts origin `ETag` and `Last-Modified` before any synthetic ETag is added.
pub(crate) fn extract_origin_validators(headers: &[(String, String)]) -> OriginValidators {
  let mut out = OriginValidators::default();
  for (name, value) in headers {
    let trimmed = value.trim();
    if trimmed.is_empty() {
      continue;
    }
    if name.eq_ignore_ascii_case("etag") && out.etag.is_none() {
      out.etag = Some(trimmed.to_string());
    } else if name.eq_ignore_ascii_case("last-modified") && out.last_modified.is_none() {
      out.last_modified = Some(trimmed.to_string());
    }
  }
  out
}

/// Strong ETag synthesized from a cached body (hex SHA-256, truncated).
/// Backends that send their own validator are left untouched; this only
/// fills the gap so conditional requests can be answered at the edge.
pub(crate) fn synthesize_etag(body: &[u8]) -> String {
  use sha2::{Digest, Sha256};
  let mut hasher = Sha256::new();
  hasher.update(body);
  finalize_etag(hasher)
}

/// Formats an already-fed SHA-256 hasher into Aperio's synthesized ETag format.
pub(crate) fn finalize_etag(hasher: sha2::Sha256) -> String {
  use sha2::Digest;
  let digest = hasher.finalize();
  let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
  format!("\"ap-{hex}\"")
}

/// True when an `If-None-Match` header value matches `etag`: either `*` or
/// any member of the comma-separated list, compared weakly (a `W/` prefix on
/// either side is ignored, per RFC 9110 conditional-GET semantics).
pub(crate) fn if_none_match_matches(if_none_match: &str, etag: &str) -> bool {
  let strip = |t: &str| t.trim().trim_start_matches("W/").to_string();
  let target = strip(etag);
  if target.is_empty() {
    return false;
  }
  if_none_match
    .split(',')
    .any(|candidate| candidate.trim() == "*" || strip(candidate) == target)
}

/// Extracts the surrogate cache tags a response advertises via `Surrogate-Key`
/// (space-separated, the CDN convention) for tag-based purge.
pub(crate) fn response_surrogate_keys(headers: &[(String, String)]) -> Vec<String> {
  headers
    .iter()
    .filter(|(n, _)| n.eq_ignore_ascii_case("surrogate-key"))
    .flat_map(|(_, v)| v.split_whitespace().map(|s| s.to_string()))
    .collect()
}

/// Parsed `Cache-Control` directives relevant to shared caching.
#[derive(Default)]
struct CacheControlInfo {
  present: bool,
  no_store: bool,
  private: bool,
  no_cache: bool,
  s_maxage: Option<u64>,
  max_age: Option<u64>,
  swr: Option<u64>,
}

fn parse_cache_control(headers: &[(String, String)]) -> CacheControlInfo {
  let mut info = CacheControlInfo::default();
  for (name, value) in headers {
    if !name.eq_ignore_ascii_case("cache-control") {
      continue;
    }
    info.present = true;
    for directive in value.split(',') {
      let d = directive.trim().to_ascii_lowercase();
      if d == "no-store" {
        info.no_store = true;
      } else if d == "private" {
        info.private = true;
      } else if d == "no-cache" || d.starts_with("no-cache=") {
        info.no_cache = true;
      } else if let Some(v) = d.strip_prefix("s-maxage=")
        && let Ok(secs) = v.trim().parse::<u64>()
      {
        info.s_maxage = Some(secs);
      } else if let Some(v) = d.strip_prefix("max-age=")
        && let Ok(secs) = v.trim().parse::<u64>()
      {
        info.max_age = Some(secs);
      } else if let Some(v) = d.strip_prefix("stale-while-revalidate=")
        && let Ok(secs) = v.trim().parse::<u64>()
      {
        info.swr = Some(secs);
      }
    }
  }
  info
}

fn has_set_cookie(headers: &[(String, String)]) -> bool {
  headers
    .iter()
    .any(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
}

/// True when a response must not be cached regardless of a positive TTL:
/// it carries `Vary`/`Set-Cookie`, or a `Cache-Control` `no-store`/`no-cache`/
/// `private`. Kept for legacy call sites and tests.
#[cfg(test)]
pub(crate) fn response_uncacheable(headers: &[(String, String)]) -> bool {
  if has_set_cookie(headers) || !response_vary_allowed(headers, None) {
    return true;
  }
  let cc = parse_cache_control(headers);
  cc.no_store || cc.no_cache || cc.private
}

/// Legacy `Cache-Control`-only TTL helper (no rule policy).
#[allow(dead_code)] // Benchmarked directly in benches/hot_paths.rs and tested in cache_tests.rs.
pub(crate) fn response_cache_ttl(headers: &[(String, String)]) -> Option<Duration> {
  if has_set_cookie(headers) || !response_vary_allowed(headers, None) {
    return None;
  }
  let cc = parse_cache_control(headers);
  if !cc.present || cc.no_store || cc.no_cache || cc.private {
    return None;
  }
  let secs = cc.s_maxage.or(cc.max_age)?;
  (secs > 0).then(|| Duration::from_secs(secs))
}

/// Extracts the `stale-while-revalidate` window (RFC 5861) a response
/// advertises via `Cache-Control`. Zero = none.
#[cfg(test)]
pub(crate) fn response_swr_window(headers: &[(String, String)]) -> Duration {
  parse_cache_control(headers)
    .swr
    .map(Duration::from_secs)
    .unwrap_or(Duration::ZERO)
}

/// Decision produced for one origin response under a resolved cache rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponseCacheDecision {
  /// Store the response with `ttl` and `swr`. A zero `ttl` with
  /// `must_revalidate = true` represents RFC 9111 `no-cache` with a validator:
  /// stored on disk/RAM and validated via `If-None-Match` -> `304` on each hit.
  Store {
    ttl: Duration,
    swr: Duration,
    must_revalidate: bool,
  },
  /// Do not store this response.
  Bypass,
}

/// Evaluates whether and for how long a response with `status` and `headers`
/// may be stored under `ttl_policy`, `vary_policy`, `revalidate`, and server
/// `negative_ttl`.
pub(crate) fn evaluate_response_cacheability(
  status: u16,
  headers: &[(String, String)],
  ttl_policy: Option<&TtlPolicy>,
  vary_policy: Option<&VaryPolicy>,
  revalidate: bool,
  negative_ttl: Duration,
) -> ResponseCacheDecision {
  // Never store session cookies, no-store, private, or disallowed Vary.
  if has_set_cookie(headers) || !response_vary_allowed(headers, vary_policy) {
    return ResponseCacheDecision::Bypass;
  }
  let cc = parse_cache_control(headers);
  if cc.no_store || cc.private {
    return ResponseCacheDecision::Bypass;
  }
  let swr = cc.swr.map(Duration::from_secs).unwrap_or(Duration::ZERO);
  let validators = extract_origin_validators(headers);

  // RFC 9111 `no-cache`: allowed to store when conditional revalidation is on
  // and the origin supplied a validator (ETag / Last-Modified), with TTL = 0
  // so every lookup revalidates via `If-None-Match` -> `304`.
  if cc.no_cache {
    if revalidate && status == 200 && !validators.is_empty() {
      return ResponseCacheDecision::Store {
        ttl: Duration::ZERO,
        swr: Duration::ZERO,
        must_revalidate: true,
      };
    }
    return ResponseCacheDecision::Bypass;
  }

  let origin_ttl = if cc.present {
    cc.s_maxage
      .or(cc.max_age)
      .filter(|&s| s > 0)
      .map(Duration::from_secs)
  } else {
    None
  };

  let clamp = |mut d: Duration, p: Option<&TtlPolicy>| -> Duration {
    if let Some(p) = p {
      if let Some(min) = p.min {
        d = d.max(min.0);
      }
      if let Some(max) = p.max {
        d = d.min(max.0);
      }
    }
    d
  };

  let mode = ttl_policy.and_then(|p| p.mode).unwrap_or_default();

  // Configured per-status TTL (e.g. `"200": "6h"`, `"404": "1m"`).
  let status_override = ttl_policy.and_then(|p| p.status_ttl(status));

  let resolved_ttl: Option<Duration> = match mode {
    TtlMode::RespectOrigin => {
      if status == 200 {
        origin_ttl.map(|d| clamp(d, ttl_policy))
      } else if matches!(status, 404 | 410) {
        status_override
          .map(|s| s.0)
          .or((!negative_ttl.is_zero()).then_some(negative_ttl))
          .filter(|d| !d.is_zero())
      } else {
        status_override.map(|s| s.0).filter(|d| !d.is_zero())
      }
    }
    TtlMode::Default => {
      if let Some(d) = origin_ttl
        && status == 200
      {
        Some(clamp(d, ttl_policy))
      } else if let Some(s) = status_override {
        (!s.is_zero()).then(|| clamp(s.0, ttl_policy))
      } else if status == 200 {
        ttl_policy
          .and_then(|p| p.default)
          .filter(|s| !s.is_zero())
          .map(|s| clamp(s.0, ttl_policy))
      } else if matches!(status, 404 | 410) && !negative_ttl.is_zero() {
        Some(negative_ttl)
      } else {
        None
      }
    }
    TtlMode::Override => {
      if let Some(s) = status_override {
        (!s.is_zero()).then(|| clamp(s.0, ttl_policy))
      } else if status == 200 {
        ttl_policy
          .and_then(|p| p.default)
          .filter(|s| !s.is_zero())
          .map(|s| clamp(s.0, ttl_policy))
          .or_else(|| origin_ttl.map(|d| clamp(d, ttl_policy)))
      } else if matches!(status, 404 | 410) && !negative_ttl.is_zero() {
        Some(negative_ttl)
      } else {
        None
      }
    }
    TtlMode::BypassByDefault => status_override
      .filter(|s| !s.is_zero())
      .map(|s| clamp(s.0, ttl_policy)),
  };

  match resolved_ttl {
    Some(ttl) if !ttl.is_zero() => ResponseCacheDecision::Store {
      ttl,
      swr,
      must_revalidate: false,
    },
    _ => ResponseCacheDecision::Bypass,
  }
}

/// Merges headers from a `304 Not Modified` origin response into the stored
/// entry's headers per RFC 9111 section 3.2: metadata headers sent by the 304
/// replace the stored ones while entity headers (such as `Content-Type`) stay.
pub(crate) fn merge_revalidated_headers(
  stored: &[(String, String)],
  res_304: &[(String, String)],
) -> Vec<(String, String)> {
  let mut out: Vec<(String, String)> = stored.to_vec();
  let mut replaced: Vec<String> = Vec::new();
  for (name, _) in res_304 {
    let lower = name.to_ascii_lowercase();
    if is_304_updatable_header(&lower) && !replaced.contains(&lower) {
      replaced.push(lower);
    }
  }
  out.retain(|(k, _)| !replaced.contains(&k.to_ascii_lowercase()));
  for (name, value) in res_304 {
    let lower = name.to_ascii_lowercase();
    if is_304_updatable_header(&lower) {
      out.push((name.clone(), value.clone()));
    }
  }
  out
}

fn is_304_updatable_header(lower: &str) -> bool {
  matches!(
    lower,
    "cache-control"
      | "etag"
      | "expires"
      | "last-modified"
      | "date"
      | "vary"
      | "surrogate-key"
      | "content-location"
  )
}

/// Applies an optional `ttl.browser` override to visitor-bound headers without
/// modifying the stored edge headers.
pub(crate) fn apply_browser_ttl(
  headers: &mut Vec<(String, String)>,
  browser_ttl: Option<aperio_config::units::Span>,
) {
  let Some(span) = browser_ttl else {
    return;
  };
  headers.retain(|(k, _)| !k.eq_ignore_ascii_case("cache-control"));
  let secs = span.as_secs();
  let val = if secs == 0 {
    "no-cache".to_string()
  } else {
    format!("public, max-age={secs}")
  };
  headers.push(("cache-control".to_string(), val));
}

/// Outcome of evaluating a request's `Range` header against a cached body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeOutcome {
  /// Serve the full body (no/unsupported/multi range).
  Full,
  /// Serve `body[start..=end]` as a 206 Partial Content.
  Partial(u64, u64),
  /// The range lies entirely outside the body: 416 with `bytes */len`.
  Unsatisfiable,
}

/// Evaluates a `Range` header value against a body of `len` bytes. Only
/// single `bytes=` ranges are honored; multipart ranges and other units are
/// answered with the full body, which RFC 9110 explicitly permits.
pub(crate) fn evaluate_range(range: &str, len: u64) -> RangeOutcome {
  let Some(spec) = range.trim().strip_prefix("bytes=") else {
    return RangeOutcome::Full;
  };
  if spec.contains(',') || len == 0 {
    return RangeOutcome::Full;
  }
  let Some((start_raw, end_raw)) = spec.split_once('-') else {
    return RangeOutcome::Full;
  };
  let (start_raw, end_raw) = (start_raw.trim(), end_raw.trim());
  if start_raw.is_empty() {
    // Suffix form: the last N bytes.
    let Ok(suffix) = end_raw.parse::<u64>() else {
      return RangeOutcome::Full;
    };
    if suffix == 0 {
      return RangeOutcome::Unsatisfiable;
    }
    let start = len.saturating_sub(suffix);
    return RangeOutcome::Partial(start, len - 1);
  }
  let Ok(start) = start_raw.parse::<u64>() else {
    return RangeOutcome::Full;
  };
  if start >= len {
    return RangeOutcome::Unsatisfiable;
  }
  let end = if end_raw.is_empty() {
    len - 1
  } else {
    match end_raw.parse::<u64>() {
      Ok(e) => e.min(len - 1),
      Err(_) => return RangeOutcome::Full,
    }
  };
  if end < start {
    return RangeOutcome::Full;
  }
  RangeOutcome::Partial(start, end)
}

/// True when the request itself allows a cached answer: GET or HEAD with no
/// `Authorization`, no `Cookie` (unless `ignore_cookies` is set), and no
/// `Cache-Control: no-cache`/`no-store` override.
pub(crate) fn request_cacheable_with_rule(
  method: &str,
  headers: &axum::http::HeaderMap,
  ignore_cookies: bool,
) -> bool {
  if !matches!(method, "GET" | "HEAD") {
    return false;
  }
  if headers.contains_key("authorization") {
    return false;
  }
  if !ignore_cookies && headers.contains_key("cookie") {
    return false;
  }
  if let Some(cc) = headers.get("cache-control").and_then(|v| v.to_str().ok()) {
    let cc = cc.to_ascii_lowercase();
    if cc.contains("no-cache") || cc.contains("no-store") {
      return false;
    }
  }
  true
}

/// Legacy helper: plain GET/HEAD without credentials or cookies.
pub(crate) fn request_cacheable(method: &str, headers: &axum::http::HeaderMap) -> bool {
  request_cacheable_with_rule(method, headers, false)
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
