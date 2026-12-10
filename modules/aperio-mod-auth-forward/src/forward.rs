//! Asking the endpoint and turning its answer into a verdict.
//!
//! The ways out (an HTTP request through the host, an ask of a connected
//! client) are passed in, so every rule here is testable without a host.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aperio_sdk::types::{
  ClientAnswer, ClientAsk, ClientAskError, GateRequest, GateVerdict, HttpRequest, HttpResponse,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Request headers copied to the question when the method names none.
///
/// The two that carry an identity. Not "everything the visitor sent": the
/// endpoint is being asked one question, and handing it the whole request
/// makes every header it happens to read part of a contract nobody wrote.
pub const DEFAULT_REQUEST_HEADERS: [&str; 2] = ["cookie", "authorization"];

/// Largest endpoint answer read back. The host stops reading past it, so the
/// endpoint, or anything able to answer as it, does not decide how much
/// memory a visitor request costs. An oversized body is dropped; the status
/// and the headers are the answer.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Most verdicts remembered at once.
const MAX_CACHED: usize = 4096;

/// The headers relayed from a refusal: what a browser needs to act on the
/// endpoint's own answer. Every value of each, since a login handoff is
/// routinely two `Set-Cookie` lines and `WWW-Authenticate` one per challenge.
const RELAYED_ON_REFUSAL: &[&str] = &["location", "content-type", "www-authenticate", "set-cookie"];

/// A `forward` method, as the host normalizes it from the `access:` block.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ForwardConfig {
  pub url: String,
  pub request_headers: Vec<String>,
  pub response_headers: Vec<String>,
  pub timeout_ms: u64,
  /// How long an admission is remembered; `0` asks every time.
  pub cache_ms: u64,
  /// Asked of the client that would serve the request rather than dialed.
  /// Always true for a method a client declared.
  pub via_client: bool,
}

impl ForwardConfig {
  fn names(&self) -> Vec<&str> {
    if self.request_headers.is_empty() {
      DEFAULT_REQUEST_HEADERS.to_vec()
    } else {
      self.request_headers.iter().map(String::as_str).collect()
    }
  }

  fn cache(&self) -> Duration {
    Duration::from_millis(self.cache_ms)
  }
}

/// The refusal used where the endpoint could not be asked at all.
pub fn refusal() -> GateVerdict {
  GateVerdict::Deny {
    status: 403,
    headers: Vec::new(),
    body: "403 Forbidden".to_string(),
  }
}

/// A remembered admission: the headers it carried, and when it was decided.
type Remembered = (Vec<(String, String)>, Instant);

/// The `forward` method's state: remembered admissions.
#[derive(Default)]
pub struct Forward {
  cache: Mutex<HashMap<String, Remembered>>,
}

impl Forward {
  /// Decides `req` for `cfg`: `send` makes an outbound request, `ask` asks
  /// a connected client, `warn` logs why a visitor was refused unasked.
  pub fn decide(
    &self,
    cfg: &ForwardConfig,
    req: &GateRequest,
    send: &dyn Fn(&HttpRequest) -> Result<HttpResponse, String>,
    ask: &dyn Fn(&ClientAsk) -> Result<ClientAnswer, ClientAskError>,
    warn: &dyn Fn(&str),
  ) -> GateVerdict {
    let names = cfg.names();
    let question = question_headers(&names, req);
    if cfg.via_client {
      let Some(client) = req.serving_client.as_deref() else {
        warn("no connection was chosen to ask about a visitor; refusing the request");
        return refusal();
      };
      // An admission is the asked connection's, so it is remembered for it.
      let key = (cfg.cache_ms > 0).then(|| format!("{client}\0{}", key(cfg, &names, req)));
      if let Some(carried) = key.as_deref().and_then(|k| self.cached(cfg, k)) {
        return admitted(carried);
      }
      let answer = ask(&ClientAsk {
        client_id: client.to_string(),
        visitor_ip: req.visitor_ip.clone(),
        url: cfg.url.clone(),
        method: req.method.clone(),
        uri: req.uri.clone(),
        host: req.host.clone(),
        request_headers: question,
        response_headers: cfg.response_headers.clone(),
        timeout_ms: cfg.timeout_ms,
      });
      return match answer {
        Err(ClientAskError::RateLimited) => GateVerdict::Deny {
          status: 429,
          headers: Vec::new(),
          body: "429 Too Many Requests".to_string(),
        },
        Err(ClientAskError::Failed(why)) => {
          warn(&format!(
            "could not ask about a visitor ({why}); refusing the request"
          ));
          refusal()
        }
        Ok(ClientAnswer {
          error: Some(why), ..
        }) => {
          warn(&format!(
            "client {client} could not ask {} about a visitor ({why}); refusing the request",
            cfg.url
          ));
          refusal()
        }
        Ok(answer) if (200..300).contains(&answer.status) => {
          // Only the names the operator listed, whatever the client sent
          // back: the allowlist is what keeps identity delivery from being
          // header injection, and it is enforced on the side that wrote it.
          let carried: Vec<(String, String)> = answer
            .headers
            .into_iter()
            .filter(|(name, _)| {
              cfg
                .response_headers
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(name))
            })
            .collect();
          if let Some(k) = key {
            self.remember(cfg, k, carried.clone());
          }
          admitted(carried)
        }
        Ok(answer) => GateVerdict::Deny {
          status: answer.status,
          headers: relayed(answer.headers.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
          body: String::new(),
        },
      };
    }

    let key = (cfg.cache_ms > 0).then(|| key(cfg, &names, req));
    if let Some(carried) = key.as_deref().and_then(|k| self.cached(cfg, k)) {
      return admitted(carried);
    }
    // The question describes the original rather than replaying it: no body,
    // no method of its own beyond GET, because the endpoint is being asked a
    // question about a request, not asked to serve it. Redirects are never
    // followed by the host: a `302` is how an endpoint sends a browser to its
    // login, and it is relayed as the answer it is.
    let res = send(&HttpRequest {
      method: "GET".to_string(),
      url: cfg.url.clone(),
      headers: question,
      timeout_ms: cfg.timeout_ms,
      read_body_limit: MAX_RESPONSE_BYTES,
      ..Default::default()
    });
    let res = match res {
      Ok(res) => res,
      Err(why) => {
        // Fail closed, and say so at warn: this is the shape of an outage,
        // and an operator should find the reason their site went dark.
        warn(&format!(
          "{} did not answer, refusing the request: {why}",
          cfg.url
        ));
        return refusal();
      }
    };
    if (200..300).contains(&res.status) {
      let carried: Vec<(String, String)> = cfg
        .response_headers
        .iter()
        .filter_map(|name| {
          res
            .header_values(name)
            .next()
            .map(|v| (name.clone(), v.to_string()))
        })
        .collect();
      if let Some(k) = key {
        self.remember(cfg, k, carried.clone());
      }
      return admitted(carried);
    }
    GateVerdict::Deny {
      status: res.status,
      headers: relayed(res.headers.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
      body: res.body.unwrap_or_default(),
    }
  }

  /// A verdict remembered for this exact question, if it is still fresh.
  fn cached(&self, cfg: &ForwardConfig, key: &str) -> Option<Vec<(String, String)>> {
    let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
    let (carried, decided) = cache.get(key)?;
    (decided.elapsed() < cfg.cache()).then(|| carried.clone())
  }

  /// Remembers an admission. **Only an admission**: a refusal is not cached,
  /// so somebody who has just been given access does not keep being turned
  /// away for the rest of the window.
  fn remember(&self, cfg: &ForwardConfig, key: String, carried: Vec<(String, String)>) {
    let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= MAX_CACHED {
      cache.retain(|_, (_, decided)| decided.elapsed() < cfg.cache());
      if cache.len() >= MAX_CACHED {
        cache.clear();
      }
    }
    cache.insert(key, (carried, Instant::now()));
  }

  /// How many verdicts are remembered, for the tests.
  #[cfg(test)]
  pub(crate) fn remembered(&self) -> usize {
    self.cache.lock().unwrap().len()
  }
}

/// An admission carrying `carried`, with `x-auth-user` as who was admitted.
fn admitted(carried: Vec<(String, String)>) -> GateVerdict {
  GateVerdict::Allow {
    who: carried
      .iter()
      .find(|(k, _)| k.eq_ignore_ascii_case("x-auth-user"))
      .map(|(_, v)| v.clone()),
    headers: carried,
    consumed_authorization: false,
  }
}

/// The headers of a refusal a browser needs, every value of each.
fn relayed<'a>(headers: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
  headers
    .filter(|(name, _)| {
      RELAYED_ON_REFUSAL
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
    })
    .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
    .collect()
}

/// The question's headers: the request line as `X-Forwarded-*`, then the
/// allow-listed request headers, which is all an endpoint receives.
fn question_headers(names: &[&str], req: &GateRequest) -> Vec<(String, String)> {
  let mut out = vec![
    ("x-forwarded-method".to_string(), req.method.clone()),
    ("x-forwarded-proto".to_string(), "https".to_string()),
    ("x-forwarded-uri".to_string(), req.uri.clone()),
    ("x-forwarded-for".to_string(), req.visitor_ip.clone()),
  ];
  if let Some(host) = &req.host {
    out.push(("x-forwarded-host".to_string(), host.clone()));
  }
  for name in names {
    if let Some(value) = req.header(name) {
      out.push((name.to_string(), value.to_string()));
    }
  }
  out
}

/// The cache key: **everything the question carries**, hashed so no secret
/// is held in the key itself.
///
/// Everything, because the endpoint is told the method and the path and is
/// entitled to answer on them, which is the ordinary way this pattern is
/// used. A key made of the credential alone carries one path's "yes" to every
/// other path for the length of the window. The visitor's address is part of
/// it for the same reason: an endpoint that allowlists source addresses is
/// the commonest thing this method fronts, and leaving it out would hand one
/// address's admission to every other address asking the same question.
pub fn key(cfg: &ForwardConfig, names: &[&str], req: &GateRequest) -> String {
  let mut hasher = Sha256::default();
  for part in [
    cfg.url.as_str(),
    req.host.as_deref().unwrap_or("-"),
    req.method.as_str(),
    req.uri.as_str(),
    req.visitor_ip.as_str(),
  ] {
    hasher.update(part.as_bytes());
    hasher.update(b"\0");
  }
  for name in names {
    hasher.update(name.as_bytes());
    hasher.update(b"=");
    hasher.update(req.header(name).unwrap_or_default().as_bytes());
    hasher.update(b"\0");
  }
  format!("{:x}", hasher.finalize())
}

#[cfg(test)]
#[path = "forward_tests.rs"]
mod tests;
