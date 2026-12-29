//! Reading an `aperio.yaml` somebody wrote by hand into the window.
//!
//! Nothing in it is dropped in silence: what the window has a field for
//! becomes that field, the rest of an entry is kept beside it, and what has no
//! place here at all is named, so that whoever imports a file knows what their
//! old client did and this one does not.

use super::{Account, Connection, OWN_KEYS, Offer, Protocol, Service, Source, Visitors};
use serde_json::{Map, Value, json};
use std::path::Path;

/// The keys at the top of a file that a folder can say for itself.
const FOR_FOLDERS: &[&str] = &["serve_spa", "serve_404"];

/// What a file has.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
  pub services: Vec<Service>,
  pub offers: Vec<Offer>,
  pub connections: Vec<Connection>,
  /// The keys that have no place in the window.
  pub left_out: Vec<String>,
}

/// Reads the text of a configuration that lies in `dir`.
///
/// `${VAR}` is kept as it is written: it is a value the person decided to keep
/// out of the file, and the client puts it in when it reads this one.
pub fn read(text: &str, dir: &Path) -> Result<Imported, String> {
  let doc = aperio_config::layers::parse_document(text)?;
  let defaults = match doc.get("defaults") {
    Some(serde_yaml::Value::Mapping(m)) => m.clone(),
    _ => Default::default(),
  };
  // What a client says once for all of its folders.
  let for_folders: serde_yaml::Mapping = FOR_FOLDERS
    .iter()
    .filter_map(|k| Some(((*k).into(), doc.get(*k)?.clone())))
    .collect();
  let mut imported = Imported::default();
  for (key, value) in doc {
    let Some(key) = key.as_str() else { continue };
    // The place for yaml anchors, and what they were used for is in the
    // entries by now.
    if key == "defaults" || FOR_FOLDERS.contains(&key) || key.starts_with("x-") {
      continue;
    }
    let entries = match (&value, key) {
      (serde_yaml::Value::Mapping(entries), "services" | "tunnels" | "binds") => entries.clone(),
      _ => {
        imported.left_out.push(key.to_string());
        continue;
      }
    };
    for (name, entry) in entries {
      let Some(name) = name.as_str().map(str::to_string) else {
        continue;
      };
      let entry = match (key, entry) {
        ("services", serde_yaml::Value::Mapping(own)) => {
          let mut laid = defaults.clone();
          if own.contains_key("serve") {
            laid.extend(for_folders.clone());
          }
          aperio_config::layers::merge(&mut laid, own);
          serde_yaml::Value::Mapping(laid)
        }
        (_, entry) => entry,
      };
      let entry = serde_json::to_value(entry).map_err(|e| format!("{key}.{name}: {e}"))?;
      let taken = match key {
        "services" => service(&name, entry, dir).map(|s| imported.services.push(s)),
        "tunnels" => offer(&name, entry).map(|o| imported.offers.push(o)),
        _ => connection(&name, entry).map(|c| imported.connections.push(c)),
      };
      if taken.is_none() {
        imported.left_out.push(format!("{key}.{name}"));
      }
    }
  }
  Ok(imported)
}

fn service(name: &str, entry: Value, dir: &Path) -> Option<Service> {
  let Value::Object(mut entry) = entry else {
    return None;
  };
  let own: Map<String, Value> = OWN_KEYS
    .iter()
    .filter_map(|k| entry.shift_remove(*k).map(|v| (k.to_string(), v)))
    .collect();
  let source = match (own.get("target"), own.get("serve")) {
    (Some(target), _) => target_of(target)?,
    (_, Some(Value::String(path))) => Source::Folder {
      path: dir.join(path).to_string_lossy().into_owned(),
    },
    // A raw TCP backend is no website.
    _ => return None,
  };
  if let Some(Value::String(page)) = entry.get_mut("serve_404") {
    // Written from where the file is, and read from where the folder is.
    *page = dir.join(&*page).to_string_lossy().into_owned();
  }
  let hostname = match own.get("hostname") {
    Some(Value::String(one)) => Some(one.clone()),
    Some(Value::Array(many)) => {
      let many: Vec<&str> = many.iter().filter_map(Value::as_str).collect();
      Some(many.join(", ")).filter(|h| !h.is_empty())
    }
    _ => None,
  };
  Some(Service {
    id: name.to_string(),
    title: title_of(&own, name),
    source,
    hostname,
    assigned: false,
    visitors: visitors_of(own.get("access").cloned().unwrap_or_default()),
    settings: entry,
    on: false,
  })
}

/// `3000`, `localhost:3000` and `http://localhost:3000` are one program.
fn target_of(target: &Value) -> Option<Source> {
  let text = match target {
    Value::String(text) => text.trim().to_string(),
    Value::Number(port) => port.to_string(),
    _ => return None,
  };
  let port = text
    .strip_prefix("http://")
    .unwrap_or(&text)
    .trim_end_matches('/');
  let port = port.strip_prefix("localhost:").unwrap_or(port);
  Some(match port.parse() {
    Ok(port) => Source::Port { port },
    Err(_) => Source::Address { url: text },
  })
}

fn title_of(entry: &Map<String, Value>, name: &str) -> String {
  let title = entry.get("custom_name").and_then(Value::as_str);
  title.unwrap_or(name).to_string()
}

/// The choice in the window that means the same, or the block as it is.
fn visitors_of(access: Value) -> Visitors {
  if access == json!("public") {
    return Visitors::Everyone;
  }
  if access == json!("aperio") || access == json!({ "method": "aperio" }) {
    return Visitors::Members;
  }
  let only_users = access.as_object().is_some_and(|a| a.len() == 2);
  let one = match &access["users"] {
    Value::String(one) => Some(one.as_str()),
    Value::Array(many) if many.len() == 1 => many[0].as_str(),
    _ => None,
  };
  if access["method"] == "basic"
    && only_users
    && let Some((user, password)) = one.and_then(|o| o.split_once(':'))
    && !user.contains(',')
    && !password.contains(',')
    && !user.contains("${")
    && !password.contains("${")
  {
    return Visitors::Password {
      user: user.to_string(),
      password: password.to_string(),
    };
  }
  Visitors::Custom { access }
}

fn offer(name: &str, entry: Value) -> Option<Offer> {
  let Value::Object(mut entry) = entry else {
    return None;
  };
  let title = title_of(&entry, name);
  let text = |v: Option<Value>| v.and_then(|v| v.as_str().map(str::to_string));
  entry.shift_remove("custom_name");
  Some(Offer {
    id: name.to_string(),
    title,
    target: text(entry.shift_remove("target"))?,
    protocol: match text(entry.shift_remove("protocol")).as_deref() {
      None | Some("tcp") => Protocol::Tcp,
      Some("udp") => Protocol::Udp,
      _ => Protocol::Both,
    },
    encrypted: entry.shift_remove("encrypt") == Some(Value::Bool(true)),
    secret: text(entry.shift_remove("psk")),
    public: None,
    settings: entry,
    on: false,
  })
}

fn connection(name: &str, entry: Value) -> Option<Connection> {
  let mut entry = match entry {
    Value::Object(entry) => entry,
    Value::Number(port) => [("port".to_string(), Value::Number(port))]
      .into_iter()
      .collect(),
    Value::Null => Map::new(),
    _ => return None,
  };
  let secret = entry.shift_remove("psk");
  Some(Connection {
    tunnel: name.to_string(),
    title: name.to_string(),
    port: entry
      .shift_remove("port")
      .and_then(|p| p.as_u64()?.try_into().ok()),
    encrypted: secret.is_some(),
    secret: secret.and_then(|s| s.as_str().map(str::to_string)),
    settings: entry,
    on: false,
  })
}

impl Account {
  /// Adds what was imported, switched off: the client it was written for may
  /// still be running, and two of them would share the visitors between them.
  /// Returns what is not taken because it is here already.
  pub fn add(&mut self, imported: Imported) -> Vec<String> {
    let mut here = Vec::new();
    for service in imported.services {
      match self.services.iter().any(|s| s.id == service.id) {
        true => here.push(format!("services.{}", service.id)),
        false => self.services.push(service),
      }
    }
    for offer in imported.offers {
      match self.offers.iter().any(|o| o.id == offer.id) {
        true => here.push(format!("tunnels.{}", offer.id)),
        false => self.offers.push(offer),
      }
    }
    for connection in imported.connections {
      match self
        .connections
        .iter()
        .any(|c| c.tunnel == connection.tunnel)
      {
        true => here.push(format!("binds.{}", connection.tunnel)),
        false => self.connections.push(connection),
      }
    }
    here
  }
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
