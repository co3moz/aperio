//! `aperio-server module <action>`: offline and data-directory module
//! management (list, packs, enable, disable, on-demand, install, remove).

use std::path::{Path, PathBuf};

use aperio_config::modules::{
  META_PACKS, OFFICIAL_MODULES, find_module, resolve_with_dependencies,
};
use aperio_config::server_settings::ServerSettings;
use clap::Subcommand;
use sha2::{Digest, Sha256};

#[derive(Subcommand)]
pub(crate) enum ModuleAction {
  /// List all official and locally installed dynamic modules with their mode.
  List {
    /// Print JSON instead of a table.
    #[arg(long)]
    json: bool,
  },
  /// Show all built-in `@meta-packs` and the modules each expands to.
  Packs,
  /// Enable one or more module IDs or `@meta-packs` (resolving dependencies).
  Enable {
    /// Module IDs or `@pack` names (for example `inbox`, `waf`, `@hardened`).
    #[arg(required = true)]
    items: Vec<String>,
  },
  /// Disable one or more module IDs (including default-enabled modules).
  Disable {
    /// Module IDs to disable (for example `inspector`, `stats`).
    #[arg(required = true)]
    items: Vec<String>,
  },
  /// Approve one or more module IDs for client-triggered on-demand activation.
  OnDemand {
    /// Module IDs to add to the on-demand pool.
    #[arg(required = true)]
    items: Vec<String>,
  },
  /// Install a compiled dynamic `.dll`/`.so`/`.dylib` module into `<data_dir>/modules/`.
  Install {
    /// Path to a local `.dll`, `.so`, or `.dylib` file.
    source: String,
    /// Module ID (defaults to stripping `lib`/`aperio_mod_` from the filename).
    #[arg(long)]
    id: Option<String>,
    /// Expected lowercase hex SHA-256 checksum; refuses installation on mismatch.
    #[arg(long)]
    sha256: Option<String>,
  },
  /// Remove an installed dynamic module library and its `.sha256` sidecar.
  Remove {
    /// Module ID to remove.
    id: String,
  },
}

pub(crate) fn run(action: ModuleAction) -> i32 {
  let data_dir = crate::boot::data_dir();
  match action {
    ModuleAction::List { json } => list(&data_dir, json),
    ModuleAction::Packs => packs(),
    ModuleAction::Enable { items } => mutate_mode(&data_dir, &items, TargetMode::Enable),
    ModuleAction::Disable { items } => mutate_mode(&data_dir, &items, TargetMode::Disable),
    ModuleAction::OnDemand { items } => mutate_mode(&data_dir, &items, TargetMode::OnDemand),
    ModuleAction::Install { source, id, sha256 } => {
      install(&data_dir, &source, id.as_deref(), sha256.as_deref())
    }
    ModuleAction::Remove { id } => remove(&data_dir, &id),
  }
}

#[derive(Clone, Copy)]
pub(crate) enum TargetMode {
  Enable,
  Disable,
  OnDemand,
}

fn modules_dir_for(data_dir: &str, settings: &ServerSettings) -> PathBuf {
  settings
    .modules
    .dir
    .as_deref()
    .filter(|s| !s.trim().is_empty())
    .map(PathBuf::from)
    .unwrap_or_else(|| Path::new(data_dir).join("modules"))
}

fn load_settings(data_dir: &str) -> Result<ServerSettings, String> {
  let store = crate::store::settings::SettingsStore::load(data_dir);
  store.get().map(|s| s.unwrap_or_default())
}

fn list(data_dir: &str, as_json: bool) -> i32 {
  let settings = match load_settings(data_dir) {
    Ok(s) => s,
    Err(e) => {
      eprintln!("{e}");
      return 1;
    }
  };
  let boot_mods = crate::boot::boot_modules();
  let host = crate::modules::ModuleHost::new(&settings.modules, data_dir, &boot_mods);
  let inv = host.inventory();
  if as_json {
    println!(
      "{}",
      serde_json::to_string_pretty(&inv).unwrap_or_else(|_| "{}".to_string())
    );
    return 0;
  }
  println!("Modules directory: {}", inv.modules_dir);
  println!(
    "{:<20} {:<12} {:<16} {:<16} DESCRIPTION",
    "ID", "STATE", "TIER", "CATEGORY"
  );
  for m in &inv.modules {
    let state = serde_json::to_value(m.state)
      .ok()
      .and_then(|v| v.as_str().map(str::to_string))
      .unwrap_or_else(|| "unknown".to_string());
    println!(
      "{:<20} {:<12} {:<16} {:<16} {}",
      m.id, state, m.tier, m.category, m.description
    );
  }
  0
}

fn packs() -> i32 {
  println!("{:<18} {:<44} MODULES", "PACK", "DESCRIPTION");
  for p in META_PACKS {
    println!(
      "{:<18} {:<44} {}",
      p.name,
      p.description,
      if p.modules.is_empty() {
        "(base only, default modules disabled)".to_string()
      } else {
        p.modules.join(", ")
      }
    );
  }
  0
}

pub(crate) fn apply_mode_change(
  settings: &mut ServerSettings,
  items: &[String],
  mode: TargetMode,
) -> Result<Vec<String>, String> {
  let expanded: Vec<String> = match mode {
    TargetMode::Enable => resolve_with_dependencies(items)?,
    TargetMode::Disable | TargetMode::OnDemand => {
      let mut out = Vec::new();
      for raw in items {
        let id = raw.trim().to_ascii_lowercase();
        if !id.is_empty() && !out.contains(&id) {
          out.push(id);
        }
      }
      out
    }
  };
  for id in &expanded {
    settings.modules.enabled.retain(|x| x != id);
    settings.modules.on_demand.retain(|x| x != id);
    settings.modules.disabled.retain(|x| x != id);
    match mode {
      TargetMode::Enable => settings.modules.enabled.push(id.clone()),
      TargetMode::Disable => settings.modules.disabled.push(id.clone()),
      TargetMode::OnDemand => settings.modules.on_demand.push(id.clone()),
    }
  }
  // If the operator explicitly enabled `@minimal-prod`, also disable the 4
  // default-enabled modules so the server runs strictly minimal.
  if matches!(mode, TargetMode::Enable) && items.iter().any(|i| i.trim() == "@minimal-prod") {
    for entry in OFFICIAL_MODULES {
      if matches!(
        entry.tier,
        aperio_config::modules::ModuleTier::DefaultEnabled
      ) && !settings.modules.disabled.iter().any(|d| d == entry.id)
      {
        settings.modules.disabled.push(entry.id.to_string());
      }
    }
  }
  Ok(expanded)
}

fn mutate_mode(data_dir: &str, items: &[String], mode: TargetMode) -> i32 {
  let mut settings = match load_settings(data_dir) {
    Ok(s) => s,
    Err(e) => {
      eprintln!("{e}");
      return 1;
    }
  };
  let changed = match apply_mode_change(&mut settings, items, mode) {
    Ok(v) => v,
    Err(e) => {
      eprintln!("{e}");
      return 1;
    }
  };
  let mut store = crate::store::settings::SettingsStore::load(data_dir);
  if !store.put(&settings) {
    eprintln!("could not save module settings to the database");
    return 1;
  }
  let verb = match mode {
    TargetMode::Enable => "Enabled",
    TargetMode::Disable => "Disabled",
    TargetMode::OnDemand => "Approved for on-demand activation",
  };
  if changed.is_empty() {
    println!("{verb} (no module IDs changed).");
  } else {
    println!("{verb}: {}.", changed.join(", "));
  }
  0
}

pub(crate) fn infer_module_id_from_path(path: &Path) -> Result<String, String> {
  let raw_name = path
    .file_name()
    .and_then(|s| s.to_str())
    .ok_or_else(|| format!("cannot infer module ID from '{}'", path.display()))?;
  // Handle both POSIX `/` and Windows `\` separators regardless of host OS.
  let base = raw_name.rsplit(['/', '\\']).next().unwrap_or(raw_name);
  let stem = Path::new(base)
    .file_stem()
    .and_then(|s| s.to_str())
    .ok_or_else(|| format!("cannot infer module ID from '{}'", path.display()))?;
  let stripped = stem.strip_prefix("lib").unwrap_or(stem);
  let stripped = stripped
    .strip_prefix("aperio_mod_")
    .or_else(|| stripped.strip_prefix("aperio-mod-"))
    .unwrap_or(stripped);
  let id = stripped.replace('_', "-").to_ascii_lowercase();
  if id.is_empty() {
    return Err(format!("cannot infer module ID from '{}'", path.display()));
  }
  Ok(id)
}

pub(crate) fn install_local_library(
  modules_dir: &Path,
  source: &Path,
  explicit_id: Option<&str>,
  expected_sha256: Option<&str>,
) -> Result<(String, PathBuf, String), String> {
  if !source.is_file() {
    return Err(format!(
      "source library '{}' does not exist",
      source.display()
    ));
  }
  let ext = source
    .extension()
    .and_then(|e| e.to_str())
    .unwrap_or("")
    .to_ascii_lowercase();
  if !matches!(ext.as_str(), "dll" | "so" | "dylib") {
    return Err(format!(
      "unsupported library extension '.{ext}'; expected .dll, .so, or .dylib"
    ));
  }
  let bytes =
    std::fs::read(source).map_err(|e| format!("failed to read '{}': {e}", source.display()))?;
  let mut hasher = Sha256::new();
  hasher.update(&bytes);
  let actual_hex = format!("{:x}", hasher.finalize());

  if let Some(expected) = expected_sha256 {
    let want = expected.trim().to_ascii_lowercase();
    if actual_hex != want {
      return Err(format!(
        "SHA-256 mismatch for '{}': expected {want}, got {actual_hex}",
        source.display()
      ));
    }
  }

  let id = match explicit_id {
    Some(raw) => raw.trim().to_ascii_lowercase(),
    None => infer_module_id_from_path(source)?,
  };
  if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
    return Err(format!(
      "invalid module ID '{id}'; use lowercase ASCII letters, digits, and hyphens"
    ));
  }

  std::fs::create_dir_all(modules_dir).map_err(|e| {
    format!(
      "failed to create modules directory '{}': {e}",
      modules_dir.display()
    )
  })?;

  let stem = id.replace('-', "_");
  let dest_name = if ext == "dll" {
    format!("aperio_mod_{stem}.dll")
  } else {
    format!("libaperio_mod_{stem}.{ext}")
  };
  let dest_path = modules_dir.join(&dest_name);
  std::fs::write(&dest_path, &bytes)
    .map_err(|e| format!("failed to write '{}': {e}", dest_path.display()))?;

  let sidecar = PathBuf::from(format!("{}.sha256", dest_path.display()));
  std::fs::write(&sidecar, format!("{actual_hex}  {dest_name}\n")).map_err(|e| {
    format!(
      "failed to write checksum sidecar '{}': {e}",
      sidecar.display()
    )
  })?;

  Ok((id, dest_path, actual_hex))
}

fn install(
  data_dir: &str,
  source: &str,
  explicit_id: Option<&str>,
  expected_sha256: Option<&str>,
) -> i32 {
  let settings = match load_settings(data_dir) {
    Ok(s) => s,
    Err(e) => {
      eprintln!("{e}");
      return 1;
    }
  };
  let dir = modules_dir_for(data_dir, &settings);
  match install_local_library(&dir, Path::new(source), explicit_id, expected_sha256) {
    Ok((id, dest, sha)) => {
      let kind = if find_module(&id).is_some() {
        "official"
      } else {
        "third-party"
      };
      println!(
        "Installed {kind} module `{id}` to {} (sha256: {sha}). Enable it with `aperio-server module enable {id}`.",
        dest.display()
      );
      0
    }
    Err(e) => {
      eprintln!("{e}");
      1
    }
  }
}

fn remove(data_dir: &str, id: &str) -> i32 {
  let id = id.trim().to_ascii_lowercase();
  let mut settings = match load_settings(data_dir) {
    Ok(s) => s,
    Err(e) => {
      eprintln!("{e}");
      return 1;
    }
  };
  let dir = modules_dir_for(data_dir, &settings);
  let mut removed_files = 0usize;
  if let Some(lib_path) = crate::modules::loader::find_library_file(&dir, &id) {
    let sidecar = PathBuf::from(format!("{}.sha256", lib_path.display()));
    if std::fs::remove_file(&lib_path).is_ok() {
      removed_files += 1;
    }
    let _ = std::fs::remove_file(&sidecar);
  }
  settings.modules.enabled.retain(|x| x != &id);
  settings.modules.on_demand.retain(|x| x != &id);
  let mut store = crate::store::settings::SettingsStore::load(data_dir);
  if !store.put(&settings) {
    eprintln!("could not update module settings in the database");
    return 1;
  }
  if removed_files > 0 {
    println!("Removed dynamic library and settings entries for `{id}`.");
  } else {
    println!("Removed `{id}` from enabled/on-demand lists (no dynamic library file found).");
  }
  0
}

#[cfg(test)]
#[path = "modules_tests.rs"]
mod tests;
