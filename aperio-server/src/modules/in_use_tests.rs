//! What this pins down: which modules a settings document needs, told apart
//! by what happens without them (nothing acts on the setting, or the server
//! refuses what it covers), and that no guard in the catalog is left out.

use super::*;

fn settings(yaml: &str) -> ServerSettings {
  ServerSettings::from_yaml(yaml).unwrap()
}

#[test]
fn settings_of_a_module_nobody_enabled_are_noticed() {
  let mut settings = ServerSettings::default();
  assert!(configured_but_unnamed(&settings, |_| false).is_empty());
  settings.advanced.compression = !settings.advanced.compression;
  assert_eq!(
    configured_but_unnamed(&settings, |_| false),
    vec!["compression"]
  );
  assert!(configured_but_unnamed(&settings, |id| id == "compression").is_empty());
}

/// The windows are written on the sites, which the module does not own.
#[test]
fn a_site_with_maintenance_windows_needs_the_maintenance_module() {
  let s = settings(
    "sites:\n  - hostname: app.example.com\n    maintenance: [{from: '02:00', to: '04:00'}]\n",
  );
  assert_eq!(configured_but_unnamed(&s, |_| false), vec!["maintenance"]);
  assert!(guards_in_use(&s).is_empty(), "nothing is refused over it");
}

/// The configuration that took every route down on 0.14.0 with a log that
/// named `edge` and said nothing about `waf`.
#[test]
fn a_waf_rule_on_every_hostname_is_a_guard_in_use() {
  let s = settings(
    "edge: {token: an-edge-token}\nsites:\n  - hostname: '*'\n    waf: [{path: '^/\\.git'}]\n",
  );
  assert_eq!(guards_in_use(&s), vec![guard::SITES_WAF]);
  assert_eq!(configured_but_unnamed(&s, |_| false), vec!["edge"]);
  assert!(refusal(guard::SITES_WAF).contains("503"));
}

/// Pinning is a section of its module too. Off, it does not "do nothing": it
/// refuses clients, so it is said once, as what it is.
#[test]
fn a_guarded_setting_is_not_reported_as_doing_nothing() {
  let s = settings("security: {token_pinning: true}\n");
  assert_eq!(guards_in_use(&s), vec![guard::TOKEN_PINNING]);
  assert!(configured_but_unnamed(&s, |_| false).is_empty());
}

#[test]
fn a_gate_is_found_on_the_server_on_a_site_and_in_a_list() {
  let jwt = "{method: jwt, hmac_secret: a-long-enough-secret}";
  for yaml in [
    format!("access: {jwt}\n"),
    format!("access: [{{method: aperio}}, {jwt}]\n"),
    format!("sites:\n  - hostname: app.example.com\n    access: {jwt}\n"),
  ] {
    assert_eq!(
      guards_in_use(&settings(&yaml)),
      vec![guard::ACCESS_JWT],
      "{yaml}"
    );
  }
  for word in ["aperio", "deny", "public"] {
    assert!(guards_in_use(&settings(&format!("access: {word}\n"))).is_empty());
  }
}

/// A guard added to the catalog and not here would refuse traffic without a
/// word at startup, which is the omission this file exists to end.
#[test]
fn every_guard_in_the_catalog_is_recognised_and_explained() {
  let everything = settings(
    "access: [{method: jwt, hmac_secret: a-long-enough-secret}, {method: forward, url: 'https://auth.example.com/check'}]\n\
     security: {token_pinning: true}\n\
     sites:\n  - hostname: '*'\n    waf: [{path: '^/x'}]\n    rate_limit: {rps: 5}\n",
  );
  let mut found = guards_in_use(&everything);
  found.sort_unstable();
  let mut catalog: Vec<&str> = OFFICIAL_MODULES
    .iter()
    .flat_map(|m| m.guards.iter().copied())
    .collect();
  catalog.sort_unstable();
  assert_eq!(found, catalog);
  for key in catalog {
    assert_ne!(refusal(key), refusal("no such guard"), "{key}");
  }
}
