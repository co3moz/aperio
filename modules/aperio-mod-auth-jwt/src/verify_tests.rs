//! What the `jwt` method accepts and, mostly, what it refuses.
//!
//! Signed here with `HS256` so the tests need no key server: the claim rules,
//! the expiry and the signature check are the same code path whichever
//! algorithm produced the signature, and the parts that differ (fetching a key
//! set, picking one by `kid`) are covered separately below, with the fetch
//! stood in for by a closure.

use std::cell::Cell;

use super::*;

/// A secret long enough for the file to accept it.
const SECRET: &str = "0123456789abcdef-jwt-test-secret";

/// Mints a token with the given claims, signed with `secret`.
fn token_with(secret: &[u8], header: jsonwebtoken::Header, claims: serde_json::Value) -> String {
  jsonwebtoken::encode(
    &header,
    &claims,
    &jsonwebtoken::EncodingKey::from_secret(secret).unwrap(),
  )
  .expect("a signed token")
}

fn token(claims: serde_json::Value) -> String {
  token_with(
    SECRET.as_bytes(),
    jsonwebtoken::Header::new(Algorithm::HS256),
    claims,
  )
}

/// Seconds since the epoch, offset by `delta`.
fn at(delta: i64) -> i64 {
  let now = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs() as i64;
  now + delta
}

/// The simplest configuration that verifies anything.
fn hmac_config() -> JwtConfig {
  JwtConfig {
    hmac_secret: Some(SECRET.to_string()),
    ..Default::default()
  }
}

/// A fetch that must never happen.
fn no_fetch(url: &str) -> Option<JwkSet> {
  panic!("nothing should be fetched, but {url} was")
}

fn verify(cfg: &JwtConfig, token: &str) -> Option<VerifiedToken> {
  Verifier::default().verify(cfg, token, &no_fetch)
}

#[test]
fn a_good_token_is_accepted_and_names_who_presented_it() {
  let t = token(serde_json::json!({"sub": "u-1", "email": "alice@example.com", "exp": at(600)}));
  let verified = verify(&hmac_config(), &t).expect("a valid token");
  // The email rather than `sub`: an opaque provider id means nothing to the
  // application behind the tunnel.
  assert_eq!(verified.who.as_deref(), Some("alice@example.com"));
}

#[test]
fn the_subject_is_the_identity_when_there_is_no_email() {
  let t = token(serde_json::json!({"sub": "u-1", "exp": at(600)}));
  let verified = verify(&hmac_config(), &t).expect("valid");
  assert_eq!(verified.who.as_deref(), Some("u-1"));
}

#[test]
fn a_token_signed_by_somebody_else_is_refused() {
  let forged = token_with(
    b"a-different-secret-entirely-here",
    jsonwebtoken::Header::new(Algorithm::HS256),
    serde_json::json!({"sub": "u-1", "exp": at(600)}),
  );
  assert!(verify(&hmac_config(), &forged).is_none());

  // And so is a token nobody signed: `alg: none` is the classic way in.
  let unsigned = format!(
    "{}.{}.",
    base64_url(br#"{"alg":"none","typ":"JWT"}"#),
    base64_url(br#"{"sub":"u-1"}"#)
  );
  assert!(verify(&hmac_config(), &unsigned).is_none());
}

#[test]
fn an_expired_token_is_refused_and_one_with_no_expiry_never_arrives() {
  // Well past the library's default sixty seconds of clock leeway.
  let t = token(serde_json::json!({"sub": "u-1", "exp": at(-3600)}));
  assert!(verify(&hmac_config(), &t).is_none());

  // `exp` is required whatever the file says: a token with no expiry is one
  // that never stops working.
  let forever = token(serde_json::json!({"sub": "u-1"}));
  assert!(verify(&hmac_config(), &forever).is_none());
}

#[test]
fn the_issuer_and_audience_are_only_required_when_the_file_asks() {
  let t = token(serde_json::json!({
    "sub": "u-1", "exp": at(600), "iss": "https://accounts.example.com", "aud": "aperio"
  }));

  // Unset: not checked. The library's default is the opposite, and an unset
  // `aud` reading as "accept any audience" would be a silent widening.
  assert!(verify(&hmac_config(), &t).is_some());

  let mut cfg = hmac_config();
  cfg.issuer = Some("https://accounts.example.com".to_string());
  cfg.audience = vec!["aperio".to_string()];
  assert!(verify(&cfg, &t).is_some());

  cfg.issuer = Some("https://somewhere.else".to_string());
  assert!(verify(&cfg, &t).is_none());

  let mut cfg = hmac_config();
  cfg.audience = vec!["something-else".to_string()];
  assert!(verify(&cfg, &t).is_none());

  // A token carrying neither against a configuration that wants them.
  // Requiring one has to mean requiring the claim as well, or the token the
  // rule was written to keep out is exactly the one that gets in.
  let bare = token(serde_json::json!({"sub": "u-1", "exp": at(600)}));
  let mut cfg = hmac_config();
  cfg.audience = vec!["aperio".to_string()];
  assert!(verify(&cfg, &bare).is_none(), "no aud");
  let mut cfg = hmac_config();
  cfg.issuer = Some("https://accounts.example.com".to_string());
  assert!(verify(&cfg, &bare).is_none(), "no iss");
}

#[test]
fn a_required_claim_must_be_present_and_equal() {
  let mut cfg = hmac_config();
  cfg
    .claims
    .insert("groups".to_string(), "engineering".to_string());

  let ok = token(serde_json::json!({"sub": "u", "exp": at(600), "groups": "engineering"}));
  assert!(verify(&cfg, &ok).is_some());

  let wrong = token(serde_json::json!({"sub": "u", "exp": at(600), "groups": "sales"}));
  assert!(verify(&cfg, &wrong).is_none());

  let missing = token(serde_json::json!({"sub": "u", "exp": at(600)}));
  assert!(verify(&cfg, &missing).is_none());
}

#[test]
fn a_numeric_claim_matches_the_text_the_file_writes() {
  // An issuer sending `{"tier": 2}` and a file saying `tier: "2"` are the
  // same intention twice; refusing that would read as the claim missing.
  let mut cfg = hmac_config();
  cfg.claims.insert("tier".to_string(), "2".to_string());
  let t = token(serde_json::json!({"sub": "u", "exp": at(600), "tier": 2}));
  assert!(verify(&cfg, &t).is_some());
}

/// A claim of the wrong JSON type is a refusal, not a claim that is absent.
///
/// CVE-2026-25537 (GHSA-h395-gr6q-cpjc) in `jsonwebtoken` before 10.3: a
/// standard claim carrying the wrong type parsed to `FailedToParse`, and the
/// validator treated that as "not present", so an enabled check was skipped
/// for exactly the token that was malformed. Listing the claim in
/// `required_spec_claims` is the mitigation, done for `exp` always and for
/// `iss` and `aud` whenever the operator configured them; this fails if
/// somebody decides `exp` need not be required.
#[test]
fn a_claim_of_the_wrong_type_is_refused_rather_than_ignored() {
  for bad in [
    serde_json::json!({"sub": "u-1", "exp": "9999999999"}),
    serde_json::json!({"sub": "u-1", "exp": true}),
    serde_json::json!({"sub": "u-1", "exp": [at(600)]}),
  ] {
    let t = token(bad.clone());
    assert!(
      verify(&hmac_config(), &t).is_none(),
      "an `exp` of the wrong type must refuse the token: {bad}"
    );
  }
  let mut cfg = hmac_config();
  cfg.audience = vec!["aperio".to_string()];
  let t = token(serde_json::json!({"sub": "u-1", "exp": at(600), "aud": 42}));
  assert!(
    verify(&cfg, &t).is_none(),
    "an `aud` of the wrong type is not an absent `aud`"
  );
}

#[test]
fn a_token_must_name_its_key_once_there_is_more_than_one() {
  // Guessing which of several keys signed something is how a verifier accepts
  // a signature the issuer did not mean to make.
  let one: JwkSet = serde_json::from_str(ONE_KEY).unwrap();
  assert!(pick(&one, None).is_some(), "one key needs no name");
  assert!(pick(&one, Some("k1")).is_some());
  assert!(pick(&one, Some("nope")).is_none());

  let two: JwkSet = serde_json::from_str(TWO_KEYS).unwrap();
  assert!(
    pick(&two, None).is_none(),
    "two keys and no `kid` is a guess, not a verification"
  );
  assert!(pick(&two, Some("k2")).is_some());
}

/// `k1`'s secret, as the key set below publishes it.
const K1_SECRET: &[u8] = b"secret";

fn k1_token() -> String {
  let mut header = jsonwebtoken::Header::new(Algorithm::HS256);
  header.kid = Some("k1".to_string());
  token_with(
    K1_SECRET,
    header,
    serde_json::json!({"sub": "u", "exp": at(600)}),
  )
}

fn jwks_config() -> JwtConfig {
  JwtConfig {
    jwks_url: Some("https://issuer.example/keys.json".to_string()),
    ..Default::default()
  }
}

#[test]
fn a_key_set_is_fetched_once_and_then_served_from_memory() {
  let verifier = Verifier::default();
  let fetches = Cell::new(0);
  let fetch = |url: &str| {
    assert_eq!(url, "https://issuer.example/keys.json");
    fetches.set(fetches.get() + 1);
    Some(serde_json::from_str::<JwkSet>(ONE_KEY_HS256).unwrap())
  };
  let t = k1_token();
  assert!(verifier.verify(&jwks_config(), &t, &fetch).is_some());
  assert!(verifier.verify(&jwks_config(), &t, &fetch).is_some());
  assert_eq!(
    fetches.get(),
    1,
    "a verification is not a request to the issuer"
  );
  assert_eq!(verifier.cached(), 1);
}

#[test]
fn an_unknown_key_id_refetches_but_not_faster_than_the_floor() {
  // A rotation looks like an unknown `kid`, and is worth one fetch. A stream
  // of tokens naming random key ids is not worth one fetch each.
  let verifier = Verifier::default();
  let fetches = Cell::new(0);
  let fetch = |_: &str| {
    fetches.set(fetches.get() + 1);
    Some(serde_json::from_str::<JwkSet>(ONE_KEY_HS256).unwrap())
  };
  assert!(
    verifier
      .verify(&jwks_config(), &k1_token(), &fetch)
      .is_some()
  );
  let mut header = jsonwebtoken::Header::new(Algorithm::HS256);
  header.kid = Some("rotated".to_string());
  let unknown = token_with(
    K1_SECRET,
    header,
    serde_json::json!({"sub": "u", "exp": at(600)}),
  );
  for _ in 0..5 {
    assert!(verifier.verify(&jwks_config(), &unknown, &fetch).is_none());
  }
  assert_eq!(
    fetches.get(),
    1,
    "inside the floor, an unknown kid is refused"
  );
}

#[test]
fn a_key_set_that_cannot_be_fetched_refuses_and_caches_nothing() {
  let verifier = Verifier::default();
  assert!(
    verifier
      .verify(&jwks_config(), &k1_token(), &|_| None)
      .is_none()
  );
  assert_eq!(verifier.cached(), 0);
}

#[test]
fn the_token_comes_from_the_bearer_header_or_the_named_cookie() {
  let headers = vec![
    (
      "Authorization".to_string(),
      "Bearer abc.def.ghi".to_string(),
    ),
    (
      "cookie".to_string(),
      "theme=dark; CF_Authorization=from.the.cookie".to_string(),
    ),
  ];
  assert_eq!(
    token_from_request(&headers, &JwtConfig::default()).as_deref(),
    Some("abc.def.ghi")
  );
  let cookie = JwtConfig {
    cookie: Some("CF_Authorization".to_string()),
    ..Default::default()
  };
  assert_eq!(
    token_from_request(&headers, &cookie).as_deref(),
    Some("from.the.cookie")
  );
  let basic = vec![("authorization".to_string(), "Basic dTpw".to_string())];
  assert_eq!(token_from_request(&basic, &JwtConfig::default()), None);
}

/// base64url without padding, for hand-built tokens.
fn base64_url(bytes: &[u8]) -> String {
  use base64::prelude::*;
  BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

const ONE_KEY: &str = r#"{"keys":[
  {"kty":"oct","kid":"k1","k":"c2VjcmV0"}
]}"#;

/// `k1` with its algorithm named, so the verifier checks it as HS256.
const ONE_KEY_HS256: &str = r#"{"keys":[
  {"kty":"oct","kid":"k1","alg":"HS256","k":"c2VjcmV0"}
]}"#;

const TWO_KEYS: &str = r#"{"keys":[
  {"kty":"oct","kid":"k1","k":"c2VjcmV0"},
  {"kty":"oct","kid":"k2","k":"c2VjcmV0Mg"}
]}"#;
