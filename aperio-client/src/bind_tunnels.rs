//! `aperio-client bind`: local listeners for tunnels declared elsewhere.
//!
//! A normally unexposed service (a database, an internal admin port, an SSH
//! daemon) is declared as a tunnel by the client running next to it. Any
//! client permitted to bind it can turn it into a local listener: every
//! accepted connection is relayed through the server to the declaring client,
//! which dials its local target.
//!
//! Tunnels are addressed by **name** (`pg_main`, or `acme@pg_main` for one
//! organization's), never by a client id: the server-side connection id is a
//! fresh UUID per connection and the client suffixes its own id per service,
//! so neither is something a configuration file can name and keep naming
//! across a restart.
//!
//! What can be bound is discovered rather than assumed: the server lists the
//! tunnels the presented token may reach, so a name that cannot be bound is
//! reported at startup, next to the names that can, instead of failing later
//! as a dropped packet.
//!
//! [`listen`] opens the local ports. [`follow`] is the same command run by
//! another program (`--events`), which keeps at it instead of settling
//! everything at the start.

pub(crate) mod follow;
mod listen;

use std::time::Duration;
use tracing::{error, info, warn};

use crate::config::{ClientSettings, build_http_url};
use crate::events::{Event, Reason};

/// Seconds between discovery retries while nothing is bindable yet.
const DISCOVERY_RETRY_SECS: u64 = 15;

/// Range the derived local port is drawn from when the declared one cannot be
/// reused. Above the privileged range and below the ephemeral range most
/// systems allocate from, so a derived port collides with neither.
const DERIVED_PORT_BASE: u16 = 20000;
const DERIVED_PORT_SPAN: u16 = 10000;

/// One tunnel as the server reports it (`GET /aperio/tunnels`).
#[derive(serde::Deserialize, Clone, Debug)]
pub(crate) struct TunnelView {
  pub(crate) name: String,
  pub(crate) protocol: String,
  pub(crate) target: String,
  #[serde(default)]
  pub(crate) available: bool,
  #[serde(default)]
  pub(crate) encrypt: bool,
  #[serde(default)]
  pub(crate) idle_timeout: Option<u64>,
  /// What the declaring client calls it on screen, when it named one.
  #[serde(default)]
  pub(crate) custom_name: Option<String>,
  /// The client that declares it, by the name it goes by.
  #[serde(default)]
  pub(crate) client_name: Option<String>,
  /// Organization that owns it, by name; absent for the master organization
  /// and for a server too old to report it.
  #[serde(default)]
  pub(crate) org: Option<String>,
  /// The token this view was discovered with, so a binding uses the
  /// credential that could actually see it. Client-side only.
  #[serde(skip)]
  pub(crate) discovered_with: Option<String>,
}

impl TunnelView {
  /// The tunnel's name with its organization, which is what makes it the name
  /// of one tunnel: `acme@pg_main`, `master@pg_main`.
  pub(crate) fn address(&self) -> String {
    format!("{}@{}", self.org.as_deref().unwrap_or("master"), self.name)
  }

  fn event(&self) -> crate::events::Tunnel {
    crate::events::Tunnel {
      name: self.address(),
      custom_name: self.custom_name.clone(),
      client_name: self.client_name.clone(),
      protocol: self.protocol.clone(),
      target: self.target.clone(),
      encrypt: self.encrypt,
      available: self.available,
    }
  }
}

/// One resolved binding: a tunnel, where it will listen, and what it needs.
#[derive(Debug, Clone)]
struct Binding {
  /// `<org>@<name>`, which the server relays by. Always with the
  /// organization: a bare name is looked for in every organization the token
  /// reaches, so it would go to whichever of two tunnels came up first.
  name: String,
  /// `tcp`, `udp` or `tcp/udp`.
  protocol: String,
  /// What the declaring client dials.
  target: String,
  encrypt: bool,
  /// UDP only: seconds a relay may sit idle.
  idle_timeout: Option<u64>,
  /// Whether a client is there to serve it.
  available: bool,
  /// What this binding is called in logs.
  label: String,
  address: String,
  /// The local port that was written, if one was.
  port: Option<u16>,
  token: String,
  psk: Option<String>,
}

impl Binding {
  /// The local ports to try, in order: the one that was written, else the
  /// declared target's when that is usable, else one derived from the name so
  /// it is the same on every run.
  ///
  /// The declared port stays the default because binders in the field depend
  /// on it; only the cases that could not work (a privileged port, none to
  /// parse, one that is taken here) fall through to the derived one.
  fn ports(&self) -> Vec<u16> {
    if let Some(port) = self.port {
      return vec![port];
    }
    let declared = self
      .target
      .trim()
      .rsplit_once(':')
      .and_then(|(_, port)| port.parse::<u16>().ok())
      .filter(|p| *p >= 1024);
    let name = self.name.split_once('@').map_or("", |(_, name)| name);
    declared.into_iter().chain([derived_port(name)]).collect()
  }
}

/// Runs bind mode until the process is stopped. `names` are the tunnels
/// `aperio-client bind` was given; none binds what the `binds:` section
/// names, or everything visible when it has nothing to say.
pub(crate) async fn run_bind_tunnels(
  settings: &ClientSettings,
  server: &str,
  names: &[String],
) -> ! {
  crate::tcp::spawn_shutdown_watcher();

  let fallback_token = settings
    .token
    .clone()
    .map(|t| t.trim().to_string())
    .filter(|t| !t.is_empty());

  // Discovery is the startup check: it answers what exists, what a token may
  // bind, and whether a client is there to serve it, in one call. A binding
  // that cannot be resolved is reported now rather than accepting connections
  // that will never be relayed.
  //
  // Every configured credential is asked, because an entry may carry its own
  // `token:` and be the only one that can see its tunnel.
  let tokens = tokens_of(settings);
  if tokens.is_empty() {
    error!(
      "CRITICAL SECURITY ERROR: a token is required (--server-token, APERIO_SERVER_TOKEN, yaml: server.token, or a binds: entry's token)"
    );
    std::process::exit(1);
  }
  let http = http_client(settings);
  let visible = discover(&http, server, &tokens).await;

  let bindings = match plan(settings, names, &visible, &fallback_token) {
    Ok(bindings) => bindings,
    Err(e) => {
      error!("{}", e);
      std::process::exit(1);
    }
  };
  if bindings.is_empty() {
    error!("Nothing to bind. {}", visible_hint(&visible));
    std::process::exit(1);
  }

  // Held until the process ends: dropping one closes its port.
  let mut listening = Vec::new();
  for binding in bindings {
    if !binding.available {
      warn!(
        "{} is declared but no client can serve it right now; binding anyway, connections will fail until one is back",
        binding.label
      );
    }
    match listen::open(server, &binding).await {
      Ok(open) => listening.push(open),
      Err(e) => error!("{e}, not binding"),
    }
  }

  if listening.is_empty() {
    error!("No tunnel could be bound; exiting.");
    std::process::exit(1);
  }
  info!(
    "{} tunnel listener(s) active. Press Ctrl+C to stop.",
    listening.len()
  );
  // The shutdown watcher exits the process on SIGINT/SIGTERM.
  std::future::pending().await
}

/// Every token that was written: `server.token`, and those of the `binds:`
/// entries, each of which may be the only one that sees its tunnel.
fn tokens_of(settings: &ClientSettings) -> Vec<String> {
  let entries = settings.binds.values().map(|value| value.entry().token);
  let mut tokens: Vec<String> = Vec::new();
  for token in std::iter::once(settings.token.clone())
    .chain(entries)
    .flatten()
  {
    let token = token.trim().to_string();
    if !token.is_empty() && !tokens.contains(&token) {
      tokens.push(token);
    }
  }
  tokens
}

/// Names the tunnels this token can reach, for an error that tells the reader
/// what to write instead of only what failed.
fn visible_hint(visible: &[TunnelView]) -> String {
  if visible.is_empty() {
    return "This token can bind no tunnel on this server: nothing is declared, or the declaring clients are in another organization and the token lacks allow_bind.".to_string();
  }
  let names: Vec<&str> = visible.iter().map(|v| v.name.as_str()).collect();
  format!("This token can bind: {}.", names.join(", "))
}

/// Turns the configuration into concrete bindings, resolving every name
/// against what the server says is bindable.
fn plan(
  settings: &ClientSettings,
  names: &[String],
  visible: &[TunnelView],
  fallback_token: &Option<String>,
) -> Result<Vec<Binding>, String> {
  let entries = &settings.binds;
  let mut planned: Vec<Binding> = Vec::new();

  // Names on the command line select what to bind; a `binds:` entry of the
  // same name, when there is one, supplies the port and the rest.
  if !names.is_empty() {
    let mut failures: Vec<String> = Vec::new();
    for name in names {
      let entry = entries.get(name).map(|v| v.entry()).unwrap_or_default();
      match resolve_name(name, &entry, visible, fallback_token) {
        Ok(binding) => planned.push(binding),
        Err(e) => failures.push(e),
      }
    }
    if !failures.is_empty() {
      return Err(format!("{} {}", failures.join(" "), visible_hint(visible)));
    }
    return Ok(planned);
  }

  // No name: the `binds:` section drives it.
  if entries.is_empty() {
    // Nothing configured either, so bind what this token can reach. This is
    // the "I just want in" case, and it is only reasonable because the server
    // decides what is on the list.
    for view in visible {
      planned.push(binding_for_view(view, &Default::default(), fallback_token)?);
    }
    return Ok(planned);
  }

  let mut failures: Vec<String> = Vec::new();
  for (name, value) in entries {
    let entry = value.entry();
    match resolve_name(name, &entry, visible, fallback_token) {
      Ok(binding) => planned.push(binding),
      Err(e) => failures.push(e),
    }
  }
  // One unresolvable entry must not take down the bindings that did resolve:
  // this is a break-glass tool, and getting three of four tunnels up during
  // an incident beats getting none.
  for failure in &failures {
    error!("{} {}", failure, visible_hint(visible));
  }
  Ok(planned)
}

/// Resolves one tunnel name: `pg_main`, or `acme@pg_main` for one
/// organization's.
fn resolve_name(
  key: &str,
  entry: &aperio_config::BindEntry,
  visible: &[TunnelView],
  fallback_token: &Option<String>,
) -> Result<Binding, String> {
  let key = key.trim();
  // `<org>@<name>` addresses one organization's tunnel. A name is unique
  // inside an organization and nowhere else, so a binder that can see two of
  // them needs a way to say which; a bare name still works and matches the
  // one tunnel of that name it can see.
  if let Some((org, name)) = key.split_once('@') {
    let (org, name) = (org.trim(), name.trim());
    let found = visible.iter().find(|v| {
      v.name == name
        && match &v.org {
          Some(owner) => owner.eq_ignore_ascii_case(org),
          None => org.eq_ignore_ascii_case("master"),
        }
    });
    return match found {
      Some(view) => binding_for_view(view, entry, fallback_token),
      None => Err(format!(
        "`{key}` is not a tunnel this token may bind: no `{name}` in the organization `{org}`."
      )),
    };
  }
  let by_name: Vec<&TunnelView> = visible.iter().filter(|v| v.name == key).collect();
  // A bare name is an address only while it means one thing. A token that can
  // see two organizations sees `postgres` twice, and binding whichever came
  // back first would put the local port on someone else's database without
  // saying so.
  if by_name.len() > 1 {
    let options: Vec<String> = by_name.iter().map(|v| v.address()).collect();
    return Err(format!(
      "`{key}` names a tunnel in more than one organization; write one of {}.",
      options.join(", ")
    ));
  }
  match by_name.first() {
    Some(view) => binding_for_view(view, entry, fallback_token),
    None => Err(format!("`{key}` is not a tunnel this token may bind.")),
  }
}

/// Builds the binding for one discovered tunnel.
fn binding_for_view(
  view: &TunnelView,
  entry: &aperio_config::BindEntry,
  fallback_token: &Option<String>,
) -> Result<Binding, String> {
  let token = entry
    .token
    .clone()
    .or_else(|| view.discovered_with.clone())
    .or_else(|| fallback_token.clone())
    .map(|t| t.trim().to_string())
    .filter(|t| !t.is_empty())
    .ok_or_else(|| format!("tunnel `{}` has no token to bind with", view.name))?;
  let address = entry
    .address
    .clone()
    .map(|a| a.trim().to_string())
    .filter(|a| !a.is_empty())
    .unwrap_or_else(|| "127.0.0.1".to_string());
  Ok(Binding {
    name: view.address(),
    protocol: view.protocol.clone(),
    target: view.target.clone(),
    encrypt: view.encrypt,
    idle_timeout: view.idle_timeout,
    available: view.available,
    port: entry.port.filter(|p| *p > 0),
    label: match view.org {
      Some(_) => format!("tunnel {}", view.address()),
      None => format!("tunnel {}", view.name),
    },
    address,
    token,
    psk: entry.psk.clone(),
  })
}

/// A stable local port for a tunnel name (FNV-1a, folded into the range).
fn derived_port(name: &str) -> u16 {
  let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
  for byte in name.as_bytes() {
    hash ^= *byte as u64;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
  }
  DERIVED_PORT_BASE + (hash % DERIVED_PORT_SPAN as u64) as u16
}

/// Lists everything the configured credentials may bind, retrying while the
/// answer is empty: a binder may legitimately start before the clients it
/// binds, so nothing visible yet is a wait rather than a failure.
async fn discover(http: &reqwest::Client, server: &str, tokens: &[String]) -> Vec<TunnelView> {
  loop {
    let (seen, failure) = look(http, server, tokens).await;
    match failure {
      Some(NoList::Answered(404)) => {
        error!(
          "This server does not support tunnel discovery (404); it predates named tunnels. Upgrade it, or bind against the older server with an older client."
        );
        std::process::exit(1);
      }
      Some(why) => warn!("Tunnel discovery: {}", why.message()),
      None => {}
    }
    if !seen.is_empty() {
      info!("{} tunnel(s) bindable with this configuration", seen.len());
      return seen;
    }
    warn!(
      "No tunnel is bindable yet; retrying in {}s",
      DISCOVERY_RETRY_SECS
    );
    tokio::time::sleep(Duration::from_secs(DISCOVERY_RETRY_SECS)).await;
  }
}

/// Why a server did not list its tunnels.
#[derive(Debug, PartialEq)]
enum NoList {
  /// It answered this status instead.
  Answered(u16),
  /// It answered something else.
  Garbled(String),
  /// It did not answer.
  Unreachable(String),
}

impl NoList {
  fn reason(&self) -> Reason {
    match self {
      NoList::Answered(status) => Reason::of_status(*status),
      NoList::Garbled(_) => Reason::Answer,
      NoList::Unreachable(_) => Reason::Unreachable,
    }
  }

  fn message(&self) -> String {
    match self {
      NoList::Answered(401) => "the server rejected a configured token (401)".to_string(),
      NoList::Answered(status) => format!("the server answered HTTP {status}"),
      NoList::Garbled(why) => format!("the server's list cannot be read: {why}"),
      NoList::Unreachable(why) => format!("the server cannot be reached: {why}"),
    }
  }
}

/// What the server is asked with beside the tunnel, on the route the tunnel
/// itself takes.
pub(crate) fn http_client(settings: &ClientSettings) -> reqwest::Client {
  crate::ensure_crypto_provider();
  let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(10));
  if let Some(proxy) = &settings.egress_proxy {
    match crate::egress::as_reqwest(proxy) {
      Ok(proxy) => builder = builder.proxy(proxy),
      Err(e) => warn!("Asking the server: {e}"),
    }
  }
  builder.build().unwrap_or_default()
}

/// One look at what every token may bind, and the last thing that went wrong.
async fn look(
  http: &reqwest::Client,
  server: &str,
  tokens: &[String],
) -> (Vec<TunnelView>, Option<NoList>) {
  let url = match build_http_url(server, "/aperio/tunnels") {
    Ok(u) => u,
    Err(e) => return (Vec::new(), Some(NoList::Unreachable(e))),
  };
  let mut seen: Vec<TunnelView> = Vec::new();
  let mut failure = None;
  for token in tokens {
    match list_for(http, &url, token).await {
      Ok(views) => {
        for mut view in views {
          if !seen.iter().any(|v| v.address() == view.address()) {
            view.discovered_with = Some(token.clone());
            seen.push(view);
          }
        }
      }
      Err(why) => failure = Some(why),
    }
  }
  (seen, failure)
}

/// What one token may bind.
async fn list_for(
  http: &reqwest::Client,
  url: &str,
  token: &str,
) -> Result<Vec<TunnelView>, NoList> {
  let response = http
    .get(url)
    .bearer_auth(token)
    .send()
    .await
    .map_err(|e| NoList::Unreachable(e.to_string()))?;
  if !response.status().is_success() {
    return Err(NoList::Answered(response.status().as_u16()));
  }
  response
    .json()
    .await
    .map_err(|e| NoList::Garbled(e.to_string()))
}

/// `aperio-client bind --list`: prints what could be bound and returns
/// whether the server said so.
pub(crate) async fn list(settings: &ClientSettings, server: &str, events: bool) -> bool {
  let answer = listing(settings, server).await;
  let listed = answer.is_ok();
  match (answer, events) {
    (Ok(seen), true) => crate::events::emit(|| self::listed(&seen)),
    (Ok(seen), false) => print!("{}", table(&seen)),
    (Err((reason, message)), true) => {
      crate::events::emit(|| crate::events::refused(reason, message));
    }
    (Err((_, message)), false) => eprintln!("{message}"),
  }
  listed
}

/// What could be bound, or why the server did not tell.
pub(crate) async fn listing(
  settings: &ClientSettings,
  server: &str,
) -> Result<Vec<TunnelView>, (Reason, String)> {
  let tokens = tokens_of(settings);
  let (seen, failure) = look(&http_client(settings), server, &tokens).await;
  match failure {
    _ if tokens.is_empty() => Err((Reason::Token, "no token is configured".to_string())),
    Some(why) if seen.is_empty() => Err((why.reason(), why.message())),
    _ => Ok(seen),
  }
}

/// The list as an event.
pub(crate) fn listed(seen: &[TunnelView]) -> Event {
  Event::Tunnels {
    tunnels: seen.iter().map(TunnelView::event).collect(),
  }
}

/// The list as a person reads it: a tunnel a line, by the name to bind it
/// with.
fn table(views: &[TunnelView]) -> String {
  if views.is_empty() {
    return format!("{}\n", visible_hint(views));
  }
  let name = |v: &TunnelView| match v.org {
    Some(_) => v.address(),
    None => v.name.clone(),
  };
  let width = views.iter().map(|v| name(v).len()).max().unwrap_or(0);
  views
    .iter()
    .map(|v| {
      let mut about = vec![v.target.clone()];
      about.extend(v.custom_name.clone());
      about.extend(v.client_name.as_ref().map(|c| format!("from {c}")));
      about.extend((!v.available).then(|| "offline".to_string()));
      format!(
        "{:width$}  {:7}  {}\n",
        name(v),
        v.protocol,
        about.join(", ")
      )
    })
    .collect()
}

#[cfg(test)]
#[path = "bind_tunnels_tests.rs"]
mod tests;
