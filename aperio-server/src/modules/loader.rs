//! Dynamic library loader (`libloading`) for `.dll` / `.so` / `.dylib` Aperio
//! server modules.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aperio_abi::{
  APERIO_ABI_VERSION, AperioModuleDescriptor, CAP_CERT_RESOLVER, CAP_RESPONSE_STREAM,
  CAP_TUNNEL_MSG, ENTRY_SYMBOL, EntryFn,
};
use aperio_sdk::types::{Manifest, UiKind};
use libloading::{Library, Symbol};
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::modules::host_api::{HostContext, ModuleHostApi, build_module_api};

/// Capability bits the ABI reserves but the host has no hook for yet. A
/// module declaring one is loaded, and told in the log that nothing calls it.
const RESERVED_CAPS: &[(u64, &str)] = &[
  (CAP_CERT_RESOLVER, "CAP_CERT_RESOLVER"),
  (CAP_RESPONSE_STREAM, "CAP_RESPONSE_STREAM"),
  (CAP_TUNNEL_MSG, "CAP_TUNNEL_MSG"),
];

/// Applies what the host allows a module's manifest to ask for.
///
/// An `esm` page runs inside the dashboard's own origin, with the operator's
/// session, so only an official module (one the catalog names) may mount
/// one; a third-party module's page must be an `iframe`, which the dashboard
/// sandboxes. Returns the reason when something was dropped.
pub(crate) fn restrict_manifest(id: &str, manifest: &mut Manifest) -> Option<String> {
  let official = aperio_config::modules::find_module(id).is_some();
  if !official && manifest.ui.as_ref().is_some_and(|u| u.kind == UiKind::Esm) {
    manifest.ui = None;
    return Some(format!(
      "module `{id}` asked for an `esm` dashboard page, which only official modules may mount; its page is not shown (use `kind: iframe`)"
    ));
  }
  None
}

/// Platform shared-library filename extension.
pub(crate) fn platform_ext() -> &'static str {
  if cfg!(target_os = "windows") {
    "dll"
  } else if cfg!(target_os = "macos") {
    "dylib"
  } else {
    "so"
  }
}

/// True when `id` is a well-formed module id: 1 to 64 lowercase ASCII
/// letters, digits and hyphens. The same rule the CLI applies on install, so
/// a library can never register under an id that no file name could carry.
pub(crate) fn valid_module_id(id: &str) -> bool {
  !id.is_empty()
    && id.len() <= 64
    && id
      .chars()
      .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Candidate filenames for a module id `foo-bar` inside `<modules_dir>`.
pub(crate) fn candidate_paths(dir: &Path, id: &str) -> Vec<PathBuf> {
  let ext = platform_ext();
  let snake = id.replace('-', "_");
  let mut out = Vec::new();
  let names = [
    format!("aperio_mod_{snake}.{ext}"),
    format!("libaperio_mod_{snake}.{ext}"),
    format!("{snake}.{ext}"),
    format!("lib{snake}.{ext}"),
    format!("{id}.{ext}"),
  ];
  for name in names {
    let p = dir.join(name);
    if !out.contains(&p) {
      out.push(p);
    }
  }
  out
}

/// Finds an existing dynamic module binary for `id` inside `dir`.
pub(crate) fn find_library_file(dir: &Path, id: &str) -> Option<PathBuf> {
  candidate_paths(dir, id).into_iter().find(|p| p.is_file())
}

/// Computes lowercase hex SHA-256 of a file on disk.
pub(crate) fn file_sha256(path: &Path) -> Result<String, String> {
  let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
  let digest = Sha256::digest(&bytes);
  Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Verifies a sibling `<file>.sha256` file unless `allow_unsigned` is true.
///
/// This is an integrity check, not a signature: it catches a truncated copy
/// or a library swapped without its sidecar, but anyone who can write the
/// modules directory can write both files. That directory is the trust
/// boundary, which is what [`check_permissions`] guards.
pub(crate) fn verify_checksum(path: &Path, allow_unsigned: bool) -> Result<String, String> {
  let checksum_path = PathBuf::from(format!("{}.sha256", path.display()));
  if !checksum_path.is_file() {
    // Nothing to compare against: hashing a library nobody checks costs a
    // full read of it at every start (tens of megabytes for a debug build)
    // and proves nothing, so the inventory shows it unverified instead.
    if allow_unsigned {
      return Ok(String::new());
    }
    return Err(format!(
      "refusing module {}: missing checksum sidecar {} (install it with `aperio-server module install`, or set modules.allow_unsigned: true for local development)",
      path.display(),
      checksum_path.display()
    ));
  }
  let actual = file_sha256(path)?;
  let raw = std::fs::read_to_string(&checksum_path)
    .map_err(|e| format!("read {}: {e}", checksum_path.display()))?;
  let expected = raw
    .split_whitespace()
    .next()
    .unwrap_or("")
    .trim()
    .to_ascii_lowercase();
  if expected.len() != 64 || expected != actual {
    return Err(format!(
      "checksum mismatch for {}: expected {expected}, got {actual}",
      path.display()
    ));
  }
  Ok(actual)
}

/// True when every local user may write `path`.
#[cfg(unix)]
pub(crate) fn world_writable(path: &Path) -> Result<bool, String> {
  use std::os::unix::fs::PermissionsExt;
  let meta = std::fs::metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
  Ok(meta.permissions().mode() & 0o002 != 0)
}

/// Windows has no mode bits to read; see [`check_permissions`].
#[cfg(not(unix))]
pub(crate) fn world_writable(_path: &Path) -> Result<bool, String> {
  Ok(false)
}

/// Refuses a library that any local user could have replaced: one that is
/// itself world-writable, or sits in a world-writable directory. Code loaded
/// from there runs inside the server with all of its privileges, and the
/// checksum sidecar next to it proves nothing against whoever wrote both.
#[cfg(unix)]
pub(crate) fn check_permissions(path: &Path) -> Result<(), String> {
  if world_writable(path)? {
    return Err(format!(
      "refusing module {}: the file is writable by every user (chmod o-w it)",
      path.display()
    ));
  }
  if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
    && world_writable(dir)?
  {
    return Err(format!(
      "refusing module {}: its directory {} is writable by every user (chmod o-w it)",
      path.display(),
      dir.display()
    ));
  }
  Ok(())
}

/// Windows has no mode bits to read; access there is the directory's ACL,
/// which the installer owns.
#[cfg(not(unix))]
pub(crate) fn check_permissions(_path: &Path) -> Result<(), String> {
  Ok(())
}

/// Live dynamic module instance backed by an OS shared library.
///
/// Field declaration order matters for `Drop`: `instance` is destroyed inside
/// `Drop::drop` BEFORE `_host_api` and `_library` are dropped, so the
/// module's destructor can still call the host and its own code remains
/// mapped during teardown.
pub(crate) struct DynamicModule {
  pub(crate) id: String,
  pub(crate) version: String,
  pub(crate) capabilities: u64,
  pub(crate) priority: i32,
  pub(crate) path: PathBuf,
  pub(crate) sha256: String,
  pub(crate) manifest: Manifest,
  pub(crate) descriptor: *const AperioModuleDescriptor,
  pub(crate) instance: *mut c_void,
  _host_api: ModuleHostApi,
  _library: Library,
}

// Safety: `AperioModuleDescriptor` requires every plugin to be `Send + Sync`,
// and `instance` is only accessed through the module's thread-safe C-ABI hooks.
unsafe impl Send for DynamicModule {}
unsafe impl Sync for DynamicModule {}

impl DynamicModule {
  /// Loads and initializes one dynamic module from `path`.
  ///
  /// `expected_id` is the id the library was looked up for. A library whose
  /// descriptor names another id is refused before `create` runs: otherwise a
  /// file found as `foo` could register as `waf` and stand in for it.
  pub(crate) fn load(
    path: &Path,
    host: &Arc<HostContext>,
    allow_unsigned: bool,
    expected_id: Option<&str>,
  ) -> Result<Self, String> {
    if !allow_unsigned {
      check_permissions(path)?;
    }
    let sha256 = verify_checksum(path, allow_unsigned)?;
    let library =
      unsafe { Library::new(path).map_err(|e| format!("failed to load {}: {e}", path.display()))? };
    let desc_ptr = unsafe {
      let entry: Symbol<EntryFn> = library
        .get(ENTRY_SYMBOL)
        .map_err(|e| format!("{} missing aperio_module_entry: {e}", path.display()))?;
      entry()
    };
    if desc_ptr.is_null() {
      return Err(format!(
        "{} returned null AperioModuleDescriptor",
        path.display()
      ));
    }
    let desc = unsafe { &*desc_ptr };
    if desc.abi_version != APERIO_ABI_VERSION {
      return Err(format!(
        "{} targets ABI v{}, server requires ABI v{}",
        path.display(),
        desc.abi_version,
        APERIO_ABI_VERSION
      ));
    }
    let id = unsafe { desc.id.as_str() }
      .map_err(|_| format!("{} has non-UTF-8 module id", path.display()))?
      .trim()
      .to_string();
    if !valid_module_id(&id) {
      return Err(format!(
        "{} declares invalid module id `{id}` (use 1 to 64 lowercase letters, digits and hyphens)",
        path.display()
      ));
    }
    if let Some(expected) = expected_id
      && expected != id
    {
      return Err(format!(
        "{} declares module id `{id}` but was loaded as `{expected}`",
        path.display()
      ));
    }
    let version = unsafe { desc.version.as_str() }
      .unwrap_or("0.0.0")
      .trim()
      .to_string();

    // Each module gets its own host vtable, whose context names the module:
    // that is what scopes its KV storage to its own namespace.
    let host_api = build_module_api(host, &id);
    let instance = (desc.create)(host_api.as_ptr());
    if instance.is_null() {
      return Err(format!("module `{id}` create() returned null"));
    }

    let manifest_res = (desc.manifest)(instance);
    let mut manifest = if manifest_res.is_ok() {
      let parsed = manifest_res
        .payload
        .into_local_string()
        .map_err(|e| format!("module `{id}` invalid manifest utf-8: {e}"))
        .and_then(|raw| {
          serde_json::from_str::<Manifest>(&raw)
            .map_err(|e| format!("module `{id}` invalid manifest json: {e}"))
        });
      match parsed {
        Ok(m) => m,
        Err(e) => {
          (desc.destroy)(instance);
          return Err(e);
        }
      }
    } else {
      let err = manifest_res
        .payload
        .into_local_string()
        .unwrap_or_else(|_| "manifest failed".to_string());
      (desc.destroy)(instance);
      return Err(format!("module `{id}` manifest failed: {err}"));
    };

    if let Some(reason) = restrict_manifest(&id, &mut manifest) {
      warn!("{reason}");
    }
    for (bit, name) in RESERVED_CAPS {
      if desc.capabilities & bit != 0 {
        warn!("Module `{id}` declares {name}, which this server reserves and never calls");
      }
    }

    Ok(Self {
      id,
      version,
      capabilities: desc.capabilities,
      priority: desc.priority,
      path: path.to_path_buf(),
      sha256,
      manifest,
      descriptor: desc_ptr,
      instance,
      _host_api: host_api,
      _library: library,
    })
  }

  pub(crate) fn desc(&self) -> &AperioModuleDescriptor {
    unsafe { &*self.descriptor }
  }
}

impl Drop for DynamicModule {
  fn drop(&mut self) {
    if !self.instance.is_null() && !self.descriptor.is_null() {
      let destroy = unsafe { (*self.descriptor).destroy };
      destroy(self.instance);
      self.instance = std::ptr::null_mut();
    }
  }
}

#[cfg(test)]
#[path = "loader_tests.rs"]
mod tests;
