# Traffic Rules (WAF, Rate Limits, Fallback, Custom Pages)

Combine per-site WAF rules, aggregate route rate limits (`/api/login` at 5 rps vs `/api` at 200 rps), an offline fallback redirect, and custom `503` maintenance HTML.

- **Modules:** [`sites`](../../modules/transport-and-routing.md#sites), [`waf`](../../modules/security.md#waf), [`rate-limit`](../../modules/traffic-and-cache.md#rate-limit), [`maintenance`](../../modules/transport-and-routing.md#maintenance)
- **Guide:** [02. Configuration](../../02-configuration.md#sites)

## Run

```bash
APERIO_SERVER_TOKEN=apr_traffic_rules_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
