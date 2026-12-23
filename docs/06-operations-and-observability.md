# 06. Operations and Observability

Operate Aperio day to day with the adaptive dashboard and CLI, monitor traffic with Prometheus, OpenTelemetry, alerts, logs, audit chains, and webhooks, and integrate with pub/sub, autoscaling, or edge proxies.

## Part 1: The Dashboard

Open `/aperio` on any hostname the server serves and sign in as `aperio` (master token) or as a named user. Press `Ctrl`/`⌘`+`K` to jump to any page or setting. Pages tied to disabled modules stay hidden automatically.

### Live Overview

![Overview: stat tiles and the live request-rate chart](images/dashboard-overview.png)

Real-time clients, request rate, latency, and daily traffic over SSE (`/aperio/api/stream`), plus the **bell** for org-scoped server notifications.

### Clients

![Clients table: binds, health, version, and the uptime panel](images/dashboard-clients.png)

Shows hostnames, health (`BACKEND DOWN`), heartbeat RTT, effective merged YAML config, a **kill switch** (pull out of routing without disconnecting), and 30-day **Uptime** bars.

### Live Traffic

![Live traffic table with latency percentiles and a status mix bar](images/dashboard-traffic.png)

Streaming request table, latency percentiles, and `tail -f`-style **Console**.

- **Request inspector** ([`inspector`](modules/starter.md#inspector), built in): inspect headers, 64 KB body previews (redacted unless `inspector.redact: false`), stage waterfall, one-click **Replay**, **Copy as cURL**, and **HAR**. Disable in high-load production to save CPU/RAM.
  ![Request inspector: headers, body, timeline waterfall, replay and cURL](images/dashboard-inspector.png)
- **Webhook inbox** ([`inbox`](modules/observability-and-automation.md#inbox)): persists the newest 500 `POST`s on `webhook_inbox: true` services for inspection and **Re-fire**.

### Topology

![Topology map: routes, tunnel clients, and backends](images/dashboard-topology.png)

Live map of routes, sites, public listeners, clients, bound tunnels, and backends ([`topology`](modules/starter.md#topology)). Includes **Explain** (`aperio-client api explain app.example.com --path /api`), which simulates proxy routing without sending a request:

![Explain: the decision chain for a request nobody sent, with the deciding stage marked](images/dashboard-explain.png)

### Breakdown

![The Breakdown page: traffic by token and hostname, route trends and per-stage latencies](images/dashboard-breakdown.png)

Traffic history, top tokens/hostnames, bandwidth ([`stats`](modules/starter.md#stats)), route trends, slowest p95 endpoints, stage latency anomalies ([`analytics`](modules/observability-and-automation.md#analytics)), and **Server Health** (memory, SQLite size, two-tier cache stats).

### Maintenance

![Maintenance: the per-hostname 503 switch, with each flag's reason and when it lifts](images/dashboard-maintenance.png)

Per-hostname `503` toggle with reason and TTL ([`maintenance`](modules/transport-and-routing.md#maintenance)): `aperio-client api maintenance on '*.example.com' --reason "migration" --ttl 1800`.

### Settings

![The settings dialog, open over the page underneath rather than replacing it](images/dashboard-settings.png)

Modal dialog with **Server Settings**, **Modules** (individual module toggles, detail sheet, pending client approvals), **Organizations**, **Users**, **Webhooks**, **Webhook Inbox**, **Messages**, and **Export & Import**.

### Tools

- **Audit Log:** Organization-scoped event search and CSV export.
- **API Explorer:** Embedded OpenAPI try-it console.
- **Config Builder:** Visual editor for `aperio.yaml` and `server-init.yaml`.

## Part 2: Admin CLI and Server Data

Every dashboard action is available via `aperio-client api <group> <action>` (prints JSON, exits non-zero on error):

```bash
printf '%s' "$APERIO_SERVER_TOKEN" | aperio-client login --server-url https://tunnel.example.com --password -
aperio-client api capabilities
aperio-client api modules list
aperio-client api token list
aperio-client api cache purge --hostname app.example.com
```

### The Server's Data

Everything persists in `APERIO_DATA_DIR`: `aperio.db` (settings, tokens, users, sessions, orgs, webhooks, inbox, stats), `audit.jsonl`, `cache/` (persistent disk cache), and `tls/` (ACME certs).

- **Export / Import (built-in):** `aperio-client api export` / `import` moves configuration between servers (`*: admin`).
- **Scheduled backups, retention, and GDPR erasure:** See [`ops-data`](modules/observability-and-automation.md#ops-data).

## Part 3: Metrics, Logs, Traces, Alerts, and Webhooks

- **Prometheus metrics (built-in):** Enable `metrics.enabled: true` (restart required) to scrape `/aperio/metrics?token=<metrics-token>`. Key families: `aperio_requests_*`, `aperio_request_duration_seconds`, `aperio_connected_clients`, `aperio_token_*`, `aperio_hostname_*`, `aperio_rate_limited_total{limit}`, `aperio_messages_*`, `aperio_expose_*`. Add up to 8 static labels per service with `metrics_labels: { env: prod }`.
- **Access logs:** Structured `aperio_access` events on stdout (plus recent 100 via `GET /aperio/api/logs`). For JSONL file logging (built in), see [`logging-audit`](modules/observability-and-automation.md#logging-audit).
- **OpenTelemetry traces & client bridge:** See [`otel`](modules/observability-and-automation.md#otel).
- **Threshold alerts and custom rules:** See [`alerts`](modules/observability-and-automation.md#alerts) ([Your own rules](#your-own-rules)).
- **Outbound webhooks (JSON, Slack, Discord, Teams, HMAC signing):** See [`webhooks`](modules/observability-and-automation.md#webhooks).

### Your Own Rules

With the [`alerts`](modules/observability-and-automation.md#alerts) module enabled, add custom threshold rules under `alerts.rules:` (`connected_clients`, `pending_requests`, `store_bytes`, or Linux `rss_bytes`):

```yaml
settings:
  alerts:
    error_rate: 0.05
    window: 5m
    min_requests: 20
    client_down: 2m
    rules:
      - name: disk_filling
        metric: store_bytes
        above: 536870912
        for: 300
```

### Audit Log Catalogue

Hash-chained in `audit.jsonl` (verify with `aperio-server audit verify`, search via `GET /aperio/api/audit` or `/aperio/api/export/audit.csv`):

| Group | Events |
| --- | --- |
| Sign-in | `login_success`, `login_failed`, `login_lockout`, `oidc_login_success`, `oidc_login_denied`, `sso_login_success`, `sso_login_denied`, `passkey_registered`, `passkey_deleted`, `totp_enabled`, `totp_disabled`, `totp_admin_reset`, `session_revoked`, `sessions_cleared` |
| Tokens and keys | `token_created`, `token_updated`, `token_revoked`, `token_rotated`, `token_refreshed`, `token_expiring`, `token_new_ip`, `token_pin_mismatch`, `canary_tripped`, `admin_key_created`, `admin_key_revoked`, `share_created` |
| Clients and tunnels | `client_connected`, `client_disconnected`, `client_draining`, `client_enabled`, `client_disabled`, `tunnel_created`, `tunnel_deleted`, `tunnel_denied`, `tcp_stream_opened`, `udp_stream_opened`, `expose_stream_opened` |
| Public listeners | `expose_changed`, `expose_failed`, `expose_runtime`, `expose_policy_changed` |
| Users and organizations | `user_created`, `user_updated`, `user_deleted`, `user_grant_added`, `user_grant_removed`, `grants_widened_on_upgrade`, `org_created`, `org_renamed`, `org_deleted`, `org_hostnames_set`, `org_panel_set`, `org_quota_updated`, `org_oidc_updated` |
| Configuration | `settings_updated`, `settings_security_changed`, `module_mode_changed`, `maintenance_on`, `maintenance_off`, `cache_purged`, `tls_certificate_issued`, `tls_certificate_failed` |
| Data | `export_created`, `import_applied`, `db_backup`, `data_purged`, `retention_pruned`, `disk_pruned`, `request_replayed` |
| Alerts and scaling | `alert_triggered`, `alert_resolved`, `disk_usage_warning`, `scaling_requested`, `scaling_failed`, `scaling_disarmed` |
| Webhooks and messages | `webhook_created`, `webhook_deleted`, `webhook_tested`, `webhook_refired`, `webhook_redelivered`, `message_published` |

## Part 4: Integrations

Three features connect Aperio to external workflows. Messages and autoscaling are built in, and `edge` is a module:

- **Messages between clients (`pubsub`):** MQTT-style topic pub/sub over the tunnel with `run:` hooks, local HTTP SSE/POST, and local MQTT translator. See [`pubsub`](modules/observability-and-automation.md#pubsub).
- **Autoscaling (`scaling`):** Cold-start and scale-out/in webhooks paired with client `idle_timeout`. See [`scaling`](modules/observability-and-automation.md#scaling).
  ![The Autoscaling page: armed records with the live utilisation of each pool](images/dashboard-scaling.png)
- **Dynamic edge proxy (`edge`):** Live hostname discovery endpoints for Caddy (`on_demand_tls`) and Traefik (`providers.http`). See [`edge`](modules/observability-and-automation.md#edge).

---

**Previous:** [05. Traffic and Tunnels](05-traffic-and-tunnels.md) | **Next:** [07. Deployment](07-deployment.md) (production setup, HTTPS, backups, and upgrades)
