# 02. Configuration

Clients are configured with a YAML file (`aperio.yaml`) plus environment variables and CLI flags. The server reads only a tiny boot environment and keeps every other setting in its database, edited live from the dashboard or API.

## Client Configuration

### Writing `aperio.yaml`

Put `aperio.yaml` next to your project (or generate one with `aperio-client init 3000 --hostname app.example.com --access public`):

```yaml
server:
  url: https://tunnel.example.com
  token: ${APERIO_SERVER_TOKEN}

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

- Every service sits under `services:` keyed by its [handle](#names) (use `custom_name:` for display labels).
- Nested blocks (`health:`, `limits:`) merge field by field with `defaults:`.
- Saving `aperio.yaml` **hot-reloads** within ~5 seconds and touches only what the edit changed; see [What a Reload Touches](#what-a-reload-touches).
- Durations accept `250ms`, `30s`, `5m`, `2h`, `1d`; sizes accept `512KB`, `10MB`, `1GB`.

### Layers and Includes

The client merges four layers from lowest to highest priority:

**`~/.aperio.yaml` < `./aperio.yaml` < environment < CLI flags**

- Keep shared `server.url` and `server.token` in `~/.aperio.yaml` and per-project `services:` in `./aperio.yaml`.
- Split large files with `include: [shared/defaults.yaml, services/prod.yaml]` (max depth 5; hot-reload watches included files).
- Expand secrets from the environment with `${VAR}` or `${VAR:-default}` (bare `$VAR` is untouched). `aperio-client check` warns if secrets are hardcoded.

### What a Reload Touches

The client compares the edited file with what is running, and logs what it found (`added shop; changed admin`).

| The edit | What happens |
| :--- | :--- |
| A comment, spacing, the order of services | Nothing. |
| A service is added | It joins the connection that is up, or gets one of its own when it [does not share](05-traffic-and-tunnels.md#connections-and-pooling). |
| A service is changed | New requests and sockets use the new settings. What is already open carries on as it was opened. |
| A service or tunnel is removed | Its traffic stops at once, and what is open on it has `reload_drain` (default `10s`) to finish. |
| Something a connection is opened with: `server.url`, `server.token`, `max_message_size`, `connections`, a newly required module | A new connection is opened. The old one serves until the new one is up, then takes nothing new and closes when what is open on it has finished. |
| The file does not parse, or a setting is not valid | The previous configuration keeps running, and the log says what is wrong. |
| The server refuses the new connection (a wrong token, a missing module) | The previous configuration keeps serving, and the client goes on trying. |

- Clearing a service's `path` or its last `hostname`, or changing or removing its `limits.concurrent_requests`, moves that one service to a new connection. So does going from one service to several, or back, because a single service has a connection pool of its own.
- A tighter `access` or `allowed_ips` applies to new visitors. It does not close WebSockets that are already open; to do that, remove the service or restart the client.
- `reload_drain`, when written, also limits how long a replaced connection may stay open. Without it the connection stays as long as something is open on it, and counts towards the server's `limits.tunnels`.
- `client_id`, the device key, `log_level`, `log_format`, `pid_file`, `otel_bridge` and the `server` keys `ip_family`, `proxy`, `min_tls_version` and `tls_cipher_suites` are read once at startup; the log names the ones an edit changed.

### One Name, Three Spellings

Every scalar client key derives its environment variable and CLI flag automatically:

| YAML Key | Environment Variable | CLI Flag |
| --- | --- | --- |
| `server.token` | `APERIO_SERVER_TOKEN` | `--server-token` |
| `defaults.timeout` | `APERIO_TIMEOUT` (`defaults.` prefix dropped) | `--timeout` |
| `health.interval` | `APERIO_HEALTH_INTERVAL` | `--health-interval` |
| `log_level` | `LOG_LEVEL` | `--log-level` |

Lists use commas (`APERIO_ALLOWED_IPS=10.0.0.0/8,203.0.113.7`), string maps use `k=v`, and blocks accept inline YAML. Only entry maps (`services:`, `tunnels:`, `binds:`) and `include:` require a file.

### Service Types

| Key | Exposes | Notes |
| --- | --- | --- |
| `target:` | `http://`, `https://`, `h2c://`, `h2://` (gRPC), or `unix://` | Standard backend proxy |
| `serve:` | Local static directory | Built-in loopback file server (`Range`, `ETag`, `index.html`) |
| `tcp_target:` | Raw TCP backend | Dedicated tunnel stream |

#### Static Files (`serve:`)

`aperio-client --serve ./dist` serves a folder directly with no external web server. Set `serve_spa: true` for client-side routers (`index.html` fallback on HTML navigations, `404` for missing assets) and `serve_404: ./dist/404.html` for custom error pages. At the top level they apply to every folder of the client; a service can write its own.

> [!WARNING]
> Everything inside the `serve:` folder is public, including `.env` or `.git/`. Serve a clean build folder like `./dist`. Path traversal (`..`, escaping symlinks) is always blocked.

#### Reaching the Target from the Server (`server_side:`)

Set `server_side: true` on a service when `aperio-server` can dial the target directly instead of routing through the client. [Built in](modules/transport-and-routing.md#server-side): it takes the target listed in `security.server_side_targets` and `allow_server_side` on the token.

#### Start Order

`depends_on: [db]` waits up to 60 s for named services to come up before starting; `startup_delay: 2s` adds a fixed delay.

#### Editing Headers

```yaml
defaults:
  headers:
    request:
      add: { X-Forwarded-Env: staging }
    response:
      remove: [Server, X-Powered-By]
  security_headers: true   # HSTS, X-Frame-Options, nosniff, Referrer-Policy (or map + csp)
```

Explicit `headers:` rules win over `security_headers`.

### Useful Client Commands

```bash
aperio-client check                    # Validate config layers, server version, modules, token, targets
aperio-client check --config-only      # Only the configuration: no server, no token, no connection
aperio-client init 3000 --hostname app.example.com --access public
aperio-client completions bash          # or zsh, fish, elvish, powershell
```

Whenever the server ignores or overrides a client request (unclaimed hostname, missing token permission, policy mismatch), the client logs `The server says, about <service>: ...` once per connection.

Attach editor autocomplete in `.vscode/settings.json`:

```jsonc
{
  "yaml.schemas": {
    "https://github.com/co3moz/aperio/releases/latest/download/aperio-client.schema.json": ["aperio.yaml"]
  }
}
```

`aperio-server.schema.json` describes the settings themselves, which is what sits *under* `settings:` in a `server-init.yaml`. Attached to that file, an editor marks `settings:` as unknown, so validate it with `aperio-server check server-init.yaml` instead.

### Running the Client from Another Program

With `--events` the client reports to a program instead of a person, one JSON object a line on stdout. The log goes to stderr.

```bash
aperio-client --events --config aperio.yaml
```

| `event` | Meaning | Fields |
| --- | --- | --- |
| `configured` | The configuration in force, at the start and after a reload | `version`, `services` (`name`, `hostnames`) |
| `config_rejected` | The configuration cannot be used. After a reload the previous one goes on; at the start the client ends | `message` |
| `connecting` | A connection is being opened | `services`, `server` |
| `up`, `down` | Visitors reach the service, or no longer do | `service` |
| `hostname_assigned` | The server gave the connection a hostname (`routing.random_subdomain`) | `services`, `hostname` |
| `refused` | It could not connect, and tries again | `services`, `reason`, `message` |
| `notice` | Something the server says about this configuration | `service`, `message` |
| `requests` | The answer to the command `requests`: the last 200, oldest first | `requests` (`id`, `service`, `at`, `method`, `path`, `visitor`, `status`, `took`) |

With `aperio-client --events bind` the events are about [tunnels bound on this computer](05-traffic-and-tunnels.md#part-2-private-tcpudp-tunnels). It looks for them every ten seconds, so a tunnel whose client connects later is bound then.

| `event` | Meaning | Fields |
| --- | --- | --- |
| `binding` | The tunnels to bind, at the start and after a reload | `version`, `tunnels` |
| `bound` | Programs on this computer reach the tunnel at this address | `tunnel`, `address`, `port` |
| `unbound` | They do not, and it is tried again | `tunnel`, `reason`, `message` |

`reason` is one of `token`, `full`, `release`, `modules`, `access`, `answer` (another HTTP answer) and `unreachable`. For a tunnel it can also be `missing` (none of that name that the token may bind), `offline` (no client to serve it) and `port` (the local port is taken). Ignore events and fields you do not know; later releases may add some.

- **Commands** go to stdin, one a line: `reload` reads the configuration file now instead of within five seconds, `stop` finishes what is open and exits (with `bind`, it exits at once), `requests` asks for the last requests. What the server answers from its cache does not reach the client and is not among them.
- **The end of stdin stops the client too**, so it is gone when the program that started it is.
- **`aperio-client --events check`** tries the server and the token once. It prints `accepted` or `refused`, with the server's release as `server_version`, and exits with `0` or `1`.
- **`aperio-client --events check --config-only`** connects to nothing. It prints `configured` when a client would start with the configuration, else `config_rejected`.
- **`aperio-client --events expose <tunnel>`** opens a [public port](05-traffic-and-tunnels.md#public-listeners) and prints `exposed` (`expose`: `host`, `tunnel`, `protocol`, `port`, `listening`, `error`). `--close` prints `expose_closed`, `--list` prints `exposes`, and a server that says no is `expose_refused` with its word for why as `reason`.
- **`aperio-client --events bind --list`** prints what the token may bind as one `tunnels` event, or `refused`, and exits the same way.

## Server Configuration

### Boot Environment

The server reads only these variables before opening `aperio.db` (older removed variables fail fast naming their replacement):

| Variable | Description | Default |
| --- | --- | --- |
| `APERIO_SERVER_TOKEN` | **Required.** Master token for clients and `aperio` admin login. | |
| `HOST` / `PORT` | Bind address and port. | `0.0.0.0` / `8080` |
| `APERIO_DATA_DIR` | Data directory (`aperio.db`, `audit.jsonl`, `cache/`, `tls/`). | `./data` |
| `LOG_LEVEL` | `error`, `warn`, `info`, `debug`, or `trace`. | `info` |
| `APERIO_REUSEPORT` | `1` enables `SO_REUSEPORT` for zero-downtime restarts. | `0` |
| `APERIO_BACKUP_KEY` / `_FILE` | 32-byte key (64 hex or base64) encrypting database backups. | |
| `APERIO_INIT_FILE` | First-start settings file applied once to an empty database. | |

### Changing a Setting

Runtime settings live in `aperio.db` and use dotted paths (`proxy.trusted`, `cache.enabled`, `limits.request_body`). Edit them in **Settings** in the dashboard, via `GET`/`PUT /aperio/api/settings`, or via `POST /aperio/api/import`:

- Most changes apply on the next request. Startup-only sections (`tls`, `oidc`, `metrics.enabled`, `otel`, `backup`, `edge.token`, `dashboard.enabled`, `dashboard.webauthn`, `logging.access_log`, `outbound.proxy`) save and report `restart_pending`.
- Security-sensitive paths require `*: admin` and a sign-in within the last 10 minutes.
- Secrets read back as `********`; writing `********` keeps the stored secret.

### The First Start

When `APERIO_DATA_DIR` is empty, `APERIO_INIT_FILE` seeds `settings:` (plus optional `tokens`, `users`, `organizations`, `webhooks`, `scaling`, `exposes`). It supports `include:` and `${VAR}` and is read **only once**, so the database remains the single source of truth afterward.

```bash
aperio-server check server-init.yaml
APERIO_SERVER_TOKEN=apr_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
```

### Server CLI

```bash
aperio-server settings show                 # What differs from the defaults; --full for all, --json
aperio-server settings reset security       # One setting, a section, or all of them
aperio-server apply server-init.yaml        # Replace the settings with a document's
aperio-server check server-init.yaml        # Validate a document
aperio-server schema                        # Print the settings' JSON Schema
aperio-server module list                   # Also enable, disable, on-demand, install, remove
aperio-server admin list-keys               # Also create-key, revoke-key
```

These work on the database in `APERIO_DATA_DIR`. A running server reads settings and modules changed this way at its next start, and admin keys within a second. `settings reset` is the way back in when a setting has locked you out.

### Sites

Define hostname- or path-specific rules on the server (exact host, `*.example.com`, `*-pi.example.com`, or `*`):

```yaml
settings:
  sites:
    - hostname: old.example.com
      redirect: { url: https://new.example.com, permanent: true, preserve_path: true }
    - hostname: app.example.com
      path: /login
      rate_limit: { rps: 5, burst: 10 }
```

The most specific matching site wins for `access`, `redirect`, `respond`, `timeout`, `rate_limit`, `canary`, `fallback`, and `pages`; `headers`, `waf`, and `maintenance` accumulate across all matching sites. See the [`sites`](modules/transport-and-routing.md#sites) module guide for full examples.

### Names

Organizations, services, and tunnels use immutable **handles**: lowercase `a-z`, `0-9`, and `_` (max 64 chars). Display labels go in `custom_name:`.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| Editing `server-init.yaml` has no effect on restart | `APERIO_INIT_FILE` runs only on an empty DB; use Dashboard, `/aperio/api/import`, or `aperio-server apply` |
| Client ignores a key in `aperio.yaml` | Run `aperio-client check` to see if an env var or CLI flag overrode it |
| Locked out by `security.admin_allowed_ips` | Stop server and run `aperio-server settings reset security.admin_allowed_ips` |

---

**Previous:** [01. Getting Started](01-getting-started.md) | **Next:** [03. Modules](03-modules.md) (turning optional features on and off)
