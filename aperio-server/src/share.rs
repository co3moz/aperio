use axum::{
  Json,
  body::Body,
  extract::{ConnectInfo, State},
  http::{HeaderMap, StatusCode, Uri},
  response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::info;

use crate::routing::{
  extract_client_ip, normalize_hostname_bind, normalize_path_bind, path_matches_bind,
  request_path_has_traversal,
};
use crate::state::AppState;

/// Payload for generating a share link (dashboard).
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ShareCreateRequest {
  /// Hostname the link grants access to.
  pub(crate) hostname: String,
  /// Optional path prefix; omitted = the whole site.
  pub(crate) path: Option<String>,
  /// Lifetime in seconds; defaults to 3 days, capped at 10 years. `0` never
  /// expires. This comment is what the API schema publishes, so it says the
  /// cap the code enforces rather than a rounder number.
  pub(crate) ttl_seconds: Option<u64>,
}

/// Generates a signed share link: a URL that grants temporary, scoped access
/// to an auth-protected proxied site without a dashboard login. Stateless,
/// the token is HMAC-signed and simply expires; there is nothing to list or
/// revoke individually (rotating the master token invalidates all links).
#[utoipa::path(post, path = "/aperio/api/share", tag = "dashboard",
  description = "Mints a signed, expiring share link that grants visitors gate-free access to a host/path scope.",
  request_body = ShareCreateRequest,
  responses((status = 200, description = "Share URL + expiry", body = serde_json::Value), (status = 400, description = "Invalid scope/ttl")))]
pub(crate) async fn share_create_handler(
  State(state): State<Arc<AppState>>,
  ConnectInfo(addr): ConnectInfo<SocketAddr>,
  headers: HeaderMap,
  Json(payload): Json<ShareCreateRequest>,
) -> Response {
  let actor_ip = extract_client_ip(
    &headers,
    addr.ip(),
    state.config().trust_proxy,
    state.config().real_ip_header.as_deref(),
    &state.config().trusted_proxies,
  )
  .to_string();

  let hostname = match normalize_hostname_bind(payload.hostname.trim()) {
    Some(h) => h,
    None => {
      return (
        StatusCode::BAD_REQUEST,
        format!("Invalid hostname: {}", payload.hostname),
      )
        .into_response();
    }
  };

  // Isolation: a share link may only be minted for a hostname that is the
  // caller's to share, so one organization cannot hand out access to
  // another's site. The link is redeemed by hostname and path alone, so this
  // gate is the whole of it, and it asks who serves the name rather than only
  // whose fence covers it.
  let Some(org) = org_to_share_for(&state, &headers, &hostname).await else {
    return (
      StatusCode::FORBIDDEN,
      "that hostname is not served by your organization",
    )
      .into_response();
  };
  let path = match payload
    .path
    .as_deref()
    .map(str::trim)
    .filter(|p| !p.is_empty() && *p != "/")
  {
    None => None,
    Some(raw) => match normalize_path_bind(raw) {
      Some(p) => Some(p),
      None => {
        return (StatusCode::BAD_REQUEST, format!("Invalid path: {}", raw)).into_response();
      }
    },
  };
  // ttl_seconds: omitted = 3 days, 0 = the link never expires.
  let ttl = payload.ttl_seconds.unwrap_or(SHARE_DEFAULT_TTL_SECS);
  if ttl > SHARE_MAX_TTL_SECS {
    return (
      StatusCode::BAD_REQUEST,
      format!(
        "ttl_seconds must be at most {} (or 0 for never)",
        SHARE_MAX_TTL_SECS
      ),
    )
      .into_response();
  }

  let now = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs();
  let claims = ShareClaims {
    host: hostname.clone(),
    path: path.clone(),
    exp: if ttl == 0 { None } else { Some(now + ttl) },
    id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
  };
  let token = sign_share_claims(&claims, &share_signing_key(&state.config().token));
  let url = format!(
    "https://{}{}?aperio_share={}",
    hostname,
    path.as_deref().unwrap_or("/"),
    token
  );

  info!(
    "Share link created: id={} host={} path={:?} expires_at={:?}",
    claims.id, hostname, path, claims.exp
  );
  // Filed under the organization whose hostname it is, which from master is
  // not the one the caller is acting in: the tenant's own trail has to say
  // that somebody was let into its site.
  let actor = state.session_actor(&headers).await;
  state
    .audit_in(
      "share_created",
      &actor,
      &actor_ip,
      org.clone(),
      &format!(
        "id={} hostname={} path={:?} expires_at={:?}",
        claims.id, hostname, path, claims.exp
      ),
    )
    .await;
  state
    .emit_event_in(
      "share_created",
      serde_json::json!({"id": claims.id, "hostname": hostname, "path": path, "expires_at": claims.exp}),
      org,
    )
    .await;

  (
    StatusCode::OK,
    Json(serde_json::json!({
      "id": claims.id,
      "url": url,
      "token": token,
      "expires_at": claims.exp,
    })),
  )
    .into_response()
}

/// The organization a link to `hostname` is minted for (`Some(None)` =
/// master), or `None` when the name is not the caller's to share.
///
/// Whoever acts inside a tenant shares that tenant's names and no others.
/// From master it is also every name the caller could share by switching
/// first: refusing until they did protected nothing, since the switch is
/// theirs to make. That is why the question is the role held in each
/// organization that has a claim on the name, by its fence or by serving it,
/// and not whether the caller is in master: a role in master alone reaches no
/// tenant, and is refused as it always was.
async fn org_to_share_for(
  state: &AppState,
  headers: &HeaderMap,
  hostname: &str,
) -> Option<Option<String>> {
  use crate::store::orgs::hostname_in_org_allowlist;
  use crate::store::users::Role;

  let caller = crate::auth::resolve_caller(state, headers).await;
  let acting = caller.as_ref().and_then(|c| c.effective_org());
  if state
    .org_may_act_on_hostname(acting.as_deref(), hostname)
    .await
  {
    return Some(acting);
  }
  if acting.is_some() {
    return None;
  }
  let caller = caller?;

  // A name can have two claims on it: master is never fenced, so a client of
  // its own may be serving one inside a tenant's fence. Sharing it takes the
  // role in both, and it is filed under the one that serves it.
  let serving: BTreeSet<Option<String>> = state
    .clients
    .read()
    .await
    .values()
    .filter(|c| c.effective_hostnames().iter().any(|h| *h == hostname))
    .map(|c| c.perms.org_id.clone())
    .collect();
  let fenced: BTreeSet<Option<String>> = state
    .org_store
    .lock()
    .await
    .list()
    .iter()
    .filter(|o| !o.hostnames.is_empty() && hostname_in_org_allowlist(hostname, &o.hostnames))
    .map(|o| Some(o.id.clone()))
    .collect();
  let holds = |org: &Option<String>| caller.role_in(org.as_deref()) >= Some(Role::Operator);
  if !serving.iter().chain(&fenced).all(holds) {
    return None;
  }
  serving.into_iter().chain(fenced).next()
}

// --- Share links: signed, expiring, hostname/path-scoped access tokens ---

/// Cookie (and query parameter) name carrying a share token.
const SHARE_COOKIE: &str = "aperio_share";
/// Default share link lifetime: 3 days.
const SHARE_DEFAULT_TTL_SECS: u64 = 3 * 24 * 3600;
/// Maximum finite share link lifetime: 10 years (`ttl_seconds: 0` = never).
const SHARE_MAX_TTL_SECS: u64 = 10 * 365 * 24 * 3600;

/// Claims embedded in a share token. The token is
/// `base64url(json).base64url(hmac_sha256)`, signed with a key derived from
/// the master token, nothing is persisted server-side, so links survive
/// restarts and simply expire.
#[derive(Serialize, Deserialize)]
pub(crate) struct ShareClaims {
  /// Hostname the link grants access to.
  pub(crate) host: String,
  /// Path prefix the link grants access to (None = the whole site).
  #[serde(default)]
  pub(crate) path: Option<String>,
  /// Unix expiry timestamp in seconds (None = the link never expires).
  #[serde(default)]
  pub(crate) exp: Option<u64>,
  /// Random ID tying proxy-side usage back to the audit trail.
  pub(crate) id: String,
}

/// Derives the HMAC signing key for share tokens from the master token, so
/// links stay valid across restarts without persisting key material.
pub(crate) fn share_signing_key(server_token: &str) -> [u8; 32] {
  let mut hasher = Sha256::default();
  hasher.update(b"aperio-share-signing-key:");
  hasher.update(server_token.as_bytes());
  hasher.finalize().into()
}

pub(crate) fn sign_share_claims(claims: &ShareClaims, key: &[u8]) -> String {
  use base64::prelude::*;
  use hmac::Mac;
  let payload = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap_or_default());
  let mut mac = hmac::Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
  mac.update(payload.as_bytes());
  let sig = BASE64_URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
  format!("{payload}.{sig}")
}

/// How long the cookie minted for a `?aperio_token=` page load lasts.
///
/// Short on purpose. It exists so a page opened with a secret in its URL can
/// load its own stylesheet, not so a browser keeps standing access: the
/// durable credential is the secret, which the caller still holds.
const QUERY_TOKEN_COOKIE_SECS: u64 = 3600;

/// Mints a share cookie scoped to `host` and redirects to `clean_url`.
///
/// The move a share link already makes on its first click, reused by the
/// `bearer` method's query form (`planned_features.md` #107) so that a secret
/// in a URL is turned into a cookie once and never travels again: not in the
/// access log, not in `Referer`, not in browser history, and not on each of
/// the page's own assets.
/// `scope` is the path bind of the route whose policy admitted the secret, and
/// it is not optional decoration. A share cookie is read by *every* branch of
/// the visitor gate, including the server's own, so a cookie minted from a
/// route-scoped `bearer` secret and left host-wide would open the whole
/// hostname: routes gated by another client's `basic`, by a `forward`
/// endpoint, by OIDC, or by the operator's own password. The secret is a key
/// to one route; what is minted from it may not be a key to more. `None` here
/// means the route really is the whole host (a pool with no path bind).
pub(crate) fn grant_cookie_and_redirect(
  state: &AppState,
  host: &str,
  scope: Option<String>,
  clean_url: &str,
) -> Response {
  let now = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs();
  let claims = ShareClaims {
    host: host.to_string(),
    path: scope,
    exp: Some(now + QUERY_TOKEN_COOKIE_SECS),
    id: uuid::Uuid::new_v4().to_string(),
  };
  let token = sign_share_claims(&claims, &share_signing_key(&state.config().token));
  let secure_flag = if state.config().secure_cookies {
    "; Secure"
  } else {
    ""
  };
  let cookie = format!(
    "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
    SHARE_COOKIE, token, QUERY_TOKEN_COOKIE_SECS, secure_flag
  );
  info!("Query token accepted for {host}, redirected to a clean address");
  Response::builder()
    .status(StatusCode::FOUND)
    // Through the same filter the login redirect uses. The clean address is
    // built from the visitor's own path, and `//evil.example/` is a path that
    // a browser reads as another origin, so without this the redirect is the
    // attacker's to choose.
    .header("Location", crate::auth::safe_redirect_path(clean_url))
    .header("Set-Cookie", cookie)
    .body(Body::empty())
    .unwrap()
}

/// Verifies signature and expiry; returns the claims when the token is valid.
pub(crate) fn verify_share_token(token: &str, key: &[u8]) -> Option<ShareClaims> {
  use base64::prelude::*;
  use hmac::Mac;
  let (payload, sig) = token.split_once('.')?;
  let sig_bytes = BASE64_URL_SAFE_NO_PAD.decode(sig).ok()?;
  let mut mac = hmac::Hmac::<Sha256>::new_from_slice(key).ok()?;
  mac.update(payload.as_bytes());
  mac.verify_slice(&sig_bytes).ok()?;
  let claims: ShareClaims =
    serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
  let now = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .ok()?
    .as_secs();
  if let Some(exp) = claims.exp
    && exp <= now
  {
    return None;
  }
  Some(claims)
}

/// True when the claims cover the given request host and path.
pub(crate) fn share_claims_cover(claims: &ShareClaims, host: Option<&str>, uri_path: &str) -> bool {
  // A traversal segment in the request path can widen the granted scope
  // (`/public/../admin` starts with `/public/`), so never treat such a path as
  // covered, the request falls back to the normal login gate.
  if request_path_has_traversal(uri_path) {
    return false;
  }
  if host != Some(claims.host.as_str()) {
    return false;
  }
  match &claims.path {
    None => true,
    Some(p) => path_matches_bind(uri_path, p),
  }
}

/// Extracts a named cookie value from the Cookie header.
pub(crate) fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
  let cookie_str = headers.get("cookie")?.to_str().ok()?;
  for part in cookie_str.split(';') {
    let kv: Vec<&str> = part.trim().splitn(2, '=').collect();
    if kv.len() == 2 && kv[0] == name {
      return Some(kv[1].to_string());
    }
  }
  None
}

/// Extracts a share token from the Cookie header.
fn share_token_from_cookies(headers: &HeaderMap) -> Option<String> {
  cookie_value(headers, SHARE_COOKIE)
}

/// Checks share-link access for a request without a dashboard session:
/// - `Some(None)`, a valid share cookie covers this request; proceed.
/// - `Some(Some(response))`, a valid token arrived via the `aperio_share`
///   query parameter (first click on a link): redirect to the clean URL,
///   setting the cookie for subsequent requests.
/// - `None`, no valid share credential.
pub(crate) fn check_share_access(
  state: &AppState,
  headers: &HeaderMap,
  uri: &Uri,
  host: Option<&str>,
) -> Option<Option<Response>> {
  let key = share_signing_key(&state.config().token);
  let uri_path = uri.path();

  // 1. Token in the query string: the first click on a generated link.
  if let Some(query) = uri.query() {
    let mut rest: Vec<&str> = Vec::new();
    let mut presented: Option<&str> = None;
    for pair in query.split('&') {
      match pair.strip_prefix("aperio_share=") {
        // The token alphabet is base64url plus '.', so no percent-decoding
        // is needed here.
        Some(v) => presented = Some(v),
        None => {
          if !pair.is_empty() {
            rest.push(pair);
          }
        }
      }
    }
    if let Some(raw) = presented
      && let Some(claims) = verify_share_token(raw, &key)
      && share_claims_cover(&claims, host, uri_path)
    {
      let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
      let clean_url = if rest.is_empty() {
        uri_path.to_string()
      } else {
        format!("{}?{}", uri_path, rest.join("&"))
      };
      let secure_flag = if state.config().secure_cookies {
        "; Secure"
      } else {
        ""
      };
      // Never-expiring links get a 10-year cookie.
      let max_age = claims
        .exp
        .map(|exp| exp.saturating_sub(now))
        .unwrap_or(SHARE_MAX_TTL_SECS);
      let cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        SHARE_COOKIE, raw, max_age, secure_flag
      );
      info!(
        "Share link {} used for {} (path {})",
        claims.id, claims.host, uri_path
      );
      let resp = Response::builder()
        .status(StatusCode::FOUND)
        // Through the same filter every other redirect here passes. The clean
        // address is the visitor's own path with one parameter removed, and
        // `//evil.example/` is a path a whole-site link covers and a browser
        // reads as another origin, so without this a valid link was also an
        // open redirect on the host it was minted for.
        .header("Location", crate::auth::safe_redirect_path(&clean_url))
        .header("Set-Cookie", cookie)
        .body(Body::empty())
        .unwrap();
      return Some(Some(resp));
    }
  }

  // 2. Share cookie from a previous visit.
  if let Some(token) = share_token_from_cookies(headers)
    && let Some(claims) = verify_share_token(&token, &key)
    && share_claims_cover(&claims, host, uri_path)
  {
    return Some(None);
  }
  None
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
