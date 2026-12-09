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
