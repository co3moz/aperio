# Access

Control who can visit a proxied HTTP route using a single `access` grammar across client services, server sites, and the server default.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Base (`aperio`, `public`/`none`, `deny`, `basic`, `bearer`) + Optional (`auth-jwt`, `auth-forward`, `auth-oidc`, `share-links`) |
| **Meta-pack** | `@enterprise-auth` for `jwt`, `forward`, and `sso` |
| **Configured via** | `aperio.yaml` (`services.<name>.access`), Server Settings (`access`, `sites[].access`) |
| **Primary commands** | `aperio-client api explain <host> --path /`, `aperio-client api share` |

## How It Works

```mermaid
flowchart LR
  V["Visitor Request"] --> S{"Site access?"}
  S -- "Yes" --> Eval["Evaluate Gate"]
  S -- "No" --> C{"Client access?"}
  C -- "Yes" --> Eval
  C -- "No" --> D["Server Default (access: aperio)"] --> Eval
  Eval -- "Allow" --> B["Forward to Backend"]
  Eval -- "Deny (Browser)" --> L["Redirect /aperio/auth"]
  Eval -- "Deny (API)" --> U["401 Unauthorized"]
```

- **Unified grammar:** Write `access` as a keyword (`aperio`, `public`, `deny`), a single method object, or an **any-of** list where the first matching method admits the visitor.
- **Fail closed on unknown methods:** A `method:` unknown to the build stops startup so a gate is never silently skipped.
- **Credential stripping:** Aperio cookies and `Authorization` headers that satisfied the gate are always stripped before forwarding to your backend.

> [!NOTE]
> By default, `aperio-server` sets `access: aperio`: live undeclared routes require a valid Aperio dashboard session reaching that organization. Unclaimed or offline routes still answer `504` so unused hostnames do not leak.

## Quick Setup

1. **Gate a service with Basic + Bearer auth (`aperio.yaml`):**
   ```yaml
   services:
     app:
       target: http://localhost:3000
       hostname: app.example.com
       access:
         - method: basic
           users: [admin:${APP_PASSWORD}]
         - method: bearer
           secret: ${API_BEARER_KEY}
   ```
2. **Verify the effective gate before sending traffic:**
   ```bash
   aperio-client api explain app.example.com --path /
   # -> Deciding stage: access (basic, bearer)
   ```

## Who Has the Last Word

1. **A site's `access`** on the server wins over everything clients declare for that hostname (overruled clients log a notice).
2. **A client's `access:`** decides for its service. Under hardened mode (`guard-strict`), declaring any gate (`public` included) requires the token's *may publish public services* permission.
3. **The server's `access`** covers any route neither layer above declares.

- **One route, one policy:** Multiple clients serving the same hostname and path must declare identical `access`, `allowed_ips`, and `denied`. A disagreeing client is kept out of routing with both sides logging which field differs.
- **Stealth closed mode (`access: deny`):** Set server `access: deny` (and enable `guard-stealth` if desired) to refuse undeclared routes with `504 Nothing is published at this address`. Even under `deny`, signed-in Aperio dashboard users reach their organization's routes, and services with `cache.offline` continue serving cached pages.
- **IP filtering:** `allowed_ips:` on a service restricts visitors to matching IPs/CIDRs before dispatch (`waf` module).

## Authentication Methods

| `method:` | Layer | Best For | Written By |
| --- | --- | --- | --- |
| `aperio` | Base (default) | Internal tools for existing Aperio dashboard users | client or server |
| `none` (`public`) | Base | Public websites, docs, and open webhooks | client or server |
| `deny` | Base | Strict closed-by-default server posture | server |
| `basic` | Base | Quick login form with `user:password` pairs | client or server |
| `bearer` | Base | Scripts, webhooks, and machine-to-machine APIs | client or server |
| `jwt` | `auth-jwt` | Cloudflare Access, AWS ALB OIDC, or JWKS/HS256 tokens | client or server |
| `forward` | `auth-forward` | External auth endpoints (`auth_request`), server or `via: client` | client or server |
| `sso` | `auth-oidc` | Per-hostname visitor OIDC login (Google, Okta, Keycloak) | server |

### `aperio`

Admits any signed-in Aperio dashboard session (master token, named user, passkey, or dashboard OIDC) whose grants reach the hostname's organization. Non-browser callers receive `401` without a `WWW-Authenticate` header; pair it with `bearer` in a list so humans sign in while scripts present a key.

### `basic`

Renders a login form backed by `users:` (one `user:password` string or a list). A session from the server's `basic` gate covers every hostname using that gate; a client-defined `basic` gate scopes its session to that single hostname. Neither opens `/aperio`.

### `bearer`

```yaml
access:
  method: bearer
  secret: [new-key-xxxxxxxxxxxx, old-key-xxxxxxxxxxxx]
```

Secrets are compared verbatim (minimum 16 characters); pass a list to rotate keys without downtime. Setting `query: true` also accepts `?aperio_token=<secret>` (off by default because query strings leak to logs and `Referer`); the parameter is stripped and browser navigations redirect to the clean URL with a short-lived cookie.

### `jwt`

**Module:** `auth-jwt` (optional, included in `@enterprise-auth`).

```yaml
access:
  - method: jwt
    jwks_url: https://accounts.example.com/.well-known/jwks.json
    issuer: https://accounts.example.com
    audience: aperio
    claims: { groups: engineering }
    cookie: CF_Authorization
```

JWKS keys cache for 1 hour and refresh on unknown `kid` (throttled to 30 s). Use `hmac_secret:` for `HS256`. `exp` is always enforced; `iss` and `aud` are strictly required whenever configured.

### `forward`

**Module:** `auth-forward` (optional, included in `@enterprise-auth`).

```yaml
access:
  - method: forward
    url: http://127.0.0.1:7070/_authcheck
    request_headers: [cookie, authorization]
    response_headers: [x-auth-user]
    timeout: 5
    cache: 30
    via: client
```

Sends a `GET` with `X-Forwarded-Method`, `-Proto`, `-Host`, `-Uri`, `-For`, and the selected `request_headers`. Any `2xx` admits the visitor and copies `response_headers` onto the proxied request (stripping any visitor-supplied copy first); non-`2xx` answers are relayed directly to the visitor, and timeouts refuse. `cache:` caches admissions only.

- **`via: client`** runs the check over the tunnel on the client's network (required for client-declared `forward` gates; max 32 concurrent checks per connection). Clients only answer checks their own `access:` declares unless `allow_server_forward: true` is set.
- Without `via: client`, the server calls the URL directly subject to its [outbound policy](reference.md#outbound).

### `sso`

**Module:** `auth-oidc` (optional, included in `@enterprise-auth`).

```yaml
access:
  method: sso
  issuer: https://accounts.google.com
  client_id: xxxx.apps.googleusercontent.com
  client_secret: ${SSO_CLIENT_SECRET}
  allowed_emails: [me@corp.com, "*@team.example.com"]
```

Issues a session scoped to that hostname only and re-checks `allowed_emails` on every request so removals take effect immediately. Register `https://<hostname>/aperio/sso/callback` at your provider. Audited as `sso_login_success` and `sso_login_denied`. Separate from operator dashboard OIDC ([Tokens and Organizations](tokens-and-organizations.md#signing-in-to-the-dashboard)).

## Sessions, Refusals, and Identity Headers

| Session Created By | Opens |
| --- | --- |
| Master token, named user, passkey, dashboard OIDC | Dashboard + API + fenced organization sites |
| Server or site `basic` | Hostnames covered by that gate |
| Client `access:` | That hostname only |
| `sso` | That hostname only, for that gate |

- **Refusal behavior:** Browsers redirect to `/aperio/auth`; non-browser callers get `401` (with `WWW-Authenticate: Bearer` when `bearer` or `jwt` is present); `forward` relays the auth endpoint's own response.
- **Telling the backend who came in:** Enable `identity_headers.visitor: true` on the server to attach `x-aperio-visitor-how` (`session`, `bearer`, `jwt`, `forward`, `share`) and `x-aperio-visitor-id` (email, username, or `x-auth-user`). Inbound `x-aperio-*` headers from visitors are always stripped.

## Share Links

**Module:** `share-links` (optional).

Mint stateless, expiring URLs that grant temporary gate-free access without creating an account:

```bash
aperio-client api share --hostname app.example.com --path /docs --expire 1d
# -> https://app.example.com/docs?aperio_share=eyJob3N0IjoiYXBw...9f2c
```

The first visit validates the signature (derived from `APERIO_SERVER_TOKEN`), sets a scoped cookie, and redirects to the clean URL. Audited as `share_created`.

> [!WARNING]
> Share links are stateless and cannot be individually revoked. Keep expiries short (default 3 days) and narrow `--path`; rotating `APERIO_SERVER_TOKEN` invalidates all outstanding links at once.

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Browser redirected to `/aperio/auth` unexpectedly | Service omitted `access:` and server default is `access: aperio` | Set `access: public` on the service or update server `access` |
| Visitor gets `504` on a connected service | Server `access` is `deny`, or token lacks `allow_public` under `guard-strict` | Check client logs (`The server says...`) and `aperio-client api explain` |
| Second client stays out of routing | Clients disagree on `access`, `allowed_ips`, or `denied` | Match policy fields across all clients serving that route |
| `jwt`, `forward`, `sso`, or `share` unavailable | Corresponding optional module is disabled | Enable `@enterprise-auth` or `share-links` ([Modules](modules.md)) |

## Examples and Next Steps

- **Runnable examples:** [`visitor_auth`](examples/visitor_auth/) (mixed `basic`, `public`, and `allowed_ips`), [`oidc`](examples/oidc/) (per-hostname visitor `sso`), [`share_links`](examples/share_links/) (temporary guest URLs).
- **Related guides:** [Tokens and Organizations](tokens-and-organizations.md) for tunnel credentials and multi-tenant isolation; [Modules](modules.md) for `@enterprise-auth`.
