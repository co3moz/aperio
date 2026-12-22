//! Tests pinning down where module libraries are looked up: the operator's
//! directory before the shipped one, and the shipped one only where nobody
//! else could have put it.

use super::*;
use crate::modules::loader::candidate_paths;

fn temp(label: &str) -> PathBuf {
  let dir = std::env::temp_dir().join(format!("aperio-moddirs-{label}-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  // Compared with canonicalized paths below, and macOS links its temp dir.
  if cfg!(unix) {
    std::fs::canonicalize(&dir).unwrap()
  } else {
    dir
  }
}

fn put(dir: &Path, id: &str) -> PathBuf {
  std::fs::create_dir_all(dir).unwrap();
  let path = candidate_paths(dir, id).remove(0);
  std::fs::write(&path, b"library").unwrap();
  path
}

#[test]
fn an_installed_library_wins_over_the_shipped_one() {
  let root = temp("order");
  let shipped = root.join("shipped");
  let data = root.join("data");
  let shipped_waf = put(&shipped, "waf");
  let shipped_inbox = put(&shipped, "inbox");
  let installed_waf = put(&data.join("modules"), "waf");

  let dirs = ModuleDirs::with_shipped(
    &ModulesSettings::default(),
    data.to_str().unwrap(),
    Some(shipped),
  );
  assert_eq!(dirs.library_to_load("waf"), Some(installed_waf.clone()));
  assert_eq!(dirs.library_to_load("inbox"), Some(shipped_inbox.clone()));
  assert_eq!(dirs.library_to_load("alerts"), None);
  assert_eq!(dirs.installed_library("inbox"), None);
  assert!(dirs.is_shipped(&shipped_waf));
  assert!(!dirs.is_shipped(&installed_waf));
  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn modules_dir_names_the_installed_directory_and_leaves_the_shipped_one() {
  let root = temp("setting");
  let own = root.join("own");
  let shipped = root.join("shipped");
  put(&own, "waf");
  put(&shipped, "inbox");
  let settings = ModulesSettings {
    dir: Some(own.display().to_string()),
    ..Default::default()
  };
  let dirs = ModuleDirs::with_shipped(&settings, "unused", Some(shipped.clone()));
  assert_eq!(dirs.installed_dir(), own);
  assert_eq!(dirs.shipped_dir(), Some(shipped.as_path()));
  assert!(dirs.installed_library("waf").is_some());
  assert!(dirs.library_to_load("inbox").is_some());
  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_shipped_directory_is_beside_the_binary_or_under_its_prefix() {
  let root = temp("shipped");
  let bin = root.join("usr").join("bin");
  std::fs::create_dir_all(&bin).unwrap();
  let exe = bin.join("aperio-server");
  std::fs::write(&exe, b"").unwrap();
  assert_eq!(shipped_dir_for(&exe), None);

  let packaged = root.join("usr").join("lib").join("aperio").join("modules");
  std::fs::create_dir_all(&packaged).unwrap();
  assert_eq!(shipped_dir_for(&exe), Some(packaged));

  let beside = bin.join("modules");
  std::fs::create_dir_all(&beside).unwrap();
  assert_eq!(shipped_dir_for(&exe), Some(beside));
  let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_binary_in_a_directory_anyone_can_write_has_no_shipped_modules() {
  use std::os::unix::fs::PermissionsExt;
  let root = temp("writable");
  let exe = root.join("aperio-server");
  std::fs::write(&exe, b"").unwrap();
  std::fs::create_dir_all(root.join("modules")).unwrap();
  std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
  assert!(shipped_dir_for(&exe).is_some());
  std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o1777)).unwrap();
  assert_eq!(shipped_dir_for(&exe), None);
  let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_linked_binary_finds_what_came_with_the_real_one() {
  let root = temp("link");
  let cellar = root.join("cellar");
  std::fs::create_dir_all(cellar.join("modules")).unwrap();
  std::fs::write(cellar.join("aperio-server"), b"").unwrap();
  let bin = root.join("bin");
  std::fs::create_dir_all(&bin).unwrap();
  let link = bin.join("aperio-server");
  std::os::unix::fs::symlink(cellar.join("aperio-server"), &link).unwrap();
  assert_eq!(shipped_dir_for(&link), Some(cellar.join("modules")));
  let _ = std::fs::remove_dir_all(&root);
}
