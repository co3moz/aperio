//! `aperio://connect?server=…&token=…`: the link with which the dashboard signs
//! this app in, without anybody typing a token.
//!
//! Any web page can have such a link, so following it does nothing but ask. The
//! page of this app is told which server it is for and not the token, which
//! waits here for the answer.

use crate::settings::{Refused, Server, refused, server_url};

/// The server a link signs in to.
pub fn sign_in_link(link: &tauri::Url) -> Result<Server, Refused> {
  let unusable = || refused("link_unusable");
  // `aperio:connect` has it as its path and `aperio://connect` as its host.
  let what = link.host_str().unwrap_or(link.path());
  if link.scheme() != "aperio" || what.trim_matches('/') != "connect" {
    return Err(unusable());
  }
  let value = |name: &str| {
    let found = link.query_pairs().find(|(key, _)| key == name);
    let value = found.map(|(_, value)| value.trim().to_string());
    value.filter(|v| !v.is_empty()).ok_or_else(unusable)
  };
  Ok(Server {
    url: server_url(&value("server")?).map_err(|_| unusable())?,
    token: value("token")?,
    proxy: None,
  })
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
