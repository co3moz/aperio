//! Dynamic library loader (`libloading`) for `.dll` / `.so` / `.dylib` Aperio
//! server modules.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use aperio_abi::{
  APERIO_ABI_VERSION, AperioHostApi, AperioModuleDescriptor, ENTRY_SYMBOL, EntryFn,
};
use aperio_sdk::types::Manifest;
use libloading::{Library, Symbol};
use sha2::{Digest, Sha256};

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
pub(crate) fn verify_checksum(path: &Path, allow_unsigned: bool) -> Result<String, String> {
  let actual = file_sha256(path)?;
  let checksum_path = PathBuf::from(format!("{}.sha256", path.display()));
  if !checksum_path.is_file() {
    if allow_unsigned {
      return Ok(actual);
    }
    return Err(format!(
      "refusing unsigned module {}: missing {} (set modules.allow_unsigned: true for local dev)",
      path.display(),
      checksum_path.display()
    ));
  }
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

/// Live dynamic module instance backed by an OS shared library.
///
/// Field declaration order matters for `Drop`: `instance` is destroyed inside
/// `Drop::drop` BEFORE `_library` is dropped so the module's destructor code
/// remains mapped during teardown.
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
  _library: Library,
}

// Safety: `AperioModuleDescriptor` requires every plugin to be `Send + Sync`,
// and `instance` is only accessed through the module's thread-safe C-ABI hooks.
unsafe impl Send for DynamicModule {}
unsafe impl Sync for DynamicModule {}

impl DynamicModule {
  /// Loads and initializes one dynamic module from `path`.
  pub(crate) fn load(
    path: &Path,
    host_api: *const AperioHostApi,
    allow_unsigned: bool,
  ) -> Result<Self, String> {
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
    if id.is_empty() {
      return Err(format!("{} has empty module id", path.display()));
    }
    let version = unsafe { desc.version.as_str() }
      .unwrap_or("0.0.0")
      .trim()
      .to_string();

    let instance = (desc.create)(host_api);
    if instance.is_null() {
      return Err(format!("module `{id}` create() returned null"));
    }

    let manifest_res = (desc.manifest)(instance);
    let manifest = if manifest_res.is_ok() {
      let raw = manifest_res
        .payload
        .into_local_string()
        .map_err(|e| format!("module `{id}` invalid manifest utf-8: {e}"))?;
      serde_json::from_str::<Manifest>(&raw)
        .map_err(|e| format!("module `{id}` invalid manifest json: {e}"))?
    } else {
      let err = manifest_res
        .payload
        .into_local_string()
        .unwrap_or_else(|_| "manifest failed".to_string());
      (desc.destroy)(instance);
      return Err(format!("module `{id}` manifest failed: {err}"));
    };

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
