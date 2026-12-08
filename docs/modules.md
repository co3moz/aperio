# Modules

Extend Aperio's lean core (`aperio-server` Base) with official or third-party dynamic modules (`.so`, `.dylib`, `.dll`) built against a stable C-ABI (`aperio-abi`, ABI v1), without switching binaries or container images.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Base (`ModuleHost`) + 4 default-enabled modules + 30 optional modules + third-party `cdylib` |
| **Meta-packs** | `@starter`, `@minimal-prod`, `@hardened`, `@enterprise-auth`, `@saas`, `@observability`, `@full` |
| **Configured via** | `APERIO_MODULES`, Server Settings (`modules.*`), **Settings -> Modules**, `aperio.yaml` (`requires:`) |
| **Primary commands** | `aperio-server module <list\|packs\|enable\|disable\|on-demand\|install\|remove>`, `aperio-client api modules` |

## How It Works

```mermaid
flowchart LR
  C["aperio-client (requires: inbox, cache?)"] -- "x-aperio-require-modules" --> S["aperio-server ModuleHost"]
  S --> Check{"Active or in on_demand?"}
  Check -- "Active / Lazy Activated" --> OK["Upgrade 101 + x-aperio-modules"]
  Check -- "Missing Required" --> Deny["424 Failed Dependency + Pending Queue"]
  Deny --> UI["Dashboard: Settings -> Modules"]
```

- **One server image line:** Aperio ships a single `aperio-server:<version>` package and container image. You enable, disable, or pre-approve modules at runtime.
- **No client DLLs:** `aperio-client` stays a single portable binary. Clients declare what server modules they need with `requires:` and pass per-service JSON/YAML blobs under `services.<name>.modules:`.
- **Safe on-demand activation:** Clients can lazily activate modules only from the operator's pre-approved `modules.on_demand` pool. Clients never trigger remote downloads.

## Quick Setup

1. **Enable modules on the server (boot env or CLI):**
   ```bash
   # At container/process boot:
   APERIO_MODULES=@hardened,inbox,cache APERIO_SERVER_TOKEN=... aperio-server

   # Or persist into aperio.db while stopped:
   aperio-server module enable @hardened inbox
   aperio-server module on-demand cache pubsub
   ```
2. **Declare client requirements (`aperio.yaml`):**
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
3. **Verify before deploying:**
   ```bash
   aperio-client check
   # -> Server modules OK: inbox (active), cache (optional, available on-demand)

   aperio-client api capabilities
   # -> {"abi_version": 1, "modules": [...], "ui": [...]}
   ```

## Core vs Modules

### Base (`aperio-server`)

Always compiled in and active with zero configuration:

- HTTP/1.1, HTTP/2 (gRPC and trailers), WebSocket relay, streaming, and flow control
- Multiplexing, auto-pooling, hostname/path routing, and load balancing (`round-robin`, `primary-standby`, `sticky`)
- Health probes, graceful drain, simplified resilience profiles (`off`, `safe`, `aggressive`), and generous default limits (`100MB` body, `1000` concurrent requests, `256` tunnels)
- Core multi-tenancy (`OrgId` and hostname fencing), scoped tunnel tokens, dashboard users, RBAC, and admin keys
- Default visitor gate `access: aperio` (plus `deny`, `public`, `basic`, `bearer`)
- `/aperio/health`, `/aperio/metrics`, `/aperio/api/explain`, export/import, `APERIO_INIT_FILE`, and the adaptive dashboard shell

### Default-Enabled Modules (4)

Active out of the box for immediate productivity, and opt-out via `modules.disabled` on lean production nodes:

| Module | Category | Purpose |
| --- | --- | --- |
| `tunnels` | transport | Private TCP and UDP peer tunnels (`aperio-client bind`) |
| `inspector` | observability | Live traffic stream, request/response body capture, timeline waterfall, and replay |
| `stats` | observability | Persistent traffic statistics, history buckets, and CSV export |
| `topology` | observability | Live route, client, and backend topology graph |

### Optional Modules (30)

Enable individually, via `@meta-packs`, or via `modules.on_demand`:

| Category | Modules |
| --- | --- |
| **Transport and routing** | `compression`, `exposes` (requires `tunnels`), `exposes-policy` (requires `exposes`), `server-side`, `preview`, `alt-servers`, `resilience-tuning`, `sites`, `canary`, `maintenance`, `tls` |
| **Identity** | `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward`, `share-links` |
| **Security and WAF** | `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound` |
| **Traffic and caching** | `rate-limit`, `quotas`, `cache` |
| **Observability and automation** | `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks`, `inbox`, `pubsub`, `scaling`, `edge`, `ops-data` |

### Meta-Packs

Use any `@pack` name wherever a module ID is accepted (`APERIO_MODULES`, `modules.enabled`, `aperio-server module enable`, or **Settings -> Modules**). Dependencies (such as `exposes-policy -> exposes -> tunnels`) resolve automatically:

| Meta-Pack | Included Modules |
| --- | --- |
| `@starter` | `tunnels`, `inspector`, `stats`, `topology` |
| `@minimal-prod` | `tls`, `rate-limit`, `waf` (enabling via CLI also disables the 4 default-enabled starter modules) |
| `@hardened` | `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound` |
| `@enterprise-auth` | `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward` |
| `@saas` | `rate-limit`, `quotas`, `exposes`, `exposes-policy`, `ops-data` |
| `@observability` | `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks` |
| `@full` | All 34 official modules |

## Configuring Modules

### Settings Document

Persist lifecycle modes and per-module JSON configuration in `server-init.yaml` or via `PUT /aperio/api/settings`:

```yaml
settings:
  modules:
    enabled: ["@hardened", inbox]
    on_demand: [cache, pubsub]
    disabled: [inspector]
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

Installed dynamic libraries and their `.sha256` sidecars live under `<data_dir>/modules/` (or `modules.dir`).

> [!IMPORTANT]
> Official Linux server binaries link dynamically against `glibc` (`debian:bookworm-slim`) so `.so` modules can load via `dlopen`. Always verify checksums with `--sha256` when installing third-party binaries.

## Client Negotiation and Dashboard Integration

- **Handshake headers:** The client sends `x-aperio-require-modules` (`id` for required, `id?` or `id?optional` for optional). The server replies with `x-aperio-modules` listing active modules, or rejects with HTTP `424 Failed Dependency` if a required module is unavailable.
- **Dashboard UI tiers:** On load, the dashboard fetches `GET /aperio/api/capabilities` and adapts its sidebar, settings panes, and custom module views using three supported UI surfaces:
  1. **Declarative (`table-detail`):** Zero-JS table, detail inspector, and row actions driven purely by JSON manifest metadata.
  2. **Official ESM:** Bundled ES modules served from `/aperio/api/modules/{id}/ui/{path}`.
  3. **Sandboxed Iframe:** Third-party UIs rendered inside `<iframe sandbox="allow-scripts allow-forms">` with a `postMessage` bridge scoped strictly to `/aperio/api/modules/{id}/*`.

## Writing Third-Party Modules

Implement `aperio_sdk::AperioPlugin` in a `crate-type = ["cdylib"]` crate and export it with `aperio_export_module!`, or target the zero-dependency C header at [`aperio-abi/include/aperio_module.h`](../aperio-abi/include/aperio_module.h) from C, C++, Go, or Zig.

See [`examples/module-template/`](../examples/module-template/) for a complete starter project with an `on_request_pre` hook, Admin API route, sandboxed iframe UI, and multi-platform GitHub Actions workflow.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Client handshake fails with `HTTP 424` | A module listed in `requires:` is neither enabled nor in `modules.on_demand` | Run `aperio-server module enable <id>` or approve the pending request in **Settings -> Modules** |
| Dynamic `.so` fails to load on Linux | Host lacks `glibc` (for example Alpine/musl) or ABI mismatch | Use the official `aperio-server:<version>` container image (`debian:bookworm-slim`) and ABI v1 module build |
| Third-party module refused at boot | Missing checksum sidecar while `modules.allow_unsigned` is `false` | Install via `aperio-server module install FILE --sha256 <hex>` (or enable `allow_unsigned` for local dev only) |
| Module page missing from dashboard sidebar | Module is disabled or in `on_demand` without activation | Check `aperio-client api capabilities` and enable the module |

## Examples and Next Steps

- **Runnable examples:** [`modules`](examples/modules/) (meta-packs, `on_demand`, `disabled`, and client `requires:`), [`examples/module-template`](../examples/module-template/) (third-party `cdylib` template).
- **Related guides:** [Architecture](architecture.md#dynamic-module-host) for FFI isolation and `module_kv` internals; [Deployment](deployment.md) for Linux `glibc` packaging.
