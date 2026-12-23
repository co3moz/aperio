# Aperio Documentation

Follow the numbered guides in order (`01` -> `09`), or jump straight to a specific module or setting.

## Guides (Read in Order)

| # | Guide | What It Covers |
| --- | --- | --- |
| `01` | [Getting Started](01-getting-started.md) | Install Aperio (native or Docker), run your first tunnel, and verify it |
| `02` | [Configuration](02-configuration.md) | Client `aperio.yaml` layers, service types, server boot env, runtime settings, and `sites` |
| `03` | [Modules](03-modules.md) | What is built in, how to enable, disable, or pre-approve modules, and client `requires:` |
| `04` | [Access and Tenants](04-access-and-tenants.md) | Visitor auth (`aperio`, `public`, `basic`, `bearer`, `jwt`, `forward`, `sso`), share links, tokens, users, and orgs |
| `05` | [Traffic and Tunnels](05-traffic-and-tunnels.md) | Routing, load balancing, canary splits, two-tier cache, failover, limits, TCP/UDP tunnels, and previews |
| `06` | [Operations and Observability](06-operations-and-observability.md) | Dashboard, `aperio-client api` CLI, metrics, traces, alerts, audit log, webhooks, pub/sub, autoscaling, edge proxy |
| `07` | [Deployment](07-deployment.md) | Production installs, systemd, Kubernetes, built-in HTTPS / reverse proxies, backups, and upgrades |
| `08` | [Architecture](08-architecture.md) | Wire protocol v11, request lifecycle, storage layout, and trust boundaries |
| `09` | [Developing Modules](09-developing-modules.md) | Writing custom third-party server plugins |
| `10` | [The Embedded Profile](10-embedded-profile.md) | Minimal protocol subset for microcontrollers and custom device clients |

## Lookup & Examples

| Resource | What It Covers |
| --- | --- |
| [Module Catalog](modules/README.md) | Individual explanation and working example for every module and every built-in feature that was one |
| [Reference](reference.md) | Every client/server setting (generated from schemas) and every HTTP endpoint |
| [Privacy](privacy.md) | What Aperio Desktop does with your data, and who receives any of it |
| [Examples](examples/README.md) | Runnable folders (`aperio.yaml` + `server-init.yaml`), one per scenario |
