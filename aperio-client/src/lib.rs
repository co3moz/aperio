use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use tracing::{error, info, warn};

mod adaptive;
mod api;
pub mod ask;
mod bind_tunnels;
mod check;
mod client_id;
mod config;
mod dial;
mod e2e;
mod egress;
mod events;
mod expose;
mod flow;
mod forward_ask;
mod health_report;
mod init;
mod messages_http;
mod messages_mqtt;
mod messages_run;
mod otel_bridge;
mod protocol;
mod proxy;
mod proxy_protocol;
mod pubsub;
mod requests;
mod serve;
mod service;
mod tcp;
mod udp;
mod upload;

// What `run` does, in the order it does it: resolve the file into specs, stand
// up the process-wide facilities, then run the connections and supervise them.
mod client {
  pub(crate) mod bandwidth;
  pub(crate) mod facilities;
  pub(crate) mod fleet;
  pub(crate) mod placement;
  pub(crate) mod pool;
  pub(crate) mod serve_mode;
  pub(crate) mod specs;
}

pub(crate) use client::bandwidth::*;
pub(crate) use client::facilities::*;
pub(crate) use client::fleet::*;
pub(crate) use client::serve_mode::*;
pub(crate) use client::specs::*;

use aperio_config::format_bandwidth;
use check::run_check;
use config::{
  CliMode, build_ws_url, load_home_config, normalize_target, parse_bandwidth, parse_cli,
  resolve_settings,
};

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
use service::Shared;
use tcp::run_tcp_bridge;

/// Install the process-wide rustls crypto provider, once, before anything
/// builds a TLS client.
///
/// Two separate things need this and both are load-bearing. rustls itself is
/// pulled with `ring` *and* `aws-lc-rs` enabled by workspace feature
/// unification, and with two providers it refuses to auto-select. And reqwest
/// is on `rustls-no-provider`, which does not fall back at all: it panics
/// inside `ClientBuilder::build()` with "No rustls crypto provider is
/// configured".
///
/// So the provider is not merely preferred, it has to exist before the first
/// client is built. Doing it only in `run()` made that an ordering rule held
/// up by a panic, which is how the whole unit suite went down the first time
/// reqwest moved to 0.13: tests build clients without ever entering `run()`.
/// Every builder in this crate calls this first instead.
pub(crate) fn ensure_crypto_provider() {
  static ONCE: std::sync::Once = std::sync::Once::new();
  ONCE.call_once(|| {
    let _ = rustls::crypto::ring::default_provider().install_default();
  });
}

/// A reqwest client for tests.
///
/// `reqwest` is on `rustls-no-provider`, so a bare `Client::new()` panics
/// unless a crypto provider is already installed, and a unit test never
/// enters `run()`, which is where the binary installs it. Tests build their
/// clients through here so that guarantee holds without each of them having
/// to know about it.
#[cfg(test)]
pub(crate) fn test_http_client() -> reqwest::Client {
  ensure_crypto_provider();
  reqwest::Client::new()
}

/// Accepts a tunnel WebSocket the way a server of this client's release does.
///
/// A bare `accept_async` answers with no release, which the pairing check
/// reads as a server from before the rule and refuses. Mock servers in the
/// tests accept through here so they look like what they stand in for.
// The error type is tungstenite's, so its size is not ours to box away.
#[cfg(test)]
#[allow(clippy::result_large_err)]
pub(crate) async fn accept_paired<S>(
  stream: S,
) -> Result<tokio_tungstenite::WebSocketStream<S>, tokio_tungstenite::tungstenite::Error>
where
  S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
  tokio_tungstenite::accept_hdr_async(
    stream,
    |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
     mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
      resp.headers_mut().insert(
        aperio_config::pairing::RELEASE_HEADER,
        tokio_tungstenite::tungstenite::http::HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
      );
      Ok(resp)
    },
  )
  .await
}

/// Ends a client that cannot start with its configuration.
fn unusable_config(why: &str) -> ! {
  match why.starts_with("CRITICAL") {
    true => error!("{why}"),
    false => error!("{}{why}", events::FATAL),
  }
  events::emit(|| events::rejected(why));
  std::process::exit(1);
}

/// Says which services the configuration in force has.
fn report_configured(specs: &[service::ServiceSpec]) {
  events::emit(|| events::configured(specs));
}

/// Entry point for the Aperio client, called by the thin binary in
/// `main.rs`. Resolves the layered configuration, runs the connections that
/// serve it, and supervises them: a config-file change re-resolves everything
/// and applies what differs, so every setting takes effect on hot-reload.
pub fn run() {
  run_with(std::env::args_os().collect());
}

/// [`run`] with another command line than this process has, its first word the
/// name of the program. For one that has the client built in and is the client
/// when it is started for that, as the desktop app does. It ends the process
/// like `run` does, so nothing else can go on in it.
#[tokio::main]
pub async fn run_with(arguments: Vec<std::ffi::OsString>) {
  // Pin the process-wide rustls provider to ring. The dependency tree pulls
  // rustls with both `ring` and `aws-lc-rs` enabled (workspace feature
  // unification), and with two providers rustls refuses to auto-select one,
  // every wss:// dial would panic at connect time without this.
  ensure_crypto_provider();

  // Parse CLI first so `--help` and argument errors never emit JSON logs.
  let cli = parse_cli(arguments);

  // Completion scripts print and exit before logging is even initialized.
  // The script goes to stdout, and this client logs to stdout too, so a
  // single startup line would be pasted into the middle of a shell function
  // and break it for whoever sourced it. It also has to be as cheap and as
  // side-effect-free as `--help`: a shell may run it at every new prompt.
  if let CliMode::Completions(shell) = cli.mode {
    config::print_completions(shell);
    return;
  }

  // `init` writes a file from the command line and the environment, and reads
  // no file: one that does not parse yet is no reason not to write a new one.
  if let CliMode::Init {
    ref service,
    force,
    stdout,
  } = cli.mode
  {
    std::process::exit(init::run(&cli, service.as_deref(), force, stdout));
  }

  // Initialize logging. Interactive terminals get human-readable output;
  // non-TTY stdout (Docker, pipes, service managers) keeps the structured
  // JSON format (pino.js style). APERIO_LOG_FORMAT=json|pretty overrides
  // the auto-detection.
  // One-shot admin API calls print their JSON answer on stdout, so their logs
  // stay quiet (warnings and above) and go to stderr: a piped `api` call must
  // emit nothing but the response document.
  let api_mode = matches!(
    cli.mode,
    CliMode::Api(_)
      | CliMode::Login(_)
      | CliMode::Logout(_)
      | CliMode::Profile(_)
      | CliMode::Bind { list: true, .. }
      | CliMode::Expose(_)
  );
  // Logging has to be up before the config files are loaded (their own load
  // messages go through it), so the two logging keys are read from the files
  // separately and cheaply here. `RUST_LOG` still wins over everything.
  let log_cfg = config::log_settings(cli.opts.config.as_deref());
  let log_filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
    let default = if api_mode { "warn" } else { "info" };
    let level = log_cfg.level.unwrap_or_else(|| default.to_string());
    tracing_subscriber::EnvFilter::new(level)
  });

  let json_logs = match log_cfg.format.as_deref() {
    Some("json") => true,
    Some("pretty") | Some("text") => false,
    _ => {
      use std::io::IsTerminal;
      !std::io::stdout().is_terminal()
    }
  };
  // Events are for a client that serves, and for asking whether it could.
  let events_mode = cli.events
    && matches!(
      cli.mode,
      CliMode::Run | CliMode::Check { .. } | CliMode::Bind { .. } | CliMode::Expose(_)
    );
  if api_mode && !events_mode {
    tracing_subscriber::fmt()
      .compact()
      .with_target(false)
      .with_writer(std::io::stderr)
      .with_env_filter(log_filter)
      .init();
  } else if events_mode {
    events::enable();
    tracing_subscriber::fmt()
      .json()
      .with_current_span(false)
      .with_span_list(false)
      .flatten_event(true)
      .with_writer(std::io::stderr)
      // A line that cannot be written is reported on stderr by default, and
      // this one could not be because stderr is gone: the report would panic
      // in whatever task was logging, such as the one carrying out the stop.
      .log_internal_errors(false)
      .with_env_filter(log_filter)
      .init();
  } else if json_logs {
    tracing_subscriber::fmt()
      .json()
      .with_current_span(false)
      .with_span_list(false)
      .flatten_event(true)
      .with_env_filter(log_filter)
      .init();
  } else {
    tracing_subscriber::fmt()
      .compact()
      .with_target(false)
      .with_env_filter(log_filter)
      .init();
  }

  if !api_mode {
    info!("Starting Aperio Client...");
  }

  // Configuration layering: ~/.aperio.yaml < ./aperio.yaml < environment < CLI.
  // At startup an unusable file or setting is fatal; only a hot-reload keeps
  // the previous configuration and carries on.
  let home_cfg = load_home_config().unwrap_or_else(|e| unusable_config(&e));
  let (file_cfg, config_files) = crate::config::load_file_config_tree(cli.opts.config.as_deref())
    .unwrap_or_else(|e| unusable_config(&e));
  let mut settings =
    resolve_settings(&cli, &home_cfg, &file_cfg).unwrap_or_else(|e| unusable_config(&e));

  // Fix the server dialing family for the process. Effective at startup only;
  // a hot-reload cannot change it (mirrors other connection-level globals).
  dial::set_ip_family(settings.ip_family);
  dial::set_tls_policy(settings.tls_policy.clone());
  if let Some(ref proxy) = settings.egress_proxy {
    // Worth a line at startup: an operator debugging a connection needs to
    // know the dial is not going where the config's `server:` says. Redacted,
    // because the value may carry a credential.
    info!(
      "Dialing the tunnel server through the proxy {}{}",
      proxy.redacted(),
      if proxy.has_credentials() {
        " (with a credential)"
      } else {
        ""
      }
    );
  }
  dial::set_egress_proxy(settings.egress_proxy.clone());

  // Admin API mode: perform one call, print the JSON answer, exit.
  if let CliMode::Api(ref command) = cli.mode {
    api::run_api(&settings, &cli.opts, command).await;
  }
  // Signing in and out of a server's admin API, and choosing among them.
  match cli.mode {
    CliMode::Login(ref args) => std::process::exit(api::run_login(&settings, args).await),
    CliMode::Logout(ref profile) => std::process::exit(api::run_logout(profile.as_deref()).await),
    CliMode::Profile(ref command) => std::process::exit(api::run_profile(command)),
    _ => {}
  }

  // Diagnostics mode reports missing config instead of exiting on it.
  if let CliMode::Check { config_only } = cli.mode {
    if config_only {
      let specs = check::check_config(&mut settings)
        .await
        .unwrap_or_else(|e| unusable_config(&e));
      report_configured(&specs);
      info!("A client starts with this configuration.");
      std::process::exit(0);
    }
    if events_mode {
      let answer = check::check_connection(&settings).await;
      let accepted = matches!(answer, events::Event::Accepted { .. });
      events::emit(|| answer);
      std::process::exit(i32::from(!accepted));
    }
    run_check(&settings, cli.opts.config.as_deref()).await;
  }

  // TCP bridge mode short-circuits the tunnel client entirely.
  if let CliMode::TcpBridge = cli.mode {
    let token = settings.token.clone().unwrap_or_else(|| {
      error!("CRITICAL SECURITY ERROR: a tunnel token is required (--server-token, APERIO_SERVER_TOKEN, or yaml: server.token)!");
      std::process::exit(1);
    });
    let server = settings.server.clone().unwrap_or_else(|| {
      error!("CRITICAL ERROR: the server URL is required (--server-url, APERIO_SERVER_URL, or yaml: server.url)!");
      std::process::exit(1);
    });
    run_tcp_bridge(cli.local_port.unwrap_or(0), &server, &token).await;
    return;
  }

  if let CliMode::Expose(ref ask) = cli.mode {
    let done = expose::run(&settings, ask, events_mode).await;
    std::process::exit(i32::from(!done));
  }

  // Bind mode: run local listeners for tunnels a peer client declares
  // instead of exposing anything.
  if let CliMode::Bind { ref names, list } = cli.mode {
    let server = settings.server.clone().unwrap_or_else(|| {
      error!("CRITICAL ERROR: the server URL is required (--server-url, APERIO_SERVER_URL, or yaml: server.url)!");
      std::process::exit(1);
    });
    if list {
      let listed = bind_tunnels::list(&settings, &server, events_mode).await;
      std::process::exit(i32::from(!listed));
    }
    if events_mode {
      let config = cli.opts.config.as_deref().unwrap_or("aperio.yaml");
      bind_tunnels::follow::run(&cli, config, settings, names).await;
    }
    bind_tunnels::run_bind_tunnels(&settings, &server, names).await;
  }

  // Stable instance id base, kept across reconnects and config reloads so
  // the server's failover `wait` mode keeps recognizing this client. Each
  // service derives its own id from it by index. `--client-id` (or yaml
  // client_id / APERIO_CLIENT_ID) makes it persistent across runs; it must
  // be a UUID like the generated default.
  let home = config::home_config_path().and_then(|p| p.parent().map(|d| d.to_path_buf()));
  let client_id = match client_id::resolve(
    settings.client_id.as_deref(),
    settings.client_id_file.as_deref(),
    config_files.first().map(|p| p.as_path()),
    home.as_deref(),
  ) {
    Ok(id) => id,
    Err(e) => {
      error!("CRITICAL ERROR: {}", e);
      std::process::exit(1);
    }
  };

  // The device key is a process identity: resolved from the full layering
  // once, before any connection announces it. It follows the id's rule: a
  // client reading a config file keeps one beside its id by default, so a
  // server enforcing token pinning recognizes this machine with nothing
  // configured. With no config file there is nowhere sensible to keep it.
  let default_key_file = match (config_files.first(), home.as_deref()) {
    (Some(config), Some(home)) if settings.device_key_file.is_none() => Some(
      client_id::default_key_file(home, config)
        .to_string_lossy()
        .into_owned(),
    ),
    _ => None,
  };
  let key_file_is_default = default_key_file.is_some();
  service::set_device_key_sources(
    settings.device_key.clone(),
    settings.device_key_file.clone().or(default_key_file),
    key_file_is_default,
  );

  if let Some(path) = settings.pid_file.clone() {
    write_pid_file(&path);
  }

  // Static file mode: start one loopback server per served directory and
  // point the target(s) at them. Listeners survive config reloads; an
  // unchanged directory and option set reuses its server, a changed one gets
  // a fresh server while the previous connections drain.
  let mut serve_started: ServeListeners = std::collections::HashMap::new();
  // Nothing is running yet at startup, so there is nothing to retire.
  if let Err(e) = apply_serve_mode(&mut settings, &mut serve_started).await {
    unusable_config(&e);
  }

  let specs = build_specs(&settings, &client_id).unwrap_or_else(|e| unusable_config(&e));
  for spec in &specs {
    log_spec(spec);
  }
  report_configured(&specs);

  // Graceful shutdown state: a signal marks the client as draining, the
  // server is notified, and the process exits once in-flight work finishes.
  // The OTel bridge: a local OTLP receiver whose exports travel to the server
  // and on to its collector. Started before the services so an exporter that
  // comes up with them is never refused, and its queue lives in `Shared` so
  // whichever tunnel connection is live can carry the exports.
  let (otel_exports, otel_credentials) = start_otel_bridge(&settings).await;

  let shared = Shared {
    otel_exports,
    shutting_down: Arc::new(AtomicBool::new(false)),
    shutdown_notify: Arc::new(tokio::sync::Notify::new()),
    inflight_requests: Arc::new(AtomicUsize::new(0)),
    ready_services: watch::channel(std::collections::HashMap::new()).0,
    // 0 = nothing served yet, which keeps the idle clock stopped.
    last_request_at: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    messages: crate::pubsub::MessageBus::new(
      settings.subscribe.iter().map(|e| e.topic.clone()).collect(),
    ),
  };

  // The local face, if the operator asked for one. Started before the
  // services so an application attaching immediately does not race the first
  // connection: the bus exists either way, and a publish before any tunnel is
  // up is refused with a reason rather than silently dropped.
  // The message faces and the subscription runners. Started before the
  // services so a message arriving on the first connection already has
  // somewhere to go, and kept in `facilities` so a reload can apply changes
  // to them: they used to be started once here and never looked at again, so
  // a listener removed from the file went on listening and a new `subscribe:`
  // entry needed a restart, while the documentation said every setting
  // applies on reload.
  let mut facilities = ProcessFacilities {
    otel_credentials,
    ..Default::default()
  };
  if let Err(e) = facilities.apply(&settings, &shared, true).await {
    error!("CRITICAL ERROR: {}", e);
    std::process::exit(1);
  }
  {
    let shutting_down = shared.shutting_down.clone();
    let shutdown_notify = shared.shutdown_notify.clone();
    tokio::spawn(async move {
      let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
      };
      #[cfg(unix)]
      let terminate = async {
        if let Ok(mut sig) =
          tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
          sig.recv().await;
        } else {
          std::future::pending::<()>().await;
        }
      };
      #[cfg(not(unix))]
      let terminate = std::future::pending::<()>();

      tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
      }
      info!("Shutdown signal received: draining before exit...");
      shutting_down.store(true, Ordering::SeqCst);
      shutdown_notify.notify_waiters();
    });
  }

  if events_mode {
    tokio::spawn(events::follow_services(shared.ready_services.subscribe()));
  }

  // Idle retirement (`idle_timeout`): once this client has served a request
  // and then stayed quiet for the configured span, it drains and exits, so a
  // scale-to-zero service scales itself back in. The server never stops a
  // client; it only ever asks for more capacity.
  // Re-read on every pass rather than captured, so a reload can change it, and
  // 0 means "not configured", which is also what a reload that removed the
  // setting has to be able to say.
  let idle_timeout = Arc::new(std::sync::atomic::AtomicU64::new(
    settings.idle_timeout.unwrap_or(0),
  ));
  {
    let idle_timeout = idle_timeout.clone();
    let shutting_down = shared.shutting_down.clone();
    let shutdown_notify = shared.shutdown_notify.clone();
    let last_request_at = shared.last_request_at.clone();
    let inflight_requests = shared.inflight_requests.clone();
    tokio::spawn(async move {
      loop {
        // Unset polls slowly and decides nothing: it is a live cell now, and
        // a reload that turns the setting on has to be picked up without a
        // restart, so the loop cannot simply not exist.
        let poll = match idle_timeout.load(Ordering::SeqCst) {
          0 => 30,
          secs => secs.clamp(1, 30),
        };
        tokio::time::sleep(Duration::from_secs(poll)).await;
        if shutting_down.load(Ordering::SeqCst) {
          return;
        }
        // Read after the sleep, so a reload during it is already in effect.
        let idle_secs = idle_timeout.load(Ordering::SeqCst);
        if idle_secs == 0 {
          continue;
        }
        let last = last_request_at.load(Ordering::SeqCst);
        // Read after `last`, and read again below: a request that starts
        // between the two loads bumps the timestamp we already have and the
        // counter we are about to read, so taking the counter last is what
        // makes "idle" mean idle at one moment rather than across two.
        let inflight = inflight_requests.load(Ordering::SeqCst);
        let now = std::time::SystemTime::now()
          .duration_since(std::time::UNIX_EPOCH)
          .unwrap_or_default()
          .as_secs();
        // `should_retire_idle` also holds retirement back while a request is
        // still in flight (a slow backend, a response streaming for longer
        // than the window) and before anything was ever served at all.
        if service::should_retire_idle(last, now, idle_secs, inflight)
          && inflight_requests.load(Ordering::SeqCst) == 0
          && last_request_at.load(Ordering::SeqCst) == last
        {
          info!(
            "Idle for {}s (idle_timeout={}s): draining and exiting",
            now.saturating_sub(last),
            idle_secs
          );
          shutting_down.store(true, Ordering::SeqCst);
          shutdown_notify.notify_waiters();
          return;
        }
      }
    });
  }

  // Config hot-reload: when the yaml config file changes on disk, the
  // supervisor re-resolves the full layered configuration and applies what
  // differs, so every setting (not just a subset) takes effect. CLI arguments
  // and environment variables keep their place in the layering.
  let config_path = cli
    .opts
    .config
    .clone()
    .unwrap_or_else(|| "aperio.yaml".to_string());
  let (reload_tx, mut reload_rx) = watch::channel(0u64);
  if events_mode {
    requests::keep();
    let mut commands = events::commands();
    let reload_tx = reload_tx.clone();
    let shutting_down = shared.shutting_down.clone();
    let shutdown_notify = shared.shutdown_notify.clone();
    tokio::spawn(async move {
      while let Some(command) = commands.recv().await {
        match command {
          events::Command::Reload => reload_tx.send_modify(|generation| *generation += 1),
          events::Command::Requests => events::emit(|| events::Event::Requests {
            requests: requests::recent(),
          }),
          events::Command::Stop => {
            shutting_down.store(true, Ordering::SeqCst);
            shutdown_notify.notify_waiters();
            info!("Asked to stop: draining before exit...");
          }
        }
      }
    });
  }
  if std::path::Path::new(&config_path).exists() {
    let watch_path = config_path.clone();
    // Every file that contributed, so editing an included fragment is a
    // configuration change like any other. The set is re-read on each tick
    // because an edit can add or remove an include, and watching only what
    // the first parse found would then miss the very file being worked on.
    let mtimes = |paths: &[std::path::PathBuf]| -> Vec<Option<std::time::SystemTime>> {
      paths
        .iter()
        .map(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()))
        .collect()
    };
    let mut watched = config_files.clone();
    let mut last_mtime = mtimes(&watched);
    if watched.len() > 1 {
      info!(
        "- Watching {} and {} included file(s) for configuration changes",
        watch_path,
        watched.len() - 1
      );
    } else {
      info!("- Watching {} for configuration changes", watch_path);
    }
    tokio::spawn(async move {
      loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mtime = mtimes(&watched);
        if mtime != last_mtime {
          last_mtime = mtime;
          // Re-read which files make up the configuration now.
          if let Ok((_, files)) =
            crate::config::parse_config_tree(std::path::Path::new(&watch_path))
          {
            watched = files;
            last_mtime = mtimes(&watched);
          }
          info!("Configuration file {} changed; reloading", watch_path);
          reload_tx.send_modify(|generation| *generation += 1);
        }
      }
    });
  }

  // Supervisor: run the connections, and bring them in line with the file
  // whenever it changes.
  let mut fleet = Fleet::new(shared.clone());
  fleet.apply(specs, settings.reload_drain);
  // The static-file listeners the adopted configuration uses, until the ones
  // it does not are stopped. That waits for the handover: a service still on
  // the previous configuration serves from the previous directory.
  let mut listeners_in_use: Option<std::collections::HashSet<ServeKey>> = None;
  loop {
    tokio::select! {
      changed = reload_rx.changed() => {
        if changed.is_err() {
          break;
        }
      }
      _ = fleet.handover_due() => {
        fleet.settle();
        if fleet.is_settled()
          && let Some(in_use) = listeners_in_use.take()
        {
          retire_unused_serve_listeners(&in_use, &mut serve_started);
        }
        continue;
      }
    }
    let rejected = |e: &dyn std::fmt::Display| {
      warn!(
        "Config reload from {} produced an invalid configuration ({}); keeping previous",
        config_path, e
      );
      events::emit(|| events::Event::ConfigRejected {
        message: e.to_string(),
      });
    };
    match config::reread_settings(&cli, &config_path) {
      Ok(mut s) => {
        let serve_needed = match apply_serve_mode(&mut s, &mut serve_started).await {
          Ok(needed) => needed,
          Err(e) => {
            rejected(&e);
            continue;
          }
        };
        match build_specs(&s, &client_id) {
          Ok(new_specs) => {
            // The process-wide facilities follow the same configuration the
            // services are about to be rebuilt from, and only once it has
            // been validated: a reload that is going to be rejected must not
            // have moved a listener on its way to being rejected.
            if let Err(e) = facilities.apply(&s, &shared, false).await {
              warn!("Config reload from {}: {}", config_path, e);
            }
            idle_timeout.store(s.idle_timeout.unwrap_or(0), Ordering::SeqCst);
            // What dials the server, the process's identity, the OTel bridge
            // and logging are set once, at startup. Saying so is the
            // difference between a change that is pending and a change the
            // log claims was applied.
            let pending =
              aperio_config::layers::restart_changes(&settings.restart_values, &s.restart_values);
            if !pending.is_empty() {
              warn!(
                "Config reload from {}: `{}` changed and apply at the next start",
                config_path,
                pending.join("`, `")
              );
            }
            let applied = fleet.apply(new_specs.clone(), s.reload_drain);
            if fleet.is_settled() {
              retire_unused_serve_listeners(&serve_needed, &mut serve_started);
              listeners_in_use = None;
            } else {
              listeners_in_use = Some(serve_needed);
            }
            info!(
              "Configuration reloaded from {} ({} service(s)): {}",
              config_path,
              new_specs.len(),
              applied
            );
            for spec in new_specs.iter().filter(|s| applied.touched(&s.label())) {
              log_spec(spec);
            }
            report_configured(&new_specs);
          }
          Err(e) => rejected(&e),
        }
      }
      Err(e) => rejected(&e),
    }
  }
  fleet.wait().await;
  // Removed only on the way out of a clean run: a pid file left behind by a
  // crash is a stale pid, and an init system reading it would signal whatever
  // process now holds that number.
  remove_pid_file();
}
