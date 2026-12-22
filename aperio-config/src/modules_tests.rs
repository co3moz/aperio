//! Tests pinning down the official module catalog: unique ids that are not
//! built-in features, dependencies that exist, and dependency ordering.

use super::*;

#[test]
fn catalog_has_unique_ids_and_valid_dependencies() {
  let mut ids = BTreeSet::new();
  for entry in OFFICIAL_MODULES {
    assert!(ids.insert(entry.id), "duplicate module id {}", entry.id);
    assert!(
      !is_built_in_feature(entry.id),
      "{} is both a module and a built-in feature",
      entry.id
    );
  }
  for entry in OFFICIAL_MODULES {
    for dep in entry.requires {
      assert!(
        ids.contains(dep),
        "module {} requires unknown module {}",
        entry.id,
        dep
      );
    }
  }
}

fn entry(id: &'static str, requires: &'static [&'static str]) -> ModuleCatalogEntry {
  ModuleCatalogEntry {
    id,
    category: "test",
    tier: ModuleTier::Optional,
    requires,
    description: "",
    settings_sections: &[],
    reads: &[],
    guards: &[],
  }
}

#[test]
fn dependencies_resolve_before_what_needs_them_and_pack_syntax_is_refused() {
  let catalog = [
    entry("base", &[]),
    entry("middle", &["base"]),
    entry("top", &["middle"]),
  ];
  let resolved = resolve_in(&catalog, &["top".to_string(), "other".to_string()]).unwrap();
  let pos = |id: &str| resolved.iter().position(|x| x == id).unwrap();
  assert!(pos("base") < pos("middle") && pos("middle") < pos("top"));
  assert!(resolved.iter().any(|x| x == "other"));

  let looped = [entry("a", &["b"]), entry("b", &["a"])];
  assert!(
    resolve_in(&looped, &["a".to_string()])
      .unwrap_err()
      .contains("circular")
  );

  let err = resolve_with_dependencies(&["@hardened".to_string()]).unwrap_err();
  assert!(err.contains("not supported"), "{err}");
}

#[test]
fn parse_require_spec_splits_required_and_optional() {
  assert_eq!(parse_require_spec("waf"), ("waf".to_string(), true));
  assert_eq!(parse_require_spec("inbox?"), ("inbox".to_string(), false));
  assert_eq!(
    parse_require_spec("maintenance?optional"),
    ("maintenance".to_string(), false)
  );
}

#[test]
fn an_optional_module_is_missed_only_when_the_server_does_not_run_it() {
  let requires: Vec<String> = ["waf?", "inbox?optional", "cache?", "alerts"]
    .map(String::from)
    .to_vec();
  let missed = |header| inactive_optional_modules(&requires, header);
  // The header carries versions. `cache` is built into the server, and a
  // required module that is off refuses the connection instead.
  assert_eq!(missed(Some("waf@0.14.2,edge@0.14.2")), vec!["inbox"]);
  assert!(missed(Some("inbox@1.0.0, waf@0.14.2")).is_empty());
  // A server running no module sends no header.
  assert_eq!(missed(None), vec!["waf", "inbox"]);
}

#[test]
fn every_catalog_module_is_a_crate_of_its_own_and_every_crate_is_listed() {
  // A module is code that is not in the server. An entry with no library
  // under `modules/` would be a server feature listed as a module, and a
  // library nobody lists would be a module the server never offers.
  let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../modules");
  for entry in OFFICIAL_MODULES {
    let manifest = root
      .join(format!("aperio-mod-{}", entry.id))
      .join("Cargo.toml");
    assert!(
      manifest.is_file(),
      "`{}` has no crate at {}",
      entry.id,
      manifest.display()
    );
    assert!(
      !is_built_in_feature(entry.id),
      "`{}` is listed as both",
      entry.id
    );
  }
  let crates: Vec<String> = std::fs::read_dir(&root)
    .unwrap()
    .filter_map(|e| {
      e.ok()?
        .file_name()
        .to_str()?
        .strip_prefix("aperio-mod-")
        .map(str::to_string)
    })
    .collect();
  for id in &crates {
    assert!(
      OFFICIAL_MODULES.iter().any(|m| m.id == id),
      "modules/aperio-mod-{id} is not in the catalog"
    );
  }
  assert_eq!(crates.len(), OFFICIAL_MODULES.len());
}

#[test]
fn every_catalog_module_is_built_by_the_release() {
  // The workflows name each module crate by hand, because building the whole
  // workspace at once would unify features across the server and the client.
  // A module missing from the list is a feature the release does not ship at
  // all: the server has no copy of its own to fall back to.
  let workflows = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows");
  for file in ["release.yml", "ci.yml"] {
    let text = std::fs::read_to_string(workflows.join(file)).unwrap();
    let built: BTreeSet<&str> = text
      .lines()
      .filter(|l| l.contains("cargo build --release"))
      .flat_map(str::split_whitespace)
      .filter_map(|word| word.strip_prefix("aperio-mod-"))
      .collect();
    let catalog: BTreeSet<&str> = OFFICIAL_MODULES.iter().map(|m| m.id).collect();
    assert_eq!(built, catalog, "the modules {file} builds for a release");
  }
}

#[test]
fn every_enforced_setting_has_one_module() {
  assert_eq!(guard_owner("sites.waf"), Some("waf"));
  assert_eq!(guard_owner("sites.rate_limit"), Some("rate-limit"));
  assert_eq!(guard_owner("security.token_pinning"), Some("guard-pinning"));
  assert_eq!(guard_owner("access.jwt"), Some("auth-jwt"));
  assert_eq!(guard_owner("access.forward"), Some("auth-forward"));
  assert_eq!(guard_owner("sites.cache"), None);
  let mut keys: Vec<&str> = OFFICIAL_MODULES
    .iter()
    .flat_map(|m| m.guards.iter().copied())
    .collect();
  let n = keys.len();
  keys.sort();
  keys.dedup();
  assert_eq!(keys.len(), n, "a setting enforced by two modules");
}
