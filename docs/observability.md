# Observability

Monitor Aperio's health, latency, and security events with Prometheus metrics, OpenTelemetry tracing, threshold alerts, structured access logs, a tamper-evident audit chain, and signed webhooks.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Base (`/aperio/metrics`, stdout access logs) + Default-enabled (`stats`, `inspector`, `topology`) + Optional (`analytics`, `otel`, `alerts`, `logging-audit`, `webhooks`) |
| **Meta-pack** | `@observability` (`analytics`, `logging-audit`, `otel`, `alerts`, `webhooks`) |
| **Configured via** | Server Settings (`metrics.*`, `otel.*`, `alerts.*`, `logging.*`, `audit.*`, `webhooks.*`), `aperio.yaml` (`metrics_labels:`, `otel_bridge:`) |
| **Primary commands** | `aperio-server audit verify`, `aperio-client api webhook ...`, `aperio-client api audit list` |

## How It Works

```mermaid
flowchart LR
  S["aperio-server"] --> Prom["/aperio/metrics (Prometheus)"]
  S --> OTel["OTLP Collector (Traces + Bridge)"]
  S --> Log["stdout + access.jsonl"]
  S --> Audit["audit.jsonl (Hash-Chained)"]
  S --> Hook["Webhooks + $aperio/* Topics"]
```

- **Low-noise defaults:** Prometheus and structured stdout access logs live in Base; heavier pipelines (`otel`, `alerts`, `logging-audit`, `webhooks`, `analytics`) are optional modules bundled under `@observability`.
- **Single-trace continuity:** Inbound W3C `traceparent` headers propagate through `aperio-server` and `aperio-client` to your backend so visitor, proxy, and app appear in one trace.

## Quick Setup

1. **Enable `@observability` and configure Prometheus + OTel + alerts (`server-init.yaml`):**
   ```yaml
   settings:
     modules:
       enabled: ["@observability"]
     metrics:
       enabled: true
       token: ${METRICS_TOKEN}
     otel:
       enabled: true
       endpoint: http://otel-collector:4318
       sample_rate: 0.01
     alerts:
       error_rate: 0.05
       window: 5m
       min_requests: 20
       client_down: 2m
   ```
2. **Verify metrics and audit chain integrity:**
   ```bash
   curl -fsS "https://tunnel.example.com/aperio/metrics?token=${METRICS_TOKEN}" | head -n 20
   aperio-server audit verify
   ```

## Metrics

Set `metrics.enabled: true` (restart required) to expose Prometheus metrics at `/aperio/metrics`, authenticated by `metrics.token` (or an auto-generated token stored in `APERIO_DATA_DIR`).

```yaml
# prometheus.yml
scrape_configs:
  - job_name: aperio
    metrics_path: /aperio/metrics
    params: { token: ["<metrics-token>"] }
    static_configs: [{ targets: ["tunnel.example.com"] }]
```

| Family | Key Metric Series |
| --- | --- |
| **Requests** | `aperio_requests_total`, `_success_total`, `_failed_total`, `aperio_request_duration_seconds` (5 ms to 30 s), `aperio_bytes_transferred_total`, `aperio_pending_requests` |
| **Clients** | `aperio_connected_clients`, `aperio_client_requests_total{client_id, service}` |
| **Tenants** | `aperio_token_*_total{token}`, `aperio_hostname_*_total{hostname}` (capped at 200 labels each) |
| **Refusals** | `aperio_rate_limited_total{limit}` ([Limits](traffic.md#limits-and-backpressure)) |
| **Messages** | `aperio_messages_published_total`, `_delivered_total`, `_dropped_total`, `_resent_total`, `_abandoned_total` |
| **Public listeners** | `aperio_expose_sessions`, `aperio_expose_bytes_total`, `aperio_expose_drops_total`, `aperio_expose_*` |

Add up to 8 static labels per client service with `metrics_labels: { env: prod }`. Parallel connections of one client process aggregate under one stable `client_id`.

![The Breakdown page: traffic by token and hostname, route trends and per-stage latencies](images/dashboard-breakdown.png)

## Traces

**Module:** `otel` (optional, included in `@observability`).

Set `otel.enabled: true` (restart required) to export one OTLP span per proxied request with child spans per stage (`protocol: http` or `grpc`; port `4317` implies `grpc`).

> [!TIP]
> `otel.sample_rate` defaults to `1.0` (useful in staging, expensive under heavy production traffic). Lower it to `0.01` on busy servers.

**Client OTel bridge:** For edge machines whose only outbound path is the tunnel, enable `otel.bridge` on the server, grant `allow_otel` on the token, and open a loopback OTLP receiver on the client:

```yaml
otel_bridge:
  listen: 127.0.0.1:4318   # Point apps at OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
```

The server stamps each export with the client's token and organization before forwarding to its collector (protobuf only; full queues drop rather than blocking apps).

## Alerts

**Module:** `alerts` (optional, included in `@observability`).

Built-in thresholds (`alerts.error_rate`, `alerts.window`, `alerts.min_requests`, `alerts.client_down`) fire `alert_triggered` once per episode and `alert_resolved` when cleared (routed to webhooks, `$aperio/` topics, and audit log):

```yaml
alerts:
  error_rate: 0.05
  window: 5m
  min_requests: 20
  client_down: 2m
```

### Your Own Rules

Define custom metric threshold rules evaluated continuously on the server:

```yaml
alerts:
  rules:
    - name: disk_filling
      metric: store_bytes      # connected_clients | pending_requests | store_bytes | rss_bytes (Linux)
      above: 536870912
      for: 300
    - name: no_clients
      metric: connected_clients
      below: 1
      for: 120
```

## Logs and Client Telemetry

- **Access logs:** Every proxied request emits a structured `aperio_access` event on stdout (`request_id`, `method`, `uri` without query string, `status`, `duration_ms`, `host`, `client_id`, `token`, `error`). `logging.access_log` (`logging-audit` module) also writes JSONL to disk; throttle with `logging.sample_rate` or disable with `logging.access_events: false`. TCP/UDP relays emit `relay_closed` with duration and bytes.
- **Recent log API:** `GET /aperio/api/logs` returns the last 100 requests (filterable by `status`, `method`, `path`).
- **Heartbeat telemetry:** Each client heartbeat reports tunnel RTT, jitter, reconnect count, and (on Linux) process CPU and memory, helping separate slow tunnels from slow backends.

## Audit Log

**Module:** `logging-audit` (optional, included in `@observability`).

Security and administrative events append to `audit.jsonl` in `APERIO_DATA_DIR`, hash-chained line by line (`aperio-server audit verify`) and rotated at `audit.max_size` (10 MB, keeping `audit.max_files`: 3). Search via the dashboard **Audit Log**, `GET /aperio/api/audit` (`event`, `actor`, `q`, `from`, `to`, `limit` up to 5000), or `/aperio/api/export/audit.csv`.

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

## Webhooks

**Module:** `webhooks` (optional, included in `@observability`).

Receive organization-scoped JSON `POST` notifications (or formatted `slack`, `discord`, `teams` cards) for subscribed events (`*` for all):

```json
{ "event": "client_connected", "timestamp": "2026-07-06T15:16:37+03:00", "data": { "client_id": "...", "token": "tenant_a" } }
```

- **Supported events:** `client_connected`, `client_disconnected`, `client_draining`, `token_created`, `token_revoked`, `token_rotated`, `token_expiring`, `token_new_ip`, `token_pin_mismatch`, `canary_tripped`, `tunnel_created`, `tunnel_deleted`, `share_created`, `maintenance_on`, `maintenance_off`, `settings_updated`, `import_applied`, `user_created`, `alert_triggered`, `alert_resolved`, `scaling_requested`, `org_usage`, `disk_usage_warning`, `db_backup`, and `disk_pruned` (also published on [`$aperio/` topics](integrations.md#messages-between-clients)).
- **Retries and redelivery:** Transport errors, `5xx`, and `429` retry at `1, 5, 25, 60` s (`webhooks.retry_schedule`); other `4xx` are final. The delivery log retains the last 500 outcomes with one-click redelivery and a live *Test* button (`webhook_test`).
- **HMAC signing:** Set a 16 to 128 character secret to sign requests with `X-Aperio-Timestamp` and `X-Aperio-Signature: sha256=<HMAC of "<timestamp>.<body>">`. Destinations obey the server's [outbound policy](reference.md#outbound).

## Statistics

**Module:** `stats` (default-enabled).

Persistent lifetime counters plus daily, weekly, monthly, and yearly buckets (per token and per hostname) survive restarts. Query via `GET /aperio/api/stats/history`, `/aperio/api/export/traffic.csv`, or the dashboard **Breakdown** page.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| `/aperio/metrics` returns `404` or `401` | `metrics.enabled` requires a restart, or `?token=` is missing/wrong | Enable `metrics.enabled`, restart server, and pass `metrics.token` (or generated token from `APERIO_DATA_DIR`) |
| OTel bridge exports are silently dropped | Token lacks `allow_otel`, `otel.bridge` is off, or queue overflowed | Grant `allow_otel`, enable `otel.bridge`, and ensure protobuf OTLP export |
| Webhook delivery blocked at creation/send | Destination violates `outbound.allowlist` or `outbound.block_private` | Allow the webhook host in `outbound` settings |
| `aperio-server audit verify` reports broken chain | `audit.jsonl` was truncated or edited externally | Inspect reported line number and ship audit logs off-host continuously |

## Examples and Next Steps

- **Runnable examples:** [`observability`](examples/observability/) (Prometheus, JSONL access log, OTel collector, built-in alerts, audit rotation).
- **Related guides:** [Operations](operations.md) for Breakdown, Live Traffic, and retention; [Integrations](integrations.md#messages-between-clients) for `$aperio/` real-time event streaming.
