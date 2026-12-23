//! The configurations the settings mean.
//!
//! Each is an ordinary `aperio.yaml`, so everything made in the window also
//! runs from a terminal. There are three, one for each thing the client is run
//! for, so that a change to one leaves the others alone.

use super::{Account, Connection, Offer, Protocol, Server, Service, Source, Visitors};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

/// One client's worth of work: its configuration, and what is in it by name.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
  pub server: Server,
  pub yaml: String,
  pub names: Vec<String>,
}

impl Account {
  /// For the client that shares websites, or `None` when there is nothing to
  /// share. One the client would not start with is left out, and shown as
  /// such, rather than taking the others with it.
  pub fn sharing(&self) -> Option<Plan> {
    let on = self.services.iter().filter(|s| s.on && s.check().is_ok());
    self.plan("services", on.map(|s| (s.id.clone(), service(s))))
  }

  /// For the client that lets other computers connect here.
  pub fn offering(&self) -> Option<Plan> {
    let on = self.offers.iter().filter(|o| o.on);
    self.plan("tunnels", on.map(|o| (o.id.clone(), offer(o))))
  }

  /// For the client that uses what others share.
  pub fn using(&self) -> Option<Plan> {
    let on = self.connections.iter().filter(|c| c.on);
    self.plan("binds", on.map(|c| (c.tunnel.clone(), connection(c))))
  }

  fn plan(&self, section: &str, entries: impl Iterator<Item = (String, Value)>) -> Option<Plan> {
    let entries: Map<String, Value> = entries.collect();
    if entries.is_empty() {
      return None;
    }
    let names = entries.keys().cloned().collect();
    let server = self.server.clone();
    let mut config = json!({
      "server": { "url": server.url, "token": server.token },
      section: entries,
    });
    if let Some(proxy) = &server.proxy {
      config["server"]["proxy"] = json!(proxy);
    }
    if let Some(name) = computer_name() {
      config["name"] = json!(name);
    }
    let yaml = to_yaml(&config).ok()?;
    let yaml = format!(
      "# Written by the Aperio desktop app, which writes it again on every change.\n{yaml}"
    );
    Some(Plan {
      server,
      yaml,
      names,
    })
  }
}

fn service(service: &Service) -> Value {
  let mut entry = json!({ "custom_name": service.title });
  if service.hostname.is_none() || service.assigned {
    // One connection for each service. The server gives an address to a
    // connection rather than to a service, so two services on one, or two
    // connections of one service, would mix up which address is whose.
    entry["multiplex"] = json!(false);
    entry["connections"] = json!(1);
  }
  add(&mut entry, &service.settings);
  // The client looks for it from the folder it was started in, which is not
  // one anybody would think of.
  if let Some(page) = service.not_found_page() {
    entry["serve_404"] = json!(page);
  }
  match &service.visitors {
    Visitors::Members => entry["access"] = json!({ "method": "aperio" }),
    Visitors::Password { user, password } => {
      entry["access"] = json!({ "method": "basic", "users": [format!("{user}:{password}")] });
    }
    Visitors::Everyone => entry["access"] = json!("public"),
    Visitors::Custom { access } if access.is_null() => {}
    Visitors::Custom { access } => entry["access"] = access.clone(),
  }
  match &service.source {
    Source::Port { port } => entry["target"] = json!(format!("http://localhost:{port}")),
    Source::Address { url } => entry["target"] = json!(url),
    Source::Folder { path } => entry["serve"] = json!(path),
  }
  if let Some(hostname) = &service.hostname {
    let hostnames: Vec<&str> = hostname.split(", ").collect();
    entry["hostname"] = match hostnames.as_slice() {
      [one] => json!(one),
      many => json!(many),
    };
  }
  entry
}

fn offer(offer: &Offer) -> Value {
  let mut entry = json!({ "custom_name": offer.title });
  add(&mut entry, &offer.settings);
  entry["target"] = json!(offer.target);
  if offer.protocol != Protocol::Tcp {
    entry["protocol"] = json!(offer.protocol);
  }
  if offer.encrypted {
    entry["encrypt"] = json!(true);
  }
  if let Some(secret) = &offer.secret {
    entry["psk"] = json!(secret);
  }
  entry
}

fn connection(connection: &Connection) -> Value {
  let mut entry = json!({});
  add(&mut entry, &connection.settings);
  if let Some(port) = connection.port {
    entry["port"] = json!(port);
  }
  if let Some(secret) = &connection.secret {
    entry["psk"] = json!(secret);
  }
  entry
}

fn add(entry: &mut Value, settings: &Map<String, Value>) {
  for (key, value) in settings {
    entry[key] = value.clone();
  }
}

pub fn to_yaml(value: &Value) -> Result<String, String> {
  serde_yaml::to_string(value).map_err(|e| e.to_string())
}

/// What this computer is called, in the letters a configuration takes: the
/// name other people read next to what it shares.
fn computer_name() -> Option<&'static str> {
  static NAME: OnceLock<Option<String>> = OnceLock::new();
  NAME
    .get_or_init(|| {
      let name = std::env::var("COMPUTERNAME").ok().or_else(|| {
        let said = std::process::Command::new("hostname").output().ok()?;
        String::from_utf8(said.stdout).ok()
      })?;
      // `Aylas-MacBook.local` is a MacBook to everybody.
      let name = name.trim().split('.').next().unwrap_or_default();
      (!name.is_empty()).then(|| aperio_config::slug(name).chars().take(40).collect())
    })
    .as_deref()
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
