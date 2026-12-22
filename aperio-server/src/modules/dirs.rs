//! Where module libraries are found: the operator's own directory, and the
//! one that came with the server.
//!
//! The container image, the packages and an unpacked release archive carry
//! the official modules next to the server, in a directory only an upgrade
//! writes. They cannot live in `<data_dir>/modules`: that is a volume, which
//! hides whatever the image had there and outlives the version it came from.
//! So there are two places. The operator's is asked first, because a library
//! put there by hand is a decision, and a shipped library runs only when a
//! `modules:` list names it, because its being there is not one.

use std::path::{Path, PathBuf};

use aperio_config::modules::ModulesSettings;
use tracing::warn;

use crate::modules::loader::{find_library_file, world_writable};

/// The directories module libraries are looked up in.
#[derive(Debug, Clone)]
pub(crate) struct ModuleDirs {
  /// `modules.dir`, or `<data_dir>/modules`: where `module install` writes.
  installed: PathBuf,
  /// What came with the server; `None` when nothing did.
  shipped: Option<PathBuf>,
}

impl ModuleDirs {
  pub(crate) fn new(settings: &ModulesSettings, data_dir: &str) -> Self {
    let shipped = std::env::current_exe()
      .ok()
      .and_then(|exe| shipped_dir_for(&exe));
    Self::with_shipped(settings, data_dir, shipped)
  }

  pub(crate) fn with_shipped(
    settings: &ModulesSettings,
    data_dir: &str,
    shipped: Option<PathBuf>,
  ) -> Self {
    let installed = settings
      .dir
      .as_deref()
      .filter(|s| !s.trim().is_empty())
      .map(PathBuf::from)
      .unwrap_or_else(|| Path::new(data_dir).join("modules"));
    Self { installed, shipped }
  }

  pub(crate) fn installed_dir(&self) -> &Path {
    &self.installed
  }

  pub(crate) fn shipped_dir(&self) -> Option<&Path> {
    self.shipped.as_deref()
  }

  /// The library the operator installed for `id`.
  pub(crate) fn installed_library(&self, id: &str) -> Option<PathBuf> {
    find_library_file(&self.installed, id)
  }

  /// The library that came with the server for `id`.
  pub(crate) fn shipped_library(&self, id: &str) -> Option<PathBuf> {
    find_library_file(self.shipped.as_deref()?, id)
  }

  /// The library `id` loads from. An installed one wins over a shipped one,
  /// and says so: it stays what it was when the server is upgraded, which is
  /// the usual reason for a module that no longer matches its server.
  pub(crate) fn library_to_load(&self, id: &str) -> Option<PathBuf> {
    let shipped = self.shipped_library(id);
    match self.installed_library(id) {
      Some(installed) => {
        if let Some(shipped) = shipped {
          warn!(
            "Module `{id}` loads from {}, not from the copy that came with this server ({}); `aperio-server module remove {id}` drops the installed one",
            installed.display(),
            shipped.display()
          );
        }
        Some(installed)
      }
      None => shipped,
    }
  }

  /// True when `path` is one of the libraries that came with the server.
  pub(crate) fn is_shipped(&self, path: &Path) -> bool {
    self
      .shipped
      .as_deref()
      .is_some_and(|dir| path.parent() == Some(dir))
  }
}

/// The modules directory that came with the server binary `exe`: `modules/`
/// beside it (the container image, an unpacked archive), or
/// `../lib/aperio/modules` (a package, whose binary is in `/usr/bin`).
///
/// Neither counts when any local user can write the binary's own directory:
/// a server started from `/tmp` would otherwise run whatever `modules/`
/// somebody else left there, which the checks on the library itself cannot
/// tell from the real one.
pub(crate) fn shipped_dir_for(exe: &Path) -> Option<PathBuf> {
  // A package manager may link the binary into its `bin`; what came with it
  // is beside the real file. Windows would answer with a `\\?\` path.
  let exe = if cfg!(unix) {
    std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf())
  } else {
    exe.to_path_buf()
  };
  let bin_dir = exe.parent()?;
  let mut candidates = vec![bin_dir.join("modules")];
  if let Some(prefix) = bin_dir.parent() {
    candidates.push(prefix.join("lib").join("aperio").join("modules"));
  }
  let dir = candidates.into_iter().find(|d| d.is_dir())?;
  if world_writable(bin_dir).unwrap_or(true) {
    warn!(
      "Ignoring the modules in {}: every user can write {}, so they may not be the ones this server came with",
      dir.display(),
      bin_dir.display()
    );
    return None;
  }
  Some(dir)
}

#[cfg(test)]
#[path = "dirs_tests.rs"]
mod tests;
