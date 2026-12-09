//! Tests pinning down `aperio-server module` CLI mode transitions, dependency
//! resolution, ID inference, and SHA-256 verified local library installation.

use super::*;

#[test]
fn infer_module_id_strips_platform_prefixes() {
  assert_eq!(
    infer_module_id_from_path(Path::new("/tmp/libaperio_mod_guard_pinning.so")).unwrap(),
    "guard-pinning"
  );
  assert_eq!(
    infer_module_id_from_path(Path::new("C:\\mods\\aperio_mod_inbox.dll")).unwrap(),
    "inbox"
  );
  assert_eq!(
    infer_module_id_from_path(Path::new("my_custom_mod.dylib")).unwrap(),
    "my-custom-mod"
  );
}

#[test]
fn apply_mode_change_expands_dependencies_and_supports_explicit_disable() {
  let mut s = ServerSettings::default();
  let enabled =
    apply_mode_change(&mut s, &["exposes-policy".to_string()], TargetMode::Enable).unwrap();
  assert!(enabled.contains(&"tunnels".to_string()));
  assert!(enabled.contains(&"exposes".to_string()));
  assert!(enabled.contains(&"exposes-policy".to_string()));

  apply_mode_change(
    &mut s,
    &["inspector".to_string(), "stats".to_string()],
    TargetMode::Disable,
  )
  .unwrap();
  assert!(s.modules.disabled.contains(&"inspector".to_string()));
  assert!(s.modules.disabled.contains(&"stats".to_string()));
}

#[test]
fn install_local_library_writes_binary_and_verifies_sha256() {
  let tmp = std::env::temp_dir().join(format!("aperio-cli-mod-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&tmp).unwrap();
  let src = tmp.join("aperio_mod_demo.dll");
  let bytes = b"dummy-dynamic-module-bytes";
  std::fs::write(&src, bytes).unwrap();
  let mods_dir = tmp.join("modules");

  // Mismatched hash is refused.
  let err = install_local_library(&mods_dir, &src, None, Some("0000")).unwrap_err();
  assert!(err.contains("SHA-256 mismatch"), "{err}");

  // Valid install writes library + `.sha256` sidecar.
  let (id, dest, sha) = install_local_library(&mods_dir, &src, None, None).unwrap();
  assert_eq!(id, "demo");
  assert!(dest.is_file());
  let sidecar = PathBuf::from(format!("{}.sha256", dest.display()));
  assert!(sidecar.is_file());
  assert!(std::fs::read_to_string(&sidecar).unwrap().starts_with(&sha));

  let _ = std::fs::remove_dir_all(&tmp);
}
