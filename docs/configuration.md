# Configuration

Understand the two configuration models in Aperio: layered `aperio.yaml` files for clients, and a runtime SQLite settings document (with a minimal boot environment) for the server.

## At a Glance

| Aspect | Client (`aperio-client`) | Server (`aperio-server`) |
| --- | --- | --- |
| **Primary source** | `./aperio.yaml` + `~/.aperio.yaml` + env + CLI flags | Database (`aperio.db`), changed via Dashboard or Admin API |
| **Boot environment** | Derived automatically for every scalar key (`APERIO_*`) | 10 boot-only variables (`BOOT_ENV`, e.g. `APERIO_SERVER_TOKEN`, `APERIO_MODULES`) |
| **Live reload** | File watcher reloads within ~5 s with graceful drain | Atomic snapshot swap on next request (boot-only keys report `restart_pending`) |
| **Validation** | `aperio-client check` | `aperio-server check <file>` |

## How It Works

```mermaid
flowchart LR
  subgraph Client Layers ["Client Precedence (Lowest to Highest)"]
    L1["~/.aperio.yaml"] --> L2["./aperio.yaml (+ include:)"] --> L3["Environment (APERIO_*)"] --> L4["CLI Flags"]
  end
  subgraph Server Lifecycle ["Server Settings"]
    B["Boot Env (BOOT_ENV)"] --> DB["aperio.db Settings Document"]
    I["APERIO_INIT_FILE (First Start Only)"] -.-> DB
    DB <--> API["Dashboard / PUT /aperio/api/settings"]
  end
```

- **Strict validation on both sides:** Unknown keys fail fast and suggest the likely spelling or the replacement key from earlier releases. Top-level client keys prefixed with `x-` are ignored so you can use YAML anchors.
- **Units:** Durations accept `250ms`, `30s`, `5m`, `2h`, `1d`; sizes accept `512KB`, `10MB`, `1GB`. Bare numbers parse as seconds or bytes.
- **Complete key catalogue:** Every setting on both sides is generated directly from the JSON Schemas in [Reference](reference.md).

## Quick Setup

1. **Seed a fresh server (`server-init.yaml`):**
   ```yaml
   settings:
     modules:
       enabled: ["@hardened", cache]
     proxy:
       trusted: [10.0.0.0/8]
     cache:
       enabled: true
   ```
   ```bash
   aperio-server check server-init.yaml
   APERIO_SERVER_TOKEN=apr_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
   ```
2. **Create a client config (`aperio.yaml`) or generate one with `init`:**
   ```bash
   aperio-client init 3000 --hostname app.example.com --access public
   aperio-client check
   # -> Reports winning layer per setting and verifies server, token, modules, and backend
   ```

## Client

### One name, three spellings

Every client setting has one canonical YAML key, and its environment variable and CLI flag derive from it automatically:

| Spelling | Rule | Example |
| --- | --- | --- |
| YAML key | `snake_case`, dotted inside a block | `server.token`, `health.interval` |
| Environment | `APERIO_` + uppercase key, dots as `_` | `APERIO_SERVER_TOKEN`, `APERIO_HEALTH_INTERVAL` |
| CLI flag | `--` + key, dots and `_` as `-` | `--server-token` |

- Keys under `defaults:` drop the prefix (`APERIO_TIMEOUT` sets `defaults.timeout`), and `log_level` uses bare `LOG_LEVEL`.
- Non-scalar values still work in env vars: lists are comma-separated (`APERIO_ALLOWED_IPS=10.0.0.0/8,203.0.113.7`), string maps use `k=v,k=v`, and blocks accept inline YAML (`APERIO_ACCESS='{method: basic, users: "admin:secret"}'`).
- Only entry maps (`services:`, `tunnels:`, `binds:`) and `include:` have no environment spelling.

### Layers

The client merges four layers from lowest to highest precedence:

**`~/.aperio.yaml` < `./aperio.yaml` < environment < command line**

Mappings merge key by key and scalars replace, so `~/.aperio.yaml` can hold shared `server.url` and `server.token` while each repository's `./aperio.yaml` defines its own services.

Files are **hot-reloaded** within ~5 seconds: new connections establish before old ones drain, and a syntax error keeps the previous valid configuration running with a warning. Startup-only keys (server dial options, identity, `otel_bridge`, `pid_file`, logging) log a notice if modified during a reload.

### A file

```yaml
# ~/.aperio.yaml (shared across projects)
server:
  url: https://tunnel.example.com
  token: ${APERIO_SERVER_TOKEN}
```

```yaml
# ./aperio.yaml
defaults:
  access: public
  timeout: 60s
services:
  web:
    target: http://localhost:3000
    hostname: app.example.com
    health:
      endpoint: /health
  api:
    target: http://localhost:4000
    hostname: api.example.com
    limits:
      concurrent_requests: 8
```

Always declare backends under `services:` keyed by their [handle](#names) (use `custom_name:` for human display labels). Entries inherit from `defaults:` and merge nested blocks (`health:`, `limits:`) field by field.

For a single service without a file, use a CLI or env one-liner (a bare port expands to `http://localhost:<port>`):

```bash
aperio-client 3000 --server-url https://tunnel.example.com \
  --server-token apr_xxxxxxxxxxxxxxxx --hostname app.example.com --access public
```

### Splitting a file and keeping secrets out of it

- **`include:`** loads files relative to the current file in order (later files win, the including file wins overall, max depth 5, cycles refused). Hot-reload watches every included file.
- **Variable expansion:** `${NAME}` and `${NAME:-default}` expand from the environment before YAML parsing. Unset variables with no default fail fast; bare `$NAME` is left untouched.
- **Secret audit:** `aperio-client check` warns whenever credentials (`token`, `psk`, `client_secret`, `password`, `api_key`, `device_key`, `secret`) are hardcoded instead of `${VAR}`.

### Kinds of service

Each entry under `services:` exposes one backend type:

| Key | Target Type | Notes |
| --- | --- | --- |
| `target:` | HTTP, HTTPS, `h2c://`/`h2://` (gRPC), or `unix://` socket | Standard reverse proxy |
| `serve:` | Local static directory | Built-in loopback file server, no external backend |
| `tcp_target:` | Raw TCP backend | Carried over dedicated tunnel stream |

#### Static files (`serve:`)

`aperio-client --serve ./dist` runs an internal loopback file server and exposes it through the tunnel:

- Supports `GET`/`HEAD`, directory `index.html`, streaming from disk, single `Range` (`206`), `If-Range`, and strong `ETag`.
- `serve_spa: true` routes unmatched HTML navigations to root `index.html` while keeping `404` for missing assets; `serve_404: ./dist/404.html` customizes non-SPA misses. Both apply to all `serve:` entries in the process.

> [!WARNING]
> Everything inside the served directory is published (including `.env` or `.git/`). Serve a clean build output directory such as `./dist`, never a repository root. Path traversal (`..`, backslashes, colons, escaping symlinks) is always blocked.

#### Reaching the target from the server (`server_side:`)

**Module:** `server-side` (optional).

When `aperio-server` can reach an internal target directly without traversing the client tunnel, set `server_side: true`:

```yaml
services:
  internal_api:
    target: http://10.0.0.5:8080
    hostname: api.example.com
    server_side: true
```

> [!IMPORTANT]
> Requires both `security.server_side_targets` on the server (unset permits nothing) and `allow_server_side` on the client's token. Disallowed targets are refused rather than falling back to the tunnel. See [Architecture](architecture.md#server-to-a-clients-target).

#### Start order

`depends_on: [db]` waits up to 60 s for named services to open a tunnel before starting (startup ordering only; unknown names and cycles fail fast), and `startup_delay: 2s` adds an explicit pause.

#### Editing headers

`headers.request` and `headers.response` support `add:` (replace) and `remove:` (strip). `security_headers: true` injects HSTS, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, and `Referrer-Policy` (or use a mapping to toggle individually and add `csp`). Explicit `headers:` rules override the preset.

### Declaring server modules (`requires:` and `modules:`)

Declare required or optional server modules at the top level and pass per-service module config under `services.<name>.modules:`:

```yaml
requires:
  - inbox
  - cache?optional

services:
  webhooks:
    target: http://localhost:3000
    hostname: hooks.example.com
    webhook_inbox: true
    modules:
      inbox:
        capture_headers: true
```

Modules listed in the server's `modules.on_demand` activate lazily during handshake; missing required modules reject with HTTP `424` and appear in the dashboard approval queue. See [Modules](modules.md).

### Commands

| Command | Purpose |
| --- | --- |
| `aperio-client` / `aperio-client 3000` | Run from config files and env, or expose a quick target |
| `aperio-client bind [NAME...]` | Bind remote TCP/UDP tunnels to local ports |
| `aperio-client init ...` | Render a one-liner into `aperio.yaml` (`--force`, `--stdout`) |
| `aperio-client check` | Validate config layers, server release, required modules, token, and targets |
| `aperio-client api <group> <action>` | Call Admin API endpoints (alias: `admin`) |
| `aperio-client login\|logout\|profile` | Manage saved server profiles and admin keys |
| `aperio-client completions SHELL` | Generate shell completion scripts |

| Common CLI Flag | Equivalent YAML Key |
| --- | --- |
| `--server-url`, `--server-token`, `--server-api-key` | `server.url`, `server.token`, `server.api_key` |
| `--server-ip-family`, `--server-proxy`, `--name`, `--client-id` | `server.ip_family`, `server.proxy`, `name`, `client_id` |
| positional target, `--serve`, `--hostname`, `--path` | single service `target`, `serve`, `hostname`, `path` |
| `--access`, `--allowed-ips`, `--priority`, `--pass-hostname` | `defaults.access`, `defaults.allowed_ips`, `defaults.priority`, `defaults.pass_hostname` |
| `--config FILE` | Override `./aperio.yaml` |

### When the server does not apply a setting

The client requests; the server and token decide. Whenever the server ignores or overrides a client setting, the client logs `The server says, about <service>: ...` once per connection (for example: unclaimed hostname, refused `access:` under `deny` or missing token permission, multi-client policy mismatch, disabled server cache, refused `server_side`, invalid `allowed_ips`, or dropped scaling/OTel declarations).

### Editor support

Attach the release JSON Schemas in VS Code (YAML extension) for autocomplete and inline docs:

```jsonc
{
  "yaml.schemas": {
    "https://github.com/co3moz/aperio/releases/latest/download/aperio-client.schema.json": ["aperio.yaml"],
    "https://github.com/co3moz/aperio/releases/latest/download/aperio-server.schema.json": ["server-init.yaml"]
  }
}
```

## Server

### Boot environment

`aperio-server` reads only these 10 variables before opening its database. Any removed variable from older releases fails fast naming its `ServerSettings` replacement:

| Variable | Description | Default |
| --- | --- | --- |
| `APERIO_SERVER_TOKEN` | **Required.** Master token for clients and built-in `aperio` admin login. | |
| `HOST` | Bind address. | `0.0.0.0` |
| `PORT` | Listen port. | `8080` |
| `APERIO_DATA_DIR` | Directory for `aperio.db`, `modules/`, `cache/`, `tls/`, `audit.jsonl`, metrics token. | `./data` |
| `LOG_LEVEL` | `error`, `warn`, `info`, `debug`, or `trace`. | `info` |
| `APERIO_REUSEPORT` | `1` binds with `SO_REUSEPORT` for zero-downtime restarts. | `0` |
| `APERIO_BACKUP_KEY` | 64 hex chars or base64 of 32 bytes to encrypt database snapshots. | |
| `APERIO_BACKUP_KEY_FILE` | File holding the backup key (refused inside `backup.dir`). | |
| `APERIO_INIT_FILE` | First-start settings document applied once to an empty database. | |
| `APERIO_MODULES` | Comma-separated module IDs or `@meta-packs` enabled at startup. | |

### Changing a setting

Settings use dotted paths (`proxy.trusted`, `cache.enabled`, `limits.request_body`) edited via **Settings**, `GET`/`PUT /aperio/api/settings`, or `POST /aperio/api/import`:

- **Immediate apply:** Most settings take effect on the next request and audit as `settings_updated`. Startup-only sections (`dashboard.enabled`, `dashboard.webauthn`, `oidc`, `metrics.enabled`, `otel`, `logging.access_log`, `outbound.proxy`, `outbound.no_proxy`, `edge.token`, `backup`, `tls`) report `restart_pending`.
- **Security paths:** Paths controlling access or outbound steering require `*: admin` and a recent dashboard sign-in (last 10 minutes), auditing additionally as `settings_security_changed`.
- **Masked secrets:** Credentials always read back as `********`; writing `********` back preserves the stored secret.

### The first start

When `APERIO_DATA_DIR` has no stored settings yet, `APERIO_INIT_FILE` seeds `settings:` (plus optional `tokens`, `users`, `organizations`, `webhooks`, `scaling`, `exposes`). It supports `include:` and `${VAR}` like client files and is consulted **only once** so the file and database never drift.

### Keeping settings in git

```bash
# Export non-default settings
curl -fsS -b cookies.txt "https://tunnel.example.com/aperio/api/export?include=settings" > aperio-settings.json
# Validate offline
aperio-server check aperio-settings.json
# Apply to a running server
curl -fsS -b cookies.txt -H 'Content-Type: application/json' \
  --data @aperio-settings.json https://tunnel.example.com/aperio/api/import
```

### The `aperio-server` command

| Command | Purpose |
| --- | --- |
| `aperio-server` (`run`) | Start the server |
| `aperio-server settings show [--full] [--json]` | Print stored settings (diff from defaults unless `--full`) |
| `aperio-server settings reset [path]` | Reset one setting, section, or all settings (stopped server) |
| `aperio-server apply FILE` / `check FILE` | Persist settings offline or validate a settings document |
| `aperio-server schema` | Print the server JSON Schema |
| `aperio-server module list\|packs\|enable\|disable\|on-demand\|install\|remove` | Manage official and dynamic modules |
| `aperio-server audit verify` | Verify the audit log hash chain |
| `aperio-server backup decrypt IN [OUT]` | Decrypt an encrypted database snapshot |
| `aperio-server admin create-key\|list-keys\|revoke-key` | Manage programmatic admin keys (works live) |

> [!TIP]
> Locked yourself out with `security.admin_allowed_ips` or `dashboard.hostname`? Stop the server and run `aperio-server settings reset security.admin_allowed_ips`.

### Sites

**Module:** `sites` (optional; `waf`, `rate_limit`, `canary`, and `maintenance` fields use their respective modules).

`sites` defines server-owned behavior per hostname (exact, `*.example.com`, `*-pi.example.com`, or `*`) and optional segment-boundary `path`:

```yaml
sites:
  - hostname: "*"
    headers:
      response: {remove: [Server]}
    waf:
      - path: "^/\\.git"
  - hostname: old.example.com
    redirect: {url: https://new.example.com, permanent: true, preserve_path: true}
  - hostname: app.example.com
    fallback: {url: https://status.example.com}
    maintenance:
      - {from: "02:00", to: "04:00", days: [sun], tz: Europe/Istanbul}
  - hostname: app.example.com
    path: /login
    rate_limit: {rps: 5, burst: 10}
```

Most settings inherit from the **most specific** matching site (exact host > pattern > `*`, then longest path, then order). `headers`, `waf`, and `maintenance` **accumulate** across all matching sites so narrower rules cannot bypass `*`.

| Field | Effect |
| --- | --- |
| `access` | Visitor gate overriding any client `access:` on that hostname |
| `redirect` / `respond` | Server-only static answer (cannot combine with proxy-side fields on the same entry) |
| `timeout` / `headers` | Per-site response timeout or request/response header edits |
| `rate_limit` / `waf` | Aggregate site RPS cap (`429`) or regex/body firewall rules (`403`/`413`) |
| `canary` | Weighted or header-triggered split to another service ([Canary releases](traffic.md#canary-releases)) |
| `fallback` / `pages` / `maintenance` | Host-wide (no `path`) offline redirect, custom `504`/`503` HTML, or scheduled windows |

### Names

Organizations, services, and tunnels use immutable **handles**: lowercase `a-z`, `0-9`, and `_` up to 64 characters. Put human-readable display text in `custom_name:`, which can change at any time without breaking references.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Server refuses to start naming an old env var | Legacy pre-0.13 environment variable still set | Move it into `server-init.yaml` or **Settings**; keep only `BOOT_ENV` variables |
| Changes in `server-init.yaml` have no effect on restart | `APERIO_INIT_FILE` is read only when `aperio.db` has no settings | Update via Dashboard, `PUT /aperio/api/settings`, or `aperio-server apply` |
| Client ignores a file change | Env var or CLI flag overrides `./aperio.yaml`, or key is startup-only | Run `aperio-client check` to see which layer won |
| Unknown key error on startup | Typo or removed key | Follow the suggested key name in the error output |

## Examples and Next Steps

- **Runnable examples:** [`simple`](examples/simple/), [`multiple_services`](examples/multiple_services/), [`modules`](examples/modules/), [`headers`](examples/headers/), [`static_site`](examples/static_site/), [`routes`](examples/routes/), [`traffic_rules`](examples/traffic_rules/).
- **Related guides:** [Reference](reference.md) for every setting key and default; [Modules](modules.md) for dynamic module configuration.
