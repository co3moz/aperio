//! The server's settings document, stored in the shared database.
//!
//! One row. It holds the document in its minimal form, only what differs
//! from the defaults, so a default that improves in a later release reaches
//! every setting the operator never chose. `access` is the exception and is
//! always written, since a new default there changes who gets in. A database
//! with no row is a server that has never been configured, which is what
//! decides whether `APERIO_INIT_FILE` is applied.

use aperio_config::server_settings::ServerSettings;
use rusqlite::Connection;

/// The row id the document is kept under.
const ROW: &str = "server";

pub(crate) struct SettingsStore {
  conn: Connection,
}

impl SettingsStore {
  pub(crate) fn load(data_dir: &str) -> Self {
    let mut store = SettingsStore {
      conn: super::open_db(data_dir),
    };
    store.write_down_access();
    store
  }

  /// Fills in the `access` a document stored by 0.14.0 or older leaves out,
  /// once, with what it meant to the release that wrote it.
  ///
  /// Those releases left out a value equal to their default, and 0.14.0
  /// changed that default from `deny` to `aperio`. A server that 0.13 ran
  /// with `access: deny` therefore came up on 0.14.0 asking visitors for a
  /// login on routes it had kept unpublished, whether the operator had
  /// written `deny` or not.
  ///
  /// Which release it was shows in the `module_kv` table, which a server has
  /// created at every start since 0.14.0. Without it the document is still
  /// 0.13's. With it 0.14.0 has already served under `aperio`, so that stays:
  /// this release does not change what a running server does, it only says
  /// so. Here rather than at boot because the CLI opens the store too, and
  /// `module list` creates that table before any start.
  fn write_down_access(&mut self) {
    let Ok(raw) = self
      .conn
      .query_row("SELECT data FROM settings WHERE id = ?1", [ROW], |row| {
        row.get::<_, String>(0)
      })
    else {
      return;
    };
    // A document this build cannot read is `get`'s to report.
    let Ok(serde_json::Value::Object(mut document)) = serde_json::from_str(&raw) else {
      return;
    };
    if document.contains_key("access") {
      return;
    }
    let has_run_modules = self
      .conn
      .query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'module_kv'",
        [],
        |_| Ok(()),
      )
      .is_ok();
    let access = if has_run_modules { "aperio" } else { "deny" };
    document.insert("access".to_string(), access.into());
    let data = serde_json::Value::Object(document).to_string();
    if !super::replace_all(&mut self.conn, "settings", &[(ROW.to_string(), data)]) {
      return;
    }
    // Printed rather than logged: this runs before logging is up.
    if has_run_modules {
      eprintln!(
        "aperio-server: the stored settings did not say `access`, which has meant `aperio` (an Aperio login on routes nothing declares) since 0.14.0; it is written down as that now. If this server ran 0.13 with `access: deny`, that was lost in the upgrade: set `access` to `deny` again in Settings."
      );
    } else {
      eprintln!(
        "aperio-server: kept `access: deny`, the default of the release that stored these settings. Since 0.14.0 a new server defaults to `aperio`; change `access` in Settings to move to it."
      );
    }
  }

  /// The stored document, `Ok(None)` when none was ever written. An `Err`
  /// is a stored document this build cannot read, which names the key: a
  /// server must not start under settings it would half apply.
  pub(crate) fn get(&self) -> Result<Option<ServerSettings>, String> {
    let raw: Option<String> = self
      .conn
      .query_row("SELECT data FROM settings WHERE id = ?1", [ROW], |row| {
        row.get(0)
      })
      .map(Some)
      .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(other),
      })
      .map_err(|e| format!("cannot read the stored settings: {e}"))?;
    match raw {
      None => Ok(None),
      Some(raw) => serde_json::from_str::<ServerSettings>(&raw)
        .map(Some)
        .map_err(|e| format!("the stored settings do not read under this build: {e}")),
    }
  }

  /// Replaces the stored document. `false` when it could not be written,
  /// which the caller reports.
  pub(crate) fn put(&mut self, settings: &ServerSettings) -> bool {
    let data = settings.minimal().to_string();
    super::replace_all(&mut self.conn, "settings", &[(ROW.to_string(), data)])
  }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
