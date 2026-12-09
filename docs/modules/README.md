# Module Catalog

Individual guide and working example for every official Aperio module, and for the built-in features that were modules once (marked **Built in**: there is nothing to enable for those).

To learn how enabling, disabling, `on_demand`, and client `requires:` work, read [03. Modules](../03-modules.md) first.

## Categories

| Page | Modules | Built in |
| --- | --- | --- |
| [Starter](starter.md) | | `tunnels`, `inspector`, `stats`, `topology` |
| [Transport and Routing](transport-and-routing.md) | `compression`, `maintenance` | `exposes`, `exposes-policy`, `server-side`, `preview`, `alt-servers`, `resilience-tuning`, `sites`, `canary`, `tls` |
| [Identity](identity.md) | | `share-links`, `auth-oidc`, `auth-passkeys`, `auth-totp`, `auth-jwt`, `auth-forward` |
| [Security](security.md) | `waf`, `guard-pinning`, `guard-canary`, `guard-stealth` | `guard-strict`, `guard-outbound` |
| [Traffic and Cache](traffic-and-cache.md) | `rate-limit`, `quotas` | `cache` |
| [Observability and Automation](observability-and-automation.md) | `analytics`, `alerts`, `webhooks`, `inbox`, `edge` | `logging-audit`, `otel`, `pubsub`, `scaling`, `ops-data` |

## Quick Activation Cheat Sheet

```bash
# Enable one or more modules (persists to aperio.db):
aperio-server module enable waf alerts
aperio-server module on-demand inbox   # let clients activate on connect
```
