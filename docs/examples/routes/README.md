# Static Server-Only Sites

Serve redirects (`redirect`) and fixed responses (`respond`) directly from `aperio-server` with no connected client.

- **Modules:** [`sites`](../../modules/transport-and-routing.md#sites)
- **Guide:** [02. Configuration](../../02-configuration.md#sites)

## Run

```bash
APERIO_SERVER_TOKEN=apr_routes_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
