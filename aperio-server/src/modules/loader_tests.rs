//! Tests pinning down what the loader refuses before any library code runs:
//! malformed module ids, a missing or wrong checksum sidecar, and (on Unix) a
//! library any local user could have replaced.

use super::*;

fn temp_dir(label: &str) -> PathBuf {
  let dir = std::env::temp_dir().join(format!("aperio-loader-{label}-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  dir
}

#[test]
fn module_ids_are_lowercase_letters_digits_and_hyphens() {
  assert!(valid_module_id("waf"));
  assert!(valid_module_id("guard-pinning"));
  assert!(valid_module_id("a1"));
  assert!(!valid_module_id(""));
  assert!(!valid_module_id("WAF"));
  assert!(!valid_module_id("a b"));
  assert!(!valid_module_id("../waf"));
  assert!(!valid_module_id("a:b"));
  assert!(!valid_module_id(&"x".repeat(65)));
}

#[test]
fn checksum_sidecar_is_required_and_must_match() {
  let dir = temp_dir("checksum");
  let lib = dir.join("aperio_mod_demo.so");
  std::fs::write(&lib, b"library-bytes").unwrap();

  let err = verify_checksum(&lib, false).unwrap_err();
  assert!(err.contains("missing checksum sidecar"), "{err}");
  assert_eq!(
    verify_checksum(&lib, true).unwrap(),
    "",
    "no sidecar, nothing hashed"
  );

  let sidecar = dir.join("aperio_mod_demo.so.sha256");
  std::fs::write(
    &sidecar,
    format!(
      "{}  x
",
      "0".repeat(64)
    ),
  )
  .unwrap();
  assert!(
    verify_checksum(&lib, false)
      .unwrap_err()
      .contains("checksum mismatch")
  );

  let actual = file_sha256(&lib).unwrap();
  std::fs::write(
    &sidecar,
    format!(
      "{actual}  aperio_mod_demo.so
"
    ),
  )
  .unwrap();
  assert_eq!(verify_checksum(&lib, false).unwrap(), actual);
  let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn world_writable_library_or_directory_is_refused() {
  use std::os::unix::fs::PermissionsExt;
  let dir = temp_dir("perms");
  std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
  let lib = dir.join("aperio_mod_demo.so");
  std::fs::write(&lib, b"library-bytes").unwrap();
  std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(0o644)).unwrap();
  assert!(check_permissions(&lib).is_ok());

  std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(0o646)).unwrap();
  assert!(
    check_permissions(&lib)
      .unwrap_err()
      .contains("the file is writable")
  );

  std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(0o644)).unwrap();
  std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
  assert!(
    check_permissions(&lib)
      .unwrap_err()
      .contains("its directory")
  );
  let _ = std::fs::remove_dir_all(&dir);
}

fn manifest_with_page(kind: UiKind) -> Manifest {
  serde_json::from_value(serde_json::json!({
    "id": "x",
    "version": "1.0.0",
    "ui": { "placement": "nav-page", "label": "X", "kind": kind, "entry": "app.js" }
  }))
  .unwrap()
}

#[test]
fn only_official_modules_keep_an_esm_page() {
  let mut third_party = manifest_with_page(UiKind::Esm);
  let reason = restrict_manifest("acme-dash", &mut third_party).expect("dropped");
  assert!(reason.contains("only official modules"), "{reason}");
  assert!(third_party.ui.is_none());

  let mut sandboxed = manifest_with_page(UiKind::Iframe);
  assert!(restrict_manifest("acme-dash", &mut sandboxed).is_none());
  assert!(sandboxed.ui.is_some());

  let mut official = manifest_with_page(UiKind::Esm);
  assert!(restrict_manifest("inbox", &mut official).is_none());
  assert!(official.ui.is_some());
}
