//! What the person set up in the window.
//!
//! The window keeps its own file because it knows things a configuration has
//! no place for: a service that is switched off, the name it was given.
//! [`plan`] is the configurations it means, and [`import`] reads one that was
//! written by hand.

pub mod import;
pub mod plan;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// Why something was not done: a word the window has a sentence for, or a
/// sentence of its own, and the detail when there is one.
pub type Refused = (String, String);

pub fn refused(reason: &str) -> Refused {
  (reason.to_string(), String::new())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Settings {
  /// The servers this computer is signed in to, all of them at once.
  #[serde(default)]
  pub accounts: Vec<Account>,
  /// Whether the system says when something stops working.
  #[serde(default = "yes")]
  pub notifications: bool,
  /// The language of the window, when somebody chose one: `None` is the
  /// system's. Which ones there are is for the page to know.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub language: Option<String>,
}

fn yes() -> bool {
  true
}

impl Default for Settings {
  fn default() -> Self {
    Settings {
      accounts: Vec::new(),
      notifications: true,
      language: None,
    }
  }
}

/// One server, and what goes over it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Account {
  /// Made from the server's address once and then kept: the folder its
  /// configurations are in is called this.
  pub id: String,
  pub server: Server,
  /// What this computer shares with visitors.
  #[serde(default)]
  pub services: Vec<Service>,
  /// What it shares with other computers on the server.
  #[serde(default)]
  pub offers: Vec<Offer>,
  /// What it uses of the things other computers share.
  #[serde(default)]
  pub connections: Vec<Connection>,
  /// The offers whose public port was opened and not closed again. They stay
  /// here until the server has said that the port is closed, however long the
  /// offer has been gone by then.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub open_ports: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Server {
  pub url: String,
  pub token: String,
  /// The proxy to reach it through, on a network with no other way out.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub proxy: Option<String>,
}

/// A website: an entry of `services:`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Service {
  /// The key in `services:`, made from the title once and then kept: it is
  /// what the server files the service's statistics under. Empty on a service
  /// that has not been saved yet.
  #[serde(default)]
  pub id: String,
  pub title: String,
  pub source: Source,
  /// The public address, or several with commas between them. `None` until the
  /// server has given one.
  #[serde(default)]
  pub hostname: Option<String>,
  /// Whether the address is one the server gave.
  #[serde(default)]
  pub assigned: bool,
  pub visitors: Visitors,
  /// The other keys of its entry, as a configuration writes them: `cache`,
  /// `limits`, `headers` and whatever else a service can say.
  #[serde(default, skip_serializing_if = "Map::is_empty")]
  pub settings: Map<String, Value>,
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
  /// Anything else the client can reach, such as another device in the house.
  Address { url: String },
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
  /// An `access:` this window has no words for, kept as it was imported.
  /// `null` leaves it to the server.
  Custom {
    access: Value,
  },
}

/// A connection other computers may use: an entry of `tunnels:`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Offer {
  /// The key in `tunnels:`. The whole organization shares these names, and two
  /// computers with one name would be taken for two ways to the same thing, so
  /// part of it is chance.
  #[serde(default)]
  pub id: String,
  pub title: String,
  /// `host:port`.
  pub target: String,
  pub protocol: Protocol,
  /// Encrypted between the two computers, so that the server cannot read it.
  #[serde(default)]
  pub encrypted: bool,
  #[serde(default)]
  pub secret: Option<String>,
  /// A port of the server that leads here, for people without Aperio.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub public: Option<Public>,
  /// The other keys of its entry.
  #[serde(default, skip_serializing_if = "Map::is_empty")]
  pub settings: Map<String, Value>,
  pub on: bool,
}

/// How an offer is reached from outside.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Public {
  /// `None` until the server has chosen one.
  #[serde(default)]
  pub port: Option<u16>,
  /// The name or address people connect to, when it is not the server's: a
  /// server behind a CDN has one that takes no such connections.
  #[serde(default)]
  pub host: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Protocol {
  #[serde(rename = "tcp")]
  Tcp,
  #[serde(rename = "udp")]
  Udp,
  #[serde(rename = "tcp/udp")]
  Both,
}

/// A tunnel another client declares, reached at a port of this computer: an
/// entry of `binds:`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Connection {
  /// `<org>@<name>`, the key in `binds:`. A tunnel is used once.
  pub tunnel: String,
  pub title: String,
  /// `None` until the client has found one that is free.
  #[serde(default)]
  pub port: Option<u16>,
  /// Whether the two clients encrypt it between them, which is when there may
  /// be a secret to it.
  #[serde(default)]
  pub encrypted: bool,
  #[serde(default)]
  pub secret: Option<String>,
  /// The other keys of its entry.
  #[serde(default, skip_serializing_if = "Map::is_empty")]
  pub settings: Map<String, Value>,
  pub on: bool,
}

/// The keys of a `services:` entry that the window has fields of its own for.
pub const OWN_KEYS: &[&str] = &[
  "target",
  "serve",
  "tcp_target",
  "hostname",
  "custom_name",
  "access",
];

impl Settings {
  /// Reads the file, or starts empty without one. A file that makes no sense
  /// is moved aside rather than written over: it may hold somebody's token.
  pub fn read(path: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path) else {
      return Settings::default();
    };
    let read = serde_json::from_str::<Value>(&text).and_then(|file| {
      // The first tries of this app had one server and no name for it.
      match file.get("accounts") {
        None if file.get("services").is_some() => one_server(file),
        _ => serde_json::from_value(file),
      }
    });
    read.unwrap_or_else(|_| {
      let _ = std::fs::rename(path, path.with_extension("broken.json"));
      Settings::default()
    })
  }

  pub fn account(&self, id: &str) -> Option<&Account> {
    self.accounts.iter().find(|a| a.id == id)
  }

  pub fn account_mut(&mut self, id: &str) -> Result<&mut Account, Refused> {
    let found = self.accounts.iter_mut().find(|a| a.id == id);
    // It was left in the meantime, from another place.
    found.ok_or_else(|| refused("server_missing"))
  }

  /// Signs in to `server`: anew, or with another token where it is known.
  /// Returns the account's id.
  pub fn sign_in(&mut self, server: Server) -> String {
    if let Some(known) = self
      .accounts
      .iter_mut()
      .find(|a| a.server.url == server.url)
    {
      known.server = server;
      return known.id.clone();
    }
    let host = server.url.split_once("://").map_or("", |(_, host)| host);
    let id = free_id(host, |id| self.accounts.iter().any(|a| a.id == id));
    self.accounts.push(Account::new(id.clone(), server));
    id
  }

  pub fn write(&self, path: &Path) -> Result<(), String> {
    let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
    write_private(path, &text)
  }
}

/// The file of a version that knew one server.
fn one_server(file: Value) -> serde_json::Result<Settings> {
  #[derive(Deserialize)]
  struct Old {
    server: Option<Server>,
    #[serde(default)]
    services: Vec<Service>,
    #[serde(default)]
    offers: Vec<Offer>,
    #[serde(default)]
    connections: Vec<Connection>,
  }
  let old: Old = serde_json::from_value(file)?;
  let mut settings = Settings::default();
  if let Some(server) = old.server {
    settings.sign_in(server);
    let account = &mut settings.accounts[0];
    account.services = old.services;
    account.offers = old.offers;
    account.connections = old.connections;
  }
  Ok(settings)
}

impl Account {
  pub fn new(id: String, server: Server) -> Account {
    Account {
      id,
      server,
      services: Vec::new(),
      offers: Vec::new(),
      connections: Vec::new(),
      open_ports: Vec::new(),
    }
  }

  /// Adds `service`, or replaces the one with its id. Returns the id.
  pub fn save_service(&mut self, mut service: Service) -> Result<String, Refused> {
    service.title = service.title.trim().to_string();
    service.hostname = service
      .hostname
      .map(|h| hosts_of(&h).join(", "))
      .filter(|h| !h.is_empty());
    if let Source::Address { url } = &mut service.source {
      *url = url.trim().to_string();
    }
    let known = self
      .services
      .iter()
      .position(|s| s.id == service.id && !s.id.is_empty());
    service.assigned = known.is_some_and(|at| {
      let known = &self.services[at];
      known.assigned && known.hostname == service.hostname
    });
    service.check()?;
    // Asked only now: a site is not taken down because this page is gone.
    if service.not_found_page().is_some_and(|p| !p.is_file()) {
      return Err(refused("page_missing"));
    }
    match known {
      Some(at) => self.services[at] = service.clone(),
      None => {
        service.id = free_id(&service.title, |id| {
          self.services.iter().any(|s| s.id == id)
        });
        self.services.push(service.clone());
      }
    }
    Ok(service.id)
  }

  /// Adds `offer`, or replaces the one with its id. Returns the id.
  pub fn save_offer(&mut self, mut offer: Offer) -> Result<String, Refused> {
    offer.title = offer.title.trim().to_string();
    offer.target = offer.target.trim().to_string();
    // The client takes a secret only on an encrypted connection, and encrypts
    // no datagrams.
    offer.encrypted &= offer.protocol == Protocol::Tcp;
    offer.secret = offer.secret.filter(|s| !s.is_empty() && offer.encrypted);
    if offer.title.is_empty() {
      return Err(refused("title_missing"));
    }
    check_target(&offer.target)?;
    check_secret(&offer.secret)?;
    if let Some(public) = &mut offer.public {
      if offer.encrypted {
        return Err(refused("expose_encrypted"));
      }
      public.port = public.port.filter(|p| *p > 0);
      public.host = public
        .host
        .take()
        .and_then(|h| hosts_of(&h).into_iter().next());
    }
    let twice =
      |o: &&Offer| o.id != offer.id && o.target == offer.target && o.protocol == offer.protocol;
    if let Some(other) = self.offers.iter().find(twice) {
      return Err(("offered_already".into(), other.title.clone()));
    }
    match self.offers.iter_mut().find(|o| o.id == offer.id) {
      Some(known) if !offer.id.is_empty() => *known = offer.clone(),
      _ => {
        let base: String = aperio_config::slug(&offer.title).chars().take(40).collect();
        offer.id = format!("{base}_{:04x}", chance() as u16);
        self.offers.push(offer.clone());
      }
    }
    Ok(offer.id)
  }

  /// Adds `connection`, or replaces the one to the same tunnel.
  pub fn save_connection(&mut self, mut connection: Connection) -> Result<(), Refused> {
    connection.title = connection.title.trim().to_string();
    connection.port = connection.port.filter(|p| *p > 0);
    connection.secret = connection.secret.filter(|s| !s.is_empty());
    if connection.title.is_empty() {
      return Err(refused("title_missing"));
    }
    if connection.tunnel.is_empty() {
      return Err(refused("tunnel_missing"));
    }
    check_secret(&connection.secret)?;
    let known = self
      .connections
      .iter_mut()
      .find(|c| c.tunnel == connection.tunnel);
    match known {
      Some(known) => *known = connection,
      None => self.connections.push(connection),
    }
    Ok(())
  }

  /// The offers that should have a public port now.
  pub fn public_offers(&self) -> impl Iterator<Item = (&Offer, &Public)> {
    let on = self.offers.iter().filter(|o| o.on);
    on.filter_map(|o| Some((o, o.public.as_ref()?)))
  }
}

impl Service {
  /// What the client would refuse the whole file over, in words the window
  /// has a sentence for. It is asked again before every start, because a
  /// folder can go while nobody is looking and would take every other service
  /// down with it.
  pub fn check(&self) -> Result<(), Refused> {
    if self.title.is_empty() {
      return Err(refused("title_missing"));
    }
    match &self.source {
      Source::Port { port: 0 } => return Err(refused("port_missing")),
      Source::Folder { path } if !Path::new(path).is_dir() => {
        return Err(refused("folder_missing"));
      }
      Source::Address { url } if url.is_empty() || url.contains(char::is_whitespace) => {
        return Err(refused("target_unusable"));
      }
      _ => {}
    }
    if let Visitors::Password { user, password } = &self.visitors {
      if user.trim().is_empty() || password.is_empty() {
        return Err(refused("password_missing"));
      }
      // The first colon ends the user name, and `${...}` in a configuration
      // names an environment variable.
      if user.contains(':') || user.contains("${") || password.contains("${") {
        return Err(refused("password_unusable"));
      }
    }
    let hostnames = self.hostname.iter().flat_map(|h| h.split(", "));
    for hostname in hostnames {
      let usable = match hostname.contains('*') {
        true => hostname == "*",
        false => aperio_config::site_rules::normalize_hostname_bind(hostname).is_some(),
      };
      if !usable {
        return Err(refused("address_unusable"));
      }
    }
    let twice: Vec<&str> = OWN_KEYS
      .iter()
      .filter(|k| self.settings.contains_key(**k))
      .copied()
      .collect();
    if !twice.is_empty() {
      return Err(("settings_twice".into(), twice.join(", ")));
    }
    Ok(())
  }
}

impl Service {
  /// Where the page for what is not found is: beside the files, unless it was
  /// written with its whole path.
  pub fn not_found_page(&self) -> Option<PathBuf> {
    let (Source::Folder { path }, Some(Value::String(page))) =
      (&self.source, self.settings.get("serve_404"))
    else {
      return None;
    };
    Some(Path::new(path).join(page))
  }
}

/// `host:port`, as the client dials it.
fn check_target(target: &str) -> Result<(), Refused> {
  let usable = target.rsplit_once(':').is_some_and(|(host, port)| {
    !host.is_empty()
      && !target.contains(char::is_whitespace)
      && !target.contains("://")
      && port.parse::<u16>().is_ok_and(|p| p > 0)
  });
  usable.then_some(()).ok_or_else(|| refused("port_missing"))
}

fn check_secret(secret: &Option<String>) -> Result<(), Refused> {
  match secret {
    Some(s) if s.contains("${") => Err(refused("secret_unusable")),
    _ => Ok(()),
  }
}

/// A key for something called `title` that is not `taken`.
fn free_id(title: &str, taken: impl Fn(&str) -> bool) -> String {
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
    .find(|id| !taken(id))
    .unwrap_or(base)
}

/// Some bits nobody else has. The standard library seeds its hash maps with
/// what the system calls random, which is all this needs.
fn chance() -> u64 {
  use std::hash::{BuildHasher, Hasher};
  std::hash::RandomState::new().build_hasher().finish()
}

/// The hostnames in what was pasted, which may be whole addresses.
fn hosts_of(raw: &str) -> Vec<String> {
  let mut hosts = Vec::new();
  for one in raw.split([',', '\n']).map(str::trim) {
    let rest = one.split_once("://").map_or(one, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if !host.is_empty() && !hosts.contains(&host) {
      hosts.push(host);
    }
  }
  hosts
}

/// The server's address out of what was pasted: a bare name, or a page of its
/// dashboard. Encrypted unless `http://` was written or it is this computer.
pub fn server_url(raw: &str) -> Result<String, Refused> {
  let raw = raw.trim();
  if raw.is_empty() {
    return Err(refused("server_missing"));
  }
  let with_scheme = if raw.contains("://") {
    raw.to_string()
  } else if raw.starts_with("localhost") || raw.starts_with("127.") {
    format!("http://{raw}")
  } else {
    format!("https://{raw}")
  };
  let url = tauri::Url::parse(&with_scheme).map_err(|_| refused("server_unusable"))?;
  let scheme = match url.scheme() {
    "https" | "wss" => "https",
    "http" | "ws" => "http",
    _ => return Err(refused("server_unusable")),
  };
  let host = url.host_str().ok_or_else(|| refused("server_unusable"))?;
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
pub mod tests;
