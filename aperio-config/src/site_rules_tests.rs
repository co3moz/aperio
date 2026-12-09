//! Which site a request falls under, and one firewall rule: what it matches
//! on (path, method, header, body over a limit), and that a rule which
//! cannot work is refused by name rather than dropped. (A header value that
//! is not UTF-8 never reaches a rule: the host leaves it out of the pairs.)

use super::*;

fn rule(yaml: &str) -> WafRule {
  let raw: crate::WafRule = serde_yaml::from_str(yaml).unwrap();
  WafRule::compile(&raw, "waf[0]").unwrap()
}

fn refused(yaml: &str) -> String {
  let raw: crate::WafRule = serde_yaml::from_str(yaml).unwrap();
  WafRule::compile(&raw, "waf[0]").expect_err("refused")
}

#[test]
fn deny_matches_path_and_method() {
  let r = rule("path: \"^/admin\"\nmethods: [POST]\n");
  let h: Vec<(String, String)> = Vec::new();
  assert!(r.denies("POST", "/admin/x", &h));
  assert!(!r.denies("GET", "/admin/x", &h), "wrong method");
  assert!(!r.denies("POST", "/public", &h), "wrong path");
}

#[test]
fn deny_matches_a_header_pattern() {
  let r = rule("header:\n  name: User-Agent\n  regex: \"(?i)sqlmap\"\n");
  let mut h: Vec<(String, String)> = Vec::new();
  assert!(!r.denies("GET", "/", &h), "no header, no match");
  h.retain(|(k, _)| k != "user-agent");
  h.push(("user-agent".to_string(), "curl/8".to_string()));
  assert!(!r.denies("GET", "/", &h));
  h.retain(|(k, _)| k != "user-agent");
  h.push(("user-agent".to_string(), "sqlMAP/1.0".to_string()));
  assert!(r.denies("GET", "/", &h));
  assert!(r.desc.contains("header=user-agent"), "{}", r.desc);
}

#[test]
fn a_body_rule_only_trips_over_its_limit() {
  let r = rule("path: \"^/upload\"\nmax_body: 100\n");
  let h: Vec<(String, String)> = Vec::new();
  assert!(
    !r.denies("POST", "/upload", &h),
    "a size rule is not a deny rule"
  );
  assert!(!r.refuses_body("POST", "/upload", &h, 50));
  assert!(r.refuses_body("POST", "/upload", &h, 500));
  assert!(!r.refuses_body("POST", "/other", &h, 500));
  assert!(r.desc.contains("max_body=100"), "{}", r.desc);
}

#[test]
fn a_size_is_written_with_units() {
  let r = rule("max_body: 1KB\n");
  assert_eq!(r.max_body, Some(1024));
}

#[test]
fn methods_are_uppercased() {
  let r = rule("methods: [post, delete]\n");
  let h: Vec<(String, String)> = Vec::new();
  assert!(r.denies("POST", "/x", &h));
  assert!(r.denies("DELETE", "/x", &h));
  assert!(!r.denies("GET", "/x", &h));
}

#[test]
fn a_rule_that_cannot_work_is_refused_by_name() {
  // Dropping it would leave the operator believing a deny rule is up.
  assert!(refused("path: \"(unclosed\"\n").contains("waf[0].path"));
  assert!(refused("header:\n  name: x\n  regex: \"(bad\"\n").contains("header.regex"));
  assert!(refused("{}\n").contains("sets no condition"));
  assert!(refused("methods: []\n").contains("would match nothing"));
}

fn site(yaml: &str) -> crate::Site {
  serde_yaml::from_str(yaml).unwrap()
}

#[test]
fn the_most_specific_site_comes_first_and_paths_match_on_segments() {
  let sites = vec![
    site(
      "hostname: \"*\"
respond: {status: 200}
",
    ),
    site(
      "hostname: App.Example.com.
path: /api/
respond: {status: 200}
",
    ),
    site(
      "hostname: \"*.example.com\"
respond: {status: 200}
",
    ),
  ];
  let order: Vec<usize> = scopes(&sites).iter().map(|s| s.index).collect();
  assert_eq!(order, vec![1, 2, 0]);
  let api = SiteScope::of(1, &sites[1]);
  assert_eq!(api.hostname, "app.example.com");
  assert_eq!(api.path.as_deref(), Some("/api"));
  assert!(api.matches(Some("APP.example.com"), "/api/v1"));
  assert!(!api.matches(Some("app.example.com"), "/apixyz"));
  assert!(SiteScope::of(2, &sites[2]).matches(Some("x.example.com"), "/"));
  assert!(!SiteScope::of(2, &sites[2]).matches(Some("example.com"), "/"));
  assert_eq!(api.shown(&sites[1]), "sites[1] (App.Example.com./api/)");
}
