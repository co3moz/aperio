# Modules

Aperio separates its small, reliable core (`aperio-server` base) from optional capabilities packaged as dynamic modules (`.so` on Linux, `.dylib` on macOS, `.dll` on Windows) built against a stable C-ABI (`aperio-abi`, ABI v1).

The server ships as a single package and container image line (`aperio-server:<version>`). You choose which modules are active, approved for client on-demand activation, or disabled without changing binaries.

## Core vs Modules

### Base (`aperio-server`)

Always present and zero-configuration:

- HTTP/1.1, HTTP/2 (including gRPC and trailers), WebSocket relay, streaming, and flow control
- Multiplexing and auto-pooling, hostname and path routing, load balancing (`round-robin`, `primary-standby`, `sticky`)
- Health probing, graceful drain, simplified resilience profiles (`off`, `safe`, `aggressive`), and generous default limits (`100MB` request body, `1000` concurrent requests, `256` tunnels)
- Core multi-tenancy (`OrgId` and organization hostname fencing), scoped tunnel tokens, dashboard users, RBAC, and admin keys
- Default visitor access policy `access: aperio` (with `deny`, `public`, `basic`, and `bearer` built in)
- `/aperio/health`, `/aperio/metrics`, `/aperio/api/explain`, export/import, `APERIO_INIT_FILE`, and the modular dashboard shell

### Default-Enabled Modules (4)

Active by default for immediate developer productivity, and individually opt-out via `modules.disabled` in resource-constrained production deployments:

| Module | Category | Purpose |
| --- | --- | --- |
| `tunnels` | transport | Private TCP and UDP peer tunnels (`aperio-client bind`) |
| `inspector` | observability | Live traffic stream, request and response body capture, timeline waterfall, and replay |
| `stats` | observability | Persistent traffic statistics, history buckets, and CSV export |
| `topology` | observability | Live route, client, and backend topology graph |

### Optional Modules (30)

Available on demand, individually, or through curated `@meta-packs`:

- **Transport and routing:** `compression`, `exposes` (requires `tunnels`), `exposes-policy` (requires `exposes`), `server-side`, `preview`, `alt-servers`, `resilience-tuning`, `sites`, `canary`, `maintenance`, `tls`
- **Identity:** `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward`, `share-links`
- **Security and WAF:** `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound`
- **Traffic and caching:** `rate-limit`, `quotas`, `cache`
- **Observability, automation, and operations:** `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks`, `inbox`, `pubsub`, `scaling`, `edge`, `ops-data`

### Meta-Packs

Use a `@pack` name anywhere a module ID is accepted (`modules.enabled`, `APERIO_MODULES`, `aperio-server module enable`, or the dashboard Modules pane). Dependencies such as `exposes-policy -> exposes -> tunnels` are resolved automatically:

- `@starter`: `tunnels`, `inspector`, `stats`, `topology` (the four default-enabled modules)
- `@minimal-prod`: `tls`, `rate-limit`, `waf` (lean production edge; pair with `modules.disabled: [inspector, topology, stats, tunnels]` to run without starter modules)
- `@hardened`: `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound`
- `@enterprise-auth`: `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward`
- `@saas`: `rate-limit`, `quotas`, `exposes`, `exposes-policy`, `ops-data`
- `@observability`: `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks`
- `@full`: every official module (all 34)

## Configuring Modules

### Boot Environment Variable

`APERIO_MODULES` accepts a comma-separated list of module IDs and `@meta-packs` at startup:

```bash
APERIO_MODULES=@hardened,inbox,cache aperio-server
```

### Settings Document

Persist module modes and per-module JSON configuration in the server settings (or via the dashboard under **Settings -> Modules**):

```yaml
settings:
  modules:
    enabled:
      - "@hardened"
      - inbox
    on_demand:
      - cache
      - pubsub
    disabled:
      - inspector
    config:
      waf:
        blocked_paths: ["^/wp-admin", "\\.env$"]
      inbox:
        max_entries: 500
```

### Server CLI

```bash
aperio-server module list
aperio-server module packs
aperio-server module enable @hardened inbox
aperio-server module disable inspector stats
aperio-server module on-demand cache pubsub
aperio-server module install ./libaperio_mod_waf.so --sha256 <hex>
aperio-server module remove waf
```

Dynamic module binaries live in `<data_dir>/modules/` (or the directory set by `modules.dir`).

## Client Module Negotiation and On-Demand Activation

`aperio-client` stays a single portable binary with no client-side DLLs. Clients declare server module requirements in `aperio.yaml`:

```yaml
requires:
  - inbox
  - cache?optional

services:
  webhooks:
    target: http://127.0.0.1:3000
    hostname: hooks.example.com
    webhook_inbox: true
    modules:
      inbox:
        capture_headers: true
```

During the WebSocket tunnel handshake:

1. `aperio-client` sends `x-aperio-require-modules` combining explicit `requires:` entries with optional auto-inferred module hints.
2. `aperio-server` checks each requested module. If it is in the operator-approved `modules.on_demand` pool, the server activates it immediately.
3. If a required module (without `?` or `?optional`) is not active and not in `on_demand`, the server rejects the handshake with HTTP `424 Failed Dependency` naming the missing module and records a pending request in the dashboard so an operator can review and approve it. Clients never trigger remote downloads.
4. On success, the server returns `x-aperio-modules` listing active modules, and per-service `modules:` blobs travel in `ServiceDecl` to loaded modules' `on_client_declare` hooks.

Check compatibility before deploying with `aperio-client check`.

## Dashboard Integration

The dashboard fetches `GET /aperio/api/capabilities` at startup and dynamically adapts its navigation, settings panes, and slots:

1. **Declarative (`table-detail`):** Zero-JS list, detail inspector, and row actions driven purely by JSON manifest metadata.
2. **Official ESM:** Embedded ES modules served from `/aperio/api/modules/{id}/ui/{path}`.
3. **Sandboxed Iframe:** Third-party UIs run inside `<iframe sandbox="allow-scripts allow-forms">` with a `postMessage` bridge scoped strictly to `/aperio/api/modules/{id}/*`.

## Writing Third-Party Modules

Implement `aperio_sdk::AperioPlugin` in a `crate-type = ["cdylib"]` crate and export it with `aperio_export_module!`, or target the zero-dependency C header at [`aperio-abi/include/aperio_module.h`](../aperio-abi/include/aperio_module.h) from C, C++, Go, or Zig.

See [`examples/module-template/`](../examples/module-template/) in the repository for a complete starter project with a working `on_request_pre` hook, Admin API endpoint, sandboxed iframe UI, and multi-platform GitHub Actions workflow.

## Examples

[`modules`](examples/modules/).
