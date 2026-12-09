//! Secret redaction shared by everything that shows a captured request: the
//! server's request inspector and the `inbox` module.
//!
//! Captures keep their raw form (a replay or re-fire must re-send the
//! original bytes); what a viewer sees passes through here first, so
//! credential-bearing headers, query parameters and secret-looking body
//! fields are masked. Pure: whether to redact at all is the caller's setting
//! (`inspector.redact`).

use base64::prelude::*;

pub const MASK: &str = "[REDACTED]";

/// Header names whose values are masked (case-insensitive).
pub const SENSITIVE_HEADERS: &[&str] = &[
  "authorization",
  "proxy-authorization",
  "cookie",
  "set-cookie",
  "x-api-key",
  "api-key",
  "x-auth-token",
  "x-access-token",
  "x-amz-security-token",
  "x-aperio-totp",
];

/// Body field names whose values are masked (case-insensitive, JSON keys and
/// form-urlencoded parameter names).
pub const SENSITIVE_FIELDS: &[&str] = &[
  "password",
  "passwd",
  "secret",
  "token",
  "api_key",
  "apikey",
  "access_key",
  "access_token",
  "refresh_token",
  "client_secret",
  "private_key",
  "credential",
  "credentials",
  "otp",
  "otp_code",
  "totp",
  "totp_code",
  "mfa_code",
  "pin",
  "passphrase",
  "pwd",
  "id_token",
  "session_token",
  "auth_token",
  "authtoken",
  "jwt",
  "bearer",
  "cvv",
  "cvc",
];

/// High-signal secret substrings: any field/param/header name *containing* one
/// is masked, so compound names (`aws_secret_access_key`, `user_password`,
/// `x-api-key`, `session-token`) don't slip past the exact-match list.
/// Over-masking a non-secret is safe; leaking a secret to the inspector, HAR
/// download, or copy-as-cURL is not.
pub const SENSITIVE_NEEDLES: &[&str] = &[
  "password",
  "passwd",
  "secret",
  "token",
  "apikey",
  "api_key",
  "api-key",
  "private_key",
  "passphrase",
  "credential",
];

pub fn field_is_sensitive(name: &str) -> bool {
  let lower = name.to_ascii_lowercase();
  SENSITIVE_FIELDS.iter().any(|f| lower == *f)
    || SENSITIVE_NEEDLES.iter().any(|n| lower.contains(n))
}

/// Masks the values of sensitive query parameters in a request URI, so secrets
/// carried in the query string (`?api_key=`, `?access_token=`, an OAuth
/// `?code=`, and Aperio's own `?aperio_share=` / `?aperio_token=`) never reach
/// the inspector, the HAR download, or copy-as-cURL. The path and
/// non-sensitive parameters are preserved.
pub fn redact_uri(uri: &str) -> String {
  let Some((path, query)) = uri.split_once('?') else {
    return uri.to_string();
  };
  let redacted: Vec<String> = query
    .split('&')
    .map(|pair| match pair.split_once('=') {
      Some((k, _))
        if field_is_sensitive(k)
          || k.eq_ignore_ascii_case("aperio_share")
          || k.eq_ignore_ascii_case("aperio_token")
          || k.eq_ignore_ascii_case("code")
          || k.eq_ignore_ascii_case("sig")
          || k.eq_ignore_ascii_case("signature") =>
      {
        format!("{k}={MASK}")
      }
      _ => pair.to_string(),
    })
    .collect();
  format!("{path}?{}", redacted.join("&"))
}

/// Masks one header value, preserving harmless structure: cookies keep their
/// names, `Authorization` keeps its scheme, everything else is fully masked.
pub fn redact_header_value(name: &str, value: &str) -> String {
  let lower = name.to_ascii_lowercase();
  match lower.as_str() {
    "cookie" => value
      .split(';')
      .map(|pair| match pair.split_once('=') {
        Some((k, _)) => format!("{}={}", k.trim(), MASK),
        None => MASK.to_string(),
      })
      .collect::<Vec<_>>()
      .join("; "),
    "set-cookie" => match value.split_once('=') {
      Some((k, _)) => format!("{}={}", k.trim(), MASK),
      None => MASK.to_string(),
    },
    "authorization" | "proxy-authorization" => match value.trim().split_once(' ') {
      Some((scheme, _)) => format!("{scheme} {MASK}"),
      None => MASK.to_string(),
    },
    _ => MASK.to_string(),
  }
}

/// Returns the headers with sensitive values masked.
pub fn redact_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
  headers
    .iter()
    .map(|(name, value)| {
      let lower = name.to_ascii_lowercase();
      if SENSITIVE_HEADERS.contains(&lower.as_str()) {
        (name.clone(), redact_header_value(name, value))
      } else {
        (name.clone(), value.clone())
      }
    })
    .collect()
}

/// Recursively masks sensitive fields of a JSON value in place.
pub fn redact_json(value: &mut serde_json::Value) {
  match value {
    serde_json::Value::Object(map) => {
      for (key, val) in map.iter_mut() {
        if field_is_sensitive(key) {
          *val = serde_json::Value::String(MASK.to_string());
        } else {
          redact_json(val);
        }
      }
    }
    serde_json::Value::Array(items) => {
      for item in items {
        redact_json(item);
      }
    }
    _ => {}
  }
}

/// Masks sensitive parameters of a form-urlencoded body; None when the text
/// doesn't look like one.
pub fn redact_form(text: &str) -> Option<String> {
  if !text.contains('=') || text.contains(['{', '<', '\n']) {
    return None;
  }
  Some(
    text
      .split('&')
      .map(|pair| match pair.split_once('=') {
        Some((k, _)) if field_is_sensitive(k.trim()) => format!("{k}={MASK}"),
        Some((k, v)) => format!("{k}={v}"),
        None => pair.to_string(),
      })
      .collect::<Vec<_>>()
      .join("&"),
  )
}

/// Redacts a captured (base64) body: JSON fields and form parameters with
/// secret-looking names are masked; anything else passes through untouched.
pub fn redact_body_b64(body_b64: &str) -> String {
  let Ok(bytes) = BASE64_STANDARD.decode(body_b64) else {
    return body_b64.to_string();
  };
  let Ok(text) = std::str::from_utf8(&bytes) else {
    return body_b64.to_string(); // binary bodies carry no parseable secrets
  };
  if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(text) {
    redact_json(&mut json);
    return BASE64_STANDARD.encode(json.to_string());
  }
  if let Some(form) = redact_form(text) {
    return BASE64_STANDARD.encode(form);
  }
  body_b64.to_string()
}
