# 03. Modules

Aperio starts with a lean core and lets you turn optional features on or off without switching binaries or container images.

## What Is Always Included (Base)

You never need to enable a module for core tunneling:

- HTTP/1.1, HTTP/2 (gRPC), WebSockets, static file serving, and streaming
- Hostname/path routing, load balancing (`round-robin`, `primary-standby`, `sticky`), health probes, and failover
- Default visitor gate (`access: aperio`, plus `public`, `deny`, `basic`, `bearer`)
- Scoped tunnel tokens, dashboard users, RBAC, organizations, and hostname fences
- Embedded dashboard shell, `/aperio/health`, `/aperio/metrics`, `/aperio/api/explain`, and export/import

## What Is On by Default (Starter Modules)

Four quality-of-life modules are enabled automatically on a fresh install, and can be switched off in lean production setups:

| Module | What It Adds |
| --- | --- |
| [`tunnels`](modules/starter.md#tunnels) | Private TCP/UDP port tunneling (`aperio-client bind`) |
| [`inspector`](modules/starter.md#inspector) | Request/response body capture, waterfall timeline, and replay |
| [`stats`](modules/starter.md#stats) | Persistent traffic charts, history buckets, and CSV export |
| [`topology`](modules/starter.md#topology) | Live routing map in the dashboard |

## How to Turn Modules On and Off

Pick whichever workflow fits your setup. All four control the exact same module state:

### 1. Boot Environment Variable (Quickest for Docker)

```bash
APERIO_MODULES=cache,waf,alerts APERIO_SERVER_TOKEN=... aperio-server
```

### 2. Server CLI (Persists to `aperio.db`)

```bash
aperio-server module list                     # See every module and its current state
aperio-server module packs                    # See curated bundles (@meta-packs)
aperio-server module enable cache waf alerts  # Turn modules on (dependencies resolve automatically)
aperio-server module disable inspector        # Turn a default module off
aperio-server module on-demand pubsub inbox   # Allow clients to activate these automatically
```

### 3. First-Start Config (`server-init.yaml`)

```yaml
settings:
  modules:
    enabled: ["@hardened", cache, inbox]
    on_demand: [pubsub]
    disabled: [inspector]
```

### 4. Dashboard UI (Live, No Restart Needed)

Open `/aperio` -> **Settings -> Modules**. From there you can toggle individual modules, apply a `@meta-pack` with one click, and approve or deny pending module requests from clients.

> [!NOTE]
> The dashboard automatically hides pages and settings belonging to disabled modules, and reveals them as soon as you enable the module.

## Meta-Packs (One-Word Bundles)

Instead of listing modules one by one, pass any `@pack` name wherever a module ID is accepted:

| Meta-Pack | Best For | Modules Included |
| --- | --- | --- |
| `@starter` | Default developer experience | `tunnels`, `inspector`, `stats`, `topology` |
| `@minimal-prod` | Lean internet-facing edge | `tls`, `rate-limit`, `waf` (via CLI also disables the 4 starter modules) |
| `@hardened` | Strict security posture | `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound` |
| `@enterprise-auth` | Corporate SSO and MFA | `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward` |
| `@saas` | Multi-tenant hosting | `rate-limit`, `quotas`, `exposes`, `exposes-policy`, `ops-data` |
| `@observability` | Traces, alerts, audit, webhooks | `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks` |
| `@full` | Everything turned on | All 40 official modules |

Example:

```bash
APERIO_MODULES=@hardened,@observability,cache APERIO_SERVER_TOKEN=... aperio-server
```

## Requiring Modules from `aperio-client` (`requires:`)

If a client depends on a server feature (for example `inbox` or `cache`), declare it in `aperio.yaml`:

```yaml
requires:
  - inbox           # Required: fail fast if unavailable on the server
  - cache?optional  # Optional: log a warning if unavailable, but still connect

services:
  webhooks:
    target: http://localhost:3000
    hostname: hooks.example.com
    webhook_inbox: true
```

What happens when the client connects:

1. If the module is **enabled**, the client connects normally.
2. If the module is in **`modules.on_demand`**, the server activates it automatically on first connect.
3. If a required module is **disabled**, the server refuses the handshake with HTTP `424 Failed Dependency` naming the missing module, and queues a pending approval in **Settings -> Modules**. Clients never install software on the server without operator approval.

Run `aperio-client check` before deploying to verify that the server satisfies every `requires:` entry.

## Browse Every Module (With Examples)

Every single official module has its own explanation, activation command, and runnable example in the **[Module Catalog](modules/README.md)**:

- [Starter Modules](modules/starter.md): `tunnels`, `inspector`, `stats`, `topology`
- [Transport and Routing](modules/transport-and-routing.md): `compression`, `exposes`, `exposes-policy`, `server-side`, `preview`, `alt-servers`, `resilience-tuning`, `sites`, `canary`, `maintenance`, `tls`
- [Identity](modules/identity.md): `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward`, `share-links`
- [Security](modules/security.md): `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound`
- [Traffic and Cache](modules/traffic-and-cache.md): `rate-limit`, `quotas`, `cache`
- [Observability and Automation](modules/observability-and-automation.md): `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks`, `inbox`, `pubsub`, `scaling`, `edge`, `ops-data`

> [!TIP]
> Want to write your own custom module? See [09. Developing Modules](09-developing-modules.md).

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Client fails with `HTTP 424` | A module in `requires:` is off and not in `on_demand` | Run `aperio-server module enable <id>` or approve it in **Settings -> Modules** |
| Dashboard page is missing | The module behind that page is disabled | Check `aperio-client api capabilities` and enable the module |
| Setting saved but does nothing | Its owning module is turned off | Enable the module shown in the [Module Catalog](modules/README.md) |

---

**Previous:** [02. Configuration](02-configuration.md) | **Next:** [04. Access and Tenants](04-access-and-tenants.md) (visitor gates, tunnel tokens, users, and organizations)
