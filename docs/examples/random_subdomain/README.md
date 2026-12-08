# Random Preview Subdomains

Assign every connected client a random subdomain under `routing.random_subdomain` with `X-Robots-Tag: noindex` behind a wildcard DNS record and TLS certificate.

- **Modules:** [`preview`](../../modules/transport-and-routing.md#preview)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#preview-environments)

## Run

```bash
APERIO_SERVER_TOKEN=apr_preview_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
