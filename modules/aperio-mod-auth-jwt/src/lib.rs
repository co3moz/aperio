//! Official Aperio dynamic module: `auth-jwt`, the `jwt` visitor-auth method.
//!
//! A token the visitor already holds, verified against keys the issuer
//! publishes or a shared `HS256` secret. The operational difference from
//! `forward` is the whole reason both exist: this costs a signature check and
//! no round trip, so it scales with CPU rather than with someone else's
//! availability. It also subsumes a shelf of provider integrations, since
//! Cloudflare Access, an ALB doing OIDC and anybody's own auth service all
//! hand out the same thing.
//!
//! The server keeps the `access:` grammar and asks this module about every
//! `jwt` method in force (`on_gate`). While the module is not running, a
//! route gated by `jwt` refuses rather than opening.

use std::sync::RwLock;

use aperio_config::server_settings::Jwks;
use aperio_sdk::prelude::*;
use jsonwebtoken::jwk::JwkSet;

pub mod verify;

use verify::{JwtConfig, Verifier};

/// Largest key-set document accepted. The host stops reading past it, so the
/// issuer, or anything able to answer as one, does not decide how much memory
/// a fetch costs.
pub const JWKS_MAX_BYTES: usize = 256 * 1024;

/// How long a key-set fetch may take. A fetch can happen on the request path,
/// so it is never unbounded.
const FETCH_TIMEOUT_MS: u64 = 10_000;

pub struct AuthJwtModule {
  host: Host,
  /// `security.jwks`: how far a client-declared key-set URL is fenced.
  jwks: RwLock<Jwks>,
  verifier: Verifier,
}

/// The request that fetches `url`'s key set.
///
/// A URL a *client* named is fenced whatever the operator's own outbound
/// policy says, because that policy is the operator's preference about their
/// own callbacks and is permissive by default. This one is not a preference:
/// the fetch happens before any signature is checked, so anyone holding a
/// tunnel token could otherwise aim the server at a metadata service or an
/// internal admin port and read the answer off the timing. An operator naming
/// an issuer on their own network is describing their deployment, so their
/// URL is not fenced by this rule.
pub fn key_set_request(url: &str, declared_by_client: bool, jwks: &Jwks) -> HttpRequest {
  HttpRequest {
    method: "GET".to_string(),
    url: url.to_string(),
    timeout_ms: FETCH_TIMEOUT_MS,
    read_body_limit: JWKS_MAX_BYTES,
    client_fence: declared_by_client.then(|| ClientFence {
      allow_http: jwks.allow_http,
      allow_private: jwks.allow_private,
      setting: "security.jwks".to_string(),
    }),
    ..Default::default()
  }
}

/// The key set in a fetch's answer, or why there is none.
pub fn key_set_from(res: &HttpResponse) -> Result<JwkSet, String> {
  if !(200..300).contains(&res.status) {
    return Err(format!("it answered {}", res.status));
  }
  let body = res
    .body
    .as_deref()
    .ok_or_else(|| format!("it is unreadable or larger than {JWKS_MAX_BYTES} bytes"))?;
  serde_json::from_str(body).map_err(|e| format!("it is not a JWKS: {e}"))
}

impl AuthJwtModule {
  fn fetch(&self, url: &str, declared_by_client: bool) -> Option<JwkSet> {
    let jwks = self.jwks.read().map(|g| g.clone()).unwrap_or_default();
    let req = key_set_request(url, declared_by_client, &jwks);
    let outcome = self
      .host
      .http_request(&req)
      .and_then(|res| key_set_from(&res));
    match outcome {
      Ok(keys) => {
        self.host.info(
          "auth-jwt",
          &format!("Fetched {} key(s) from {url}", keys.keys.len()),
        );
        Some(keys)
      }
      Err(why) => {
        self.host.warn(
          "auth-jwt",
          &format!("Not using the key set at {url}: {why}"),
        );
        None
      }
    }
  }

  /// The verdict for one `jwt` method on one request.
  pub fn decide(&self, req: &GateRequest, fetch: &dyn Fn(&str) -> Option<JwkSet>) -> GateVerdict {
    let Ok(cfg) = serde_json::from_value::<JwtConfig>(req.config.clone()) else {
      return GateVerdict::Pass;
    };
    let Some(token) = verify::token_from_request(&req.headers, &cfg) else {
      return GateVerdict::Pass;
    };
    match self.verifier.verify(&cfg, &token, fetch) {
      Some(verified) => GateVerdict::Allow {
        who: verified.who,
        headers: Vec::new(),
        // Only where the bearer header carried it: a token in a cookie is the
        // visitor's own, and stripping the cookie header would take the
        // application's session with it.
        consumed_authorization: cfg.cookie.is_none(),
      },
      None => {
        self.host.debug("auth-jwt", "a presented token was refused");
        GateVerdict::Pass
      }
    }
  }
}

impl AperioPlugin for AuthJwtModule {
  const ID: &'static str = "auth-jwt";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_VISITOR_GATE;

  fn new(host: Host) -> Self {
    Self {
      host,
      jwks: RwLock::new(Jwks::default()),
      verifier: Verifier::default(),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description:
        "The `jwt` visitor-auth method: tokens verified against a JWKS URL or an HS256 secret"
          .to_string(),
      requires: Vec::new(),
      settings_schema: None,
      ui: None,
      ui_slots: Vec::new(),
      routes: Vec::new(),
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let jwks: Jwks = settings.section("security.jwks")?.unwrap_or_default();
    if let Ok(mut guard) = self.jwks.write() {
      *guard = jwks;
    }
    Ok(())
  }

  fn on_gate(&self, req: &GateRequest) -> GateVerdict {
    if req.method_name != "jwt" {
      return GateVerdict::Pass;
    }
    let declared = req.declared_by_client;
    self.decide(req, &|url| self.fetch(url, declared))
  }
}

aperio_export_module!(AuthJwtModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
