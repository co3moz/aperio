//! Cache-key construction, query-string normalization, and `Vary` request
//! fingerprinting.

use aperio_config::{QueryKeyMode, QueryKeyPolicy, VaryAction, VaryDefault, VaryPolicy};

/// Legacy cache key helper: `host|normalized_uri` with default tracking-param
/// stripping. Kept for micro-benchmarks and tests that have no org or rule.
pub(crate) fn cache_key(host: Option<&str>, uri: &str) -> String {
  format!("{}|{}", host.unwrap_or(""), normalize_cache_uri(uri))
}

/// Full cache key carrying tenant isolation, normalized hostname, policy-shaped
/// URI, and optional `Vary` fingerprint.
pub(crate) fn build_cache_key(
  org_id: Option<&str>,
  host: Option<&str>,
  uri: &str,
  query_policy: Option<&QueryKeyPolicy>,
  vary_fingerprint: Option<&str>,
) -> String {
  let org = org_id.unwrap_or("");
  let host_norm = host.unwrap_or("").to_ascii_lowercase();
  let norm_uri = normalize_uri_with_policy(uri, query_policy);
  match (org.is_empty(), vary_fingerprint) {
    (true, None) => format!("{host_norm}|{norm_uri}"),
    (true, Some(v)) => format!("{host_norm}|{norm_uri}|v:{v}"),
    (false, None) => format!("{org}@{host_norm}|{norm_uri}"),
    (false, Some(v)) => format!("{org}@{host_norm}|{norm_uri}|v:{v}"),
  }
}

/// Cache key for one aligned range slice of `parent_key`.
pub(crate) fn slice_cache_key(parent_key: &str, slice_size: u64, slice_index: u64) -> String {
  format!("{parent_key}|slice:{slice_size}:{slice_index}")
}

/// True for query-parameter names that only carry click/analytics tracking and
/// never affect the response, so they can be dropped from the cache key.
fn is_tracking_param(name: &str) -> bool {
  let n = name.to_ascii_lowercase();
  n.starts_with("utm_")
    || matches!(
      n.as_str(),
      "gclid" | "fbclid" | "gbraid" | "wbraid" | "mc_cid" | "mc_eid" | "_ga" | "igshid"
    )
}

/// Drops tracking parameters from a request URI for cache-key purposes,
/// preserving the order of the remaining parameters.
pub(crate) fn normalize_cache_uri(uri: &str) -> String {
  normalize_uri_with_policy(uri, None)
}

/// Normalizes a request URI's query string according to `policy` for cache-key
/// construction. The URI forwarded to the backend is never altered.
pub(crate) fn normalize_uri_with_policy(uri: &str, policy: Option<&QueryKeyPolicy>) -> String {
  let Some((path, query)) = uri.split_once('?') else {
    return uri.to_string();
  };
  let (mode, params, sort) = policy.map(QueryKeyPolicy::resolved).unwrap_or_default();
  if mode == QueryKeyMode::Ignore {
    return path.to_string();
  }
  let mut kept: Vec<&str> = query
    .split('&')
    .filter(|p| {
      if p.is_empty() {
        return false;
      }
      let name = p.split('=').next().unwrap_or("");
      match mode {
        QueryKeyMode::Default => !is_tracking_param(name),
        QueryKeyMode::All => true,
        QueryKeyMode::Ignore => false,
        QueryKeyMode::Include => params.iter().any(|k| k.eq_ignore_ascii_case(name)),
        QueryKeyMode::Exclude => !params.iter().any(|k| k.eq_ignore_ascii_case(name)),
      }
    })
    .collect();
  if sort {
    kept.sort_unstable();
  }
  if kept.is_empty() {
    path.to_string()
  } else {
    format!("{path}?{}", kept.join("&"))
  }
}

/// Computes the deterministic `Vary` fingerprint for an incoming request from
/// the rule's configured `vary.headers` (`include` and `normalize` entries).
///
/// Computed at lookup time so cache lookups stay a single O(1) key check.
/// At store time, [`response_vary_allowed`] verifies that the origin's actual
/// `Vary` header only names headers covered by this policy.
pub(crate) fn vary_lookup_fingerprint(
  req_headers: &axum::http::HeaderMap,
  policy: Option<&VaryPolicy>,
) -> Option<String> {
  let policy = policy?;
  let mut parts: Vec<(String, String)> = Vec::new();
  for (raw_name, rule) in &policy.headers {
    let name = raw_name.trim().to_ascii_lowercase();
    if name.is_empty() {
      continue;
    }
    let val = req_headers
      .get(name.as_str())
      .and_then(|v| v.to_str().ok())
      .unwrap_or("");
    match rule.action {
      VaryAction::Include => {
        parts.push((name, val.trim().to_ascii_lowercase()));
      }
      VaryAction::Normalize => {
        let canonical = normalize_vary_value(&name, val, &rule.values);
        parts.push((name, canonical));
      }
      VaryAction::Ignore | VaryAction::Bypass => {}
    }
  }
  if parts.is_empty() {
    return None;
  }
  parts.sort_by(|a, b| a.0.cmp(&b.0));
  let joined = parts
    .into_iter()
    .map(|(k, v)| format!("{k}={v}"))
    .collect::<Vec<_>>()
    .join("&");
  Some(joined)
}

/// Checks whether a response's `Vary` header(s) are permitted by `policy`.
///
/// `Vary: *` is always refused (per RFC 9111). Without a `VaryPolicy`, any
/// `Vary` header disqualifies caching, matching the safe default.
pub(crate) fn response_vary_allowed(
  headers: &[(String, String)],
  policy: Option<&VaryPolicy>,
) -> bool {
  let vary_names: Vec<String> = headers
    .iter()
    .filter(|(k, _)| k.eq_ignore_ascii_case("vary"))
    .flat_map(|(_, v)| v.split(','))
    .map(|s| s.trim().to_ascii_lowercase())
    .filter(|s| !s.is_empty())
    .collect();

  if vary_names.is_empty() {
    return true;
  }
  if vary_names.iter().any(|n| n == "*") {
    return false;
  }
  let Some(policy) = policy else {
    return false;
  };
  let default_action = policy.default.unwrap_or_default();
  for name in &vary_names {
    let matched = policy
      .headers
      .iter()
      .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
      .map(|(_, r)| r.action);
    match matched {
      Some(VaryAction::Bypass) => return false,
      Some(VaryAction::Ignore | VaryAction::Include | VaryAction::Normalize) => {}
      None => match default_action {
        VaryDefault::Bypass => return false,
        VaryDefault::Ignore => {}
      },
    }
  }
  true
}

/// Normalizes a header value (such as `Accept-Language: tr-TR,tr;q=0.9,en;q=0.8`
/// or `Accept: text/html,application/json;q=0.9`) against the rule's allowed
/// canonical `values`, picking the highest-q matching value.
fn normalize_vary_value(header_name: &str, raw: &str, allowed: &[String]) -> String {
  if allowed.is_empty() || raw.trim().is_empty() {
    return String::new();
  }
  let mut weighted: Vec<(&str, u16)> = raw
    .split(',')
    .filter_map(|item| {
      let mut segs = item.split(';');
      let token = segs.next()?.trim();
      if token.is_empty() {
        return None;
      }
      let mut q: u16 = 1000;
      for param in segs {
        if let Some(qval) = param.trim().strip_prefix("q=")
          && let Ok(f) = qval.trim().parse::<f32>()
        {
          q = (f.clamp(0.0, 1.0) * 1000.0).round() as u16;
        }
      }
      (q > 0).then_some((token, q))
    })
    .collect();
  // Highest quality first; stable order breaks ties as sent by the client.
  weighted.sort_by_key(|a| std::cmp::Reverse(a.1));

  let is_lang = header_name.eq_ignore_ascii_case("accept-language");
  for (token, _) in weighted {
    let tok_lower = token.to_ascii_lowercase();
    for candidate in allowed {
      let cand_lower = candidate.trim().to_ascii_lowercase();
      if tok_lower == cand_lower {
        return cand_lower;
      }
      // Language prefix matching: `tr-TR` matches configured `tr`.
      if is_lang
        && let Some(primary) = tok_lower.split('-').next()
        && primary == cand_lower
      {
        return cand_lower;
      }
    }
  }
  String::new()
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
