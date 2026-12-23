# Observability and Automation Modules

Optional modules for deep analytics, audit/access logs, OpenTelemetry, alerts, webhooks, webhook inbox, pub/sub messaging, autoscaling, edge proxies, and backup/retention operations.

---

## `analytics`

**What it does:** Adds per-stage latency breakdowns, anomaly detection, slowest p95 endpoints, 30-minute route status trends, and 30-day uptime SLA tracking to the dashboard **Breakdown** page. It builds them from the requests clients answer (stage timings need the inspector's capture on, as before) and from the server's service availability every `uptime.tick`, keeping the uptime history in its own storage. The API lives under `/aperio/api/modules/analytics` (`GET /stage-stats`, `/slow-endpoints`, `/route-trends`, `/uptime`). Bandwidth per token and hostname is part of the built-in statistics (`/aperio/api/bandwidth`) and needs no module.

**Enable:** `aperio-server module enable analytics`

**Example (CLI):**

```bash
aperio-client api slow-endpoints
aperio-client api stage-stats
aperio-client api route-trends
aperio-client api uptime
```

---

## `logging-audit`

**What it does:** Writes structured JSONL access logs to disk (`logging.access_log`) with sampling, and maintains tamper-evident hash-chain verification and rotation for `audit.jsonl`.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + CLI):**

```yaml
settings:
  logging:
    access_log: ./data/access.jsonl
    sample_rate: 1.0
  audit:
    max_size: 10MB
    max_files: 3
```

```bash
aperio-server audit verify
```

---

## `otel`

**What it does:** Exports OpenTelemetry spans for every proxied request (`otel.enabled`, restart required) and runs the client-to-server OTLP tunnel bridge (`otel.bridge`) for isolated edge hosts.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + `aperio.yaml`):**

```yaml
# server-init.yaml
settings:
  otel:
    enabled: true
    endpoint: http://otel-collector:4318
    sample_rate: 0.01
    bridge: true
```

```yaml
# aperio.yaml (token needs allow_otel)
otel_bridge:
  listen: 127.0.0.1:4318
```

---

## `alerts`

**What it does:** Evaluates built-in error-rate and client-down thresholds plus custom metric rules (`connected_clients`, `pending_requests`, `store_bytes`, Linux `rss_bytes`), emitting `alert_triggered` and `alert_resolved`. It reads the server's `alerts` settings section; the server itself no longer alerts, so without this module those settings are kept (and checked when written) but nothing evaluates them. The alerts firing now are listed on the dashboard's Overview and at `GET /aperio/api/modules/alerts/firing`; alerting watches the whole server, so both are for the master organization only.

**Enable:** `aperio-server module enable alerts`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [alerts]
  alerts:
    error_rate: 0.05
    window: 5m
    min_requests: 20
    client_down: 2m
    rules:
      - { name: no_clients, metric: connected_clients, below: 1, for: 120 }
```

---

## `webhooks`

**What it does:** Delivers signed organization-scoped event notifications (`JSON`, `slack`, `discord`, `teams`) with automatic retries (`1, 5, 25, 60` s), a 500-entry delivery log, live testing, and one-click redelivery. The requests go through the server, which applies the outbound policy at send time and never follows a redirect. The API lives under `/aperio/api/modules/webhooks` (`GET /`, `POST /`, `DELETE /{id}`, `POST /{id}/test`, `GET /deliveries`, `POST /deliveries/{id}/redeliver`); without this module no webhook fires.

**Enable:** `aperio-server module enable webhooks`

**Example (CLI):**

```bash
aperio-client api webhook create \
  --name ops \
  --url https://hooks.example.com/aperio \
  --event client_disconnected --event alert_triggered \
  --secret "a-16-to-128-char-hmac-secret"
```

---

## `inbox`

**What it does:** Stores the newest 500 inbound `POST` webhooks for any service with `webhook_inbox: true`, letting you inspect payloads and **re-fire** them after your backend recovers. Entries follow `retention.captures` and are redacted in the view unless `inspector.redact` is off. The API lives under `/aperio/api/modules/inbox` (`GET /`, `GET /{id}`, `DELETE /`, `DELETE /{id}`, `POST /{id}/refire`); the server keeps no inbox of its own, so without this module nothing is captured.

**Enable:** `aperio-server module enable inbox`

**Example (`aperio.yaml` + CLI):**

```yaml
requires: [inbox]
services:
  stripe_hooks:
    target: http://localhost:3000
    hostname: hooks.example.com
    access: public
    webhook_inbox: true
```

```bash
aperio-client api inbox list
aperio-client api inbox refire <entry-id>
```

---

## `pubsub`

**What it does:** Provides organization-scoped MQTT-style topic messaging (`+` / `#`) over existing client tunnels, including `run:` command triggers, local HTTP SSE/POST (`messages.listen`), and a local MQTT 3.1.1 translator (`messages.mqtt_listen`).

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`aperio.yaml` + CLI):**

```yaml
requires: [pubsub]
subscribe:
  - topic: deploy/web
    run: ./deploy.sh
messages:
  listen: 127.0.0.1:1888
  mqtt_listen: 127.0.0.1:1883
```

```bash
aperio-client api publish deploy/web --payload v2.1.0
```

---

## `scaling`

**What it does:** Calls your orchestrator webhook on `cold_start`, `scale_out`, and `scale_in` based on live tunnel utilization, paired with client `idle_timeout` for scale-to-zero.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + `aperio.yaml`):**

```yaml
# server-init.yaml
settings:
  scaling:
    enabled: true
```

```yaml
# aperio.yaml
requires: [scaling]
idle_timeout: 5m
scaling:
  url: https://api.provider.example/scale
  secret: ${SCALE_SECRET}
  min: 0
  max: 8
  cold_start: 45s
defaults:
  limits: { concurrent_requests: 10 }
```

---

## `edge`

**What it does:** Exposes read-only endpoints (`/aperio/api/edge/ask` for Caddy `on_demand_tls` and `/aperio/api/edge/traefik` for Traefik's HTTP provider) so an external proxy learns this server's hostnames dynamically: the ones connected clients serve, and the panels (`dashboard.hostname` and each organization's panel hostname). A site that answers by itself is not among them, nor is a hostname you only open `/aperio` on, so route those in the proxy's own configuration. The server keeps those two paths and hands them to this module, which checks `edge.token` and builds the answers from the host's live hostname inventory; without the module they answer 404, like an edge integration with no token.

**Enable:** `aperio-server module enable edge`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [edge]
  edge:
    token: ${EDGE_TOKEN}    # restart required
    service_url: http://aperio:8080   # for Traefik: this server, as the proxy reaches it
    entrypoints: [websecure]
```

**Traefik (static configuration):**

```yaml
providers:
  http:
    endpoint: http://aperio:8080/aperio/api/edge/traefik
    pollInterval: 10s
    headers:
      Authorization: Bearer <edge.token>
```

---

## `ops-data`

**What it does:** Adds scheduled encrypted database backups (`backup.*`), automatic retention pruning and DB size caps (`retention.*`), and GDPR right-to-erasure (`POST /aperio/api/purge`).

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + CLI):**

```yaml
settings:
  backup:
    interval: 24h
    dir: ./data/backups
    keep: 7
  retention:
    captures: 7d
    audit: 90d
    db_max_size: 1GB
```

```bash
aperio-client api purge --hostname app.example.com
```

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
