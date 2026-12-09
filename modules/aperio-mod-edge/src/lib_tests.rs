//! What the edge endpoints have to get right: the token (header or query),
//! 404 while unconfigured, `ask`'s input and verdict, and the Traefik
//! document's routers, with and without their optional fields.

use super::*;

fn edge(token: Option<&str>) -> Edge {
  Edge {
    token: token.map(str::to_string),
    ..Edge::default()
  }
}

fn req(path: &str, query: &[(&str, &str)], bearer: Option<&str>) -> ApiRequest {
  ApiRequest {
    method: "GET".to_string(),
    path: path.to_string(),
    query: query
      .iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect(),
    org_id: None,
    role: "public".to_string(),
    actor: String::new(),
    caller_ip: "203.0.113.1".to_string(),
    body: None,
    headers: bearer
      .map(|t| vec![("Authorization".to_string(), format!("Bearer {t}"))])
      .unwrap_or_default(),
  }
}

fn served() -> Vec<String> {
  vec!["app.example.com".to_string()]
}

#[test]
fn ask_answers_200_for_a_served_hostname_and_404_otherwise() {
  let e = edge(Some("t0k"));
  let ok = answer(
    &e,
    &req("/ask", &[("domain", "APP.example.com")], Some("t0k")),
    served,
  );
  assert_eq!(ok.status, 200);
  let not = answer(
    &e,
    &req("/ask", &[("domain", "other.example.com")], Some("t0k")),
    served,
  );
  assert_eq!(not.status, 404);
}

#[test]
fn ask_validates_its_input() {
  let e = edge(Some("t0k"));
  assert_eq!(
    answer(&e, &req("/ask", &[], Some("t0k")), served).status,
    400
  );
  assert_eq!(
    answer(
      &e,
      &req("/ask", &[("domain", "not a host")], Some("t0k")),
      served
    )
    .status,
    400
  );
}

#[test]
fn the_endpoints_require_the_token_and_vanish_without_one() {
  let e = edge(Some("t0k"));
  assert_eq!(answer(&e, &req("/traefik", &[], None), served).status, 401);
  assert_eq!(
    answer(&e, &req("/traefik", &[], Some("wrong")), served).status,
    401
  );
  // The query works where a header cannot be set (Caddy's `ask`).
  assert_eq!(
    answer(
      &e,
      &req(
        "/ask",
        &[("domain", "app.example.com"), ("token", "t0k")],
        None
      ),
      served
    )
    .status,
    200
  );
  assert_eq!(
    answer(&edge(None), &req("/ask", &[], Some("t0k")), served).status,
    404
  );
}

#[test]
fn the_traefik_document_has_one_router_per_hostname() {
  let doc = traefik_document(
    &["a.example.com".to_string(), "b.example.com".to_string()],
    "http://aperio:8080",
    &["websecure".to_string()],
    Some("letsencrypt"),
  );
  let routers = doc["http"]["routers"].as_object().unwrap();
  assert_eq!(routers.len(), 2);
  let a = &routers["aperio-a.example.com"];
  assert_eq!(a["rule"], "Host(`a.example.com`)");
  assert_eq!(a["entryPoints"][0], "websecure");
  assert_eq!(a["tls"]["certResolver"], "letsencrypt");
  assert_eq!(
    doc["http"]["services"]["aperio"]["loadBalancer"]["servers"][0]["url"],
    "http://aperio:8080"
  );
  // Optional fields stay out when unset.
  let bare = traefik_document(&["a.example.com".to_string()], "http://x", &[], None);
  let a = &bare["http"]["routers"]["aperio-a.example.com"];
  assert!(a.get("entryPoints").is_none() && a.get("tls").is_none());
}

#[test]
fn the_traefik_document_needs_a_service_url() {
  let e = edge(Some("t0k"));
  assert_eq!(
    answer(&e, &req("/traefik", &[], Some("t0k")), served).status,
    503
  );
  let with_url = Edge {
    service_url: Some("http://aperio:8080".to_string()),
    ..e
  };
  assert_eq!(
    answer(&with_url, &req("/traefik", &[], Some("t0k")), served).status,
    200
  );
}
