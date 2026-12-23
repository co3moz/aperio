//! What the client's events add up to: how each service is doing now.

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
  Connecting,
  /// Visitors reach it.
  Up,
  /// It does not work, and is tried again. `reason` is the client's word for
  /// it, which the window has a sentence for; `message` is the detail.
  Problem {
    reason: String,
    message: String,
  },
}

/// The status of every service the client runs, by id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
  pub services: BTreeMap<String, Status>,
  /// What the server last said about a service.
  pub notices: BTreeMap<String, String>,
}

/// Something in an event that is not about how a service is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Learned {
  /// The server gave this service's connection an address.
  Address { service: String, hostname: String },
}

impl Board {
  /// Where a client starts from. Not left for its first event to say: one
  /// that ends before it has cards to say so on.
  pub fn connecting(services: impl Iterator<Item = String>) -> Board {
    Board {
      services: services.map(|id| (id, Status::Connecting)).collect(),
      notices: BTreeMap::new(),
    }
  }

  /// Takes in one line of the client's output. Lines that are no event, and
  /// events this app does not know, change nothing.
  pub fn take(&mut self, line: &str) -> Option<Learned> {
    let event: Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| event[key].as_str().unwrap_or_default().to_string();
    let services = || -> Vec<String> {
      let list = event["services"].as_array();
      list
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().or_else(|| s["name"].as_str()))
        .map(str::to_string)
        .collect()
    };
    match event["event"].as_str()? {
      "configured" => {
        let named = services();
        self.services.retain(|id, _| named.contains(id));
        self.notices.retain(|id, _| named.contains(id));
        for id in named {
          self.services.entry(id).or_insert(Status::Connecting);
        }
      }
      // Another attempt does not end a problem; only coming up does. A card
      // that went back to "connecting" every few seconds could not be read.
      "connecting" => {
        for id in services() {
          self.services.entry(id).or_insert(Status::Connecting);
        }
      }
      "up" => {
        self.services.insert(text("service"), Status::Up);
      }
      "down" => {
        if let Some(status) = self.services.get_mut(&text("service")) {
          *status = Status::Connecting;
        }
      }
      "refused" => {
        for id in services() {
          let problem = Status::Problem {
            reason: text("reason"),
            message: text("message"),
          };
          self.services.insert(id, problem);
        }
      }
      "notice" => {
        if let Some(id) = event["service"].as_str() {
          self.notices.insert(id.to_string(), text("message"));
        }
      }
      "hostname_assigned" => {
        if let [service] = services().as_slice() {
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

  /// Marks every service as down for one reason.
  pub fn all_down(&mut self, reason: &str, message: &str) {
    for status in self.services.values_mut() {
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
