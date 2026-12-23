//! What the person set up in the window, and the `aperio.yaml` it means.
//!
//! The window keeps its own file because it knows things a configuration has
//! no place for: a service that is switched off, the name it was given. The
//! client is handed an ordinary `aperio.yaml` written from it, so everything
//! made here also runs from a terminal.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Settings {
  #[serde(default)]
  pub server: Option<Server>,
  #[serde(default)]
  pub services: Vec<Service>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Server {
  pub url: String,
  pub token: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Service {
  /// The key in `services:`, made from the title once and then kept: it is
  /// what the server files the service's statistics under. Empty on a service
  /// that has not been saved yet.
  #[serde(default)]
  pub id: String,
  pub title: String,
  pub source: Source,
  /// The public address. `None` until the server has given one.
  #[serde(default)]
  pub hostname: Option<String>,
  pub visitors: Visitors,
  pub on: bool,
}

/// What visitors get to see.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
  /// A program answering on this computer.
  Port { port: u16 },
  /// The files of a folder.
  Folder { path: String },
}

/// Who gets in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "who", rename_all = "snake_case")]
pub enum Visitors {
  /// People with an account on the Aperio server.
  Members,
  Password {
    user: String,
    password: String,
  },
  Everyone,
}

impl Settings {
  /// Reads the file, or starts empty without one. A file that makes no sense
  /// is moved aside rather than written over: it may hold somebody's token.
  pub fn read(path: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path) else {
      return Settings::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|_| {
      let _ = std::fs::rename(path, path.with_extension("broken.json"));
      Settings::default()
    })
  }

  pub fn write(&self, path: &Path) -> Result<(), String> {
    let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
    write_private(path, &text)
  }

  /// Adds `service`, or replaces the one with its id. Returns the id.
  pub fn save(&mut self, mut service: Service) -> Result<String, String> {
    service.title = service.title.trim().to_string();
    service.hostname = service
      .hostname
      .map(|h| host_of(&h))
      .filter(|h| !h.is_empty());
    check(&service)?;
    match self.services.iter_mut().find(|s| s.id == service.id) {
      Some(known) if !service.id.is_empty() => {
        let id = service.id.clone();
        *known = service;
        Ok(id)
      }
      _ => {
        service.id = self.free_id(&service.title);
        let id = service.id.clone();
        self.services.push(service);
        Ok(id)
      }
    }
  }

  fn free_id(&self, title: &str) -> String {
    // Room for the number below, inside what the client accepts.
    let base: String = aperio_config::slug(title)
      .chars()
      .take(aperio_config::MAX_NAME_LEN - 8)
      .collect();
    (1..)
      .map(|n| match n {
        1 => base.clone(),
        n => format!("{base}_{n}"),
      })
      .find(|id| self.services.iter().all(|s| s.id != *id))
      .unwrap_or(base)
  }

  /// The services that are switched on.
  pub fn running(&self) -> impl Iterator<Item = &Service> {
    self.services.iter().filter(|s| s.on)
  }

  /// The `aperio.yaml` for the services that are switched on, or `None` when
  /// there is nothing to run.
  pub fn client_yaml(&self) -> Option<String> {
    let server = self.server.as_ref()?;
    let services: serde_json::Map<String, Value> =
      self.running().map(|s| (s.id.clone(), entry(s))).collect();
    if services.is_empty() {
      return None;
    }
    let config = json!({
      "server": { "url": server.url, "token": server.token },
      "services": services,
    });
    let yaml = serde_yaml::to_string(&config).ok()?;
    Some(format!(
      "# Written by the Aperio desktop app, which writes it again on every change.\n{yaml}"
    ))
  }
}

fn entry(service: &Service) -> Value {
  let mut entry = json!({
    "custom_name": service.title,
    // One connection for each service. The server gives an address to a
    // connection rather than to a service, so two services on one, or two
    // connections of one service, would mix up which address is whose.
    "multiplex": false,
    "connections": 1,
    "access": match &service.visitors {
      Visitors::Members => json!({ "method": "aperio" }),
      Visitors::Password { user, password } => {
        json!({ "method": "basic", "users": [format!("{user}:{password}")] })
      }
      Visitors::Everyone => json!("public"),
    },
  });
  match &service.source {
    Source::Port { port } => entry["target"] = json!(format!("http://localhost:{port}")),
    Source::Folder { path } => entry["serve"] = json!(path),
  }
  if let Some(hostname) = &service.hostname {
    entry["hostname"] = json!(hostname);
  }
  entry
}

/// What the client would refuse the whole file over, so that one service
/// cannot take the others down with it. The words are keys the window
/// translates.
fn check(service: &Service) -> Result<(), String> {
  if service.title.is_empty() {
    return Err("title_missing".into());
  }
  match &service.source {
    Source::Port { port: 0 } => return Err("port_missing".into()),
    Source::Folder { path } if !Path::new(path).is_dir() => return Err("folder_missing".into()),
    _ => {}
  }
  if let Visitors::Password { user, password } = &service.visitors {
    if user.trim().is_empty() || password.is_empty() {
      return Err("password_missing".into());
    }
    // The first colon ends the user name, and `${...}` in a configuration
    // names an environment variable.
    if user.contains(':') || user.contains("${") || password.contains("${") {
      return Err("password_unusable".into());
    }
  }
  if let Some(hostname) = &service.hostname
    && (hostname.contains('*')
      || aperio_config::site_rules::normalize_hostname_bind(hostname).is_none())
  {
    return Err("address_unusable".into());
  }
  Ok(())
}

/// The hostname in what was pasted, which may be a whole address.
fn host_of(raw: &str) -> String {
  let raw = raw.trim();
  let rest = raw.split_once("://").map_or(raw, |(_, rest)| rest);
  let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
  let host = host.split_once(':').map_or(host, |(host, _)| host);
  host.trim_end_matches('.').to_ascii_lowercase()
}

/// The server's address out of what was pasted: a bare name, or a page of its
/// dashboard. Encrypted unless `http://` was written or it is this computer.
pub fn server_url(raw: &str) -> Result<String, String> {
  let raw = raw.trim();
  if raw.is_empty() {
    return Err("server_missing".into());
  }
  let with_scheme = if raw.contains("://") {
    raw.to_string()
  } else if raw.starts_with("localhost") || raw.starts_with("127.") {
    format!("http://{raw}")
  } else {
    format!("https://{raw}")
  };
  let url = tauri::Url::parse(&with_scheme).map_err(|_| "server_unusable".to_string())?;
  let scheme = match url.scheme() {
    "https" | "wss" => "https",
    "http" | "ws" => "http",
    _ => return Err("server_unusable".into()),
  };
  let host = url.host_str().ok_or("server_unusable")?;
  Ok(match url.port() {
    Some(port) => format!("{scheme}://{host}:{port}"),
    None => format!("{scheme}://{host}"),
  })
}

/// Writes a file only this user may read, through a sibling so that a crash
/// leaves the old one or the new one.
pub fn write_private(path: &Path, text: &str) -> Result<(), String> {
  let failed = |e: std::io::Error| format!("{}: {e}", path.display());
  if let Some(dir) = path.parent() {
    std::fs::create_dir_all(dir).map_err(failed)?;
  }
  let mut tmp = path.as_os_str().to_owned();
  tmp.push(".tmp");
  let tmp = PathBuf::from(tmp);
  write_owner_only(&tmp, text.as_bytes()).map_err(failed)?;
  std::fs::rename(&tmp, path).map_err(failed)
}

#[cfg(unix)]
fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  use std::io::Write;
  use std::os::unix::fs::OpenOptionsExt;
  let mut file = std::fs::OpenOptions::new()
    .write(true)
    .create(true)
    .truncate(true)
    .mode(0o600)
    .open(path)?;
  file.write_all(bytes)
}

/// On Windows a file in the user's profile is that user's by inheritance.
#[cfg(not(unix))]
fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  std::fs::write(path, bytes)
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
