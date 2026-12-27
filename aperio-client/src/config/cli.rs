//! The command line: what `aperio-client` accepts, and turning it into the
//! highest of the layers the configuration is merged from.

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(
  name = "aperio-client",
  version,
  about = "Aperio tunnel client, expose a local service through an Aperio server",
  after_help = "Layers, lowest first: ~/.aperio.yaml < ./aperio.yaml < environment < command line\n\n\
Examples:\n  \
aperio-client                          run from config file / environment (Docker mode)\n  \
aperio-client 3000                     expose http://localhost:3000\n  \
aperio-client example.com              expose http://example.com\n  \
aperio-client bind pg_main            bind a tunnel a peer client declares, locally\n  \
aperio-client init 3000 --hostname app.example.com   write the aperio.yaml for it\n  \
aperio-client check                    diagnose configuration and connectivity"
)]
pub(crate) struct Cli {
  /// What to expose: a port (3000 → http://localhost:3000), a hostname
  /// (example.com → http://example.com) or a full URL. Optional when the
  /// services come from a config file or the environment.
  target: Option<String>,

  /// For a program that runs this client: report what changes as JSON lines on
  /// stdout, log to stderr, and take `reload` and `stop` on stdin, whose end
  /// stops the client too. Works with `bind` as well. `--events check` answers
  /// in one line whether the server takes the token
  #[arg(long)]
  events: bool,

  #[command(subcommand)]
  command: Option<Command>,

  #[command(flatten)]
  opts: CommonOpts,
}

#[derive(Subcommand)]
pub(crate) enum Command {
  /// Bridge a local TCP port to the server's /aperio/tcp endpoint
  #[command(hide = true)]
  Tcp {
    /// Local port to listen on (127.0.0.1)
    local_port: u16,
  },
  /// Diagnose configuration and connectivity
  Check {
    /// Only read the configuration and say whether a client would start with
    /// it. Nothing is connected to
    #[arg(long)]
    config_only: bool,
  },
  /// Write the aperio.yaml that means what this command line (and the
  /// environment) says: `aperio-client init 3000 --hostname app.example.com`
  Init {
    /// What to expose, the same forms as the positional argument
    target: Option<String>,
    /// The service's name in the file (default: the hostname's first label,
    /// or `web`)
    #[arg(long, value_name = "NAME")]
    service: Option<String>,
    /// Replace the config file when it exists
    #[arg(long)]
    force: bool,
    /// Print the file instead of writing it
    #[arg(long)]
    stdout: bool,
  },
  /// Bind tunnels a peer client declares as local listeners: the named ones,
  /// or every entry of the `binds:` section, or, with neither, everything
  /// the token may bind
  Bind {
    /// Tunnel names (`pg_main`, or `acme@pg_main` for one organization's)
    names: Vec<String>,
    /// Print the tunnels the token may bind, and bind nothing
    #[arg(long, conflicts_with = "names")]
    list: bool,
  },
  /// Open a public port on the server for a tunnel this token's clients
  /// declare, so that anybody can connect to it without a client. The token
  /// needs `allow_expose`, and the server's organization ports for it
  Expose {
    /// The tunnel's name under `tunnels:`
    #[arg(required_unless_present = "list")]
    tunnel: Option<String>,
    /// The port to open (default: the one it has, else the tunnel's own when
    /// that may be used, else a free one)
    #[arg(long)]
    port: Option<u16>,
    /// The name or address to tell visitors, when it is not the server's
    #[arg(long, value_name = "HOST")]
    host: Option<String>,
    /// Only let this address or network connect; repeatable
    #[arg(long = "allow-ip", value_name = "IP_OR_CIDR")]
    allow_ips: Vec<String>,
    /// Close the tunnel's port instead
    #[arg(long, conflicts_with_all = ["port", "host", "allow_ips"])]
    close: bool,
    /// List the ports this token has open
    #[arg(long, conflicts_with_all = ["tunnel", "port", "host", "allow_ips", "close"])]
    list: bool,
  },
  /// Print a shell completion script (bash, zsh, fish, elvish, powershell)
  Completions {
    /// Which shell to generate for
    shell: clap_complete::Shell,
  },
  /// Call the server's admin API: share links, tokens, tunnels, maintenance,
  /// users, orgs, webhooks, cache, and the read-only reports
  #[command(visible_alias = "admin")]
  Api {
    #[command(subcommand)]
    command: crate::api::ApiCommand,
  },
  /// Sign in to a server's admin API and keep a key for `api`/`admin`:
  /// `aperio-client login --server-url https://tunnel.example.com`
  Login(crate::api::LoginArgs),
  /// Forget a profile here, revoking its key when this machine minted it
  Logout {
    /// The profile (default: the one in use)
    profile: Option<String>,
  },
  /// The servers this machine is signed in to
  Profile {
    #[command(subcommand)]
    command: crate::api::ProfileCmd,
  },
}

/// Options shared by all modes. Each is the key its help names, and writes
/// the same place in the configuration as that key's environment variable.
#[derive(Args, Clone, Default)]
pub(crate) struct CommonOpts {
  /// Aperio server URL (yaml: server.url, env: APERIO_SERVER_URL)
  #[arg(long, global = true, value_name = "URL")]
  pub(crate) server_url: Option<String>,
  /// Tunnel token, master or dynamic (yaml: server.token, env: APERIO_SERVER_TOKEN)
  #[arg(long, global = true, value_name = "TOKEN")]
  pub(crate) server_token: Option<String>,
  /// Admin API key for the `api` subcommand, not the tunnel itself
  /// (yaml: server.api_key, env: APERIO_SERVER_API_KEY)
  #[arg(long, global = true, value_name = "KEY")]
  pub(crate) server_api_key: Option<String>,
  /// IP family to dial the server over: auto (default), ipv4, or ipv6. Use
  /// ipv4 when the server hostname resolves to an unreachable IPv6 address
  /// (yaml: server.ip_family, env: APERIO_SERVER_IP_FAMILY)
  #[arg(long, global = true, value_name = "auto|ipv4|ipv6")]
  pub(crate) server_ip_family: Option<String>,
  /// HTTP proxy to dial the server through, on a network with no direct
  /// outbound connection. The tunnel only; your backend is never reached
  /// through it (yaml: server.proxy, env: APERIO_SERVER_PROXY)
  #[arg(long, global = true, value_name = "[user:password@]host:port")]
  pub(crate) server_proxy: Option<String>,
  /// Fixed instance id, a UUID (yaml: client_id, env: APERIO_CLIENT_ID)
  #[arg(long, global = true, value_name = "UUID")]
  pub(crate) client_id: Option<String>,
  /// What to call this client on screen and in the server's logs, e.g.
  /// eu_server_1. A label, not an address: client_id stays the identity
  /// (yaml: name, env: APERIO_NAME)
  #[arg(long, global = true, value_name = "NAME")]
  pub(crate) name: Option<String>,
  /// Serve a local directory of static files instead of forwarding to a
  /// backend (a services entry's `serve`, env: APERIO_SERVE)
  #[arg(long, global = true, value_name = "DIR")]
  pub(crate) serve: Option<String>,
  /// Public hostname(s), comma-separated (a services entry's `hostname`,
  /// env: APERIO_HOSTNAME)
  #[arg(long, global = true, value_name = "HOSTNAME")]
  pub(crate) hostname: Option<String>,
  /// Public path prefix, e.g. /api (a services entry's `path`, env: APERIO_PATH)
  #[arg(long, global = true, value_name = "PREFIX")]
  pub(crate) path: Option<String>,
  /// Who may reach the service: `public`, or a method block as yaml, e.g.
  /// '{method: basic, users: "admin:secret"}' (yaml: defaults.access, env:
  /// APERIO_ACCESS)
  #[arg(long, global = true, value_name = "POLICY")]
  pub(crate) access: Option<String>,
  /// Visitor IPs/CIDRs allowed to reach the service, comma-separated (e.g.
  /// 203.0.113.7,10.0.0.0/8); unset = everyone (yaml: defaults.allowed_ips,
  /// env: APERIO_ALLOWED_IPS)
  #[arg(long, global = true, value_name = "IPS")]
  pub(crate) allowed_ips: Option<String>,
  /// Failover tier: 0 = primary, higher = standby (yaml: defaults.priority,
  /// env: APERIO_PRIORITY)
  #[arg(long, global = true, value_name = "N")]
  pub(crate) priority: Option<u32>,
  /// Forward the visitor's Host header to the backend (yaml:
  /// defaults.pass_hostname, env: APERIO_PASS_HOSTNAME)
  #[arg(long, global = true)]
  pub(crate) pass_hostname: bool,
  /// Config file path (default: ./aperio.yaml)
  #[arg(long, global = true, value_name = "FILE")]
  pub(crate) config: Option<String>,
}

/// Parsed command line, normalized for the rest of the client.
pub(crate) struct CliArgs {
  pub(crate) mode: CliMode,
  /// Normalized target from the positional argument (port → localhost URL,
  /// bare hostname → http:// URL).
  pub(crate) target: Option<String>,
  pub(crate) local_port: Option<u16>,
  /// `--events`: a program runs this client; see [`crate::events`].
  pub(crate) events: bool,
  pub(crate) opts: CommonOpts,
}

pub(crate) enum CliMode {
  /// Normal tunnel operation (config file / env / positional target).
  Run,
  /// `aperio-client tcp <local_port>`: local TCP bridge to /aperio/tcp.
  TcpBridge,
  /// `aperio-client check`: configuration & connectivity diagnostics.
  Check { config_only: bool },
  /// `aperio-client init`: write the file the command line describes.
  Init {
    service: Option<String>,
    force: bool,
    stdout: bool,
  },
  /// `aperio-client completions <shell>`: print the script and exit.
  Completions(clap_complete::Shell),
  /// `aperio-client api ...` (or `admin ...`): one admin API call, then exit.
  Api(crate::api::ApiCommand),
  /// `aperio-client login`: sign in and keep a key in a profile.
  Login(crate::api::LoginArgs),
  /// `aperio-client logout [profile]`.
  Logout(Option<String>),
  /// `aperio-client profile ...`.
  Profile(crate::api::ProfileCmd),
  /// `aperio-client bind [name...]`: bind tunnels a peer client declares as
  /// local listeners. Empty when no name was given (the `binds:` section
  /// drives it). With `list`, print what could be bound instead.
  Bind { names: Vec<String>, list: bool },
  /// `aperio-client expose`: public ports for this token's own tunnels.
  Expose(crate::expose::Ask),
}

/// Interprets a target: a bare port number becomes a localhost URL, a bare
/// hostname gets an http:// scheme, URLs pass through.
pub(crate) fn normalize_target(raw: &str) -> String {
  let trimmed = raw.trim();
  if let Ok(port) = trimmed.parse::<u16>() {
    format!("http://localhost:{}", port)
  } else if trimmed.contains("://") || trimmed.is_empty() {
    trimmed.to_string()
  } else {
    format!("http://{}", trimmed)
  }
}

/// Writes a completion script for `shell` to stdout.
///
/// Generated from the same clap definition the CLI is parsed from, rather
/// than written by hand, which is the whole reason to have it: a hand-written
/// script describes the flags somebody remembered on the day they wrote it,
/// and this one cannot describe a flag that does not exist.
pub(crate) fn print_completions(shell: clap_complete::Shell) {
  let mut command = <Cli as clap::CommandFactory>::command();
  clap_complete::generate(shell, &mut command, "aperio-client", &mut std::io::stdout());
}

pub(crate) fn parse_cli(arguments: Vec<std::ffi::OsString>) -> CliArgs {
  cli_to_args(Cli::parse_from(arguments))
}

pub(crate) fn cli_to_args(cli: Cli) -> CliArgs {
  let mut target = cli.target;
  let (mode, local_port) = match cli.command {
    None => (CliMode::Run, None),
    Some(Command::Tcp { local_port }) => (CliMode::TcpBridge, Some(local_port)),
    Some(Command::Check { config_only }) => (CliMode::Check { config_only }, None),
    Some(Command::Init {
      target: init_target,
      service,
      force,
      stdout,
    }) => {
      target = target.or(init_target);
      (
        CliMode::Init {
          service,
          force,
          stdout,
        },
        None,
      )
    }
    Some(Command::Bind { names, list }) => (
      CliMode::Bind {
        names: names
          .into_iter()
          .map(|n| n.trim().to_string())
          .filter(|n| !n.is_empty())
          .collect(),
        list,
      },
      None,
    ),
    Some(Command::Expose {
      tunnel,
      port,
      host,
      allow_ips,
      close,
      list: _,
    }) => (
      CliMode::Expose(match tunnel {
        None => crate::expose::Ask::List,
        Some(tunnel) if close => crate::expose::Ask::Close { tunnel },
        Some(tunnel) => crate::expose::Ask::Open {
          tunnel,
          request: aperio_config::expose::OwnExposeRequest {
            port,
            advertised_host: host,
            allowed_ips: allow_ips,
          },
        },
      }),
      None,
    ),
    Some(Command::Completions { shell }) => (CliMode::Completions(shell), None),
    Some(Command::Api { command }) => (CliMode::Api(command), None),
    Some(Command::Login(args)) => (CliMode::Login(args), None),
    Some(Command::Logout { profile }) => (CliMode::Logout(profile), None),
    Some(Command::Profile { command }) => (CliMode::Profile(command), None),
  };
  CliArgs {
    mode,
    target: target.as_deref().map(normalize_target),
    local_port,
    events: cli.events,
    opts: cli.opts,
  }
}

impl CliArgs {
  /// The command line as a layer: each flag written where its key is, read
  /// the way that key's environment variable is read.
  pub(crate) fn overlay(&self) -> Result<aperio_config::layers::Overlay, String> {
    use aperio_config::layers::{Overlay, Scope};
    let o = &self.opts;
    let mut overlay = Overlay::default();
    let mut set = |scope: Scope, path: &str, raw: Option<String>| -> Result<(), String> {
      let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else {
        return Ok(());
      };
      let setting = aperio_config::layers::client_env()
        .iter()
        .find(|s| s.scope == scope && s.path == path)
        .ok_or_else(|| format!("--{}: no such setting", path.replace(['.', '_'], "-")))?;
      let value = aperio_config::layers::parse_env_value(setting, &raw)
        .map_err(|e| format!("--{}: {e}", path.replace(['.', '_'], "-")))?;
      overlay.set(scope, path, value);
      Ok(())
    };
    set(Scope::File, "server.url", o.server_url.clone())?;
    set(Scope::File, "server.token", o.server_token.clone())?;
    set(Scope::File, "server.api_key", o.server_api_key.clone())?;
    set(Scope::File, "server.ip_family", o.server_ip_family.clone())?;
    set(Scope::File, "server.proxy", o.server_proxy.clone())?;
    set(Scope::File, "client_id", o.client_id.clone())?;
    set(Scope::File, "name", o.name.clone())?;
    set(Scope::Defaults, "access", o.access.clone())?;
    set(Scope::Defaults, "allowed_ips", o.allowed_ips.clone())?;
    set(
      Scope::Defaults,
      "priority",
      o.priority.map(|p| p.to_string()),
    )?;
    set(
      Scope::Defaults,
      "pass_hostname",
      o.pass_hostname.then(|| "true".to_string()),
    )?;
    set(Scope::Service, "target", self.target.clone())?;
    set(Scope::Service, "serve", o.serve.clone())?;
    // `api` reads these two as the scope of its call, not as a service.
    if !matches!(self.mode, CliMode::Api(_)) {
      set(Scope::Service, "hostname", o.hostname.clone())?;
      set(Scope::Service, "path", o.path.clone())?;
    }
    Ok(overlay)
  }
}
