# Multiple Services

Publish three local backends (web, API with concurrency cap, docs on `/docs`) over a single multiplexed WebSocket tunnel.

- **Modules:** Base (no extra modules required)
- **Guide:** [02. Configuration](../../02-configuration.md#writing-aperioyaml)

## Run

```bash
APERIO_SERVER_TOKEN=apr_multi_change_me aperio-server
aperio-client
```
