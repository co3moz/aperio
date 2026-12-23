//! `aperio-client check`: configuration & connectivity diagnostics.

use std::time::Duration;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};

use crate::config::{ClientSettings, build_http_url, build_ws_url, normalize_target};
use crate::events::{Event, Reason};

/// `aperio-client check`: diagnoses configuration and connectivity, config
/// resolution (with the layer each value came from), server reachability and
/// version skew, token validity, local targets and the health endpoint.
/// Exits 0 when everything passes, 1 otherwise.
pub(crate) async fn run_check(settings: &ClientSettings, config: Option<&str>) -> ! {
  println!(
    "aperio-client {}, configuration & connectivity check\n",
    env!("CARGO_PKG_VERSION")
  );

  let mut failures = 0u32;
  let pass = |label: &str, detail: String| println!("  ok    {label}: {detail}");
  // Not a failure, the client starts and serves, but the file says something
  // it will not do, which is exactly what this command exists to surface.
  let warn = |label: &str, detail: String| println!("  warn  {label}: {detail}");
  let fail = |label: &str, detail: String, failures: &mut u32| {
    *failures += 1;
    println!("  FAIL  {label}: {detail}");
  };

  // Both probes below have to take the route the running client takes, or
  // this command diagnoses a connection nobody makes. The WebSocket handshake
  // goes through `dial`, so it needs the process-wide setting applied here as
  // startup would; the health request is an ordinary HTTP call and carries
  // the proxy itself.
  crate::dial::set_egress_proxy(settings.egress_proxy.clone());
  crate::ensure_crypto_provider();
  let mut http_builder = reqwest::Client::builder().timeout(Duration::from_secs(5));
  if let Some(ref proxy) = settings.egress_proxy {
    match crate::egress::as_reqwest(proxy) {
      Ok(configured) => http_builder = http_builder.proxy(configured),
      Err(e) => println!("  warn  egress proxy: {e}"),
    }
  }
  let http = http_builder.build().unwrap_or_default();

  // --- 1. Configuration resolution ---------------------------------------
  let server = settings.server.clone();
  let token = settings.token.clone().filter(|t| !t.trim().is_empty());
  let from = |path: &str| {
    settings
      .sources
      .get(path)
      .map(|layer| format!(" (from {})", layer.label()))
      .unwrap_or_default()
  };

  match &server {
    Some(s) => pass("server url", format!("{}{}", s, from("server.url"))),
    None => fail(
      "server url",
      "missing (--server-url / APERIO_SERVER_URL / yaml: server.url)".to_string(),
      &mut failures,
    ),
  }
  match &token {
    Some(_) => pass("token", format!("configured{}", from("server.token"))),
    None => fail(
      "token",
      "missing (--server-token / APERIO_SERVER_TOKEN / yaml: server.token)".to_string(),
      &mut failures,
    ),
  }
  // Named when set, because the two probes below then say something about a
  // route the reader cannot otherwise see, and a "server unreachable" whose
  // real subject is the proxy is the least useful answer this command gives.
  // Host and port only: the value may carry a credential.
  if let Some(ref proxy) = settings.egress_proxy {
    pass(
      "egress proxy",
      format!(
        "dialing through {}{}",
        proxy.redacted(),
        if proxy.has_credentials() {
          " with a credential"
        } else {
          ""
        }
      ),
    );
  }
  // Every visitor gate is checked here rather than at the moment a visitor
  // fails to get in: a method that does not exist, or a credential missing
  // half of itself, presents hours later as "the password does not work".
  let label_of = |service: &crate::config::Service| match &service.name {
    Some(name) => format!("service '{name}'"),
    None => "the service".to_string(),
  };
  for service in &settings.services {
    let Some(access) = service.entry.policy.access.as_ref() else {
      continue;
    };
    let auth = access.auth_setting();
    let label = format!("access for {}", label_of(service));
    match aperio_config::validate_auth_setting(&auth) {
      Ok(()) => {
        let methods: Vec<String> = auth
          .methods()
          .iter()
          .map(|m| m.method.trim().to_ascii_lowercase())
          .collect();
        pass(&label, format!("method(s): {}", methods.join(", ")))
      }
      Err(why) => fail(&label, why, &mut failures),
    }
  }

  // What this client runs, mirroring `build_specs`.
  let carries_messages = !settings.subscribe.is_empty()
    || settings.messages_listen.is_some()
    || settings.messages_mqtt_listen.is_some();
  match settings.services.as_slice() {
    [one] if settings.single => {
      let entry = &one.entry;
      let what = match (&entry.target, &entry.serve, &entry.tcp_target) {
        (Some(t), _, _) => format!("{}{}", normalize_target(t), from("service.target")),
        (_, Some(dir), _) => format!(
          "static directory '{dir}' (serve mode){}",
          from("service.serve")
        ),
        (_, _, Some(t)) => format!("raw TCP {t}{}", from("service.tcp_target")),
        _ => "none".to_string(),
      };
      pass("target", what)
    }
    [] if !settings.tunnels.is_empty() => pass(
      "target",
      format!("none, {} tunnel(s) declared", settings.tunnels.len()),
    ),
    // A binder exposes nothing: it exists to open local listeners onto tunnels
    // someone else declared.
    [] if !settings.binds.is_empty() => pass(
      "target",
      format!("none, binds {} tunnel(s)", settings.binds.len()),
    ),
    // A client that only sends and receives messages exposes nothing either,
    // and is as complete a configuration as a binder.
    [] if carries_messages => pass(
      "target",
      format!(
        "none, messaging only, {} subscription(s)",
        settings.subscribe.len()
      ),
    ),
    [] => fail(
      "target",
      "missing (an argument, APERIO_TARGET, or yaml: services:, tunnels:, binds: or subscribe:)"
        .to_string(),
      &mut failures,
    ),
    services => pass(
      "target",
      format!("{} service(s) configured", services.len()),
    ),
  }

  // Literal credentials in the file. A warning rather than a failure: it is
  // a working configuration, and where the file is a private, unreadable
  // deploy artifact it may even be the deliberate one. But a secret typed
  // into a file is a secret that ends up in a repository, a backup and a
  // support ticket, and the alternative costs one `${VAR}`.
  for (path, findings) in literal_secrets_in_config_files(config) {
    for finding in findings {
      warn(
        "secrets",
        format!(
          "{path}: `{finding}` holds a literal value; write `${{{}}}` and keep the secret in the environment",
          finding.to_ascii_uppercase()
        ),
      );
    }
  }

  // --- 2. Server health + version skew -----------------------------------
  if let Some(server) = &server {
    match build_http_url(server, "/aperio/health") {
      Err(e) => fail("server health", e, &mut failures),
      // The version, protocol and client count are answered to a credential,
      // so the token goes along when there is one; without it the server
      // still says whether it is up.
      Ok(health_url) => match token
        .iter()
        .fold(http.get(&health_url), |req, t| req.bearer_auth(t))
        .send()
        .await
      {
        Err(e) => fail(
          "server health",
          format!("{health_url} unreachable: {e}"),
          &mut failures,
        ),
        Ok(resp) if !resp.status().is_success() => fail(
          "server health",
          format!("{} returned HTTP {}", health_url, resp.status()),
          &mut failures,
        ),
        Ok(resp) => {
          let body: serde_json::Value = resp.json().await.unwrap_or_default();
          let version = body
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
          pass(
            "server health",
            health_summary(
              body.get("version").and_then(|v| v.as_str()),
              body.get("connected_clients").and_then(|v| v.as_u64()),
            ),
          );
          match body.get("version").and_then(|v| v.as_str()) {
            None if token.is_none() => pass(
              "release",
              "not reported to a check without a token (the server keeps its version for \
               credentialed callers); configure the token to compare"
                .to_string(),
            ),
            // A server that knows the token tells it. One from before it did
            // is caught by the handshake below, which names both releases.
            None => warn(
              "release",
              "not reported, which is what a server answers a token it does not know".to_string(),
            ),
            announced => match aperio_config::pairing::check(
              env!("CARGO_PKG_VERSION"),
              aperio_config::pairing::Side::Client,
              announced,
            ) {
              None => pass(
                "release",
                format!(
                  "server v{version} and client v{} share a minor release",
                  env!("CARGO_PKG_VERSION")
                ),
              ),
              Some(refused) => fail("release", refused.message(), &mut failures),
            },
          }
        }
      },
    }
  }

  // --- 3. Token validity (WebSocket handshake) ----------------------------
  if let (Some(server), Some(token)) = (&server, &token) {
    match build_ws_url(server) {
      Err(e) => fail("token check", e, &mut failures),
      Ok(ws_url) => match handshake(&ws_url, token, &settings.requires) {
        None => fail(
          "token check",
          "could not build handshake request".to_string(),
          &mut failures,
        ),
        Some(req) => {
          let started = std::time::Instant::now();
          match tokio::time::timeout(Duration::from_secs(5), crate::dial::connect_ws(req, None))
            .await
          {
            Ok(Ok((mut ws, response))) => {
              let rtt = started.elapsed();
              let _ = ws.close(None).await;
              if let Some(refused) = crate::dial::unpaired_server(&response) {
                fail("token check", refused, &mut failures);
              } else {
                pass(
                  "token check",
                  format!(
                    "accepted by the server (WS handshake {} ms)",
                    rtt.as_millis()
                  ),
                );
                if let Some(mods) = response
                  .headers()
                  .get(aperio_config::MODULES_HEADER)
                  .and_then(|v| v.to_str().ok())
                {
                  let display = if mods.trim().is_empty() {
                    "(base only)".to_string()
                  } else {
                    mods.to_string()
                  };
                  pass("server modules", display);
                }
              }
            }
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp)))
              if resp.status().as_u16() == 424 =>
            {
              let detail = resp
                .body()
                .as_ref()
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::trim)
                .unwrap_or("a required server module is not active")
                .to_string();
              fail("required modules", detail, &mut failures)
            }
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp)))
              if resp.status().as_u16() == 426 =>
            {
              let detail = resp
                .body()
                .as_ref()
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::trim)
                .unwrap_or("this client and this server do not share a minor release")
                .to_string();
              fail("token check", detail, &mut failures)
            }
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) => fail(
              "token check",
              format!(
                "server rejected the handshake with HTTP {} (invalid or expired token?)",
                resp.status()
              ),
              &mut failures,
            ),
            Ok(Err(e)) => fail(
              "token check",
              format!("handshake failed: {e}"),
              &mut failures,
            ),
            Err(_) => fail(
              "token check",
              "handshake timed out".to_string(),
              &mut failures,
            ),
          }
        }
      },
    }
  }

  // --- 4. Local targets (and their health endpoints) ----------------------
  // A `serve:` directory is the backend itself, so its check is a directory
  // check rather than an HTTP probe.
  let check_serve_dir = |label: &str, dir: &str, failures: &mut u32| {
    if std::path::Path::new(dir).is_dir() {
      pass(label, format!("serve directory '{}' exists", dir));
    } else {
      fail(
        label,
        format!("serve directory '{}' is missing or not a directory", dir),
        failures,
      );
    }
  };
  // Names are identifiers, and the check is where a file learns that before
  // a deploy does. Both lists, since a tunnel name is addressed from another
  // machine entirely.
  for service in &settings.services {
    if let Some(name) = service.name.as_deref()
      && let Err(why) = aperio_config::validate_name("service", name)
    {
      fail(&format!("services.{name}"), why, &mut failures);
    }
  }
  for decl in &settings.tunnels {
    if let Some(name) = decl.name.as_deref()
      && let Err(why) = aperio_config::validate_tunnel_name(name)
    {
      fail("tunnels", why, &mut failures);
    }
  }
  let mut probes: Vec<(String, String, Option<String>)> = Vec::new();
  for service in &settings.services {
    let entry = &service.entry;
    let label = if settings.single {
      "target".to_string()
    } else {
      label_of(service)
    };
    let health = entry
      .policy
      .health
      .as_ref()
      .and_then(|h| h.endpoint.clone());
    if let Some(t) = &entry.target {
      probes.push((label, normalize_target(t), health));
    } else if let Some(dir) = &entry.serve {
      check_serve_dir(&label, dir, &mut failures);
    }
  }
  for (label, target, health) in &probes {
    // h2c/h2 schemes are aperio vocabulary; probe over plain HTTP(S).
    let target = &target
      .replacen("h2c://", "http://", 1)
      .replacen("h2://", "https://", 1);
    match http.get(target).send().await {
      Ok(resp) => pass(label, format!("reachable (HTTP {})", resp.status())),
      Err(e) => fail(label, format!("{target} unreachable: {e}"), &mut failures),
    }
    if let Some(health_path) = health {
      let url = if health_path.starts_with("http://") || health_path.starts_with("https://") {
        health_path.clone()
      } else {
        format!(
          "{}/{}",
          target.trim_end_matches('/'),
          health_path.trim_start_matches('/')
        )
      };
      let health_label = format!("{label} health");
      match http.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => {
          pass(&health_label, format!("{url} → HTTP {}", resp.status()))
        }
        Ok(resp) => fail(
          &health_label,
          format!("{url} → HTTP {}", resp.status()),
          &mut failures,
        ),
        Err(e) => fail(
          &health_label,
          format!("{url} unreachable: {e}"),
          &mut failures,
        ),
      }
    }
  }

  // --- 5. TCP targets (tcp_target + declared tunnels) ---------------------
  // These are raw TCP services, so reachability is probed with a plain
  // connect instead of an HTTP request.
  let mut tcp_probes: Vec<(String, String)> = Vec::new();
  for service in &settings.services {
    if let Some(t) = &service.entry.tcp_target {
      tcp_probes.push((format!("tcp target of {}", label_of(service)), t.clone()));
    }
  }
  for decl in &settings.tunnels {
    tcp_probes.push((format!("tunnel '{}'", decl.target), decl.target.clone()));
  }
  for (label, addr) in &tcp_probes {
    match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await {
      Ok(Ok(_)) => pass(label, format!("{addr} accepts TCP connections")),
      Ok(Err(e)) => fail(label, format!("{addr} unreachable: {e}"), &mut failures),
      Err(_) => fail(label, format!("{addr} connect timed out"), &mut failures),
    }
  }

  println!();
  if failures == 0 {
    println!("All checks passed.");
    std::process::exit(0);
  }
  println!("{failures} check(s) failed.");
  std::process::exit(1);
}

/// The upgrade request a tunnel connection is opened with.
fn handshake(
  ws_url: &str,
  token: &str,
  requires: &[String],
) -> Option<tokio_tungstenite::tungstenite::handshake::client::Request> {
  let mut req = ws_url.into_client_request().ok()?;
  let bearer = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
  req.headers_mut().insert("Authorization", bearer);
  if !requires.is_empty()
    && let Ok(reqs) = HeaderValue::from_str(&requires.join(","))
  {
    req
      .headers_mut()
      .insert(aperio_config::REQUIRE_MODULES_HEADER, reqs);
  }
  Some(req)
}

/// `aperio-client --events check`: whether this server takes this token, as
/// the one event a program asking for it reads. Only the connection: such a
/// program asks before there is a service to look at.
pub(crate) async fn check_connection(settings: &ClientSettings) -> Event {
  crate::dial::set_egress_proxy(settings.egress_proxy.clone());
  crate::ensure_crypto_provider();
  let refused = |reason: Reason, message: String| Event::Refused {
    services: Vec::new(),
    reason,
    message,
    server_version: None,
  };
  let server = settings.server.as_deref().unwrap_or_default();
  let token = settings.token.as_deref().unwrap_or_default().trim();
  if token.is_empty() {
    return refused(Reason::Token, "no token is configured".to_string());
  }
  let ws_url = match build_ws_url(server) {
    Ok(url) => url,
    Err(e) => return refused(Reason::Unreachable, e),
  };
  let Some(req) = handshake(&ws_url, token, &settings.requires) else {
    return refused(
      Reason::Token,
      "the token cannot be sent in a header".to_string(),
    );
  };
  let answer =
    tokio::time::timeout(Duration::from_secs(10), crate::dial::connect_ws(req, None)).await;
  match answer {
    Err(_) => refused(
      Reason::Unreachable,
      "no answer within ten seconds".to_string(),
    ),
    Ok(Ok((mut ws, response))) => {
      let _ = ws.close(None).await;
      let server_version = release_of(response.headers());
      match crate::dial::unpaired_server(&response) {
        Some(message) => Event::Refused {
          services: Vec::new(),
          reason: Reason::Release,
          message,
          server_version,
        },
        None => Event::Accepted { server_version },
      }
    }
    Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) => {
      let said = resp
        .body()
        .as_ref()
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
      let code = resp.status().as_u16();
      Event::Refused {
        services: Vec::new(),
        reason: Reason::of_status(code),
        message: said.unwrap_or_else(|| format!("HTTP {code}")),
        server_version: release_of(resp.headers()),
      }
    }
    Ok(Err(e)) => refused(Reason::Unreachable, e.to_string()),
  }
}

/// The release a server announces on its answer to a handshake.
fn release_of(headers: &tokio_tungstenite::tungstenite::http::HeaderMap) -> Option<String> {
  let value = headers.get(aperio_config::pairing::RELEASE_HEADER)?;
  value.to_str().ok().map(str::to_string)
}

/// `check --config-only`: whether a client would start with this
/// configuration, asked of the code that starts one. `Err` is the reason.
///
/// The server and the token may be missing. Who checks a file before it is
/// deployed often has neither.
pub(crate) async fn check_config(
  settings: &mut ClientSettings,
) -> Result<Vec<crate::service::ServiceSpec>, String> {
  settings
    .server
    .get_or_insert_with(|| "http://localhost".to_string());
  settings.token.get_or_insert_with(|| "none".to_string());
  crate::apply_serve_mode(settings, &mut Default::default()).await?;
  let only_binds = settings.services.is_empty() && settings.tunnels.is_empty();
  if only_binds && !settings.binds.is_empty() {
    return Ok(Vec::new());
  }
  crate::build_specs(settings, "check")
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;

/// Keys whose value is a credential.
///
/// Named rather than guessed at from the value: a heuristic over values would
/// flag every long random-looking string, and a config file is full of those.
const SECRET_KEYS: &[&str] = &[
  "token",
  "psk",
  "client_secret",
  "secret",
  "password",
  "api_key",
  "device_key",
];

/// The health line: what the server said about itself. The release and the
/// client count are answered to a credential, so without a token they are
/// absent rather than "unknown", which read as a server that could not say.
pub(crate) fn health_summary(version: Option<&str>, clients: Option<u64>) -> String {
  match (version, clients) {
    (Some(v), Some(n)) => format!("healthy (server v{v}, {n} client(s) connected)"),
    (Some(v), None) => format!("healthy (server v{v})"),
    (None, Some(n)) => format!("healthy ({n} client(s) connected)"),
    (None, None) => {
      "healthy (release and client count are told to a token; configure one to see them)"
        .to_string()
    }
  }
}

/// Secret-bearing keys in one config file's text whose value is written out
/// literally.
///
/// Reads the file as text rather than through the parsed configuration: by the
/// time a value is a `String` in memory, a literal and an expanded `${VAR}`
/// are the same thing, and the distinction is the entire point.
pub(crate) fn literal_secrets_in(text: &str) -> Vec<String> {
  let mut found: Vec<String> = Vec::new();
  for line in text.lines() {
    let line = line.trim();
    if line.starts_with('#') {
      continue;
    }
    let Some((key, value)) = line.split_once(':') else {
      continue;
    };
    let key = key.trim_start_matches(['-', ' ']).trim();
    let value = value.trim().trim_matches(['"', '\'']);
    if value.is_empty() || value.starts_with("${") {
      continue;
    }
    if SECRET_KEYS.contains(&key) && !found.iter().any(|k| k == key) {
      found.push(key.to_string());
    }
  }
  found
}

/// The same, over the config files this client would load: the file
/// `--config` names when it does, else the two default names, and the user's
/// `~/.aperio.yaml` either way. The named file, because that is the one the
/// client reads; a check that looked only at `./aperio.yaml` said nothing
/// about a deployment whose file is called anything else.
fn literal_secrets_in_config_files(config: Option<&str>) -> Vec<(String, Vec<String>)> {
  let mut out = Vec::new();
  let project: Vec<String> = match config {
    Some(path) => vec![path.to_string()],
    None => vec!["aperio.yaml".to_string(), "aperio.yml".to_string()],
  };
  for path in project.into_iter().chain(dirs_home_config()) {
    let Ok(text) = std::fs::read_to_string(&path) else {
      continue;
    };
    let found = literal_secrets_in(&text);
    if !found.is_empty() {
      out.push((path, found));
    }
  }
  out
}

/// `~/.aperio.yaml`, when there is a home directory to look in.
fn dirs_home_config() -> Option<String> {
  std::env::var("HOME")
    .or_else(|_| std::env::var("USERPROFILE"))
    .ok()
    .map(|h| format!("{h}/.aperio.yaml"))
}
