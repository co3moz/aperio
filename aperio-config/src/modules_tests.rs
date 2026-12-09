//! Tests pinning down the official module catalog and dependency ordering.

use super::*;

#[test]
fn catalog_has_unique_ids_and_valid_dependencies() {
  let mut ids = BTreeSet::new();
  for entry in OFFICIAL_MODULES {
    assert!(ids.insert(entry.id), "duplicate module id {}", entry.id);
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
  assert_eq!(
    default_enabled_modules(),
    vec!["tunnels", "inspector", "stats", "topology"]
  );
}

#[test]
fn dependency_resolution_orders_exposes_chain_and_rejects_pack_syntax() {
  let resolved =
    resolve_with_dependencies(&["exposes-policy".to_string(), "waf".to_string()]).unwrap();
  let t_idx = resolved.iter().position(|x| x == "tunnels").unwrap();
  let e_idx = resolved.iter().position(|x| x == "exposes").unwrap();
  let p_idx = resolved.iter().position(|x| x == "exposes-policy").unwrap();
  assert!(t_idx < e_idx && e_idx < p_idx);
  assert!(resolved.iter().any(|x| x == "waf"));

  let err = resolve_with_dependencies(&["@hardened".to_string()]).unwrap_err();
  assert!(err.contains("not supported"), "{err}");
}

#[test]
fn parse_require_spec_splits_required_and_optional() {
  assert_eq!(parse_require_spec("waf"), ("waf".to_string(), true));
  assert_eq!(parse_require_spec("inbox?"), ("inbox".to_string(), false));
  assert_eq!(
    parse_require_spec("cache?optional"),
    ("cache".to_string(), false)
  );
}
