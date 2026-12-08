# Architecture

Inside Aperio: the tunnel wire protocol (`PROTOCOL_VERSION` 11), dynamic C-ABI module host, 16-stage request pipeline, storage matrix, and security trust boundaries.

## System Overview

```mermaid
flowchart LR
  V["Visitor (HTTP/HTTPS/WS/gRPC)"] --> S["aperio-server (Tokio + Axum)"]
  subgraph Server ["aperio-server Process"]
    S <--> MH["ModuleHost (C-ABI v1 .so/.dylib/.dll)"]
    S <--> DB["aperio.db + audit.jsonl + cache/"]
  end
  C["aperio-client (Private Network)"] -- "Outbound WSS Tunnel (v11)" --> S
  C --> B["Local Backend / Static Dir / TCP-UDP"]
```

`aperio-server` is the only public-facing component. `aperio-client` dials out over WebSocket and holds persistent connections open; all proxied traffic travels back through those outbound connections, requiring zero inbound ports on private networks.

## The Tunnel Protocol

One WebSocket carries tagged JSON control envelopes (`TunnelMessage`) alongside raw binary frames for bulk payloads. Clients and servers pair strictly on the same `major.minor` release (`x-aperio-release`), so both ends always speak `PROTOCOL_VERSION` 11. See [The Embedded Profile](embedded-profile.md) for the minimal device subset.

### Handshake Module Negotiation

- **`x-aperio-require-modules` (client to server):** lists required (`id`) and optional (`id?` / `id?optional`) server modules. Pre-approved `modules.on_demand` modules activate lazily; missing required modules fail fast with `424 Failed Dependency` and queue an operator approval entry.
- **`x-aperio-modules` (server to client):** returns active server modules (`id@version`).

### Wire Primitives

| Mechanism | Behavior |
| --- | --- |
| **`Ping` / `Pong`** | Heartbeat carrying the complete `services` declaration (`ServiceDecl`: binds, limits, gate, `cache_policy`, `modules`, flags, health); applied idempotently on reconnect |
| **Buffered vs Streamed HTTP** | Small bodies ride inside binary envelopes; responses > 32 KB and uploads > 256 KB stream as `[tag][id_len][id][payload]` chunks bounded by `limits.response_body` |
| **WebSockets, TCP, UDP** | Relayed end to end in raw binary frames; half-closed public TCP sends `TcpEof`; UDP is best effort |
| **Per-Stream Flow Control** | `StreamPause` at `advanced.stream.pause_at` (2 MB) and `StreamResume` below `resume_at` (512 KB) propagate TCP backpressure without stalling sibling streams or heartbeats (auto-resumes after 30 s; misbehaving peers cut off at `backlog_limit`) |
| **Optional Extensions** | `compression` (bounded zlib on JSON frames), `pubsub` (`Subscribe`/`Publish`), `auth-forward` (`AuthAsk`/`AuthVerdict`), `OtlpExport`, `Notice`, `Draining`, `ServerShutdown` |

The frame decoder, JSON parser, and zlib paths are continuously fuzzed ([`tools/fuzz/`](../tools/fuzz)).

## Dynamic Module Host

`aperio-server` isolates optional capabilities behind an embedded `ModuleHost` and stable C-ABI v1 ([`aperio-abi/include/aperio_module.h`](../aperio-abi/include/aperio_module.h)):

- **Discovery and verification:** Dynamic libraries in `<data_dir>/modules/` (or `modules.dir`) export a single `aperio_module_v1()` entry point returning metadata, capability bitflags (`CAP_*`), and vtable pointers. Operators pin SHA-256 checksums on install (`aperio-server module install --sha256`).
- **Capability hooks:** Modules subscribe only to what they need: `CAP_REQUEST_PRE`, `CAP_RESPONSE_POST`, `CAP_CLIENT_DECLARE`, `CAP_API_ROUTES` (`/aperio/api/modules/{id}/*`), `CAP_DASHBOARD_UI` (`/aperio/api/modules/{id}/ui/*`), `CAP_EVENT_SUB`, and `CAP_KV_STORE`.
- **Fault and storage isolation:** Every FFI call runs inside `catch_unwind` so module panics cannot crash the host. Persistent module state uses host vtable callbacks writing namespaced keys in `aperio.db`'s `module_kv` table.

See [Modules](modules.md) for the full 34-module catalog and third-party SDK.

## A Request, in Order

`GET /aperio/api/explain` evaluates this exact pipeline without sending traffic:

| Stage | Action |
| --- | --- |
| **0. Module pre-hook** | Active `CAP_REQUEST_PRE` modules (`waf`, `rate-limit`, `inbox`, custom) inspect, mutate, or short-circuit |
| **1. Visitor IP** | Resolved from `X-Forwarded-For` / `real_ip_header` only behind trusted proxies |
| **2. Maintenance** | Active `maintenance` flag for the hostname answers `503` |
| **3. Static site answer** | `sites` `redirect` or `respond` answers before rate limiting |
| **4. Visitor rate limit** | Per-IP bucket (`rate-limit` module) |
| **5. Visitor gate** | `access` check runs before routing so unauthenticated callers cannot probe clients |
| **6. Client wait / cold start** | Bounded by `gateway.timeout`; triggers `scaling` cold starts |
| **7. Admission** | Server-wide concurrency slot (`limits.concurrent_requests`) |
| **8. Site WAF & route limit** | Evaluated after admission because rules may inspect request bodies |
| **9. Routing** | Eligibility, hostname, longest path, LB strategy, `canary` split, `allowed_ips`; misses hit serve-stale, `fallback`, or `504` |
| **10. Quotas** | Per-token and per-organization caps (`quotas` module) |
| **11. Response cache** | Two-tier lookup after routing because `cache.rules` belong to the serving client |
| **12. Client concurrency** | Per-service permit queue (`limits.concurrent_requests` on client) |
| **13. Dispatch** | Forward over selected tunnel connection and await response head/stream |
| **14. Failover** | Re-dispatch on dropped client or retryable `5xx` per `resilience.failover` |
| **15. Response** | Rewrite headers, tee to RAM/disk cache, capture (`inspector`), record (`stats`), stream to visitor |

## Inside the Server

Built on [Tokio](https://tokio.rs) and [Axum](https://github.com/tokio-rs/axum). Each tunnel connection owns a reader task and a bandwidth-paced writer task; requests await oneshot channels resolved by the reader. Runtime settings compile into an immutable snapshot validated before atomic swap.

### State and Storage Matrix

| Store | Persistence | Contents |
| --- | --- | --- |
| `aperio.db` (SQLite WAL) | Durable | Settings, tokens, admin keys, users, sessions, orgs, webhooks/deliveries, inbox, statistics, `module_kv` |
| `audit.jsonl` | Durable (hash-chained) | Tamper-evident administrative and security audit log (`aperio-server audit verify`) |
| `<data_dir>/modules/` | Durable | Installed dynamic libraries (`.so`, `.dylib`, `.dll`) and `.sha256` sidecars |
| `<data_dir>/cache/` | Durable | Persistent disk cache (`index.db` + two-level hashed body shards) when `cache.persistent.enabled` is on |
| `<data_dir>/tls/` | Durable | ACME account credentials and issued certificates |
| Process RAM | Volatile (resets on restart) | Connected clients, pending requests, RAM cache tier, rate-limit buckets, inspector captures, latency windows, manual maintenance flags, outlier ejection state |

### TLS Model

- **Inbound (`tls` module):** Rustls SNI selection checks ACME certs, then `tls.certificates`, then wildcards; unknown SNI gets no handshake. ACME TLS-ALPN-01 (`acme-tls/1`) answers on port 443 only while an order is active.
- **Outbound:** The client's tunnel dial trusts only compiled-in Mozilla roots (preventing host-CA tunnel interception). Other outbound HTTPS calls (webhooks, OIDC, JWKS, scaling, OTLP, ACME, client-to-backend) use the host root store, except `h2://` backends and server-side WebSocket dials which use compiled-in roots.

## Trust Boundaries

**Core principle:** the client does not trust the server, and the server does not trust the visitor.

| Boundary | Enforcement |
| --- | --- |
| **Visitor -> Server** | Generous base ceilings (`100MB` body, `1000` concurrency, `256` tunnels), optional `@hardened` WAF/rate-limits, trusted-proxy-only `X-Forwarded-For`, default `access: aperio` gate (or `deny`), login lockout |
| **Anyone -> Admin API** | RBAC sessions + optional TOTP/passkeys; visitor sessions never open `/aperio`; `security.admin_allowed_ips` fences admin routes; `/aperio/metrics` requires its token |
| **Server -> Dynamic Modules** | Operator-installed local binaries only (optional SHA-256 pinning, never downloaded on client request); clients can trigger only pre-approved `on_demand` modules; third-party UIs run in sandboxed iframes scoped to `/aperio/api/modules/{id}/*` |
| **Server -> Client** | Server never dials out to clients; scoped tokens + `guard-canary` + `guard-pinning`; clients dial only declared targets/tunnels and bound frame/decompression sizes |
| **Server -> Callbacks** | `outbound.allowlist` / `outbound.block_private` (`guard-outbound`) fence webhooks, scaling, JWKS, `forward`, OIDC, and ACME; redirects never followed; scaling requires HTTPS + public IPs by default |

### Server to a Client's Target

`server_side:` (`server-side` module) lets the server dial an internal target directly without traversing the client tunnel. Because a tenant chooses the address, it requires both an explicit server allowlist (`security.server_side_targets`, empty by default) and `allow_server_side` on the client's token. Matching checks the literal configured target, visitor headers cannot alter the destination, and unapproved targets fail rather than falling back to the tunnel.

> [!NOTE]
> **Out of scope (not defended by Aperio):** a compromised client host or backend, a leaked master token, an untrusted native dynamic module installed by the operator, backend application bugs, and volumetric L3/L4 floods (handled by your CDN or edge firewall).

## Examples and Next Steps

- **Runnable examples:** [`grpc`](examples/grpc/), [`modules`](examples/modules/), [`encrypted_tunnels`](examples/encrypted_tunnels/), [`behind_proxy`](examples/behind_proxy/).
- **Related guides:** [The Embedded Profile](embedded-profile.md) for custom microcontroller clients; [Modules](modules.md) for C-ABI v1 plugin authoring.
