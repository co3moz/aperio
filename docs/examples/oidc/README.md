# Visitor Single Sign-On (`sso`)

Protect routes behind an external OIDC identity provider (`access: { method: sso }`). Register `https://<hostname>/aperio/sso/callback` with your provider and replace the credentials in `server-init.yaml`.

- **Modules:** [`auth-oidc`](../../modules/identity.md#auth-oidc)
- **Guide:** [04. Access and Tenants](../../04-access-and-tenants.md#part-1-visitor-access-access)

## Run

```bash
APERIO_SERVER_TOKEN=apr_oidc_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
