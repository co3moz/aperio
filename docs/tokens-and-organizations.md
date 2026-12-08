# Tokens and Organizations

Manage who may open tunnels, who may administer the server, and how one Aperio instance isolates multiple tenants. For visitor authentication on proxied routes, see [Access](access.md).

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Base (master token, tunnel tokens, users, RBAC, admin keys, orgs, hostname fences) + Optional (`guard-pinning`, `auth-totp`, `auth-passkeys`, `auth-oidc`, `quotas`) |
| **Meta-pack** | `@enterprise-auth` (OIDC, Passkeys, TOTP), `@hardened` (Pinning, Canary), `@saas` (Quotas) |
| **Configured via** | Dashboard (**API Tokens**, **Settings -> Organizations / Users**), Admin API, `aperio-server admin` |
| **Primary commands** | `aperio-client api token ...`, `aperio-client api org ...`, `aperio-server admin create-key` |

## How It Works

```mermaid
flowchart TB
  M["Master Token / Server Admin (*: admin)"] --> MasterOrg["master org"]
  M --> ChildOrg["child org (e.g. acme)"]
  ChildOrg --> Fence["Hostname Fence (*.acme.example.com)"]
  ChildOrg --> Users["Org Users (viewer / operator / admin)"]
  ChildOrg --> Tokens["Scoped Tunnel Tokens"]
  Tokens --> Clients["Isolated Clients, Traffic, Logs, Webhooks"]
```

- **Three distinct credentials:** **Tunnel tokens** connect `aperio-client`; **dashboard sessions** (named users, passkeys, OIDC) authenticate humans; **admin keys** authenticate automation calling `/aperio/api/*`.
- **Strict tenant boundaries:** Every client belongs to its token's organization. Each organization sees only its own clients, tokens, users, statistics, webhooks, audit entries, and maintenance flags.

## Quick Setup

1. **Create a child organization with a hostname fence and a scoped client token:**
   ```bash
   aperio-client api org create --name acme
   aperio-client api org hostnames <acme-id> --hostname "acme.com,*.acme.example.com"
   aperio-client api org select <acme-id>
   aperio-client api token create --name acme_web --hostname app.acme.example.com --allow-public
   # -> Prints secret once (apr_...)
   ```
2. **Create a scoped dashboard user with grants across organizations:**
   ```bash
   aperio-client api user create --username carol --password - \
     --grant <acme-id>:admin --grant master:viewer
   ```

## The Master Token

`APERIO_SERVER_TOKEN` is root: it authenticates clients into `master`, signs in to the dashboard as the built-in `aperio` server admin, and opens every API. Keep it behind HTTPS and issue scoped tunnel tokens for individual clients instead.

## Tunnel Tokens

![The API Tokens page: scoped credentials with their permissions, limits and expiry](images/dashboard-tokens.png)

Create scoped, revocable tokens on the **API Tokens** page or via `aperio-client api token create`. Secrets are displayed once and stored as SHA-256 hashes. Editing a token preserves its secret; revoking immediately drops its live connections.

| Scope / Control | Effect |
| --- | --- |
| **Hostnames / Paths** | Binds the token may claim (`*` = any). Specific hostnames auto-bind on connect. |
| **Allowed IPs** | Source client IPs allowed to connect with this token. |
| **Lifetime** | Expiry timestamp. Fires `token_expiring` when within `security.token_expiry_warning`. |
| **Rate limit / daily quota** | Per-token RPS and daily bytes (`quotas` module; excess returns `429`). |
| **`max_connections`** | Lowers `limits.connections_per_service` for clients using this token. |
| **Permissions** | `allow_public` (declare `access:`), `allow_bind` (bind org tunnels), `allow_server_side`, `allow_otel`, `topics` (pub/sub). |

- **Self-refresh:** `POST /aperio/api/tokens/refresh` with `Authorization: Bearer <token>` slides a TTL token's expiry forward by its original TTL.
- **Zero-downtime rotation:** `POST /aperio/api/tokens/{id}/rotate` with `{"grace_seconds": 86400}` mints a new secret while keeping the old one valid during the grace window (`0` cuts off immediately).
- **Device pinning (`guard-pinning` module):** `security.token_pinning: true` binds each token to the first client `device_key` that uses it (`APERIO_DEVICE_KEY` in containers). Mismatches fail and audit as `token_pin_mismatch`.

## Signing In to the Dashboard

- **Named users (Base):** Passwords stored as Argon2id hashes; roles (**viewer**, **operator**, **admin**) enforced server-side. Sessions last 24 hours and survive restarts.
- **Two-factor TOTP (`auth-totp` module):** Named users enroll an authenticator app from the sidebar with 8 single-use recovery codes. Admins can reset a lost factor. (The built-in `aperio` account has no user record.)
- **Passkeys (`auth-passkeys` module):** Set `dashboard.webauthn.origin` (and optional parent `dashboard.webauthn.rp_id`) for passwordless WebAuthn sign-in.
- **Operator OIDC (`auth-oidc` module):** Configure `oidc.issuer`, `oidc.client_id`, and `oidc.client_secret`. Logins match users by email (unknown emails get `oidc.default_grants`, empty by default) or map directory groups via `oidc.groups_claim` and `oidc.group_grants` (`<org>:<role>`).
- **Headless mode:** Set `dashboard.enabled: false` to disable the web UI while keeping `/aperio/api/*` active.

## Admin Keys

Scripts and CI use programmatic admin keys instead of browser sessions:

```bash
# On the server host (first key or automation):
aperio-server admin create-key --name ci --role operator --org acme --expire 90d

# From a workstation (mints and saves a key to ~/.aperio/profiles.yaml):
aperio-client login --server-url https://tunnel.example.com --password -
```

Each key carries one organization (`*`, `master`, or a child) and one role, sent as `Authorization: Bearer`. Only a server admin (`*: admin`) can mint keys.

## Organizations

`master` is the default organization. Server admins create child organizations on **Settings -> Organizations** or with `aperio-client api org create --name <handle>`. Child orgs can be deleted once empty (no users or tokens).

### Grants and the Server Admin

Every user holds `{org, role}` grants where `org` is a child handle, `master`, or `*`. Specific grants override `*` (for example `{*: viewer, acme: operator}`).

> [!IMPORTANT]
> **The server admin is `*: admin`.** Only `*: admin` (including built-in `aperio`) accesses server-wide surfaces: server settings, modules, organizations, admin keys, port allocations, export, and import. `master: admin` manages only the `master` organization.

Every grant change is audited as `user_grant_added` or `user_grant_removed`. A dashboard session also passes the `access: aperio` gate on hostnames belonging to its granted organizations.

### Fences, Panels, and Quotas

- **Hostname fence (Base):** Restricts which domains an organization may bind (`acme.com`, `*.acme.example.com`, `*-pi.acme.com`) across tokens, live connects, ephemeral tunnels, maintenance, and share links. `master` is never fenced; random subdomains are exempt.
  ```bash
  aperio-client api org hostnames <id> --hostname "acme.com,*.acme.example.com"
  ```
- **Panel hostname (`auth-oidc` module):** Assign a fenced hostname whose `/` serves that organization's dedicated dashboard (`aperio-client api org panel <id> --hostname aperio.acme.example.com`). Set `dashboard.fenced_login: true` once every fenced org has a panel so logins stay strictly isolated per host.
- **Quotas (`quotas` module):** Cap connected clients, tokens, users, and monthly bytes (`PUT /aperio/api/orgs/{id}/quota`); query usage and emit `org_usage` billing webhooks via `GET /aperio/api/orgs/{id}/usage`.
- **Per-org OIDC (`auth-oidc` module):** Configure a tenant-owned IdP at `/aperio/oidc/login?org=<id>` with `aperio-client api org oidc <id> --issuer ... --allowed-email '*@acme.com'`.
- **Public listener port allocations (`exposes-policy` module):** Bound which addresses, port ranges, and ceilings an org's admins may open ([Public listeners](tunnels.md#public-listeners)).

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| `403` when editing server settings or orgs | User holds `master: admin` instead of `*: admin` | Grant `*: admin` or sign in with the built-in `aperio` account |
| Client connects but hostname is ignored | Hostname violates org fence or token allowlist | Check client log (`The server says...`) and update org fence or token hostnames |
| Connection refused with `token_pin_mismatch` | `security.token_pinning` is on and client moved machines | Pass the original `APERIO_DEVICE_KEY` or rotate the token |
| OIDC login rejected after IdP redirect | Email has no matching user record and `oidc.default_grants` is empty | Pre-create the user or configure `oidc.group_grants` |

## Examples and Next Steps

- **Runnable examples:** [`organizations`](examples/organizations/) (child tenant setup and scoped client token).
- **Related guides:** [Access](access.md) for visitor gates; [Operations](operations.md) for CLI profiles and admin API workflows.
