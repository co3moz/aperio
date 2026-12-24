# <img src="docs/assets/aperio-mark.svg" alt="" height="30"> Aperio

Expose a local service through one outbound connection. The client needs no inbound port. Aperio is self-hosted, modular, and written in Rust.

- **It is yours.** Two binaries you run: no account, no third-party relay, nothing priced per tunnel.
- **Nothing else to run.** State lives in a single SQLite file and the admin dashboard is built in.
- **Modular.** Start with a small core and turn extra features on or off whenever you need them.
- **One connection out.** The client dials the server, so your app can sit behind NAT or a strict firewall.
- **Small.** Measured on Apple Silicon, `aperio-server` is ~14 MB and `aperio-client` is ~6 MB.

[![The Aperio admin dashboard](docs/images/dashboard-overview.png)](docs/06-operations-and-observability.md)

## Install

### Linux / macOS (install script)

```bash
curl -sSf https://raw.githubusercontent.com/co3moz/aperio/master/install.sh | sh
```

### Homebrew (macOS / Linux)

```bash
brew install co3moz/tap/aperio-client
```

### Aperio Desktop (no terminal)

A window for the client: sign in to a server, pick a running program or a folder, and share it.

<a href="https://apps.microsoft.com/detail/9PHGPJ27J3FF"><img src="https://get.microsoft.com/images/en-us%20dark.svg" alt="Get Aperio from the Microsoft Store" width="180"></a>

- **Windows 10 (version 2004) or later:** from the [Microsoft Store](https://apps.microsoft.com/detail/9PHGPJ27J3FF), which also keeps it up to date. Without the Store, `Aperio_<version>_x64-setup.exe` of the [latest release](https://github.com/co3moz/aperio/releases/latest). That one is not signed yet, so Windows asks before it runs.
- **macOS 13.3 or later:** `Aperio_<version>_universal.dmg` of the [latest release](https://github.com/co3moz/aperio/releases/latest), or `brew install --cask co3moz/tap/aperio`. Apple has not notarized it yet, so macOS does not open the app of the `.dmg` the first time: press **Done**, then **Open Anyway** at the bottom of System Settings, Privacy & Security. The cask spares you that.

### Scoop (Windows)

```powershell
scoop install https://github.com/co3moz/aperio/releases/latest/download/aperio-client.json
```

### Linux packages (`.deb` / `.rpm`)

Download from the [latest release](https://github.com/co3moz/aperio/releases/latest):

```bash
sudo dpkg -i aperio-server_<version>_amd64.deb
# or: sudo rpm -i aperio-server-<version>-1.x86_64.rpm
```

### Docker

```bash
docker pull ghcr.io/co3moz/aperio-server:latest
docker pull ghcr.io/co3moz/aperio-client:latest
```

## Quick Start

Start `aperio-server` on a public host:

```bash
APERIO_SERVER_TOKEN="a-long-random-string" aperio-server
```

Connect `aperio-client` next to a local app on port `3000`:

```bash
aperio-client 3000 \
  --server-url http://your-server-ip:8080 \
  --server-token a-long-random-string \
  --hostname '*' \
  --access public
```

Open `http://your-server-ip:8080` to view your app, and `/aperio` for the dashboard (user `aperio`, password: your token). Live routes require your Aperio dashboard login by default (`access: aperio`), so `--access public` opens the route to everyone.

See [01 Getting Started](docs/01-getting-started.md) for Docker commands and multi-service setup.

## Documentation

Read in order from `01` to `09`, or jump straight to a module or setting:

1. [01 Getting Started](docs/01-getting-started.md): install, run your first tunnel, and verify it.
2. [02 Configuration](docs/02-configuration.md): client `aperio.yaml`, server settings, and `sites`.
3. [03 Modules](docs/03-modules.md): what is built in, the official modules, and client `requires:`.
4. [04 Access and Tenants](docs/04-access-and-tenants.md): visitor login gates, tunnel tokens, users, and organizations.
5. [05 Traffic and Tunnels](docs/05-traffic-and-tunnels.md): routing, caching, failover, limits, and private/public TCP/UDP tunnels.
6. [06 Operations and Observability](docs/06-operations-and-observability.md): dashboard, CLI, metrics, traces, alerts, audit log, webhooks, and integrations.
7. [07 Deployment](docs/07-deployment.md): containers, packages, Kubernetes, HTTPS, backups, and upgrades.
8. [08 Architecture](docs/08-architecture.md): tunnel protocol, request pipeline, storage, and trust boundaries.
9. [09 Developing Modules](docs/09-developing-modules.md): building custom server plugins.

- [Module Catalog](docs/modules/README.md): individual guide and example for every module.
- [Reference](docs/reference.md): every setting and every HTTP endpoint.
- [Examples](docs/examples/README.md): runnable configs, one folder per scenario.

## Security

Serve `aperio-server` over HTTPS (built-in Let's Encrypt or a reverse proxy), give clients scoped tokens instead of the master token, and verify signed releases using [SECURITY.md](SECURITY.md#verifying-a-release). Report vulnerabilities [privately](https://github.com/co3moz/aperio/security/advisories/new).

## Contributing & License

Open-source and free to use. See [CONTRIBUTING.md](CONTRIBUTING.md) and [GitHub Issues](https://github.com/co3moz/aperio/issues).
