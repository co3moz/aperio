# 05. Traffic and Tunnels

How requests are routed, load-balanced, retried, cached, and rate-limited, plus how to expose raw TCP/UDP services and short-lived PR previews.

## Part 1: HTTP Routing and Load Balancing

### Routing

The server selects a client in four quick steps:

1. **Eligibility:** Skips clients silent past `gateway.client_down_threshold` (15 s), failing health probes, draining, disabled, or ejected. In-flight requests always finish.
2. **Hostname:** Case-insensitive `Host` match (ignoring port) against client `hostname:`, token grants, or random subdomains. `hostname: "*"` catches unclaimed hostnames when permitted by the token; unclaimed requests return `504`.
3. **Path:** Longest segment-boundary `path:` wins (`/api` matches `/api/v1`, never `/apix`). Stripped before forwarding unless `trim_bind: false`.
4. **Strategy (`routing.lb_strategy`):**
   - **`round-robin`** (default): distributes requests evenly.
   - **`primary-standby`:** routes only to the lowest `priority` tier (`0` is primary); standbys take over automatically when primaries drop.
   - **`sticky`:** pins each visitor (WebSockets included) to one client via a 24 h `aperio_affinity` cookie.

For weighted/header traffic splits, see the [`canary`](modules/transport-and-routing.md#canary) module. For wildcard preview domains, see [`preview`](modules/transport-and-routing.md#preview).

### Connections and Pooling

- **Multiplexing (default):** Multiple services in one `aperio.yaml` share one WebSocket automatically (max 256 per socket), unless a service sets `multiplex: false`, `connections:` > 1, its own `bandwidth:`, `startup_delay:`, `depends_on:`, or `tcp_target:`.
- **Auto-pooling:** A standalone service defaults to `connections: { min: 1, max: 4 }`, growing under load (capped by `limits.connections_per_service` and token `max_connections`) and shrinking after 2 minutes of calm.

### Failover, Health Probes, and Resilience

- **Mid-request failover (`resilience.profile`):** `off` (`502` immediately), `safe` (default: retries idempotent methods on another client), `aggressive` (retries or waits, plus retries buffered `5xx`). Fine-grained overrides live in [`resilience-tuning`](modules/transport-and-routing.md#resilience-tuning).
- **Outlier ejection:** Temporarily ejects a service that repeatedly fails real traffic (`resilience.outlier.*`), failing open if every candidate is ejected.
- **Client-side retries, breaker, and health probes:**
  ```yaml
  services:
    api:
      target: http://localhost:3000
      retry: { attempts: 3, delay: 100ms }
      circuit_breaker: { failures: 5, open_for: 30s }
      health: { endpoint: /health, interval: 10s, threshold: 2 }
  ```
- **Self-healing client:** Reconnects with randomized 1 s to 60 s backoff, supports fallback servers ([`alt-servers`](modules/transport-and-routing.md#alt-servers)), drains gracefully on `SIGINT`/`SIGTERM`, and retires when idle (`idle_timeout`).

### Response Caching

With the [`cache`](modules/traffic-and-cache.md#cache) module enabled, `aperio-server` answers repeated `GET`/`HEAD` requests from a fast **memory tier** (`64MB` default) and an optional **persistent disk tier** (`<data_dir>/cache/`, survives restarts) using path-keyed `cache.rules:`, conditional origin `304` revalidation, aligned range-slice caching, and `cache.offline: true` stale serving.

### Limits and Backpressure

Base defaults are generous: `limits.request_body: 100MB`, `limits.concurrent_requests: 1000`, `limits.tunnels: 256`, `limits.ip_rate: { burst: 500, per_second: 50 }`.

Every `429` names its trigger in the `x-aperio-limit` header:

| `x-aperio-limit` | Trigger |
| --- | --- |
| `ip` / `route` / `streams-per-ip` | Per-IP rate limit, site `rate_limit`, or open stream cap ([`rate-limit`](modules/traffic-and-cache.md#rate-limit)) |
| `server-concurrency` / `client-concurrency` | Server or client in-flight cap |
| `token-rate` / `token-quota` / `org-quota` | Per-token or per-org caps ([`quotas`](modules/traffic-and-cache.md#quotas)) |

Slow visitors trigger automatic per-stream flow control (`advanced.stream.pause_at`: 2 MB / `resume_at`: 512 KB) so backpressure reaches your backend cleanly.

## Part 2: Private TCP/UDP Tunnels

Reach private services (databases, SSH, DNS) without publishing them to the web. Enabled by default via the [`tunnels`](modules/starter.md#tunnels) starter module.

1. **Declare on the machine next to the service (`aperio.yaml`):**
   ```yaml
   tunnels:
     mongo:
       target: 127.0.0.1:27017
     ssh:
       target: 127.0.0.1:22
     dns:
       target: 127.0.0.1:53
       protocol: tcp/udp
   ```
2. **Bind locally from another machine:**
   ```bash
   aperio-client bind mongo --server-url https://tunnel.example.com --server-token apr_xxxxxxxx
   # -> Listening on 127.0.0.1:27017 -> tunnel 'mongo'
   ```

![The Tunnels page: declared tunnels with the client that declared each one](images/dashboard-tunnels.png)

- **Authorization:** Requires the master token, the declaring token, or an org token with `allow_bind`. The declaring client dials only its declared targets.
- **End-to-end encryption:** Add `encrypt: true` (and matching `psk:` on both sides) on TCP tunnels for X25519 + ChaCha20-Poly1305 encryption so the server sees only ciphertext.
- **PROXY protocol v2:** Set `proxy_protocol: true` on TCP tunnels only when the backend expects a PROXY v2 header.
- **UDP:** Best-effort datagrams up to 64 KiB, one relay per local peer.

### Public Listeners

To open a public TCP or UDP port directly on `aperio-server` (no binder client needed), enable [`exposes`](modules/transport-and-routing.md#exposes) (and [`exposes-policy`](modules/transport-and-routing.md#exposes-policy) for org port allocations). Remember to publish the TCP/UDP port through your host firewall or Docker.

### Preview Environments

To mint short-lived PR preview hostnames via API or the [GitHub Action](../aperio-tunnel-action/README.md), see [`preview`](modules/transport-and-routing.md#preview).

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `429` during load test | Inspect `x-aperio-limit` header and raise `limits.ip_rate` or `limits.concurrent_requests` |
| `502` on large downloads | The client service sets a `limits.response_body` the file is over: raise it, or remove it (no limit by default) |
| Large downloads cut off at 50 MB | The client is 0.14.3 or older, where `limits.response_body` defaulted to `50MB`: upgrade it, or set a higher limit |
| `aperio-client bind` lists nothing | Verify token has `allow_bind` and belongs to the declaring client's org |

---

**Previous:** [04. Access and Tenants](04-access-and-tenants.md) | **Next:** [06. Operations and Observability](06-operations-and-observability.md) (dashboard, CLI, metrics, logs, alerts, and integrations)
