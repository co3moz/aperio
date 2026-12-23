# Examples

Runnable configuration folders organized by scenario. Each folder contains a client `aperio.yaml` and, when server settings are needed, a `server-init.yaml`.

## Running an Example

Replace placeholder tokens (`apr_<scenario>_change_me`), hostnames, and addresses, then validate and run:

```bash
aperio-server check server-init.yaml
APERIO_SERVER_TOKEN=apr_simple_change_me APERIO_INIT_FILE=server-init.yaml aperio-server

# In another terminal, inside the example folder:
aperio-client check
aperio-client
```

> [!NOTE]
> `server-init.yaml` is applied once into an empty `APERIO_DATA_DIR`; after first start, edit settings from the dashboard or API. Because live routes default to `access: aperio`, examples meant for anonymous visitors explicitly set `access: public`.

## Basics and Modules

| Folder | Scenario |
| --- | --- |
| [simple](simple/) | Minimal single backend on port 3000 |
| [multiple_services](multiple_services/) | Three backends sharing one multiplexed tunnel |
| [modules](modules/) | `enabled`, `on_demand`, per-module `config`, and client `requires:` |
| [static_site](static_site/) | Serving local directories with `serve:` and no backend |
| [grpc](grpc/) | HTTP/2 (`h2c://`) backend with gRPC health checks |
| [headers](headers/) | Request/response header edits and security header presets |

## Traffic, Routing, and Caching

| Folder | Scenario |
| --- | --- |
| [health_check](health_check/) | Per-service backend health probing |
| [load_balancing](load_balancing/) | Primary/standby priority tiers and sticky sessions |
| [failover](failover/) | Mid-request client failover (`retry-wait`) |
| [cache](cache/) | Two-tier memory/disk cache, path rules, 304 revalidation, range slices, and offline serving |
| [tuning](tuning/) | Concurrency caps, connection pools, bandwidth pacing, and timeouts |
| [routes](routes/) | Server-only static `redirect` and `respond` sites |
| [traffic_rules](traffic_rules/) | Per-site WAF rules, rate limits, fallbacks, and custom error pages |
| [random_subdomain](random_subdomain/) | Wildcard random preview subdomains with `noindex` |

## Security, Identity, and Tenancy

| Folder | Scenario |
| --- | --- |
| [visitor_auth](visitor_auth/) | Mixed `basic`, `public`, server-wide gate, and `allowed_ips` |
| [oidc](oidc/) | Per-hostname visitor SSO with an external identity provider |
| [share_links](share_links/) | Temporary signed share URLs bypassing a gate |
| [organizations](organizations/) | Multi-tenant child organization with scoped token |

## Tunnels, Integrations, and Operations

| Folder | Scenario |
| --- | --- |
| [emergency_tunnels](emergency_tunnels/) | Private MongoDB, SSH, and TCP/UDP DNS peer tunnels (`bind`) |
| [encrypted_tunnels](encrypted_tunnels/) | End-to-end X25519 + PSK encrypted TCP tunnel |
| [public_expose](public_expose/) | Server-managed public TCP listener forwarding into a tunnel |
| [messaging](messaging/) | Client-to-client pub/sub, `run:` hook, and local HTTP/MQTT faces |
| [autoscaling](autoscaling/) | Cold-start / scale-out webhook and `idle_timeout` scale-in |
| [behind_proxy](behind_proxy/) | Trusted reverse proxy / CDN `X-Forwarded-For` configuration |
| [observability](observability/) | Prometheus metrics, JSONL access log, OTel traces, alerts, and audit rotation |
