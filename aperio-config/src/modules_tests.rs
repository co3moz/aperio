//! Tests pinning down the official module catalog, meta-pack expansion, and
//! dependency ordering.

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
  for pack in META_PACKS {
    assert!(pack.name.starts_with('@'));
    for m in pack.modules {
      assert!(
        ids.contains(m),
        "meta-pack {} lists unknown module {}",
        pack.name,
        m
      );
    }
  }
}

#[test]
fn dependency_resolution_orders_exposes_chain_and_expands_packs() {
  let resolved =
    resolve_with_dependencies(&["exposes-policy".to_string(), "@hardened".to_string()]).unwrap();
  let t_idx = resolved.iter().position(|x| x == "tunnels").unwrap();
  let e_idx = resolved.iter().position(|x| x == "exposes").unwrap();
  let p_idx = resolved.iter().position(|x| x == "exposes-policy").unwrap();
  assert!(t_idx < e_idx && e_idx < p_idx);
  assert!(resolved.iter().any(|x| x == "waf"));
  assert!(resolved.iter().any(|x| x == "guard-pinning"));
  assert!(resolved.iter().any(|x| x == "guard-stealth"));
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
