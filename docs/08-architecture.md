# 08. Architecture

Internal design of Aperio: tunnel wire protocol v11, the 16-stage request pipeline, storage layout, and security trust boundaries.

## The Tunnel Protocol

One WebSocket carries tagged JSON control envelopes (`TunnelMessage`) alongside raw binary frames for bulk payloads (`PROTOCOL_VERSION` 11). Peers verify release pairing (`x-aperio-release`) and negotiate modules (`x-aperio-require-modules` / `x-aperio-modules`, returning `424` on missing required modules) during the WebSocket upgrade.

| Mechanism | Details |
| --- | --- |
| **`Ping` / `Pong`** | Heartbeat carrying the complete `services` list (`ServiceDecl`: binds, limits, gate, `cache_policy`, `modules`, flags, health). The server reads the list from every one, so services are added, changed and withdrawn on a connection that is up |
| **Buffered vs Streamed HTTP** | Small payloads ride in binary envelopes; larger ones (responses over 32 KB, uploads over 256 KB) and responses without a declared length stream as `[tag][id_len][id][payload]` chunks, so neither side holds a whole body; `limits.response_body` caps what a service relays, and is unset by default |
| **WebSockets, TCP, UDP** | Relayed end to end as raw binary frames; half-closed public TCP sends `TcpEof`; UDP is best effort |
| **Flow Control** | `StreamPause` at `advanced.stream.pause_at` (2 MB) and `StreamResume` below `resume_at` (512 KB) backpressure slow streams without blocking sibling streams or heartbeats. A client resumes by itself 30 s after the last pause, which the server repeats while the visitor is still behind; a stream past `backlog_limit` is cut |
| **A visitor leaving** | The server sends `ResponseAbort` for a response nobody reads any more, and the client closes its request to the backend. A download the cache is finishing by itself goes on |
| **Extensions** | Bounded zlib JSON compression (`CompressionStart`/`Ack`), pub/sub frames, `AuthAsk`/`AuthVerdict` for `forward` (`via: client`), `OtlpExport`, `Notice`, `Draining`, `ServerShutdown` |

The frame decoder, JSON parser, and zlib paths are continuously fuzzed ([`tools/fuzz/`](../tools/fuzz)). For constrained microcontrollers implementing the protocol by hand, see [10. The Embedded Profile](10-embedded-profile.md).

## A Request, in Order

`GET /aperio/api/explain` walks this exact pipeline without dispatching traffic:

| Stage | Action |
| --- | --- |
| **0. Module pre-hook** | Active pre-request module hooks inspect, mutate, or short-circuit |
| **1. Visitor IP** | Resolved from `X-Forwarded-For` / `real_ip_header` only behind trusted proxies |
| **2. Maintenance** | Active maintenance flag answers `503` |
| **3. Static site answer** | `sites` `redirect` or `respond` answers before rate limiting |
| **4. Visitor rate limit** | Per-IP bucket |
| **5. Visitor gate** | `access` check runs before routing so unauthenticated callers cannot probe clients |
| **6. Client wait / cold start** | Bounded by `gateway.timeout`; triggers autoscaling cold starts |
| **7. Admission** | Server-wide concurrency slot (`limits.concurrent_requests`) |
| **8. Site WAF & route limit** | Evaluated after admission because rules may inspect bodies |
| **9. Routing** | Eligibility, hostname, longest path, LB strategy, canary split, `allowed_ips`; misses hit serve-stale, `fallback`, or `504` |
| **10. Quotas** | Per-token and per-organization caps |
| **11. Response cache** | Two-tier lookup after routing because `cache.rules` belong to the serving client |
| **12. Client concurrency** | Per-service permit queue |
| **13. Dispatch** | Forward over selected tunnel connection and await answer |
| **14. Failover** | Re-dispatch on dropped client or retryable `5xx` |
| **15. Response** | Rewrite headers, tee to RAM/disk cache, capture, record stats, stream back |

## Server Runtime and Storage

Built on Tokio and Axum. Each tunnel connection owns a reader task and a bandwidth-paced writer task; requests await oneshot channels resolved by the reader. Runtime settings compile into an immutable snapshot validated before atomic swap.

| Store | Durable? | Contents |
| --- | --- | --- |
| `aperio.db` (SQLite WAL) | Yes | Settings, tokens, admin keys, users, sessions, orgs, webhooks/deliveries, inbox, statistics, `module_kv` |
| `audit.jsonl` | Yes | Tamper-evident hash-chained audit log |
| `<data_dir>/modules/` | Yes | Locally installed external module binaries and `.sha256` sidecars |
| `<data_dir>/cache/` | Yes | Persistent disk cache (`index.db` + two-level hashed body shards) |
| `<data_dir>/tls/` | Yes | ACME account and issued certificates |
| Process RAM | No | Connected clients, pending requests, RAM cache tier, rate-limit buckets, inspector captures, latency windows, manual maintenance flags, outlier ejection state |

**TLS roots:** Client tunnel dials trust only compiled-in Mozilla roots (blocking host-CA tunnel interception). Other outbound HTTPS calls use the host certificate store, except `h2://` backends and server-side WebSocket dials which use compiled-in roots.

## Trust Boundaries

**Core rule:** the client does not trust the server, and the server does not trust the visitor.

| Boundary | Enforcement |
| --- | --- |
| **Visitor -> Server** | Generous base caps, optional WAF/rate-limits, trusted-proxy-only `X-Forwarded-For`, default `access: aperio` gate (or `deny`), escalating login lockout |
| **Anyone -> Admin API** | RBAC sessions + optional TOTP/passkeys; visitor sessions never open `/aperio`; `security.admin_allowed_ips` fences admin routes; `/aperio/metrics` requires its token |
| **Server -> External Modules** | Operator-installed local binaries only (SHA-256 pinning, never downloaded on client demand); panic-isolated FFI; third-party UIs sandboxed in iframes scoped to `/aperio/api/modules/{id}/*` |
| **Server -> Client** | Server never dials clients; scoped tokens, canary tokens, device pinning; clients dial only declared targets/tunnels and bound frame/decompression sizes |
| **Server -> Callbacks** | `outbound.allowlist` / `outbound.block_private` fence webhooks, scaling, JWKS, `forward`, OIDC, and ACME; no redirects followed |

### Server to a Client's Target

`server_side:` requires both an explicit server allowlist (`security.server_side_targets`, empty by default) and `allow_server_side` on the client's token. Matching checks the literal configured target, visitor headers cannot alter it, and disallowed targets fail rather than falling back to the tunnel.

**Out of scope (not defended by Aperio):** a compromised client host or backend, a leaked master token, an untrusted native plugin installed by the operator, backend bugs, and volumetric L3/L4 floods.

---

**Previous:** [07. Deployment](07-deployment.md) | **Next:** [09. Developing Modules](09-developing-modules.md) (building custom third-party plugins)
