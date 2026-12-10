//! What a module deciding a gate method is told about the visitor: their
//! headers, without the credentials addressed to Aperio itself.

use super::*;

fn headers_with(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
  let mut h = HeaderMap::new();
  for (k, v) in pairs {
    h.append(*k, v.parse().unwrap());
  }
  h
}

#[test]
fn aperios_own_cookies_never_reach_a_module() {
  // A dashboard session that did not open this gate, a share link and the
  // affinity cookie are Aperio's. A `forward` endpoint, possibly on a
  // tenant's machine, gets the rest.
  let pairs = header_pairs(&headers_with(&[
    (
      "cookie",
      "sid=1; __Host-aperio_session=0f0e0d0c-aaaa-bbbb-cccc-000000000000; aperio_session=x; \
       aperio_share=s; aperio_affinity=c1; theme=dark",
    ),
    ("authorization", "Bearer t"),
  ]));
  let cookie = pairs
    .iter()
    .find(|(k, _)| k == "cookie")
    .map(|(_, v)| v.as_str());
  assert_eq!(cookie, Some("sid=1; theme=dark"));
  assert!(!format!("{pairs:?}").contains("aperio_"), "{pairs:?}");
  // Everything else as sent: a token is what some methods decide on.
  assert!(
    pairs
      .iter()
      .any(|(k, v)| k == "authorization" && v == "Bearer t")
  );

  // Nothing but Aperio's cookies: no cookie header at all.
  let pairs = header_pairs(&headers_with(&[("cookie", "aperio_session=x")]));
  assert!(pairs.iter().all(|(k, _)| k != "cookie"), "{pairs:?}");
}

#[test]
fn a_refusal_keeps_every_header_value_it_was_given() {
  // A login handoff is routinely two `Set-Cookie` lines, which may not be
  // folded into one.
  let resp = refusal(
    302,
    &[
      (
        "location".to_string(),
        "https://sso.example.com/".to_string(),
      ),
      ("set-cookie".to_string(), "session=; Max-Age=0".to_string()),
      ("set-cookie".to_string(), "nonce=abc".to_string()),
    ],
    String::new(),
  );
  assert_eq!(resp.status(), StatusCode::FOUND);
  assert_eq!(resp.headers().get_all("set-cookie").iter().count(), 2);
}
