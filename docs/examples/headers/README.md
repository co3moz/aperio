# Headers

Combine client-side `headers:` / `security_headers:` rules with server-wide `sites` response headers.

- **Modules:** [`sites`](../../modules/transport-and-routing.md#sites)
- **Guide:** [02. Configuration](../../02-configuration.md#editing-headers)

## Run

```bash
APERIO_SERVER_TOKEN=apr_headers_multi_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
