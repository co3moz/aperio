//! What the client's events add up to: how each service it runs, or each
//! connection it opened, is doing now.

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
  Connecting,
  /// Visitors reach the service, or programs here the connection.
  Up,
  /// It does not work, and is tried again. `reason` is the client's word for
  /// it, which the window has a sentence for; `message` is the detail.
  Problem {
    reason: String,
    message: String,
  },
}

/// The status of everything the client runs, by its name in the
/// configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
  /// Whether everything here is on one connection, which the client's events
  /// are then about. Else each of them names what it is about.
  one_connection: bool,
  pub items: BTreeMap<String, Status>,
  /// What the server last said about a service.
  pub notices: BTreeMap<String, String>,
}

/// Something in an event that is not about how a service is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Learned {
  /// The server gave this service's connection an address.
  Address { service: String, hostname: String },
  /// A connection is open at this port.
  Port { tunnel: String, port: u16 },
}

impl Board {
  /// Where a client starts from. Not left for its first event to say: one
  /// that ends before it has cards to say so on.
  pub fn connecting(names: Vec<String>) -> Board {
    let items = names.into_iter().map(|name| (name, Status::Connecting));
    Board {
      items: items.collect(),
      ..Board::default()
    }
  }

  pub fn of_one_connection(names: Vec<String>) -> Board {
    Board {
      one_connection: true,
      ..Board::connecting(names)
    }
  }

  /// A client on one connection was given other things to carry over it. The
  /// others learn what their client runs from its events.
  pub fn rename(&mut self, names: Vec<String>) {
    if self.one_connection {
      let now = self.items.values().next().cloned();
      let now = now.unwrap_or(Status::Connecting);
      self.items = names.into_iter().map(|name| (name, now.clone())).collect();
    }
  }

  /// Takes in one line of the client's output. Lines that are no event, and
  /// events this app does not know, change nothing.
  pub fn take(&mut self, line: &str) -> Option<Learned> {
    let event: Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| event[key].as_str().unwrap_or_default().to_string();
    let names = |key: &str| -> Vec<String> {
      let list = event[key].as_array();
      list
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().or_else(|| s["name"].as_str()))
        .map(str::to_string)
        .collect()
    };
    if self.one_connection {
      let now = match event["event"].as_str()? {
        "up" => Status::Up,
        "down" => Status::Connecting,
        "refused" => Status::Problem {
          reason: text("reason"),
          message: text("message"),
        },
        "config_rejected" => {
          self.reject(text("message"));
          return None;
        }
        _ => return None,
      };
      self
        .items
        .values_mut()
        .for_each(|status| *status = now.clone());
      return None;
    }
    match event["event"].as_str()? {
      "configured" => self.configured(names("services")),
      "binding" => self.configured(names("tunnels")),
      "config_rejected" => self.reject(text("message")),
      // Another attempt does not end a problem; only coming up does. A card
      // that went back to "connecting" every few seconds could not be read.
      "connecting" => {
        for id in names("services") {
          self.items.entry(id).or_insert(Status::Connecting);
        }
      }
      "up" => {
        self.items.insert(text("service"), Status::Up);
      }
      "bound" => {
        let tunnel = text("tunnel");
        self.items.insert(tunnel.clone(), Status::Up);
        let port = event["port"].as_u64().and_then(|p| p.try_into().ok())?;
        return Some(Learned::Port { tunnel, port });
      }
      "down" => {
        if let Some(status) = self.items.get_mut(&text("service")) {
          *status = Status::Connecting;
        }
      }
      "refused" => {
        for id in names("services") {
          let problem = Status::Problem {
            reason: text("reason"),
            message: text("message"),
          };
          self.items.insert(id, problem);
        }
      }
      "unbound" => {
        let problem = Status::Problem {
          reason: text("reason"),
          message: text("message"),
        };
        self.items.insert(text("tunnel"), problem);
      }
      "notice" => {
        if let Some(id) = event["service"].as_str() {
          self.notices.insert(id.to_string(), text("message"));
        }
      }
      "hostname_assigned" => {
        if let [service] = names("services").as_slice() {
          return Some(Learned::Address {
            service: service.clone(),
            hostname: text("hostname"),
          });
        }
      }
      _ => {}
    }
    None
  }

  fn configured(&mut self, named: Vec<String>) {
    self.items.retain(|name, _| named.contains(name));
    self.notices.retain(|name, _| named.contains(name));
    for name in named {
      self.items.entry(name).or_insert(Status::Connecting);
    }
  }

  /// The client does not take its configuration. One that was asked to read a
  /// changed one goes on with the previous one, and what it carries is still
  /// up; the changes were tried before they got this far.
  fn reject(&mut self, message: String) {
    if !self.items.values().any(|s| *s == Status::Up) {
      self.all_down("settings_unusable", &message);
    }
  }

  pub fn is_rejected(&self) -> bool {
    self
      .items
      .values()
      .any(|s| matches!(s, Status::Problem { reason, .. } if reason == "settings_unusable"))
  }

  /// Marks everything as down for one reason.
  pub fn all_down(&mut self, reason: &str, message: &str) {
    for status in self.items.values_mut() {
      *status = Status::Problem {
        reason: reason.to_string(),
        message: message.to_string(),
      };
    }
  }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
