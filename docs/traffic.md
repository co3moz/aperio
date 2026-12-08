# Traffic

Control how requests are routed, pooled, retried, cached, and rate-limited across your connected tunnel clients.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Base (routing, LB, multiplexing, pooling, resilience profiles, backpressure) + Optional (`canary`, `preview`, `resilience-tuning`, `cache`, `rate-limit`, `quotas`, `compression`) |
| **Meta-pack** | `@minimal-prod` / `@hardened` (`rate-limit`), `@saas` (`rate-limit`, `quotas`) |
| **Configured via** | `aperio.yaml` (`services.<name>.*`), Server Settings (`routing.*`, `resilience.*`, `cache.*`, `limits.*`, `sites.*`) |
| **Primary commands** | `aperio-client api explain <host>`, `aperio-client api cache stats\|purge` |

## How It Works

```mermaid
flowchart LR
  Req["Incoming Request"] --> Elig["Eligibility Filter (Alive, Healthy, Not Ejected)"]
  Elig --> Match["Hostname + Longest Path Match"]
  Match --> Strat["LB Strategy / Canary Split"]
  Strat --> Cache{"Two-Tier Cache Hit?"}
  Cache -- "Hit / 304" --> Resp["Serve from RAM or Disk"]
  Cache -- "Miss" --> Pool["Client Tunnel Pool + Failover"] --> Backend["Local Backend"]
```

- **Eligibility first:** Silent clients (past `gateway.client_down_threshold`, default 15 s), unhealthy backends, draining/disabled clients, and ejected outliers are skipped automatically while in-flight requests finish.
- **Generous Base ceilings:** Out of the box, Base defaults allow `100MB` request bodies, `1000` concurrent requests, `256` tunnels, and `ip_rate: { burst: 500, per_second: 50 }`.

## Quick Setup

1. **Enable two-tier response caching on the server (`server-init.yaml`):**
   ```yaml
   settings:
     modules:
       enabled: [cache]
     cache:
       enabled: true
       size: 64MB
       persistent:
         enabled: true
         size: 2GB
   ```
2. **Configure a resilient, pooled, cached service (`aperio.yaml`):**
   ```yaml
   services:
     web:
       target: http://localhost:3000
       hostname: app.example.com
       access: public
       connections: { min: 1, max: 4 }
       health: { endpoint: /health }
       cache:
         rules:
           '/assets/*': { enabled: true, storage: memory }
           '/blobs/**': { enabled: true, storage: persistent, range: { mode: slice, slice_size: 4MB } }
   ```
3. **Verify routing and cache headers:**
   ```bash
   curl -I https://app.example.com/assets/app.js
   # -> x-aperio-cache: hit
   # -> x-aperio-cache-tier: memory
   ```

## Routing

The server narrows eligible clients in three stages:

1. **Hostname:** Case-insensitive `Host` match (port ignored) against client-declared `hostname:`, token-granted hostnames, or a [random subdomain](#random-subdomains). `hostname: "*"` catches unclaimed hostnames only when the token permits `*`. Unclaimed requests return `504`.
2. **Path:** Longest segment-boundary `path:` wins (`/api` matches `/api/v1`, never `/apix`). The prefix is stripped unless `trim_bind: false`.
3. **Strategy (`routing.lb_strategy`):**
   - **`round-robin`** (default): spreads requests evenly.
   - **`primary-standby`:** routes only to the lowest `priority` tier (`0` is primary); standbys take over when primaries disappear and hand back when they return.
   - **`sticky`:** pins each visitor (including WebSockets) to one client via a 24 h `aperio_affinity` cookie.

### Canary Releases

**Module:** `canary` (optional).

Split a percentage of visitors (or matching headers) to a second service on a site:

```yaml
sites:
  - hostname: app.example.com
    canary:
      service: web_v2
      weight: 20
      header: x-canary
      value: "on"
```

Splits hash the visitor IP so a single page load never mixes versions. `weight: 0` with `header` enables opt-in testing. If one side is down, the other serves automatically. WebSockets are not split.

### Random Subdomains

**Module:** `preview` (optional).

Set `routing.random_subdomain: "*.example.com"` (or `*-test.example.com`) behind a wildcard DNS record and TLS certificate to assign every connected client a hostname like `a1b2c3d4e5.example.com`. Parallel connections of one process share the same name. Enable `routing.preview_noindex: true` to serve `X-Robots-Tag: noindex` and a disallow-all `robots.txt`.

## Connections

- **Multiplexing (default for multiple services):** Services share one WebSocket unless a service sets `multiplex: false`, `connections:` > 1, its own `bandwidth:`, `startup_delay:`, `depends_on:`, or `tcp_target:` (max 256 services per socket). Each multiplexed service keeps independent binds, gates, health, ejection, and limits.
- **Auto-pooling (standalone services):** Defaults to `connections: { min: 1, max: 4 }`, growing when peak in-flight requests hit 8 per open socket (at most every 10 s) and shrinking after 2 minutes of calm. Capped by `limits.connections_per_service` and the token's `max_connections`.
  ```yaml
  services:
    api:
      target: http://localhost:3000
      connections: { min: 2, max: 8 }   # or fixed integer: connections: 4
  ```
- **Bandwidth pacing (`quotas` module):** Service-level `bandwidth:` (`8mbit`, `500kbit`, `2MB`) caps server-to-client push rate; top-level client `bandwidth:` sets a total budget split across services.

## When Something Fails

### A Client Dies Mid-Request

If a client drops before any response byte reaches the visitor, `resilience.failover.mode` decides what happens (`resilience.profile` presets `off`, `safe` default, `aggressive`; fine-grained overrides use `resilience-tuning`):

| Mode | Behavior | Profile |
| --- | --- | --- |
| `fail` | Return `502` immediately | `off` |
| `retry` | Re-dispatch to another client of the route, or `502` | `safe` (default) |
| `wait` | Wait for the same client to reconnect | |
| `retry-wait` | Try another client, or wait for one to appear | `aggressive` |

Bounded by `resilience.failover.max_jumps` and `resilience.failover.window`. Non-idempotent methods (`POST`, `PATCH`) only fail over with `all_methods: true`; streamed uploads/responses never fail over. `retry_on_5xx` (on in `aggressive`) also retries buffered `5xx` answers.

### A Client Keeps Failing

**Outlier ejection** removes a service from routing when real traffic fails `resilience.outlier.max_failures` times inside `resilience.outlier.window`, ejecting it for `resilience.outlier.eject_for`. Ejection is per service (never taking healthy siblings down on a shared socket) and fails open if every candidate is ejected.

### A Backend Fails Behind the Client

Configure client-side retries, circuit breakers, and health probes per service or under `defaults:`:

```yaml
services:
  api:
    target: http://localhost:3000
    retry: { attempts: 3, delay: 100ms }          # non-idempotent needs all_methods: true
    circuit_breaker: { failures: 5, open_for: 30s }
    health: { endpoint: /health, interval: 10s, threshold: 2 }
```

- A client service's `resilience:` (`off`, `safe`, `aggressive`) sets `retry` and `circuit_breaker` together; explicit fields override.
- `health.endpoint` probes HTTP paths or gRPC `grpc.health.v1.Health/Check` on `h2c://`/`h2://` targets. `health.wait_for_backend: true` holds a new service out of routing until its backend answers.

## The Client Keeps Itself Up

- **Reconnect backoff:** Randomized 1 s to 60 s (resets after 30 s uptime); retries faster on `503` full or announced server shutdown.
- **Control-plane failover (`alt-servers` module):** List fallback servers in `server.urls` or announce them server-side via `routing.alternate_servers`.
- **Graceful drain:** `SIGINT`/`SIGTERM` announces `Draining`, finishes in-flight requests (up to 30 s; reloads use `reload_drain`), and exits cleanly.
- **Idle retirement:** `idle_timeout` exits an idle client after serving its first request (the scale-in half of [Autoscaling](integrations.md#autoscaling)).
- **Redirects:** Follows up to `limits.redirects` (5) same-host or same-root HTTPS upgrades; downgrades and foreign domains pass through to the visitor.

## Response Cache

**Module:** `cache` (optional).

Answers repeated `GET`/`HEAD` requests at the server without crossing the tunnel, using two storage tiers:

| Tier | Default Settings | Characteristics |
| --- | --- | --- |
| **Memory** | `cache.size: 64MB`, `max_object_size: 4MB` | Fast volatile RAM for small hot assets |
| **Persistent disk** | `cache.persistent.enabled: false`, `size: 2GB`, `max_file_size: 512MB` | Two-level hashed shards + SQLite `index.db` under `<data_dir>/cache/`; survives restarts; streams directly to disk with zero added TTFB |

Responses carry `x-aperio-cache: hit|revalidated`, `x-aperio-cache-tier: memory|persistent`, and `Age`.

- **Path-keyed rules (`cache.rules:`):** Match globs (`'*'`, `'/api/*'`, `'/blobs/**'`, `'/exact'`). Priority defaults to the non-wildcard character count (or explicit `priority: N`), with ties broken by declaration order. Each rule controls `storage`, `query` normalization, `ttl` (`respect-origin`, `default`, `override`, `bypass-by-default`, `min`/`max`, per-status, `browser`), `vary`, `ignore_cookies` (never caches `Authorization`), `revalidate`, `offline`, and matchers (`extensions`, `methods`, `headers`, `query_present`).
- **Conditional `304` revalidation:** Expired entries with origin `ETag`/`Last-Modified` send `If-None-Match`/`If-Modified-Since`; origin `304` refreshes metadata in place with zero body transfer (`x-aperio-cache: revalidated`).
- **Aligned range-slice caching:** `range: { mode: slice, slice_size: 4MB }` (256 KB to 16 MB) caches large media/blobs in independent aligned disk slices; mid-transfer ETag changes purge sibling slices atomically.
- **Edge behaviors:** Edge `If-None-Match` answers `304` with synthesized `"ap-..."` ETags; concurrent misses coalesce under `cache.lock_timeout` (5 s); `stale-while-revalidate` refreshes asynchronously; `cache.negative_ttl` optionally caches `404`/`410`; `cache.offline: true` serves stale entries up to `cache.max_stale` while disconnected (`x-aperio-stale: true`), even when server `access` is `deny`.
- **Purging:** `POST /aperio/api/cache/purge` clears by `hostname`, `path_prefix`, `surrogate_key`, and optional `tier` (`all`, `memory`, `persistent`).

## Limits and Backpressure

Every `429` refusal names the trigger in `x-aperio-limit` and increments `aperio_rate_limited_total{limit=...}`:

| `x-aperio-limit` | Trigger | Where Configured |
| --- | --- | --- |
| `ip` | Per-visitor token bucket (`rate-limit`) | `limits.ip_rate` |
| `server-concurrency` | Server-wide in-flight cap (Base) | `limits.concurrent_requests` |
| `route` | Site aggregate RPS cap (`rate-limit`) | `sites[].rate_limit` |
| `client-concurrency` | Client permit queue timed out | Client `limits.concurrent_requests` |
| `token-rate`, `token-quota` | Token RPS or daily bytes (`quotas`) | Token settings |
| `org-quota` | Organization monthly bytes (`quotas`) | Org quota |
| `streams-per-ip` | Concurrent streams per IP (`rate-limit`) | `limits.streams_per_ip` |

- **Adaptive concurrency (`rate-limit` module):** Setting `limits.adaptive_concurrency: true` halves the client's announced `concurrent_requests` when waits exceed 250 ms and steps up under 50 ms.
- **Stream flow control:** Slow visitors trigger `StreamPause` at `advanced.stream.pause_at` (2 MB) and `StreamResume` at `resume_at` (512 KB), propagating TCP backpressure to the backend.
- **Compression (`compression` module):** `advanced.compression` zlib-compresses JSON tunnel frames (useful on slow/metered links, overhead on fast LANs; bodies over 32 KB always stream as raw binary frames).

> [!TIP]
> On high-throughput production nodes, disable the `inspector` module (or set `inspector: false` on busy services), disable `logging.access_events`, and lower `otel.sample_rate` to `0.01`.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| `429 Too Many Requests` during load testing | All test traffic shares one IP and hits `limits.ip_rate` | Inspect `x-aperio-limit` header and raise the matching ceiling |
| `502 Bad Gateway` on large responses | Response exceeds client `limits.response_body` (default 50 MB) | Increase `limits.response_body` on the service in `aperio.yaml` |
| Cache always misses (`x-aperio-cache` absent) | `cache.enabled` (or `cache.persistent.enabled`) is off, or origin sends `Set-Cookie` / `private` / `no-store` | Check `/aperio/api/explain`, verify `cache` module is active, or configure `ignore_cookies` / `ttl` in `cache.rules` |
| Service connected but returns `504` | No `hostname:` declared, unhealthy probe, or token denies the hostname | Run `aperio-client api explain <host>` and inspect client logs |

## Examples and Next Steps

- **Runnable examples:** [`load_balancing`](examples/load_balancing/), [`failover`](examples/failover/), [`health_check`](examples/health_check/), [`cache`](examples/cache/), [`random_subdomain`](examples/random_subdomain/), [`routes`](examples/routes/), [`traffic_rules`](examples/traffic_rules/), [`tuning`](examples/tuning/).
- **Related guides:** [Architecture](architecture.md#a-request-in-order) for the full 16-stage request pipeline; [Integrations](integrations.md#autoscaling) for scale-to-zero and cold starts.
