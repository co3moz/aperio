# Aperio Documentation

Self-hosted reverse tunneling in Rust: expose local HTTP, WebSocket, gRPC, static, and TCP/UDP services through one outbound connection from behind NAT or firewalls.

## Start Here

| Guide | What You Will Learn |
| --- | --- |
| [Getting Started](getting-started.md) | Launch a server and client in five minutes and verify end-to-end traffic |
| [Configuration](configuration.md) | Client `aperio.yaml` layers, service types, server boot env, runtime settings, and `sites` |
| [Modules](modules.md) | Base vs dynamic C-ABI modules, `@meta-packs`, client `requires:`, and third-party SDK |

## Security and Identity

| Guide | What You Will Learn |
| --- | --- |
| [Access](access.md) | Visitor authentication (`aperio`, `public`, `deny`, `basic`, `bearer`, `jwt`, `forward`, `sso`) and share links |
| [Tokens and Organizations](tokens-and-organizations.md) | Scoped tunnel tokens, dashboard users, RBAC, passkeys, TOTP, OIDC, and multi-tenant isolation |

## Networking and Traffic

| Guide | What You Will Learn |
| --- | --- |
| [Traffic](traffic.md) | Hostname/path routing, load balancing, canary splits, connection pools, failover, two-tier cache, and limits |
| [Tunnels](tunnels.md) | Private TCP/UDP port binding, E2E encryption, public listeners, and PR preview environments |
| [Integrations](integrations.md) | Client-to-client pub/sub messaging, autoscaling hooks, and Traefik/Caddy dynamic edge proxies |

## Running in Production

| Guide | What You Will Learn |
| --- | --- |
| [Deployment](deployment.md) | Containers, Linux `glibc` packages, systemd, Kubernetes, built-in ACME TLS, backups, and upgrades |
| [Operations](operations.md) | Adaptive dashboard, `aperio-client api` CLI, maintenance mode, data export/import, and retention |
| [Observability](observability.md) | Prometheus metrics, OpenTelemetry traces and bridge, alerts, access logs, audit chain, and webhooks |

## Internals and Reference

| Guide | What You Will Learn |
| --- | --- |
| [Architecture](architecture.md) | Tunnel protocol v11, dynamic module host, request pipeline, storage layout, and trust boundaries |
| [The Embedded Profile](embedded-profile.md) | Minimal protocol subset for constrained microcontrollers and custom device clients |
| [Reference](reference.md) | Schema-generated client/server setting tables and full HTTP Admin API reference |
| [Examples](examples/README.md) | Runnable `aperio.yaml` and `server-init.yaml` scenarios for every major feature |

> [!TIP]
> Looking to contribute code, modules, or documentation fixes? Start with [CONTRIBUTING.md](../CONTRIBUTING.md).
