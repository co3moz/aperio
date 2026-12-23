# 03. Modules

Aperio starts with a lean core and lets you turn optional features on or off without switching binaries or container images.

## What Is Built In

A module is code that is not in the server: each one is a library of its own (`.so`, `.dylib` or `.dll`, from `modules/aperio-mod-<id>/`), loaded at runtime. What the server does itself is a built-in feature, switched on and tuned through its own settings, never through `modules:`:

- HTTP/1.1, HTTP/2 (gRPC), WebSockets, static file serving, and streaming
- Hostname/path routing and `sites` (access, answers, timeouts, header edits, canary splits, preview hostnames, alternate servers, failover and outlier detection, server-side targets), load balancing, health probes
- Private TCP/UDP tunnels (`aperio-client bind`), managed exposes and their policy, and pub/sub messaging over the tunnel
- Visitor gates and dashboard logins (password, OIDC, passkeys, TOTP; `jwt` and `forward` come from their modules), share links, scoped tokens, users, RBAC, organizations and hostname fences, login lockout and admin IP allowlists
- The server's own admission: `limits.ip_rate`, `limits.streams_per_ip`, `security.denied_ips`, and the outbound (SSRF) policy
- TLS with ACME, the response cache, autoscaling, the request inspector, traffic statistics and topology, the audit trail and logging, OpenTelemetry, backups and retention
- The dashboard, `/aperio/health`, `/aperio/metrics`, `/aperio/api/explain`, and export/import

These ids were modules once and are listed in `aperio_config::modules::BUILT_IN_FEATURES`: a `modules:` list that still names one is told so in the log and ignores it, and a client's `requires:` entry for one is always satisfied.

## The Official Modules

| Module | What It Adds |
| --- | --- |
| `waf` | Every site's `waf` rules and its own global firewall rules |
| `rate-limit` | Every site's `rate_limit` buckets, and an optional extra per-visitor bucket |
| `quotas` | Per-host request quotas |
| `guard-pinning`, `guard-canary`, `guard-stealth` | Device-key pinning, canary-token tripwires, fingerprint stripping |
| `maintenance` | Maintenance switches and windows with their 503 page |
| `inbox` | The webhook inbox, with re-fire |
| `alerts` | Error-rate, client-down and metric alerts |
| `compression` | The tunnel frame codec |
| `webhooks`, `analytics`, `edge` | Webhook delivery, latency and uptime analytics, edge proxy integration |
| `auth-jwt`, `auth-forward` | The `jwt` and `forward` visitor-auth methods |

A module that changes traffic (`waf`, `rate-limit`, `guard-*`) does nothing until configured or until a site's rules ask for it, so a server that loads every official module behaves as before. A route that site rules cover while the module holding them is not running is answered `503` rather than served unprotected, and so is a route whose `access:` names a method (`jwt`, `forward`) whose module is not running.

### Where They Come From

The `aperio-server` container image and the `.deb` / `.rpm` packages carry every official module, **off**. Nothing has to be downloaded: name a module and it runs. A plain release archive holds the server alone, so unpack `aperio-modules-<target>` from the same release into a `modules/` directory beside the binary.

| Directory | Holds | Runs |
| --- | --- | --- |
| Shipped: `/app/modules` (container), `/usr/lib/aperio/modules` (packages), `modules/` beside the binary | The official modules of this release, replaced on every upgrade | Only when `modules.enabled` or `modules.on_demand` names them |
| Installed: `modules.dir`, by default `<data_dir>/modules` | What `aperio-server module install` put there | When named, and an official one also when there is no `modules.enabled` list |

A module in both places loads from the installed directory, which an upgrade does not touch. The log says so, and `aperio-server module remove <id>` goes back to the shipped copy.

The server warns at startup when its settings configure a module that no list names (`alerts:` with `alerts` off, for example), since those settings do nothing until it is enabled. When they need a module that is not running to let traffic through (site `waf` or `rate_limit` rules, a `jwt` or `forward` gate, `security.token_pinning`), it warns about that too, and says what it refuses until the module runs.

## How to Turn Modules On and Off

Pick whichever workflow fits your setup. All three control the exact same module state, the `modules` block of the settings stored in `aperio.db`:

### 1. Server CLI (Persists to `aperio.db`)

A running server reads this at its next start; the dashboard changes one while it runs.

```bash
aperio-server module list                     # See every module and its current state
aperio-server module enable waf alerts        # Turn modules on
aperio-server module on-demand inbox   # Allow clients to activate these automatically
```

### 2. First-Start Config (`server-init.yaml`, Quickest for Docker)

```yaml
settings:
  modules:
    enabled: [waf, rate-limit, inbox]
```

### 3. Dashboard UI (Live, No Restart Needed)

Open `/aperio` -> **Settings -> Modules**. From there you can toggle individual modules, inspect module details and dependencies, and approve or deny pending module requests from clients.

> [!NOTE]
> The dashboard automatically hides pages and settings belonging to disabled modules, and reveals them as soon as you enable the module.

## Requiring Modules from `aperio-client` (`requires:`)

If a client depends on a server module (for example `inbox` or `maintenance`), declare it in `aperio.yaml`:

```yaml
requires:
  - inbox           # Required: fail fast if unavailable on the server
  - maintenance?optional  # Optional: log a warning if unavailable, but still connect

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

Every official module, and every built-in feature that once was one, has its explanation and a runnable example in the **[Module Catalog](modules/README.md)**; the built-in ones say so where they used to say how to enable them.

> [!TIP]
> Want to write your own custom module? See [09. Developing Modules](09-developing-modules.md).

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Client fails with `HTTP 424` | A module in `requires:` is off and not in `on_demand` | Approve it in **Settings -> Modules**, or run `aperio-server module enable <id>` and restart |
| Dashboard page is missing | The module behind that page is disabled | Check `aperio-client api capabilities` and enable the module |
| Setting saved but does nothing | Its owning module is turned off | Enable the module shown in the [Module Catalog](modules/README.md) |

---

**Previous:** [02. Configuration](02-configuration.md) | **Next:** [04. Access and Tenants](04-access-and-tenants.md) (visitor gates, tunnel tokens, users, and organizations)
