//! Which site a request falls under, and what a site's `waf` rules say,
//! shared by the modules that act on sites (`waf`, `rate-limit`) and by the
//! server, which refuses a document whose rules cannot work when it is
//! written.
//!
//! Pure: no request type of any HTTP library, headers are `(name, value)`
//! pairs. The settings document a module is handed has passed the server's
//! validation, so [`SiteScope::of`] only normalizes what validation accepts.

use regex::Regex;

use crate::Site;

/// True when one allowlist pattern (`*`, `*.acme.com`, or an exact hostname)
/// covers `host`.
///
/// Allocation-free on purpose: this runs per request on the proxy's hot path
/// once any maintenance flag exists, and the obvious spelling cost a
/// lowercased copy of the hostname plus a `format!` per pattern, per request.
/// Compared as bytes rather than as `str` so a Host header that is not UTF-8
/// where the suffix begins cannot panic on a slice boundary.
pub fn pattern_matches_host(pattern: &str, host: &str) -> bool {
  if pattern == "*" {
    return true;
  }
  let host = host.trim_end_matches('.').as_bytes();
  if let Some(suffix) = pattern.strip_prefix("*.") {
    let (n, m) = (host.len(), suffix.len());
    // A label of at least one character, then a dot, then the suffix.
    return n > m + 1
      && host[n - m - 1] == b'.'
      && host[n - m..].eq_ignore_ascii_case(suffix.as_bytes());
  }
  if let Some(star) = pattern.find('*') {
    // Partial leftmost label: the text on each side of the placeholder has to
    // sit in the host's first label, which must have something between them.
    let (pat_head, pat_tail) = pattern.split_at(star);
    let pat_tail = &pat_tail[1..];
    let Some(dot) = host.iter().position(|b| *b == b'.') else {
      return false;
    };
    let (label, rest) = host.split_at(dot);
    // Everything after the first label is matched exactly, so the pattern
    // covers one level and cannot reach a deeper subdomain.
    let Some((pat_label_tail, pat_rest)) = pat_tail.split_once('.') else {
      return false;
    };
    return label.len() > pat_head.len() + pat_label_tail.len()
      && label[..pat_head.len()].eq_ignore_ascii_case(pat_head.as_bytes())
      && label[label.len() - pat_label_tail.len()..]
        .eq_ignore_ascii_case(pat_label_tail.as_bytes())
      && rest[1..].eq_ignore_ascii_case(pat_rest.as_bytes());
  }
  host.eq_ignore_ascii_case(pattern.as_bytes())
}

pub fn normalize_hostname_bind(host: &str) -> Option<String> {
  const MAX_HOSTNAME_LEN: usize = 253;

  let trimmed = host.trim().trim_end_matches('.').to_ascii_lowercase();
  // Strip a port suffix (not applicable to bracketed IPv6 literals).
  let without_port = match trimmed.split_once(':') {
    Some((h, port)) if !h.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h.to_string(),
    _ => trimmed,
  };
  if without_port.is_empty() || without_port.len() > MAX_HOSTNAME_LEN {
    return None;
  }
  let valid = without_port
    .split('.')
    .all(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
  if !valid {
    return None;
  }
  Some(without_port)
}

/// Normalizes one entry of an organization's hostname allowlist, lowercased
/// and without a trailing dot or port. Three shapes:
///
/// - an exact hostname, `acme.com`
/// - a subdomain wildcard, `*.acme.com`: every subdomain at any depth, never
///   the apex
/// - a **partial** leftmost label, `*-pi.acme.com` or `dev-*.acme.com`: one
///   label, matching the text around the `*`
///
/// The third is the same shape `random_subdomain` already accepts, and it is
/// what a fleet naming convention looks like: a tenant who owns every
/// `<something>-pi.acme.com` should be able to say so without being handed
/// `*.acme.com`, which is the whole domain and rather more than they own.
///
/// `*` on its own means "unrestricted". Returns None for anything else,
/// including a `*` outside the leftmost label or more than one of them: two
/// placeholders read as if both were free, and only the first would be.
pub fn normalize_org_hostname_pattern(raw: &str) -> Option<String> {
  let trimmed = raw.trim().trim_end_matches('.').to_ascii_lowercase();
  if trimmed.is_empty() {
    return None;
  }
  if trimmed == "*" {
    return Some("*".to_string());
  }
  if let Some(rest) = trimmed.strip_prefix("*.") {
    // Subdomain wildcard. The remainder must be a plain hostname: reuse the
    // bind normalizer so the allowlist can never hold something a bind could
    // not match anyway, and a wildcard needs something to be a subdomain
    // *of*, so a bare TLD is out.
    let normalized = normalize_hostname_bind(rest)?;
    return normalized.contains('.').then(|| format!("*.{normalized}"));
  }
  if trimmed.contains('*') {
    // Partial label. Exactly one placeholder, in the leftmost label only, and
    // the pattern has to describe a real hostname once it is filled in.
    if trimmed.matches('*').count() != 1 {
      return None;
    }
    let (head, tail) = trimmed.split_once('.')?;
    if !head.contains('*') || tail.contains('*') || !tail.contains('.') {
      return None;
    }
    normalize_hostname_bind(&trimmed.replacen('*', "abc123", 1))?;
    return Some(trimmed);
  }
  normalize_hostname_bind(&trimmed)
}

/// True when `uri_path` falls under a path `bind` on a segment boundary, so
/// `/apixyz` is not under `/api`.
pub fn path_matches_bind(uri_path: &str, bind: &str) -> bool {
  uri_path == bind || uri_path.starts_with(&format!("{}/", bind))
}

/// How specific a hostname pattern is: `*` matches everything and ranks last,
/// a subdomain wildcard next, a partial label above it, an exact name first.
/// A longer pattern is the narrower one.
pub fn host_rank(pattern: &str) -> u32 {
  let len = pattern.len() as u32;
  if pattern == "*" {
    0
  } else if pattern.starts_with("*.") {
    1_000 + len
  } else if pattern.contains('*') {
    2_000 + len
  } else {
    3_000 + len
  }
}

/// Where one site applies: its hostname pattern and optional path prefix,
/// with its position in the `sites` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteScope {
  /// Position in the `sites` setting; what names the site in a message and
  /// keys anything kept per site.
  pub index: usize,
  pub hostname: String,
  pub path: Option<String>,
  rank: (u32, usize),
}

impl SiteScope {
  /// The scope of `raw`, the `index`th site.
  pub fn of(index: usize, raw: &Site) -> SiteScope {
    let hostname = raw
      .hostname
      .trim()
      .trim_end_matches('.')
      .to_ascii_lowercase();
    let path = raw
      .path
      .as_deref()
      .map(|p| p.trim().trim_end_matches('/'))
      .filter(|p| !p.is_empty() && *p != "/")
      .map(|p| {
        if p.starts_with('/') {
          p.to_string()
        } else {
          format!("/{p}")
        }
      });
    let rank = (host_rank(&hostname), path.as_deref().map_or(0, str::len));
    SiteScope {
      index,
      hostname,
      path,
      rank,
    }
  }

  /// True when a request for `host` and `path` falls under this site.
  pub fn matches(&self, host: Option<&str>, path: &str) -> bool {
    (self.hostname == "*" || host.is_some_and(|h| pattern_matches_host(&self.hostname, h)))
      && self
        .path
        .as_deref()
        .is_none_or(|p| path_matches_bind(path, p))
  }

  /// `sites[i] (hostname/path)`, the way the server names a site.
  pub fn shown(&self, raw: &Site) -> String {
    format!(
      "sites[{}] ({}{})",
      self.index,
      raw.hostname.trim(),
      raw.path.as_deref().map(str::trim).unwrap_or("")
    )
  }
}

/// The scopes of every site, most specific first; equal ranks keep the order
/// they were written in.
pub fn scopes(sites: &[Site]) -> Vec<SiteScope> {
  let mut out: Vec<SiteScope> = sites
    .iter()
    .enumerate()
    .map(|(i, s)| SiteScope::of(i, s))
    .collect();
  out.sort_by_key(|s| std::cmp::Reverse(s.rank));
  out
}

/// One compiled rule.
#[derive(Clone, Debug)]
pub struct WafRule {
  path: Option<Regex>,
  /// Uppercased HTTP methods; None = any method.
  methods: Option<Vec<String>>,
  /// (lowercased header name, value regex).
  header: Option<(String, Regex)>,
  /// When set, this is a body-size rule (413) instead of a deny rule (403).
  pub max_body: Option<usize>,
  /// Human-readable description, for the log and the `x-aperio-limit` reason.
  pub desc: String,
}

impl WafRule {
  /// Compiles one rule; `at` names it in an error and its description
  /// (`waf[0]`), and the site puts its own name in front.
  pub fn compile(rule: &crate::WafRule, at: &str) -> Result<WafRule, String> {
    if rule.path.is_none()
      && rule.methods.is_none()
      && rule.header.is_none()
      && rule.max_body.is_none()
    {
      return Err(format!(
        "{at}: sets no condition, so it would refuse every request; give it a `path`, \
         `methods`, `header` or `max_body`"
      ));
    }
    let path = rule
      .path
      .as_deref()
      .map(Regex::new)
      .transpose()
      .map_err(|e| format!("{at}.path: not a regular expression: {e}"))?;
    let header = match &rule.header {
      None => None,
      Some(h) => Some((
        h.name.trim().to_ascii_lowercase(),
        Regex::new(&h.regex)
          .map_err(|e| format!("{at}.header.regex: not a regular expression: {e}"))?,
      )),
    };
    let methods: Option<Vec<String>> = rule
      .methods
      .as_ref()
      .map(|m| m.iter().map(|s| s.trim().to_ascii_uppercase()).collect());
    if methods.as_ref().is_some_and(Vec::is_empty) {
      return Err(format!(
        "{at}.methods: is empty, which would match nothing; leave it out to match every method"
      ));
    }
    let max_body = rule.max_body.map(|b| b.0 as usize);
    let desc = describe(rule.path.as_deref(), &methods, &header, max_body, at);
    Ok(WafRule {
      path,
      methods,
      header,
      max_body,
      desc,
    })
  }

  /// True when every condition this rule sets matches the request.
  pub fn conditions_match(&self, method: &str, path: &str, headers: &[(String, String)]) -> bool {
    if let Some(re) = &self.path
      && !re.is_match(path)
    {
      return false;
    }
    if let Some(methods) = &self.methods
      && !methods.iter().any(|m| m == method)
    {
      return false;
    }
    if let Some((name, re)) = &self.header {
      let matched = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .is_some_and(|(_, v)| re.is_match(v));
      if !matched {
        return false;
      }
    }
    true
  }

  /// True when this is a deny rule (no `max_body`) matching the request.
  pub fn denies(&self, method: &str, path: &str, headers: &[(String, String)]) -> bool {
    self.max_body.is_none() && self.conditions_match(method, path, headers)
  }

  /// True when this is a size rule the request matches and a body of
  /// `body_len` exceeds.
  pub fn refuses_body(
    &self,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body_len: usize,
  ) -> bool {
    self
      .max_body
      .is_some_and(|limit| body_len > limit && self.conditions_match(method, path, headers))
  }
}

fn describe(
  path: Option<&str>,
  methods: &Option<Vec<String>>,
  header: &Option<(String, Regex)>,
  max_body: Option<usize>,
  at: &str,
) -> String {
  let mut parts = Vec::new();
  if let Some(p) = path {
    parts.push(format!("path~{p}"));
  }
  if let Some(m) = methods {
    parts.push(format!("methods={m:?}"));
  }
  if let Some((name, _)) = header {
    parts.push(format!("header={name}"));
  }
  if let Some(limit) = max_body {
    parts.push(format!("max_body={limit}"));
  }
  format!("{at} ({})", parts.join(", "))
}

#[cfg(test)]
#[path = "site_rules_tests.rs"]
mod tests;
