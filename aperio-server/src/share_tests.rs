//! Share links as a credential: signing is deterministic and scoped to the token,
//! a tampered or expired one is refused, what a claim actually covers (host, path,
//! traversal), and how the query form becomes a cookie.

use super::*;
use crate::share::{
  ShareClaims, share_claims_cover, share_signing_key, sign_share_claims, verify_share_token,
};
use crate::state::AppState;
use crate::test_support::*;
use axum::http::Uri;
use axum::{
  extract::{ConnectInfo, State},
  http::{HeaderMap, StatusCode},
};

fn key() -> [u8; 32] {
  share_signing_key("test")
}

fn claims(host: &str, path: Option<&str>, exp: Option<u64>) -> ShareClaims {
  ShareClaims {
    host: host.to_string(),
    path: path.map(|p| p.to_string()),
    exp,
    id: "abcd1234".to_string(),
  }
}

fn future() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs()
    + 3600
}

// --- Signing key derivation ---

#[test]
fn signing_key_is_deterministic_and_token_scoped() {
  assert_eq!(share_signing_key("test"), share_signing_key("test"));
  assert_ne!(share_signing_key("test"), share_signing_key("other"));
}

// --- Sign / verify round trip and failure modes ---

#[test]
fn sign_and_verify_round_trip() {
  let c = claims("app.example.com", Some("/docs"), Some(future()));
  let token = sign_share_claims(&c, &key());
  let got = verify_share_token(&token, &key()).unwrap();
  assert_eq!(got.host, "app.example.com");
  assert_eq!(got.path.as_deref(), Some("/docs"));
}

#[test]
fn verify_accepts_never_expiring_and_rejects_expired() {
  // exp = None never expires.
  let never = sign_share_claims(&claims("a.com", None, None), &key());
  assert!(verify_share_token(&never, &key()).is_some());
  // exp in the past is rejected.
  let expired = sign_share_claims(&claims("a.com", None, Some(1)), &key());
  assert!(verify_share_token(&expired, &key()).is_none());
}

#[test]
fn verify_rejects_tampering_and_malformed_tokens() {
  let token = sign_share_claims(&claims("a.com", None, Some(future())), &key());
  // Wrong key (different master token) fails the HMAC check.
  assert!(verify_share_token(&token, &share_signing_key("nope")).is_none());
  // No dot separator.
  assert!(verify_share_token("no-dot-here", &key()).is_none());
  // Signature that is not valid base64.
  let (payload, _) = token.split_once('.').unwrap();
  assert!(verify_share_token(&format!("{payload}.***"), &key()).is_none());
  // Tampered payload → signature mismatch.
  let (_, sig) = token.split_once('.').unwrap();
  assert!(verify_share_token(&format!("AAAA.{sig}"), &key()).is_none());
}

// --- Scope coverage ---

#[test]
fn claims_cover_respects_host_path_and_traversal() {
  let whole = claims("app.example.com", None, None);
  // Whole-site link covers any non-traversal path on the right host.
  assert!(share_claims_cover(
    &whole,
    Some("app.example.com"),
    "/anything"
  ));
  // Wrong host is never covered.
  assert!(!share_claims_cover(&whole, Some("other.com"), "/anything"));
  assert!(!share_claims_cover(&whole, None, "/anything"));
  // A traversal segment can widen scope, so it is refused outright.
  assert!(!share_claims_cover(
    &whole,
    Some("app.example.com"),
    "/a/../b"
  ));

  let scoped = claims("app.example.com", Some("/docs"), None);
  assert!(share_claims_cover(
    &scoped,
    Some("app.example.com"),
    "/docs/page"
  ));
  assert!(!share_claims_cover(
    &scoped,
    Some("app.example.com"),
    "/other"
  ));
}

// --- Cookie extraction ---

#[test]
fn cookie_value_parses_the_cookie_header() {
  let mut h = HeaderMap::new();
  h.insert("cookie", "a=1; aperio_share=tok; b=2".parse().unwrap());
  assert_eq!(cookie_value(&h, "aperio_share").as_deref(), Some("tok"));
  assert_eq!(cookie_value(&h, "a").as_deref(), Some("1"));
  // A name that is not present yields None.
  assert_eq!(cookie_value(&h, "missing"), None);
  // No cookie header at all.
  assert_eq!(cookie_value(&HeaderMap::new(), "aperio_share"), None);
  // A malformed segment (no '=') is skipped without matching.
  let mut h2 = HeaderMap::new();
  h2.insert("cookie", "flagonly; x=9".parse().unwrap());
  assert_eq!(cookie_value(&h2, "flagonly"), None);
  assert_eq!(cookie_value(&h2, "x").as_deref(), Some("9"));
}

// --- check_share_access ---

fn uri(s: &str) -> Uri {
  s.parse().unwrap()
}

#[tokio::test]
async fn check_share_access_query_click_redirects_and_sets_cookie() {
  let state = test_state();
  let token = sign_share_claims(&claims("app.example.com", None, Some(future())), &key());
  let u = uri(&format!("/page?aperio_share={token}&foo=bar"));
  let out = check_share_access(&state, &HeaderMap::new(), &u, Some("app.example.com"));
  let resp = out
    .expect("share credential present")
    .expect("redirect response");
  assert_eq!(resp.status(), StatusCode::FOUND);
  // The clean URL drops the share param but keeps the rest.
  assert_eq!(resp.headers().get("location").unwrap(), "/page?foo=bar");
  let cookie = resp.headers().get("set-cookie").unwrap().to_str().unwrap();
  assert!(cookie.starts_with("aperio_share="));
  assert!(cookie.contains("HttpOnly"));
  // secure_cookies is off in the test config → no Secure attribute.
  assert!(!cookie.contains("Secure"));
}

#[tokio::test]
async fn check_share_access_query_only_param_and_secure_and_never_expiring() {
  let mut config = test_config();
  config.secure_cookies = true;
  let state = test_state_with(config);
  // Never-expiring link (exp = None) exercises the 10-year Max-Age branch.
  let token = sign_share_claims(&claims("app.example.com", None, None), &key());
  let u = uri(&format!("/only?aperio_share={token}"));
  let resp = check_share_access(&state, &HeaderMap::new(), &u, Some("app.example.com"))
    .unwrap()
    .unwrap();
  // No leftover params → clean URL is just the path.
  assert_eq!(resp.headers().get("location").unwrap(), "/only");
  let cookie = resp.headers().get("set-cookie").unwrap().to_str().unwrap();
  assert!(cookie.contains("Secure"));
  assert!(cookie.contains(&format!("Max-Age={}", SHARE_MAX_TTL_SECS)));
}

#[tokio::test]
async fn check_share_access_invalid_query_token_is_ignored() {
  let state = test_state();
  let u = uri("/page?aperio_share=garbage&keep=1");
  assert!(check_share_access(&state, &HeaderMap::new(), &u, Some("app.example.com")).is_none());
}

#[tokio::test]
async fn check_share_access_cookie_grants_access() {
  let state = test_state();
  let token = sign_share_claims(
    &claims("app.example.com", Some("/docs"), Some(future())),
    &key(),
  );
  let mut h = HeaderMap::new();
  h.insert("cookie", format!("aperio_share={token}").parse().unwrap());
  // Valid cookie covering the path → proceed (Some(None)).
  let out = check_share_access(&state, &h, &uri("/docs/x"), Some("app.example.com"));
  assert!(matches!(out, Some(None)));
  // A cookie that does not cover this path → no credential.
  assert!(check_share_access(&state, &h, &uri("/other"), Some("app.example.com")).is_none());
}

#[tokio::test]
async fn check_share_access_without_any_credential_is_none() {
  let state = test_state();
  assert!(
    check_share_access(
      &state,
      &HeaderMap::new(),
      &uri("/page"),
      Some("app.example.com")
    )
    .is_none()
  );
  // A malformed cookie token is ignored.
  let mut h = HeaderMap::new();
  h.insert("cookie", "aperio_share=bad.token".parse().unwrap());
  assert!(check_share_access(&state, &h, &uri("/page"), Some("app.example.com")).is_none());
}

// --- share_create_handler ---

async fn state_owning(host: &str) -> std::sync::Arc<AppState> {
  let state = test_state();
  let client = mock_client(Some(host), None);
  state.clients.write().await.insert("c1".to_string(), client);
  std::sync::Arc::new(state)
}

#[tokio::test]
async fn share_create_mints_a_link_for_an_owned_host() {
  let state = state_owning("app.example.com").await;
  let payload = ShareCreateRequest {
    hostname: "app.example.com".to_string(),
    path: Some("/docs".to_string()),
    ttl_seconds: Some(3600),
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = json_body(resp).await;
  let url = body["url"].as_str().unwrap();
  assert!(url.starts_with("https://app.example.com/docs?aperio_share="));
  assert!(body["token"].is_string());
  assert!(body["expires_at"].is_u64());
}

#[tokio::test]
async fn share_create_never_expiring_link() {
  let state = state_owning("app.example.com").await;
  let payload = ShareCreateRequest {
    hostname: "app.example.com".to_string(),
    path: None,
    ttl_seconds: Some(0),
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
  let body = json_body(resp).await;
  // ttl 0 → the whole site, never expiring.
  assert!(
    body["url"]
      .as_str()
      .unwrap()
      .starts_with("https://app.example.com/?aperio_share=")
  );
  assert!(body["expires_at"].is_null());
}

#[tokio::test]
async fn share_create_rejects_invalid_hostname() {
  let state = std::sync::Arc::new(test_state());
  let payload = ShareCreateRequest {
    hostname: "bad host!!".to_string(),
    path: None,
    ttl_seconds: None,
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// A state holding one fenced organization, with a master-admin session
/// switched into it, which is how an operator reaches an org's screens.
async fn state_with_fenced_org(
  hostnames: &[&str],
) -> (std::sync::Arc<AppState>, axum::http::HeaderMap) {
  let state = std::sync::Arc::new(test_state());
  let org = state
    .org_store
    .lock()
    .await
    .create(
      "acme",
      hostnames.iter().map(|h| h.to_string()).collect(),
      None,
    )
    .unwrap()
    .id;
  let token =
    crate::test_support::seed_session(&state, crate::store::users::Role::Admin, None, Some(org))
      .await;
  let headers = crate::test_support::cookie_headers(&token);
  (state, headers)
}

#[tokio::test]
async fn share_create_rejects_a_host_outside_the_orgs_fence() {
  let (state, headers) = state_with_fenced_org(&["x.com"]).await;
  let payload = ShareCreateRequest {
    hostname: "app.example.com".to_string(),
    path: None,
    ttl_seconds: None,
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    headers,
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn share_create_works_for_a_fenced_host_with_no_client_up() {
  // A share link is a URL that keeps working once the client comes back, so
  // requiring a connected client to mint one made it unavailable exactly
  // while an org was being set up.
  let (state, headers) = state_with_fenced_org(&["x.com", "*.x.com"]).await;
  for host in ["x.com", "app.x.com"] {
    let payload = ShareCreateRequest {
      hostname: host.to_string(),
      path: None,
      ttl_seconds: Some(3600),
    };
    let resp = share_create_handler(
      State(state.clone()),
      ConnectInfo(test_peer()),
      headers.clone(),
      Json(payload),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK, "{host}");
  }
}

#[tokio::test]
async fn share_create_for_an_unfenced_org_still_needs_a_client() {
  let (state, headers) = state_with_fenced_org(&[]).await;
  let payload = ShareCreateRequest {
    hostname: "app.example.com".to_string(),
    path: None,
    ttl_seconds: None,
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    headers,
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn share_create_rejects_invalid_path() {
  let state = state_owning("app.example.com").await;
  let payload = ShareCreateRequest {
    hostname: "app.example.com".to_string(),
    path: Some("/bad path!!".to_string()),
    ttl_seconds: None,
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn share_create_rejects_excessive_ttl() {
  let state = state_owning("app.example.com").await;
  let payload = ShareCreateRequest {
    hostname: "app.example.com".to_string(),
    path: None,
    ttl_seconds: Some(SHARE_MAX_TTL_SECS + 1),
  };
  let resp = share_create_handler(
    State(state),
    ConnectInfo(test_peer()),
    HeaderMap::new(),
    Json(payload),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn share_create_refuses_a_hostname_another_organization_serves() {
  // A share link is redeemed by hostname and path alone, so the gate that
  // mints it is the whole of the isolation. The master token is never
  // fenced, so a master client can be serving a name inside an
  // organization's fence, and coverage alone let that organization hand out
  // access to it.
  let state = std::sync::Arc::new(test_state());
  let org = state
    .org_store
    .lock()
    .await
    .create("acme", vec!["*.example.com".into()], None)
    .unwrap()
    .id;
  state.clients.write().await.insert(
    "master-conn".to_string(),
    mock_client(Some("app.example.com"), None),
  );
  let token = seed_session(
    &state,
    crate::store::users::Role::Admin,
    None,
    Some(org.clone()),
  )
  .await;

  let resp = share_create_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    cookie_headers(&token),
    Json(ShareCreateRequest {
      hostname: "app.example.com".to_string(),
      path: None,
      ttl_seconds: None,
    }),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::FORBIDDEN);

  // A name inside its fence that nobody serves is still its own to share.
  let resp = share_create_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    cookie_headers(&token),
    Json(ShareCreateRequest {
      hostname: "other.example.com".to_string(),
      path: None,
      ttl_seconds: None,
    }),
  )
  .await;
  assert_eq!(resp.status(), StatusCode::OK);
}

/// Asks for a link to `hostname` and answers with the status.
async fn mint(
  state: &std::sync::Arc<AppState>,
  headers: &axum::http::HeaderMap,
  hostname: &str,
) -> StatusCode {
  share_create_handler(
    State(state.clone()),
    ConnectInfo(test_peer()),
    headers.clone(),
    Json(ShareCreateRequest {
      hostname: hostname.to_string(),
      path: None,
      ttl_seconds: None,
    }),
  )
  .await
  .status()
}

/// A named user holding `grants`, signed in and acting in master.
async fn user_in_master(
  state: &AppState,
  name: &str,
  grants: Vec<crate::store::grants::Grant>,
) -> axum::http::HeaderMap {
  state
    .users
    .lock()
    .await
    .create_with_grants(name, "correct horse battery", None, grants)
    .unwrap();
  let token = seed_session(state, crate::store::users::Role::Viewer, Some(name), None).await;
  cookie_headers(&token)
}

/// The organization the last `share_created` was filed under.
async fn filed_under(state: &AppState) -> Option<String> {
  let audit = state.audit.lock().await;
  audit
    .recent()
    .into_iter()
    .rfind(|e| e.event == "share_created")
    .expect("a share_created record")
    .org_id
}

#[tokio::test]
async fn share_create_from_master_reaches_the_organizations_the_caller_could_switch_to() {
  // The server admin could always switch into the organization and mint the
  // same link there, so refusing it from master protected nothing.
  let (state, _) = state_with_fenced_org(&["x.com", "*.x.com"]).await;
  let (acme, beta) = {
    let mut orgs = state.org_store.lock().await;
    let beta = orgs.create("beta", Vec::new(), None).unwrap().id;
    let acme = orgs.list().iter().find(|o| o.name == "acme").unwrap();
    (acme.id.clone(), beta)
  };
  let mut client = mock_client(Some("app.example.com"), None);
  client.perms.org_id = Some(beta.clone());
  state
    .clients
    .write()
    .await
    .insert("beta-conn".to_string(), client);
  let headers = admin_headers(&state).await;

  // By its fence, with no client up.
  assert_eq!(mint(&state, &headers, "app.x.com").await, StatusCode::OK);
  assert_eq!(filed_under(&state).await, Some(acme));
  // By a client that serves the name, for an organization with no fence.
  assert_eq!(
    mint(&state, &headers, "app.example.com").await,
    StatusCode::OK
  );
  assert_eq!(filed_under(&state).await, Some(beta));
  // And master's own names as before.
  assert_eq!(
    mint(&state, &headers, "own.example.org").await,
    StatusCode::OK
  );
  assert_eq!(filed_under(&state).await, None);
}

#[tokio::test]
async fn share_create_from_master_needs_the_role_in_that_organization() {
  use crate::store::grants::{Grant, GrantOrg};
  use crate::store::users::Role;

  let (state, _) = state_with_fenced_org(&["*.x.com"]).await;
  let acme = state.org_store.lock().await.list()[0].id.clone();
  let in_acme = |role| Grant::new(GrantOrg::Child(acme.clone()), role);
  let in_master = || Grant::new(GrantOrg::Master, Role::Admin);

  // Master's admin is an organization's admin like any other: it cannot
  // switch into a tenant, so it hands out nothing of the tenant's.
  let headers = user_in_master(&state, "ann", vec![in_master()]).await;
  assert_eq!(
    mint(&state, &headers, "app.x.com").await,
    StatusCode::FORBIDDEN
  );
  let headers = user_in_master(&state, "bob", vec![in_master(), in_acme(Role::Viewer)]).await;
  assert_eq!(
    mint(&state, &headers, "app.x.com").await,
    StatusCode::FORBIDDEN
  );
  let headers = user_in_master(&state, "cem", vec![in_master(), in_acme(Role::Operator)]).await;
  assert_eq!(mint(&state, &headers, "app.x.com").await, StatusCode::OK);
}

#[tokio::test]
async fn share_create_from_master_needs_every_claim_on_the_name() {
  // Master is never fenced, so its own client may serve a name inside a
  // tenant's fence. Neither side may share it alone; who holds both may.
  use crate::store::grants::{Grant, GrantOrg};
  use crate::store::users::Role;

  let (state, _) = state_with_fenced_org(&["*.x.com"]).await;
  state.clients.write().await.insert(
    "master-conn".to_string(),
    mock_client(Some("app.x.com"), None),
  );

  let master_only = vec![Grant::new(GrantOrg::Master, Role::Admin)];
  let headers = user_in_master(&state, "ann", master_only).await;
  assert_eq!(
    mint(&state, &headers, "app.x.com").await,
    StatusCode::FORBIDDEN
  );

  let headers = admin_headers(&state).await;
  assert_eq!(mint(&state, &headers, "app.x.com").await, StatusCode::OK);
  assert_eq!(filed_under(&state).await, None, "the one that serves it");
}

#[test]
pub(crate) fn test_share_token_roundtrip() {
  let key = share_signing_key("master-token");
  let now = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs();
  let claims = ShareClaims {
    host: "app.example.com".to_string(),
    path: Some("/docs".to_string()),
    exp: Some(now + 60),
    id: "abc12345".to_string(),
  };
  let token = sign_share_claims(&claims, &key);

  // Valid token verifies and covers its scope.
  let verified = verify_share_token(&token, &key).expect("token must verify");
  assert_eq!(verified.host, "app.example.com");
  assert!(share_claims_cover(
    &verified,
    Some("app.example.com"),
    "/docs/intro"
  ));
  // Different host or out-of-scope path is not covered.
  assert!(!share_claims_cover(
    &verified,
    Some("other.example.com"),
    "/docs"
  ));
  assert!(!share_claims_cover(
    &verified,
    Some("app.example.com"),
    "/admin"
  ));
  // Segment boundary: /docsX must not match the /docs prefix.
  assert!(!share_claims_cover(
    &verified,
    Some("app.example.com"),
    "/docsecret"
  ));

  // Tampered signature and wrong key are rejected.
  assert!(verify_share_token(&format!("{}x", token), &key).is_none());
  assert!(verify_share_token(&token, &share_signing_key("other-token")).is_none());

  // Expired token is rejected.
  let expired = ShareClaims {
    host: "app.example.com".to_string(),
    path: None,
    exp: Some(now - 1),
    id: "expired1".to_string(),
  };
  let expired_token = sign_share_claims(&expired, &key);
  assert!(verify_share_token(&expired_token, &key).is_none());

  // A pathless token covers the whole host.
  let whole = ShareClaims {
    host: "app.example.com".to_string(),
    path: None,
    exp: Some(now + 60),
    id: "whole1234".to_string(),
  };
  let whole_token = sign_share_claims(&whole, &key);
  let verified = verify_share_token(&whole_token, &key).unwrap();
  assert!(share_claims_cover(
    &verified,
    Some("app.example.com"),
    "/anything"
  ));

  // exp: None = the link never expires.
  let forever = ShareClaims {
    host: "app.example.com".to_string(),
    path: None,
    exp: None,
    id: "forever12".to_string(),
  };
  let forever_token = sign_share_claims(&forever, &key);
  assert!(verify_share_token(&forever_token, &key).is_some());
}

#[tokio::test]
async fn the_first_click_redirect_cannot_leave_the_host() {
  // `//evil.example/x` is an origin-form path as far as the request line is
  // concerned: no traversal segment, so a whole-site link covers it, and the
  // clean address used to be handed back verbatim. A browser reads a
  // `Location` starting with `//` as another origin, so a valid link on
  // `app.example.com` was also an open redirect from `app.example.com`.
  let state = test_state();
  let token = sign_share_claims(&claims("app.example.com", None, Some(future())), &key());
  let u = uri(&format!("//evil.example/x?aperio_share={token}"));
  assert_eq!(u.path(), "//evil.example/x");
  let resp = check_share_access(&state, &HeaderMap::new(), &u, Some("app.example.com"))
    .expect("share credential present")
    .expect("redirect response");
  assert_eq!(resp.status(), StatusCode::FOUND);
  assert_eq!(resp.headers().get("location").unwrap(), "/");
  // The cookie is still minted: the link itself was valid, only the address
  // it was clicked on was not one to follow.
  assert!(
    resp
      .headers()
      .get("set-cookie")
      .unwrap()
      .to_str()
      .unwrap()
      .starts_with("aperio_share=")
  );
}
