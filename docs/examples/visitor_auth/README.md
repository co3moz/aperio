# Visitor Gates and Allowed IPs

Mix a server-wide `basic` gate, a `public` status page, and a `staff` service protected by both `basic` credentials and `allowed_ips`.

- **Modules:** Base (`basic`, `public`) + [`waf`](../../modules/security.md#waf) (`allowed_ips`)
- **Guide:** [04. Access and Tenants](../../04-access-and-tenants.md#part-1-visitor-access-access)

## Run

```bash
export STAFF_PASSWORD="replace-with-a-strong-password"
APERIO_SERVER_TOKEN=apr_visitor_auth_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
