# Starter Modules (Enabled by Default)

These four modules ship enabled out of the box (meta-pack `@starter`). You can disable any of them in lean production deployments with `aperio-server module disable <id>` or `modules.disabled`.

---

## `tunnels`

**What it does:** Lets clients expose private TCP and UDP services (databases, SSH, DNS) that another authorized client binds locally via `aperio-client bind`.

**Toggle:** On by default. Disable with `aperio-server module disable tunnels`.

**Example (`aperio.yaml`):**

```yaml
tunnels:
  postgres:
    target: 127.0.0.1:5432
  dns:
    target: 127.0.0.1:53
    protocol: tcp/udp
```

```bash
# On another machine:
aperio-client bind postgres --server-url https://tunnel.example.com --server-token apr_xxxxxxxx
```

---

## `inspector`

**What it does:** Captures headers, 64 KB request/response body previews, and per-stage latency waterfalls for the last 50 requests, with one-click Replay and Copy as cURL in the dashboard.

**Toggle:** On by default. Disable on high-traffic production servers to eliminate body-capture overhead (`aperio-server module disable inspector`, or `inspector: false` per service).

**Example (`server-init.yaml`):**

```yaml
settings:
  inspector:
    enabled: true
    redact: true       # masks Authorization, Cookie, and secret-looking fields
```

---

## `stats`

**What it does:** Persists lifetime traffic counters and daily, weekly, monthly, and yearly history buckets per token and hostname, powering the dashboard **Breakdown** charts and `/aperio/api/export/traffic.csv`.

**Toggle:** On by default. Disable with `aperio-server module disable stats`.

**Example (CLI):**

```bash
aperio-client api stats
aperio-client api history
aperio-client api traffic-csv > traffic.csv
```

---

## `topology`

**What it does:** Builds the live routing graph in the dashboard showing routes, sites, public listeners, clients, bound tunnels, and backends.

**Toggle:** On by default. Disable with `aperio-server module disable topology`.

**Example (CLI):**

```bash
aperio-client api topology
```

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
