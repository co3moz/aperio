# Operations

Run Aperio day to day using the adaptive embedded dashboard, the `aperio-client api` CLI, maintenance switches, and data lifecycle controls.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Base (dashboard shell, explain, export/import, Admin API) + Default-enabled (`inspector`, `stats`, `topology`, `tunnels`) + Optional (`maintenance`, `inbox`, `analytics`, `ops-data`) |
| **Meta-pack** | `@starter`, `@saas` (`ops-data`), `@observability` (`analytics`) |
| **Configured via** | Dashboard at `/aperio`, `aperio-client api`, `GET`/`POST /aperio/api/export\|import` |
| **Primary commands** | `aperio-client login`, `aperio-client api <group> <action>`, `aperio-server backup decrypt` |

## How It Works

- **Capability-driven UI:** On load, `/aperio` fetches `GET /aperio/api/capabilities` and adapts its sidebar, settings panes, and custom module views to active modules. Disabled modules stay completely hidden.
- **API-first parity:** Every dashboard action maps directly to `/aperio/api/*` (documented live at `/aperio/api/openapi.json` and callable from `aperio-client api`).
- **Command palette:** Press `Ctrl`/`⌘`+`K` anywhere in the dashboard to jump to pages or search server settings alongside their live values.

## Quick Setup

1. **Authenticate the CLI once (stores an admin key in `~/.aperio/profiles.yaml`):**
   ```bash
   printf '%s' "$APERIO_SERVER_TOKEN" | aperio-client login --server-url https://tunnel.example.com --password -
   aperio-client api capabilities
   aperio-client api explain app.example.com --path /api
   ```
2. **Switch profiles or revoke on logout:**
   ```bash
   aperio-client profile use staging
   aperio-client logout
   ```

## The Dashboard

Served at `/aperio` on every hostname the server answers (compiled directly into `aperio-server`). Sign in as `aperio` with `APERIO_SERVER_TOKEN` or as a [named user](tokens-and-organizations.md#signing-in-to-the-dashboard).

### Live Overview

![Overview: stat tiles and the live request-rate chart](images/dashboard-overview.png)

Shows connected clients, live request rate, latency, and daily traffic over Server-Sent Events (`/aperio/api/stream`, with polling fallback). History spans 1 minute (browser), 15 minutes, 2 hours, or 24 hours. The **bell** streams organization-scoped server notifications in real time.

### Clients

![Clients table: binds, health, version, and the uptime panel](images/dashboard-clients.png)

Displays every connection with hostnames, health (`BACKEND DOWN` badge on probe failure), last heartbeat, version, and priority tier:

- **Effective configuration:** Click a row to view the merged YAML showing what the client requested vs what the server applied (clamped pools, divided bandwidth, ignored cache).
- **Kill switch:** Pulls a client out of routing immediately without dropping its WebSocket.
- **Uptime panel:** Tracks up, degraded, and down percentages over today, 7 days, and 30 days (retained 60 days).

### Live Traffic

![Live traffic table with latency percentiles and a status mix bar](images/dashboard-traffic.png)

Live request feed with latency percentiles, status breakdown, filters, and a `tail -f`-style **Console** mode.

- **Request inspector (`inspector` module, default-enabled):** Click any request to inspect headers, body previews (up to 64 KB each way, secrets redacted unless `inspector.redact: false`), stage waterfall, one-click **Replay** (sends original unredacted payload), **Copy as cURL**, and **HAR export**. Keeps the newest 50 captures fairly shared across orgs. Disable `inspector` in production to eliminate body-capture overhead.
  ![Request inspector: headers, body, timeline waterfall, replay and cURL](images/dashboard-inspector.png)
- **Webhook inbox (`inbox` module, optional):** Persists the newest 500 `POST` requests on services with `webhook_inbox: true` so failed deliveries can be inspected and **re-fired** once the backend recovers.

### Topology

![Topology map: routes, tunnel clients, and backends](images/dashboard-topology.png)

**Module:** `topology` (default-enabled).

Interactive routing graph linking public routes, server-only sites, public listeners, offline token-granted binds, connected clients, bound peer tunnels, and backends.

**Explain a request** simulates proxy evaluation for any hostname and path without sending traffic, highlighting the deciding stage (maintenance, site answer, WAF, rate limit, gate, routing, fallback) and explaining why excluded clients did not match (`aperio-client api explain app.example.com --path /api`).

![Explain: the decision chain for a request nobody sent, with the deciding stage marked](images/dashboard-explain.png)

### Breakdown

**Module:** `stats` (default-enabled), extended by `analytics` (optional).

Traffic history, top tokens and hostnames, daily/monthly bandwidth, 30-minute route trends, slowest endpoints by p95, and per-stage latency anomalies. The server admin's **Server Health** page adds process memory, SQLite size, and two-tier cache statistics (RAM + persistent disk).

### Maintenance

![Maintenance: the per-hostname 503 switch, with each flag's reason and when it lifts](images/dashboard-maintenance.png)

**Module:** `maintenance` (optional).

Return `503` for an exact hostname, `*.example.com`, `*-pi.example.com`, or `*` (master only) while clients stay connected, with a custom reason and optional TTL (`Retry-After`):

```bash
aperio-client api maintenance on '*.example.com' --reason "database migration" --ttl 1800
```

Manual flags live in memory and clear on restart; for recurring schedules, configure `maintenance` windows on a [site](configuration.md#sites).

### Settings

![The settings dialog, open over the page underneath rather than replacing it](images/dashboard-settings.png)

Modal dialog with panes for **Server Settings** (schema-driven form), **Modules** (enable/disable/on-demand toggles, `@meta-packs`, and pending client approval queue), **Organizations**, **Users** (admin keys and live sessions), **Webhooks**, **Webhook Inbox**, **Messages**, and **Export & Import**. Security paths require a recent sign-in; startup-only settings flag **restart pending** after save.

### Tools

- **Audit Log:** Organization-scoped live audit viewer and CSV export.
- **API Explorer:** Embedded OpenAPI try-it console backed by your current session.
- **Config Builder:** Schema-driven visual editor for `aperio.yaml` and `server-init.yaml` that preserves unknown YAML comments/keys on round-trip.

## The Admin API from the Command Line

`aperio-client api` (alias `admin`) wraps `/aperio/api/*`, prints JSON, and exits non-zero on failure. Credentials resolve in order: `--server-api-key` / `APERIO_SERVER_API_KEY` / `server.api_key` > active profile (`~/.aperio/profiles.yaml`). Non-server-admins store a key given to them via `aperio-client login --server-url URL --key -`.

| Group | Commands |
| --- | --- |
| **Modules** | `capabilities`, `modules list\|mode` |
| **Links and tokens** | `share`, `token list\|create\|update\|rotate\|revoke\|refresh`, `tunnel create\|delete` |
| **Live state** | `client enable\|disable\|config`, `maintenance list\|on\|off`, `cache stats\|purge` |
| **People and tenants** | `user ...`, `org ...`, `admin-key ...` |
| **Events** | `webhook list\|create\|delete\|deliveries\|redeliver\|test`, `inbox ...`, `publish`, `subscribers` |
| **Reports** | `stats`, `history`, `uptime`, `logs`, `topology`, `slow-endpoints`, `bandwidth`, `route-trends`, `stage-stats`, `self-health`, `activity`, `explain`, `audit list\|verify`, `audit-csv`, `traffic-csv`, `request show\|replay` |
| **Server** | `settings get\|set`, `export`, `import`, `purge`, `scaling list\|disarm`, `expose ...`, `edge-traefik`, `edge-ask`, `schema`, `openapi`, `health` |

```bash
aperio-client api cache purge --hostname app.example.com --path-prefix /assets/
aperio-client api modules mode inbox enabled
```

Run `aperio-client api <group> --help` for flags, and `aperio-client completions bash|zsh|fish|elvish|powershell` for shell completion.

## The Server's Data

All persistent state lives under `APERIO_DATA_DIR`:

| Path | Contents |
| --- | --- |
| `aperio.db` | SQLite WAL store: settings, tokens, users, sessions, orgs, webhooks, inbox, statistics, `module_kv` |
| `audit.jsonl` | Tamper-evident hash-chained audit log |
| `modules/` | Installed dynamic module binaries (`.so`, `.dylib`, `.dll`) and `.sha256` sidecars |
| `cache/` | Persistent disk cache (`index.db` + two-level hashed body shards) when `cache.persistent.enabled` is on |
| `tls/` | ACME account and issued certificates when `tls.acme.enabled` is on |

- **Export and import (Base):** `GET /aperio/api/export` dumps configuration sections by default (`settings`, `tokens`, `webhooks`, `users`, `organizations`, `scaling`, `exposes`), plus optional `statistics`, `uptime`, `activity`, `inbox`, `admin_keys`. `POST /aperio/api/import` replaces only included sections. Both require `*: admin`; sessions and `audit.jsonl` never export.
- **Backups (`ops-data` module):** `backup.interval`, `backup.dir`, and `backup.keep` write periodic SQLite snapshots (encrypted when `APERIO_BACKUP_KEY` is set; decrypt with `aperio-server backup decrypt`).
- **Retention (`ops-data` module):** `retention.captures`, `retention.access_log`, `retention.audit`, and `retention.stats` prune old data at boot and hourly. `retention.db_max_size` warns at 90% (`disk_usage_warning`) and prunes + vacuums past 100%. Statistics natively keep 60 days, 26 weeks, 24 months, and 10 years.
- **Right-to-erasure (`ops-data` module):** `POST /aperio/api/purge` (`aperio-client api purge --hostname|--token-name|--ip`) wipes matching logs, captures, stats aggregates, cache entries, and access-log lines, audited as `data_purged`.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Expected sidebar page is missing | Backing module (`tunnels`, `topology`, `maintenance`, `scaling`, `share-links`) is disabled | Enable it in **Settings -> Modules** or via `aperio-server module enable` |
| Saving a security setting asks to re-authenticate | Dashboard session sign-in is older than 10 minutes | Re-authenticate when prompted (requires `*: admin`) |
| `aperio-client api` returns `401` or `403` | Expired/revoked admin key or insufficient org/role scope | Run `aperio-client login` or mint a key with the required `--org` and `--role` |
| Setting saved but behavior unchanged | Startup-only setting flagged `restart_pending` | Restart `aperio-server` cleanly (`APERIO_REUSEPORT=1` for zero downtime) |

## Examples and Next Steps

- **Runnable examples:** [`modules`](examples/modules/) (module lifecycle management), [`observability`](examples/observability/) (metrics, traces, alerts, audit).
- **Related guides:** [Observability](observability.md) for Prometheus, OTel, alerts, and webhooks; [Deployment](deployment.md#restoring-a-backup) for snapshot recovery.
