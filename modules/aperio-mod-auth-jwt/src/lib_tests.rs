//! What the module asks the host for, and what it answers the gate with.
//!
//! The fetch itself (the outbound policy, the fence, redirects never
//! followed) is the host's and is tested there; this pins down that the
//! module asks for the fence exactly when a client named the URL, and that a
//! verdict carries what the gate needs.

use super::*;

fn module() -> AuthJwtModule {
  AuthJwtModule::new(Host::from_raw(std::ptr::null()))
}

fn gate(config: serde_json::Value, headers: Vec<(&str, &str)>) -> GateRequest {
  GateRequest {
    method_name: "jwt".to_string(),
    config,
    method: "GET".to_string(),
    uri: "/".to_string(),
    visitor_ip: "198.51.100.9".to_string(),
    headers: headers
      .into_iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect(),
    ..Default::default()
  }
}

fn token(secret: &str) -> String {
  let exp = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs()
    + 600;
  jsonwebtoken::encode(
    &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
    &serde_json::json!({"sub": "u-1", "email": "alice@example.com", "exp": exp}),
    &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes()).unwrap(),
  )
  .unwrap()
}

const SECRET: &str = "0123456789abcdef-jwt-test-secret";

#[test]
fn a_client_named_key_set_is_fenced_and_the_operators_is_not() {
  // `jwt` is client-declarable, so `jwks_url` can be a destination a
  // tunnel-token holder chooses for this server to fetch, before any
  // signature is checked. The operator's own outbound policy is permissive
  // by default, so it cannot be what stands in the way.
  let jwks = Jwks::default();
  let declared = key_set_request("http://127.0.0.1:9/keys.json", true, &jwks);
  assert_eq!(
    declared.client_fence,
    Some(ClientFence {
      allow_http: false,
      allow_private: false,
      setting: "security.jwks".to_string(),
    })
  );
  // The operator naming an issuer on their own network is describing their
  // deployment: the identical URL is not fenced by this rule.
  let operators = key_set_request("http://127.0.0.1:9/keys.json", false, &jwks);
  assert_eq!(operators.client_fence, None);
  // Either way the fetch is bounded in size and in time.
  assert_eq!(operators.read_body_limit, JWKS_MAX_BYTES);
  assert!(operators.timeout_ms > 0);
  // The relaxations are the operator's, from `security.jwks`.
  let relaxed = Jwks {
    allow_http: true,
    allow_private: true,
  };
  let fence = key_set_request("http://x/k", true, &relaxed)
    .client_fence
    .unwrap();
  assert!(fence.allow_http && fence.allow_private);
}

#[test]
fn only_a_good_answer_is_a_key_set() {
  let ok = HttpResponse {
    status: 200,
    body: Some(r#"{"keys":[]}"#.to_string()),
    ..Default::default()
  };
  assert!(key_set_from(&ok).is_ok());
  let moved = HttpResponse {
    status: 302,
    ..Default::default()
  };
  assert!(key_set_from(&moved).unwrap_err().contains("302"));
  let too_big = HttpResponse {
    status: 200,
    body: None,
    ..Default::default()
  };
  assert!(key_set_from(&too_big).unwrap_err().contains("larger"));
  let junk = HttpResponse {
    status: 200,
    body: Some("<html>".to_string()),
    ..Default::default()
  };
  assert!(key_set_from(&junk).is_err());
}

#[test]
fn a_bearer_token_admits_and_is_consumed_a_cookie_one_keeps_travelling() {
  let m = module();
  let t = token(SECRET);
  let bearer = format!("Bearer {t}");
  let verdict = m.decide(
    &gate(
      serde_json::json!({"hmac_secret": SECRET}),
      vec![("authorization", &bearer)],
    ),
    &|_| None,
  );
  assert_eq!(
    verdict,
    GateVerdict::Allow {
      who: Some("alice@example.com".to_string()),
      headers: Vec::new(),
      consumed_authorization: true,
    }
  );
  // A token in a cookie is the visitor's own: stripping the cookie header
  // would take the application's session with it.
  let cookie = format!("CF_Authorization={t}");
  let verdict = m.decide(
    &gate(
      serde_json::json!({"hmac_secret": SECRET, "cookie": "CF_Authorization"}),
      vec![("cookie", &cookie)],
    ),
    &|_| None,
  );
  assert!(matches!(
    verdict,
    GateVerdict::Allow {
      consumed_authorization: false,
      ..
    }
  ));
}

#[test]
fn no_token_or_a_bad_one_passes_to_the_next_method() {
  // `Pass`, not a refusal of its own: the gate's other methods and a share
  // link still get their chance, and a bad token tells the visitor nothing.
  let m = module();
  let cfg = serde_json::json!({"hmac_secret": SECRET});
  assert_eq!(
    m.decide(&gate(cfg.clone(), vec![]), &|_| None),
    GateVerdict::Pass
  );
  let forged = format!("Bearer {}", token("a-different-secret-entirely-here"));
  assert_eq!(
    m.decide(&gate(cfg, vec![("authorization", &forged)]), &|_| None),
    GateVerdict::Pass
  );
}

#[test]
fn another_method_is_not_this_modules_to_decide() {
  let m = module();
  let mut req = gate(
    serde_json::json!({"hmac_secret": SECRET}),
    vec![("authorization", "Bearer x")],
  );
  req.method_name = "forward".to_string();
  assert_eq!(m.on_gate(&req), GateVerdict::Pass);
}
