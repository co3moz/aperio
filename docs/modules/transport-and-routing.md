# Transport and Routing Modules

Optional modules for compression, public TCP/UDP ports, direct server targets, PR previews, routing rules, canary splits, maintenance mode, and built-in HTTPS.

---

## `compression`

**What it does:** Compresses JSON tunnel control frames with zlib to save bandwidth on slow or metered links (binary bodies over 32 KB always stream uncompressed). The server has no codec of its own: `advanced.compression: true` offers compression only while this module is loaded, and a connection that agreed to compress keeps the module's codec until it ends.

**Enable:** `aperio-server module enable compression`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [compression]
  advanced:
    compression: true
```

---

## `exposes`

**What it does:** Opens managed public TCP or UDP ports directly on `aperio-server` and relays traffic into a client's declared tunnel without needing `aperio-client bind`. Requires `tunnels` (resolved automatically).

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example:**

```bash
aperio-client api expose create --file expose.json
```

```json
{
  "spec": {
    "org_id": "master",
    "tunnel": "ssh",
    "listener": { "address": "0.0.0.0", "port": 2222, "protocol": "tcp" },
    "enabled": true,
    "allowed_ips": ["192.0.2.0/24"],
    "limits": { "protocol": "tcp", "max_connections": 256 }
  }
}
```

---

## `exposes-policy`

**What it does:** Enforces per-organization port allocations (allowed bind addresses, port ranges, and connection/bandwidth ceilings) for `exposes`. Requires `exposes`.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example:**

```bash
curl -X PUT https://tunnel.example.com/aperio/api/exposes/policies/acme \
  -H "Authorization: Bearer $ADMIN_KEY" -H "Content-Type: application/json" \
  -d '{"allowed_addresses":["0.0.0.0"],"port_ranges":[{"start":20000,"end":20100}],"max_listeners":5}'
```

---

## `server-side`

**What it does:** Lets `aperio-server` dial an internal backend directly (`server_side: true` on a client service) instead of routing traffic through the client tunnel.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + `aperio.yaml`):**

```yaml
# server-init.yaml (token must also carry allow_server_side)
settings:
  security:
    server_side_targets: ["http://10.0.0.5:8080"]
```

```yaml
# aperio.yaml
services:
  internal_api:
    target: http://10.0.0.5:8080
    hostname: api.example.com
    server_side: true
```

---

## `preview`

**What it does:** Assigns automatic random subdomains (`a1b2c3d4e5.example.com`), adds `X-Robots-Tag: noindex`, and enables ephemeral preview tunnel provisioning (`POST /aperio/api/tunnels`).

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + CLI):**

```yaml
settings:
  routing:
    random_subdomain: "*.preview.example.com"
    preview_noindex: true
```

```bash
aperio-client api tunnel create --name pr-42 --hostname pr-42.preview.example.com --expire 2h
```

---

## `alt-servers`

**What it does:** Lets a server announce backup Aperio server URLs to connected clients for control-plane failover.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  routing:
    alternate_servers:
      - https://tunnel-eu.example.com
      - https://tunnel-us.example.com
```

---

## `resilience-tuning`

**What it does:** Exposes fine-grained failover and outlier-ejection overrides beyond the built-in `resilience.profile` (`off`, `safe`, `aggressive`).

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  resilience:
    profile: safe
    failover:
      mode: retry-wait
      max_jumps: 3
      window: 5s
    outlier:
      max_failures: 5
      window: 30s
      eject_for: 20s
```

---

## `sites`

**What it does:** Adds server-owned hostname/path rules: static `redirect` and `respond` answers with no client, custom `fallback` URLs, custom `504`/`503` HTML `pages`, and site-level header/timeout/access overrides.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  sites:
    - hostname: old.example.com
      redirect: { url: https://new.example.com, permanent: true, preserve_path: true }
    - hostname: app.example.com
      fallback: { url: https://status.example.com }
```

---

## `canary`

**What it does:** Splits a percentage of visitors (or requests with a matching header) to a second service version for safe rollouts.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  sites:
    - hostname: app.example.com
      canary:
        service: web_v2
        weight: 20
        header: x-canary
        value: "on"
```

---

## `maintenance`

**What it does:** Lets operators flip a live `503` maintenance switch per hostname (with reason and TTL) and configure recurring timezone maintenance windows on `sites`, answered with the site's `pages.maintenance`. The switches live in this module (cleared by a restart, as before); the dashboard and `aperio-client api maintenance` use `/aperio/api/modules/maintenance`. The server keeps no maintenance mode of its own: without this module, neither switches nor windows take a hostname down.

**Enable:** `aperio-server module enable maintenance`

**Example (CLI + `server-init.yaml`):**

```bash
aperio-client api maintenance on '*.example.com' --reason "database upgrade" --ttl 1800
```

```yaml
settings:
  modules:
    enabled: [maintenance]
  sites:
    - hostname: app.example.com
      maintenance:
        - { from: "02:00", to: "04:00", days: [sun], tz: Europe/Istanbul, reason: "Weekly backup" }
```

---

## `tls`

**What it does:** Terminates HTTPS directly on `aperio-server` (port 443) using hot-reloaded PEM files and/or automatic Let's Encrypt ACME TLS-ALPN-01 certificates (including on-demand certs for client hostnames).

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable. (restart required after changing `tls` settings)

**Example (`server-init.yaml`):**

```yaml
settings:
  tls:
    enabled: true
    redirect_http: true
    acme:
      enabled: true
      email: ops@example.com
      hostnames: [tunnel.example.com]
      on_demand: true
```

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
