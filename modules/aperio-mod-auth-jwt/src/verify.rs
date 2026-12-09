//! Verifying a visitor's token: the claim rules, the signature, and the key
//! set it is checked against.
//!
//! The key-set fetch is passed in rather than made here, so the rules are
//! testable without a host and the module decides how the request leaves
//! (the host's outbound policy, the fence for a client's URL).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jsonwebtoken::jwk::{Jwk, JwkSet};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;

/// How long a fetched key set is trusted before it is fetched again.
///
/// A key set changes when an issuer rotates, which is rare and announced by a
/// new `kid` rather than by a clock, so this is a backstop rather than the
/// mechanism: an unknown `kid` refetches immediately (see [`Verifier::verify`]).
pub const JWKS_TTL: Duration = Duration::from_secs(3600);

/// Shortest gap between two fetches of the same key set.
///
/// The refetch-on-unknown-kid rule is what makes rotation seamless, and it is
/// also a way to make the server fetch on demand: a stream of tokens naming
/// random key ids would otherwise be a request amplifier pointed at the
/// issuer. Past this floor an unknown `kid` is simply refused.
pub const JWKS_MIN_REFETCH: Duration = Duration::from_secs(30);

/// Most key sets remembered at once. The key is a URL from the configuration,
/// so this is already small, but a reload that rewrites the URL repeatedly
/// should not grow it forever.
const MAX_CACHED: usize = 32;

/// What a `jwt` method needs in order to accept or refuse a token, as the
/// host normalizes it from the `access:` block.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct JwtConfig {
  /// Where the issuer's public keys live, for asymmetric algorithms.
  pub jwks_url: Option<String>,
  /// A shared secret, for `HS256`. Exactly one of the two is set.
  pub hmac_secret: Option<String>,
  pub issuer: Option<String>,
  pub audience: Vec<String>,
  /// Claims that must be present and equal to these values.
  pub claims: BTreeMap<String, String>,
  /// Cookie the token is read from, when it does not arrive as a bearer.
  pub cookie: Option<String>,
}

/// The verified claims, reduced to what the gate does anything with.
#[derive(Debug, PartialEq, Eq)]
pub struct VerifiedToken {
  /// `email` where the issuer sends one, else `sub`. What a backend is told,
  /// and the reason to prefer the email: `sub` is an opaque provider id that
  /// means nothing to the application behind the tunnel.
  pub who: Option<String>,
}

/// One issuer's keys, and when they were last fetched.
struct CachedJwks {
  keys: Arc<JwkSet>,
  fetched: Instant,
}

/// Verifies tokens, remembering the key sets it fetched.
#[derive(Default)]
pub struct Verifier {
  cache: Mutex<HashMap<String, CachedJwks>>,
}

impl Verifier {
  /// Verifies `token` against `cfg`, returning its identity when it is good.
  /// `fetch` gets a key set by URL.
  ///
  /// Every refusal is the same `None`, on purpose. The reasons a token fails,
  /// wrong signature, wrong issuer, expired, missing a claim, are useful to an
  /// operator; handing them back to whoever presented the token turns the
  /// gate into an oracle for shaping the next attempt.
  pub fn verify(
    &self,
    cfg: &JwtConfig,
    token: &str,
    fetch: &dyn Fn(&str) -> Option<JwkSet>,
  ) -> Option<VerifiedToken> {
    let header = jsonwebtoken::decode_header(token).ok()?;
    let (key, algorithm) = match (&cfg.hmac_secret, &cfg.jwks_url) {
      // A secret the library refuses as a key verifies nothing, so the token
      // is refused rather than checked against a key that is not there.
      (Some(secret), _) => (
        DecodingKey::from_secret(secret.as_bytes()).ok()?,
        Algorithm::HS256,
      ),
      (None, Some(url)) => {
        let kid = header.kid.as_deref();
        let jwk = match self.find_key(url, kid, false, fetch) {
          Some(jwk) => Some(jwk),
          // A `kid` the cache does not know is what a rotation looks like from
          // here, so it is worth one fetch rather than a refusal that clears
          // up on its own an hour later.
          None => self.find_key(url, kid, true, fetch),
        }?;
        let algorithm = jwk
          .common
          .key_algorithm
          .and_then(|a| a.to_string().parse::<Algorithm>().ok())
          .unwrap_or(Algorithm::RS256);
        (DecodingKey::from_jwk(&jwk).ok()?, algorithm)
      }
      (None, None) => return None,
    };

    let mut validation = Validation::new(algorithm);
    // Both are opt-in in the file, and the library's defaults do not line up
    // with what "the operator asked for this" has to mean here. Two rules:
    //
    // Unset is unchecked. An empty `aud` list must not read as "accept any
    // audience" by accident, and an unset `iss` must not be required.
    //
    // Set means *present* and equal. Configuring an audience while the
    // library only requires it to match when it happens to be there would
    // admit a token carrying no `aud` at all, which is precisely the token the
    // requirement was written to keep out. Naming a claim as required is what
    // closes that, and `exp` is required whatever the file says: a token with
    // no expiry is one that never stops working.
    let mut required: Vec<&str> = vec!["exp"];
    match cfg.issuer.as_deref() {
      Some(issuer) => {
        validation.set_issuer(&[issuer]);
        required.push("iss");
      }
      None => validation.iss = None,
    }
    if cfg.audience.is_empty() {
      validation.validate_aud = false;
    } else {
      validation.set_audience(&cfg.audience);
      required.push("aud");
    }
    validation.set_required_spec_claims(&required);

    let data = jsonwebtoken::decode::<serde_json::Value>(token, &key, &validation).ok()?;

    for (name, want) in &cfg.claims {
      let got = data.claims.get(name).and_then(claim_as_str);
      if got.as_deref() != Some(want.as_str()) {
        return None;
      }
    }

    Some(VerifiedToken {
      who: data
        .claims
        .get("email")
        .and_then(claim_as_str)
        .or_else(|| data.claims.get("sub").and_then(claim_as_str)),
    })
  }

  /// The key with this id from `url`'s key set, fetching when asked to.
  fn find_key(
    &self,
    url: &str,
    kid: Option<&str>,
    refetch: bool,
    fetch: &dyn Fn(&str) -> Option<JwkSet>,
  ) -> Option<Jwk> {
    let cached = {
      let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
      cache.get(url).map(|c| (c.keys.clone(), c.fetched))
    };
    let keys = match cached {
      Some((keys, fetched)) if !refetch && fetched.elapsed() < JWKS_TTL => keys,
      Some((keys, fetched)) if refetch && fetched.elapsed() < JWKS_MIN_REFETCH => {
        // Too soon. A token naming an unknown key id is refused rather than
        // turned into a fetch, so a stream of them cannot be aimed at the
        // issuer through us.
        return pick(&keys, kid);
      }
      _ => {
        let keys = Arc::new(fetch(url)?);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= MAX_CACHED {
          cache.clear();
        }
        cache.insert(
          url.to_string(),
          CachedJwks {
            keys: keys.clone(),
            fetched: Instant::now(),
          },
        );
        keys
      }
    };
    pick(&keys, kid)
  }

  /// How many key sets are remembered, for the tests.
  #[cfg(test)]
  pub(crate) fn cached(&self) -> usize {
    self.cache.lock().unwrap().len()
  }
}

/// A claim's value as a string, for the exact-match requirements.
///
/// Numbers and booleans are rendered rather than refused, because a claim
/// written `{"tier": 2}` by the issuer and `tier: "2"` in the file is the
/// same intention twice, and refusing it would read as the claim missing.
fn claim_as_str(value: &serde_json::Value) -> Option<String> {
  match value {
    serde_json::Value::String(s) => Some(s.clone()),
    serde_json::Value::Number(n) => Some(n.to_string()),
    serde_json::Value::Bool(b) => Some(b.to_string()),
    _ => None,
  }
}

/// Picks the key a token names, or the only one there is.
///
/// A key set with exactly one key and a token with no `kid` is the ordinary
/// small deployment. Beyond that a token must name its key: guessing which
/// of several keys signed something is how a verifier accepts a signature the
/// issuer did not mean to make.
pub(crate) fn pick(keys: &JwkSet, kid: Option<&str>) -> Option<Jwk> {
  match kid {
    Some(kid) => keys.find(kid).cloned(),
    None => match keys.keys.as_slice() {
      [only] => Some(only.clone()),
      _ => None,
    },
  }
}

/// The token a `jwt` method should check, from wherever that method says it
/// arrives: the `Authorization: Bearer` header by default, or the cookie an
/// identity-aware proxy in front writes.
pub fn token_from_request(headers: &[(String, String)], cfg: &JwtConfig) -> Option<String> {
  let header = |name: &'static str| {
    headers
      .iter()
      .filter(move |(k, _)| k.eq_ignore_ascii_case(name))
      .map(|(_, v)| v.as_str())
  };
  match cfg.cookie.as_deref() {
    Some(name) => header("cookie")
      .flat_map(|v| v.split(';'))
      .filter_map(|part| part.trim().split_once('='))
      .find(|(k, _)| *k == name)
      .map(|(_, v)| v.to_string()),
    None => {
      let value = header("authorization").next()?;
      let head = value.get(..7)?;
      if !head.eq_ignore_ascii_case("bearer ") {
        return None;
      }
      Some(value[7..].trim().to_string()).filter(|s| !s.is_empty())
    }
  }
}

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;
