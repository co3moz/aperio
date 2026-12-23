# Traffic and Cache Modules

The `rate-limit` and `quotas` modules, and two built-in features: token and organization limits, and the two-tier response cache.

---

## `rate-limit`

**What it does:** Enforces aggregate per-site rate limits (`sites[].rate_limit`): one bucket per site, shared by every visitor of its hostname and path, counted after the visitor gate (`429` with `x-aperio-limit: route; setting=sites`). It can add an extra per-visitor bucket of its own (`modules.config.rate-limit`). The server enforces no site rate limit itself: a route a site's `rate_limit` covers while this module is not running is answered `503`. The per-visitor IP limit (`limits.ip_rate`) and the stream cap (`limits.streams_per_ip`) are the server's own admission, which also guards logins and the admin API, and apply with or without this module.

**Enable:** `aperio-server module enable rate-limit`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [rate-limit]
  limits:
    ip_rate: { burst: 200, per_second: 20 }
    streams_per_ip: 16
  sites:
    - hostname: api.example.com
      path: /login
      rate_limit: { rps: 5, burst: 10 }
```

---

## `quotas`

**What it does:** Answers `429` once a hostname has been asked for more requests than its number in `modules.config.quotas.host_request_limits`. The counts live in the module's memory: they start again when it is loaded, or with `POST /aperio/api/modules/quotas/reset`.

**Enable:** `aperio-server module enable quotas`

**Example (`server-init.yaml`):**

```yaml
settings:
  modules:
    enabled: [quotas]
    config:
      quotas:
        host_request_limits: { trial.example.com: 100000 }
```

---

## Token and Organization Limits

**What it does:** Limits a tunnel token to requests per second and bytes per day, and an organization to a number of clients, tokens and users and bytes per month. Traffic over a token's or an organization's limit gets a `429` whose `x-aperio-limit` is `token-rate`, `token-quota` or `org-quota`.

**Built in:** part of the server; none of it needs the `quotas` module.

**Example (CLI):**

```bash
# Set an organization's monthly cap:
curl -X PUT https://tunnel.example.com/aperio/api/orgs/acme/quota \
  -H "Authorization: Bearer $ADMIN_KEY" -H "Content-Type: application/json" \
  -d '{"max_clients":10,"max_tokens":20,"monthly_bytes":107374182400}'
```

**`bandwidth`** on a service paces what the server sends down to the client, which is what visitors *upload*. It keeps a slow link from being flooded; what visitors download is not paced.

```yaml
services:
  uploads:
    target: http://localhost:6000
    hostname: uploads.example.com
    bandwidth: 8mbit
```

---

## `cache`

**What it does:** Caches `GET`/`HEAD` responses at the server in RAM and/or persistent disk (`<data_dir>/cache/`), with path-keyed `cache.rules:`, conditional `304` origin revalidation, aligned range-slice caching for large blobs, and `offline: true` stale serving.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml` + `aperio.yaml`):**

```yaml
# server-init.yaml
settings:
  cache:
    enabled: true
    size: 64MB
    max_stale: 1h
    persistent:
      enabled: true
      size: 2GB
```

```yaml
# aperio.yaml
requires: [cache]
services:
  www:
    target: http://localhost:3000
    hostname: www.example.com
    access: public
    cache:
      offline: true
      rules:
        '/assets/*': { enabled: true, storage: memory }
        '/blobs/**': { enabled: true, storage: persistent, range: { mode: slice, slice_size: 4MB } }
```

`range: slice` fetches only the parts a visitor asks for, which takes an origin that supports `Range`. In front of one that does not, the server downloads the whole file once, answers `Range` requests from it, and finishes the download even when the visitor leaves. For large files that are rarely read to the end, that is more traffic through the tunnel than `range: full`, which stores a file only once somebody has downloaded all of it.

Purge entries anytime with `aperio-client api cache purge --hostname www.example.com --path-prefix /assets/`.

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
