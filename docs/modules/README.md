# Module Catalog

Individual guide, activation command, and working example for every official Aperio module (4 enabled by default + 36 optional).

To learn how enabling, disabling, `on_demand`, `@meta-packs`, and client `requires:` work, read [03. Modules](../03-modules.md) first.

## Categories

| Page | Modules Covered |
| --- | --- |
| [Starter Modules](starter.md) | `tunnels`, `inspector`, `stats`, `topology` (on by default) |
| [Transport and Routing](transport-and-routing.md) | `compression`, `exposes`, `exposes-policy`, `server-side`, `preview`, `alt-servers`, `resilience-tuning`, `sites`, `canary`, `maintenance`, `tls` |
| [Identity](identity.md) | `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward`, `share-links` |
| [Security](security.md) | `waf`, `guard-pinning`, `guard-canary`, `guard-stealth`, `guard-strict`, `guard-outbound` |
| [Traffic and Cache](traffic-and-cache.md) | `rate-limit`, `quotas`, `cache` |
| [Observability and Automation](observability-and-automation.md) | `analytics`, `logging-audit`, `otel`, `alerts`, `webhooks`, `inbox`, `pubsub`, `scaling`, `edge`, `ops-data` |

## Quick Activation Cheat Sheet

```bash
# Enable one or more modules at startup:
APERIO_MODULES=cache,waf,alerts APERIO_SERVER_TOKEN=... aperio-server

# Or persist with the CLI:
aperio-server module enable cache waf alerts
aperio-server module disable inspector        # opt out of a starter module
aperio-server module on-demand inbox pubsub   # let clients activate on connect
```
