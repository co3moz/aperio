# Health Checks

Per-service backend health probing (`health.endpoint`) paired with a server `alerts.client_down` threshold.

- **Modules:** [`alerts`](../../modules/observability-and-automation.md#alerts)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#failover-health-probes-and-resilience)

## Run

```bash
APERIO_SERVER_TOKEN=apr_health_check_multi_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
