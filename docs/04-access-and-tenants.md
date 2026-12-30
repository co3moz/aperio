# 04. Access and Tenants

Control three separate boundaries in Aperio: who may **visit** a proxied site (`access`), who may **connect** a client (tunnel tokens), and who may **administer** the server (dashboard users, admin keys, and organizations).

## Part 1: Visitor Access (`access`)

Write `access` in one grammar across client services, server `sites`, and the server default:

```yaml
access: public                                     # Anyone
access: { method: basic, users: "admin:s3cret" }   # Single method
access:                                            # Any-of list: first match admits
  - method: basic
    users: [admin:${APP_PASS}]
  - method: bearer
    secret: ${API_KEY}
```

The server default takes two more words:

```yaml
settings:
  access: aperio     # Aperio dashboard login (the default)
  # access: deny     # Stealth 504 on undeclared routes
```

`access: aperio` works on a service and on a site as well, and is short for `access: { method: aperio }`; in a list, write the method. `deny` is for the server default alone.

### Who Has the Last Word

1. **Server site `access`** wins over anything clients declare for that hostname.
2. **Client service `access:`** applies to that service when its token has the `allow_public` permission. Without it `access: public` is ignored, and a service that declares a login is not served.
3. **Server default `access`** applies when neither above is set.

- **Default is `access: aperio`:** Live undeclared routes require an Aperio dashboard session reaching that organization (browsers redirect to `/aperio/auth`; scripts get `401`). Unclaimed or offline hostnames still return `504`.
- **Route agreement:** Multiple clients serving the same hostname and path must declare identical `access`, `allowed_ips`, and `denied`.
- **Credential stripping:** Aperio cookies and `Authorization` headers used to pass the gate never reach your backend. Enable `identity_headers.visitor: true` to pass `x-aperio-visitor-how` and `x-aperio-visitor-id` instead.

### Available Methods

| Method | Built-In or Module | Best For |
| --- | --- | --- |
| `aperio` | Built-in (default) | Internal tools for your existing Aperio dashboard users |
| `public` / `none` | Built-in | Public websites and open webhooks |
| `deny` | Built-in (server default only) | Strict closed-by-default server posture |
| `basic` | Built-in | Simple username/password login form |
| `bearer` | Built-in | Scripts and APIs (`Authorization: Bearer`, list for rotation, optional `query: true`) |
| `jwt` | [`auth-jwt`](modules/identity.md#auth-jwt) | Cloudflare Access, AWS ALB OIDC, or JWKS/HS256 tokens |
| `forward` | [`auth-forward`](modules/identity.md#auth-forward) | External `auth_request` endpoint (server-side or `via: client`) |
| `sso` | [`auth-oidc`](modules/identity.md#auth-oidc) | Per-hostname visitor login via Google, Okta, Keycloak, or Entra ID |

### Share Links

Mint expiring gate-free URLs without creating user accounts ([`share-links`](modules/identity.md#share-links), built in):

```bash
aperio-client api share --hostname app.example.com --path /docs --expire 1d
# -> https://app.example.com/docs?aperio_share=...
```

Share links are stateless (cannot be revoked individually; rotate `APERIO_SERVER_TOKEN` to invalidate all). Keep `--path` narrow and expiries short. Under `access: deny`, a link opens only a service that declares an `access` of its own: one that declares nothing is not published.

A link is made for a hostname of the organization you are in. From `master` you can also make one for any organization where you are an operator or admin, which the server admin is everywhere, without switching to it first. It is recorded in that organization's audit log.

## Part 2: Tunnel Tokens

![The API Tokens page: scoped credentials with their permissions, limits and expiry](images/dashboard-tokens.png)

Keep `APERIO_SERVER_TOKEN` off client hosts in production. Mint scoped, revocable tokens on **API Tokens** or via CLI (secrets show once, stored as SHA-256 hashes):

```bash
aperio-client api token create \
  --name prod_web --hostname app.example.com --allow-public --expire 90d
```

| Token Scope | Effect |
| --- | --- |
| **Hostnames / Paths** | Restricts what the client may bind (`*` = any; specific names auto-bind on connect) |
| **Allowed IPs** | Restricts which client IPs may authenticate with this token |
| **Lifetime / Rotation** | Sliding refresh (`POST /aperio/api/tokens/refresh`) and zero-downtime rotation (`POST /aperio/api/tokens/{id}/rotate` with `grace_seconds`) |
| **Permissions** | `allow_public`, `allow_bind` (peer tunnels), `allow_expose` ([public ports](05-traffic-and-tunnels.md#public-listeners) for its own tunnels), `allow_server_side`, `allow_otel`, `topics` (pub/sub) |
| **Quotas / Pinning** | Rate/daily limits ([built in](modules/traffic-and-cache.md#token-and-organization-limits)) and device pinning ([`guard-pinning`](modules/security.md#guard-pinning)) |

Revoking a token drops its live connections immediately; editing keeps its secret intact.

## Part 3: Dashboard Users and Admin Keys

### Signing In to the Dashboard

- **Named users:** Created on **Settings -> Users** with Argon2id passwords and server-enforced roles: **viewer** (read), **operator** (clients, tokens, webhooks, maintenance, shares), **admin** (users and public listeners). Sessions last 24 h and survive restarts.
- **MFA and SSO:** Add authenticator apps ([`auth-totp`](modules/identity.md#auth-totp)), WebAuthn passkeys ([`auth-passkeys`](modules/identity.md#auth-passkeys)), or operator OIDC ([`auth-oidc`](modules/identity.md#auth-oidc)).
- **Headless mode:** Set `dashboard.enabled: false` to hide the UI while keeping `/aperio/api/*` running.

### Admin Keys

Automation and `aperio-client api` authenticate with scoped admin keys (`Authorization: Bearer`):

```bash
# On the server host:
aperio-server admin create-key --name ci --role operator --org master --expire 90d

# Or sign in once from your laptop (saves a profile in ~/.aperio/profiles.yaml):
printf '%s' "$APERIO_SERVER_TOKEN" | aperio-client login --server-url https://tunnel.example.com --password -
```

## Part 4: Organizations (Multi-Tenancy)

Organizations split one Aperio server into isolated tenants. Each tenant sees only its own clients, tokens, users, traffic, statistics, webhooks, audit logs, and maintenance flags.

- **`master`** is the default organization.
- **Child organizations** are created by a server admin (`aperio-client api org create --name acme`) and can be deleted once empty.
- A client always belongs to its token's organization.

### Grants and the Server Admin

Users hold `{org, role}` grants (`master`, a child handle, or `*`). Specific entries override `*`:

```bash
aperio-client api user create --username carol --password - \
  --grant <acme-id>:admin --grant master:viewer
```

> [!IMPORTANT]
> **Only `*: admin` is a server admin.** Server-wide settings, modules, organizations, admin keys, port allocations, and export/import require `*: admin` (the built-in `aperio` user always has it). `master: admin` administers only `master`.

### Fences, Panels, and Quotas

- **Hostname fence:** Restricts which domains an org may claim across tokens, connects, maintenance, and shares (`master` is never fenced):
  ```bash
  aperio-client api org hostnames <acme-id> --hostname "acme.com,*.acme.example.com"
  ```
- **Org panel & per-org OIDC:** Give a tenant its own dashboard hostname (`aperio-client api org panel`) and IdP (`aperio-client api org oidc`) via [`auth-oidc`](modules/identity.md#auth-oidc).
- **Org quotas:** Cap clients, tokens, users, and monthly bytes (`aperio-client api org quota`). Built in, see [Token and organization limits](modules/traffic-and-cache.md#token-and-organization-limits).

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Browser sent to `/aperio/auth` unexpectedly | Service omitted `access:` and default is `access: aperio` | Add `access: public` on the service |
| `403` when opening server settings or modules | User has `master: admin` instead of `*: admin` | Grant `*: admin` or use the built-in `aperio` admin |
| Client connects but route is not served | Hostname rejected by token scope or org fence | Run `aperio-client api explain <host>` and check client logs |

---

**Previous:** [03. Modules](03-modules.md) | **Next:** [05. Traffic and Tunnels](05-traffic-and-tunnels.md) (routing, caching, failover, and TCP/UDP tunnels)
