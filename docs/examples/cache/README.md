# Response Cache

Two-tier HTTP caching (RAM + persistent disk) with path-keyed `cache.rules:`, conditional `304` origin revalidation, aligned range-slice caching, and `offline: true` stale serving.

- **Modules:** [`cache`](../../modules/traffic-and-cache.md#cache)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#response-caching)

## Run

```bash
APERIO_SERVER_TOKEN=apr_cache_multi_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
