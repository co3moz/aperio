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

With [`cache.enabled`](modules/traffic-and-cache.md#cache) set, `aperio-server` answers repeated `GET`/`HEAD` requests from a fast **memory tier** (`64MB` default) and an optional **persistent disk tier** (`<data_dir>/cache/`, survives restarts) using path-keyed `cache.rules:`, conditional origin `304` revalidation, aligned range-slice caching, and `cache.offline: true` stale serving.

### Limits and Backpressure

How much runs at once is unlimited until you write a number. A server-wide cap goes into the server settings, and a cap for one service into its `aperio.yaml`:

| What is counted | Server-wide (settings) | One service (`aperio.yaml`) | Past it |
| --- | --- | --- | --- |
| HTTP requests | `limits.concurrent_requests` | `limits.concurrent_requests` | Server-wide: `429`. One service: they queue, and get a `429` after `gateway.timeout` |
| Open WebSockets | `limits.websockets` | `limits.websockets` | `503` |

```yaml
services:
  game:
    target: http://localhost:3000
    hostname: game.example.com
    limits:
      websockets: 100          # the 101st gets a 503 until one of them closes
```

- WebSockets and requests are counted apart: 100 open sockets take nothing from `concurrent_requests`.
- A streamed response (server-sent events, a large download) counts server-wide until it begins, and for its service until it ends or its visitor leaves. A service with `concurrent_requests: 100` and 100 event streams open has no place left, and the next request waits until its `504`. Give such a service a number that covers its streams, or none.
- A service's `concurrent_requests` is per tunnel connection. With `connections: 3` and `concurrent_requests: 8`, its backend can get 24 at once.
- The client counts a service's WebSockets, over all of its connections. Two clients serving the same hostname each allow the number they were given.
- With no cap, the machine's own ceiling is the limit. The server warns at startup when it may open too few files (`ulimit -n`).

These have a default: `limits.request_body: 100MB`, `limits.tunnels: 256`, `limits.connections_per_service: 16`, `limits.ip_rate: { burst: 500, per_second: 50 }`.

Every `429`, and the `503` of a service at its WebSocket limit, names its trigger in the `x-aperio-limit` header:

| `x-aperio-limit` | Trigger |
| --- | --- |
| `ip` / `streams-per-ip` | The server's own per-visitor limits, `limits.ip_rate` and `limits.streams_per_ip` |
| `route` | A site's `rate_limit` ([`rate-limit`](modules/traffic-and-cache.md#rate-limit)) |
| `server-concurrency` / `client-concurrency` | Server or client in-flight cap |
| `service-websockets` | The service's own `limits.websockets` |
| `token-rate` / `token-quota` / `org-quota` | [Per-token or per-org caps](modules/traffic-and-cache.md#token-and-organization-limits) |

Slow visitors trigger automatic per-stream flow control (`advanced.stream.pause_at`: 2 MB / `resume_at`: 512 KB) so backpressure reaches your backend cleanly.

### Timeouts

A service's `timeout` (default `30s`) is how long its backend may take to *answer*, and the server waits as long as you write there. It is not a limit on how long a transfer takes:

- An upload may take as long as it needs while it keeps moving. The time to answer counts from its end.
- A download may take as long as it needs, but a file whose length the backend declared may not stall for longer than `timeout`.
- A response without a length, such as server-sent events, may stay quiet for ten minutes, or for `timeout` when that is longer.
- `response_timeout` changes only how long the *server* waits. You need it when that should differ from `timeout`.

## Part 2: Private TCP/UDP Tunnels

Reach private services (databases, SSH, DNS) without publishing them to the web. [Built in](modules/starter.md#tunnels), with nothing to enable.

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
   `aperio-client bind --list` prints the tunnels your token may bind. The local port is the tunnel's own, or another one when a program on your computer already uses it; `binds:` in `aperio.yaml` sets it (`mongo: 37017`).

![The Tunnels page: declared tunnels with the client that declared each one](images/dashboard-tunnels.png)

- **Authorization:** Requires the master token, the declaring token, or an org token with `allow_bind`. The declaring client dials only its declared targets.
- **End-to-end encryption:** Add `encrypt: true` (and matching `psk:` on both sides) on TCP tunnels for X25519 + ChaCha20-Poly1305 encryption so the server sees only ciphertext.
- **PROXY protocol v2:** Set `proxy_protocol: true` on TCP tunnels only when the backend expects a PROXY v2 header.
- **UDP:** Best-effort datagrams up to 64 KiB, one relay per local peer.

### Public Listeners

To open a public TCP or UDP port directly on `aperio-server` (no binder client needed), create an [expose](modules/transport-and-routing.md#exposes); an [allocation](modules/transport-and-routing.md#exposes-policy) says which ports an organization may use. Both are built in.

A client can also open the port for its own tunnel, with a token that carries `allow_expose` and within the organization's allocation (the master token needs none):

```bash
aperio-client expose minecraft                 # -> minecraft  tunnel.example.com:25565 (tcp)
aperio-client expose minecraft --port 20001 --host play.example.com
aperio-client expose minecraft --close
```

Without `--port` it is the tunnel's own when that is allocated, else the first free one. The port stays open until it is closed, and only clients of the same token can be behind it. An encrypted tunnel cannot have one. `--host` is the address to tell visitors, for when the server's own name leads to a CDN, which does not relay raw TCP.

Remember to publish the TCP/UDP port through your host firewall or Docker.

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
