# Identity Modules

The `auth-jwt` and `auth-forward` modules, and the built-in identity features: enterprise SSO, passkeys, two-factor auth, and temporary share links.

---

## `auth-oidc`

**What it does:** Adds OIDC login for dashboard operators (global and per-organization), per-hostname visitor SSO (`access: { method: sso }`), organization dashboard panels, and `dashboard.fenced_login`.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  # Visitor SSO on a hostname (register https://app.example.com/aperio/sso/callback):
  access:
    method: sso
    issuer: https://accounts.google.com
    client_id: ${SSO_CLIENT_ID}
    client_secret: ${SSO_CLIENT_SECRET}
    allowed_emails: ["*@company.com"]
  # Operator dashboard OIDC (separate):
  oidc:
    issuer: https://idp.company.com
    client_id: ${OIDC_CLIENT_ID}
    client_secret: ${OIDC_CLIENT_SECRET}
    groups_claim: groups
    group_grants: { admins: "*:admin", devs: "master:operator" }
```

---

## `auth-passkeys`

**What it does:** Enables WebAuthn passkey registration and passwordless login for named dashboard users.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example (`server-init.yaml`):**

```yaml
settings:
  dashboard:
    webauthn:
      origin: https://tunnel.example.com
      rp_id: example.com
```

---

## `auth-totp`

**What it does:** Adds TOTP authenticator app 2FA and 8 single-use recovery codes for named dashboard users, with admin reset.

**Built in:** part of the server, switched on and tuned through its own settings; there is no module to enable.

**Example:** Once enabled, signed-in dashboard users enroll from the sidebar profile menu. Use `--totp 123456` with `aperio-client login --user alice --password -`.

---

## `auth-jwt`

**What it does:** Verifies visitor JWTs in `Authorization: Bearer` or a cookie against a JWKS URL or `hmac_secret` (Cloudflare Access, AWS ALB OIDC, custom issuers). The server keeps the `access:` grammar and asks this module about every `jwt` method, on the server's own gate, a site's, or one a client declares; the module fetches and caches the key sets through the host's outbound policy, and fences a key-set URL a client named (`security.jwks`). Without the module, a route gated by `jwt` refuses with a 503 naming it instead of opening.

**Enable:** `aperio-server module enable auth-jwt`

**Example (`aperio.yaml`):**

```yaml
requires: [auth-jwt]
services:
  app:
    target: http://localhost:3000
    hostname: app.example.com
    access:
      - method: jwt
        jwks_url: https://accounts.example.com/.well-known/jwks.json
        issuer: https://accounts.example.com
        audience: aperio
        claims: { groups: engineering }
        cookie: CF_Authorization
```

---

## `auth-forward`

**What it does:** Delegates visitor authentication to an external HTTP endpoint (`auth_request` style), either called by the server through its outbound policy or asked over the tunnel of the client that would serve the request (`via: client`). The server keeps the `access:` grammar, picks the connection to ask and prices each ask from the visitor's rate-limit bucket; the module composes the question, remembers admissions for `cache` seconds, and relays the endpoint's own refusal. Without the module, a route gated by `forward` refuses with a 503 naming it instead of opening.

**Enable:** `aperio-server module enable auth-forward`

**Example (`aperio.yaml`):**

```yaml
requires: [auth-forward]
services:
  app:
    target: http://localhost:3000
    hostname: app.example.com
    access:
      - method: forward
        url: http://127.0.0.1:7070/_authcheck
        request_headers: [cookie, authorization]
        response_headers: [x-auth-user]
        cache: 30
        via: client
```

---

## `share-links`

**What it does:** Mints stateless, signed, expiring share URLs that grant temporary gate-free access to a hostname and optional path prefix.

**Built in:** part of the visitor gate, which reads the share cookie on every branch and mints the same cookie for a `bearer` secret passed in a URL; it is signed with a key derived from the master token, which no module may hold. There is no module to enable.

**Example (CLI):**

```bash
aperio-client api share --hostname app.example.com --path /docs --expire 1d
# -> https://app.example.com/docs?aperio_share=...
```

---

**Back to:** [Module Catalog](README.md) | [03. Modules](../03-modules.md)
