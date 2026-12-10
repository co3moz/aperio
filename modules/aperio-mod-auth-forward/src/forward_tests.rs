//! The five decisions this method is made of, each pinned by a test: what
//! crosses in each direction, that an endpoint that cannot be asked refuses,
//! that an admission is remembered for exactly the question that produced it,
//! and that a refusal is the endpoint's own answer.
//!
//! The ways out are stood in for: the outbound policy, the redirect rule and
//! the bounded read are the host's and are tested there, and so is the
//! tunnel transport (pricing, the per-connection ceiling, who may answer).

use std::cell::RefCell;

use super::*;

fn request(headers: &[(&str, &str)]) -> GateRequest {
  GateRequest {
    method_name: "forward".to_string(),
    method: "GET".to_string(),
    uri: "/".to_string(),
    host: Some("app.example.com".to_string()),
    visitor_ip: "203.0.113.7".to_string(),
    headers: headers
      .iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect(),
    ..Default::default()
  }
}

fn config() -> ForwardConfig {
  ForwardConfig {
    url: "http://127.0.0.1:7070/authcheck".to_string(),
    timeout_ms: 5000,
    ..Default::default()
  }
}

fn answer(status: u16, headers: &[(&str, &str)]) -> HttpResponse {
  HttpResponse {
    status,
    headers: headers
      .iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect(),
    body: Some(String::new()),
  }
}

/// An endpoint stand-in: records every request and answers with `reply`.
struct Endpoint<F: Fn(&HttpRequest) -> Result<HttpResponse, String>> {
  seen: RefCell<Vec<HttpRequest>>,
  reply: F,
}

impl<F: Fn(&HttpRequest) -> Result<HttpResponse, String>> Endpoint<F> {
  fn new(reply: F) -> Self {
    Self {
      seen: RefCell::new(Vec::new()),
      reply,
    }
  }

  fn decide(&self, forward: &Forward, cfg: &ForwardConfig, req: &GateRequest) -> GateVerdict {
    forward.decide(
      cfg,
      req,
      &|r| {
        self.seen.borrow_mut().push(r.clone());
        (self.reply)(r)
      },
      &|_| panic!("a server-side endpoint is never asked over the tunnel"),
      &|_| {},
    )
  }

  fn calls(&self) -> usize {
    self.seen.borrow().len()
  }
}

fn header<'a>(sent: &'a [(String, String)], name: &str) -> Option<&'a str> {
  sent
    .iter()
    .find(|(k, _)| k == name)
    .map(|(_, v)| v.as_str())
}

#[test]
fn what_crosses_to_the_endpoint_is_the_request_described_not_replayed() {
  let ep = Endpoint::new(|_| Ok(answer(200, &[])));
  let mut req = request(&[
    ("cookie", "session=abc"),
    ("authorization", "Bearer t"),
    ("x-secret-of-the-app", "should-not-cross"),
  ]);
  req.method = "POST".to_string();
  req.uri = "/reports?page=2".to_string();
  let verdict = ep.decide(&Forward::default(), &config(), &req);
  assert!(matches!(verdict, GateVerdict::Allow { .. }));

  let seen = ep.seen.borrow();
  let sent = &seen[0];
  // A question about a request, not the request itself.
  assert_eq!(sent.method, "GET");
  assert_eq!(sent.url, "http://127.0.0.1:7070/authcheck");
  assert_eq!(sent.body, None);
  assert_eq!(sent.timeout_ms, 5000, "the method's own timeout");
  assert_eq!(sent.read_body_limit, MAX_RESPONSE_BYTES);
  assert_eq!(header(&sent.headers, "x-forwarded-method"), Some("POST"));
  assert_eq!(
    header(&sent.headers, "x-forwarded-host"),
    Some("app.example.com")
  );
  assert_eq!(
    header(&sent.headers, "x-forwarded-uri"),
    Some("/reports?page=2")
  );
  assert_eq!(
    header(&sent.headers, "x-forwarded-for"),
    Some("203.0.113.7")
  );
  // The default list is the two headers that carry an identity, and nothing
  // else: handing the endpoint the whole request would make every header it
  // happens to read part of a contract nobody wrote down.
  assert_eq!(header(&sent.headers, "cookie"), Some("session=abc"));
  assert_eq!(header(&sent.headers, "authorization"), Some("Bearer t"));
  assert_eq!(header(&sent.headers, "x-secret-of-the-app"), None);
}

#[test]
fn only_the_named_response_headers_come_back() {
  // This list is how the pattern delivers an identity, and an open one is how
  // it becomes a header injection, so nothing crosses unless it is named.
  let ep = Endpoint::new(|_| {
    Ok(answer(
      200,
      &[("x-auth-user", "alice"), ("x-not-asked-for", "surprise")],
    ))
  });
  let mut cfg = config();
  cfg.response_headers = vec!["x-auth-user".to_string()];
  assert_eq!(
    ep.decide(&Forward::default(), &cfg, &request(&[])),
    GateVerdict::Allow {
      who: Some("alice".to_string()),
      headers: vec![("x-auth-user".to_string(), "alice".to_string())],
      consumed_authorization: false,
    }
  );
}

#[test]
fn a_refusal_is_the_endpoints_own_answer_with_every_cookie_it_set() {
  // So it can send the visitor to a login of its own. A login handoff is
  // routinely two `Set-Cookie` lines, which may not be folded into one, and
  // relaying only the first sends the visitor into that login missing half of
  // what it needs.
  let ep = Endpoint::new(|_| {
    Ok(HttpResponse {
      status: 302,
      headers: vec![
        (
          "location".to_string(),
          "https://sso.example.com/start".to_string(),
        ),
        ("set-cookie".to_string(), "session=; Max-Age=0".to_string()),
        (
          "set-cookie".to_string(),
          "login_nonce=abc; HttpOnly".to_string(),
        ),
        ("x-internal".to_string(), "dropped".to_string()),
      ],
      body: Some("see the login".to_string()),
    })
  });
  match ep.decide(&Forward::default(), &config(), &request(&[])) {
    GateVerdict::Deny {
      status,
      headers,
      body,
    } => {
      assert_eq!(status, 302);
      assert_eq!(
        headers,
        vec![
          (
            "location".to_string(),
            "https://sso.example.com/start".to_string()
          ),
          ("set-cookie".to_string(), "session=; Max-Age=0".to_string()),
          (
            "set-cookie".to_string(),
            "login_nonce=abc; HttpOnly".to_string()
          ),
        ]
      );
      // The ordinary small body an endpoint sends to explain itself still
      // reaches the visitor.
      assert_eq!(body, "see the login");
    }
    other => panic!("expected the endpoint's refusal, got {other:?}"),
  }
}

#[test]
fn an_endpoint_that_cannot_be_asked_refuses_the_request() {
  // An auth gate that opens when its check is unreachable is not a gate, and
  // a destination the outbound policy refuses is the same answer.
  let ep = Endpoint::new(|_| Err("connection refused".to_string()));
  assert_eq!(
    ep.decide(&Forward::default(), &config(), &request(&[])),
    refusal()
  );
}

#[test]
fn a_verdict_is_remembered_for_the_credential_that_produced_it() {
  // Without this the method is a round trip per request, which is unusable on
  // anything busy.
  let ep = Endpoint::new(|_| Ok(answer(200, &[("x-auth-user", "alice")])));
  let forward = Forward::default();
  let mut cfg = config();
  cfg.cache_ms = 60_000;
  cfg.response_headers = vec!["x-auth-user".to_string()];
  let req = request(&[("cookie", "session=abc")]);
  for _ in 0..3 {
    match ep.decide(&forward, &cfg, &req) {
      GateVerdict::Allow { headers, .. } => {
        assert_eq!(headers.len(), 1, "the answer is remembered whole")
      }
      other => panic!("expected allow, got {other:?}"),
    }
  }
  assert_eq!(ep.calls(), 1, "asked once");

  // A different credential is a different question.
  let _ = ep.decide(&forward, &cfg, &request(&[("cookie", "session=zzz")]));
  assert_eq!(ep.calls(), 2);
}

#[test]
fn a_refusal_is_never_remembered() {
  // Somebody who has just been given access must not keep being turned away
  // for the rest of the window.
  let ep = Endpoint::new(|_| Ok(answer(403, &[])));
  let forward = Forward::default();
  let mut cfg = config();
  cfg.cache_ms = 60_000;
  for _ in 0..2 {
    let _ = ep.decide(&forward, &cfg, &request(&[]));
  }
  assert_eq!(ep.calls(), 2, "asked every time");
  assert_eq!(forward.remembered(), 0);
}

#[test]
fn a_remembered_verdict_is_not_reused_for_a_different_address_or_request() {
  // The address is sent as `X-Forwarded-For`, and the method and path as
  // `X-Forwarded-*`; the endpoint may answer on any of them. A key that
  // leaves one out carries one question's "yes" to another question, with
  // the endpoint never asked.
  let ep = Endpoint::new(|r: &HttpRequest| {
    let ok = header(&r.headers, "x-forwarded-for") == Some("203.0.113.7")
      && header(&r.headers, "x-forwarded-uri") == Some("/allowed")
      && header(&r.headers, "x-forwarded-method") == Some("GET");
    Ok(answer(if ok { 200 } else { 403 }, &[]))
  });
  let forward = Forward::default();
  let mut cfg = config();
  cfg.cache_ms = 60_000;
  let mut req = request(&[("cookie", "session=abc")]);
  req.uri = "/allowed".to_string();
  assert!(matches!(
    ep.decide(&forward, &cfg, &req),
    GateVerdict::Allow { .. }
  ));

  let mut other_address = req.clone();
  other_address.visitor_ip = "198.51.100.9".to_string();
  assert!(matches!(
    ep.decide(&forward, &cfg, &other_address),
    GateVerdict::Deny { .. }
  ));
  let mut other_path = req.clone();
  other_path.uri = "/admin".to_string();
  assert!(matches!(
    ep.decide(&forward, &cfg, &other_path),
    GateVerdict::Deny { .. }
  ));
  let mut other_method = req.clone();
  other_method.method = "POST".to_string();
  assert!(matches!(
    ep.decide(&forward, &cfg, &other_method),
    GateVerdict::Deny { .. }
  ));
  assert_eq!(ep.calls(), 4, "each distinct question is asked");
}

// --- asked over the tunnel ---------------------------------------------------

fn tunnel_config(cache_ms: u64) -> ForwardConfig {
  ForwardConfig {
    via_client: true,
    cache_ms,
    response_headers: vec!["x-auth-user".to_string()],
    timeout_ms: 300,
    ..config()
  }
}

fn served(req: GateRequest, client: &str) -> GateRequest {
  GateRequest {
    serving_client: Some(client.to_string()),
    ..req
  }
}

fn over_tunnel(
  forward: &Forward,
  cfg: &ForwardConfig,
  req: &GateRequest,
  reply: impl Fn(&ClientAsk) -> Result<ClientAnswer, ClientAskError>,
) -> GateVerdict {
  forward.decide(
    cfg,
    req,
    &|_| panic!("a client's endpoint is never dialed from the server"),
    &reply,
    &|_| {},
  )
}

#[test]
fn the_question_goes_to_the_chosen_client_and_only_named_headers_come_back() {
  let asked = RefCell::new(None);
  let req = served(
    request(&[("cookie", "sid=1"), ("x-other", "not-copied")]),
    "c1",
  );
  let verdict = over_tunnel(&Forward::default(), &tunnel_config(0), &req, |a| {
    *asked.borrow_mut() = Some(a.clone());
    Ok(ClientAnswer {
      status: 200,
      headers: vec![
        ("x-auth-user".to_string(), "alice".to_string()),
        ("x-injected".to_string(), "nope".to_string()),
      ],
      error: None,
    })
  });
  let a = asked.into_inner().expect("the client was asked");
  assert_eq!(a.client_id, "c1");
  assert_eq!(a.url, "http://127.0.0.1:7070/authcheck");
  assert_eq!(a.visitor_ip, "203.0.113.7");
  assert_eq!(a.response_headers, vec!["x-auth-user".to_string()]);
  assert_eq!(a.timeout_ms, 300);
  assert_eq!(header(&a.request_headers, "cookie"), Some("sid=1"));
  assert_eq!(header(&a.request_headers, "x-forwarded-uri"), Some("/"));
  assert_eq!(header(&a.request_headers, "x-other"), None);
  assert_eq!(
    verdict,
    GateVerdict::Allow {
      who: Some("alice".to_string()),
      headers: vec![("x-auth-user".to_string(), "alice".to_string())],
      consumed_authorization: false,
    },
    "only the names the operator listed come back"
  );
}

#[test]
fn a_tunnel_refusal_relays_only_what_a_browser_needs() {
  let req = served(request(&[]), "c1");
  let verdict = over_tunnel(&Forward::default(), &tunnel_config(0), &req, |_| {
    Ok(ClientAnswer {
      status: 302,
      headers: vec![
        ("location".to_string(), "https://login.test/".to_string()),
        ("set-cookie".to_string(), "nonce=1".to_string()),
        ("x-secret".to_string(), "dropped".to_string()),
      ],
      error: None,
    })
  });
  assert_eq!(
    verdict,
    GateVerdict::Deny {
      status: 302,
      headers: vec![
        ("location".to_string(), "https://login.test/".to_string()),
        ("set-cookie".to_string(), "nonce=1".to_string()),
      ],
      body: String::new(),
    }
  );
}

#[test]
fn every_way_the_answer_fails_to_come_back_refuses() {
  let forward = Forward::default();
  let cfg = tunnel_config(0);
  let req = served(request(&[]), "c1");
  // The endpoint could not be asked by the client.
  let couldnt = over_tunnel(&forward, &cfg, &req, |_| {
    Ok(ClientAnswer {
      error: Some("connection refused".to_string()),
      ..Default::default()
    })
  });
  assert_eq!(couldnt, refusal());
  // No answer at all.
  let silent = over_tunnel(&forward, &cfg, &req, |_| {
    Err(ClientAskError::Failed("timed out".to_string()))
  });
  assert_eq!(silent, refusal());
  // The visitor's bucket is spent.
  let spent = over_tunnel(&forward, &cfg, &req, |_| Err(ClientAskError::RateLimited));
  assert!(matches!(spent, GateVerdict::Deny { status: 429, .. }));
  // Nothing serves the route, so no connection was chosen.
  let unserved = over_tunnel(&forward, &cfg, &request(&[]), |_| panic!("nobody to ask"));
  assert_eq!(unserved, refusal());
}

#[test]
fn a_tunnel_admission_is_remembered_for_the_client_that_granted_it() {
  let forward = Forward::default();
  let cfg = tunnel_config(30_000);
  let asks = RefCell::new(0);
  let reply = |_: &ClientAsk| {
    *asks.borrow_mut() += 1;
    Ok(ClientAnswer {
      status: 200,
      headers: vec![("x-auth-user".to_string(), "bob".to_string())],
      error: None,
    })
  };
  let from_a = served(request(&[("cookie", "sid=same")]), "a");
  assert!(matches!(
    over_tunnel(&forward, &cfg, &from_a, reply),
    GateVerdict::Allow { .. }
  ));
  // The same credential again, to the same connection: from memory.
  match over_tunnel(&forward, &cfg, &from_a, reply) {
    GateVerdict::Allow { who, .. } => assert_eq!(who.as_deref(), Some("bob")),
    other => panic!("remembered, got {other:?}"),
  }
  assert_eq!(*asks.borrow(), 1, "the cache answered");
  // The same credential to another connection is that connection's question.
  let from_b = served(request(&[("cookie", "sid=same")]), "b");
  let _ = over_tunnel(&forward, &cfg, &from_b, reply);
  assert_eq!(*asks.borrow(), 2, "an admission is scoped to its client");
}
