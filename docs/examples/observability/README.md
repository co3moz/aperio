# Observability

Enable observability modules with Prometheus metrics, JSONL file access logs, OpenTelemetry traces, threshold alerts, and audit log rotation.

- **Modules:** [`otel`](../../modules/observability-and-automation.md#otel), [`alerts`](../../modules/observability-and-automation.md#alerts), [`logging-audit`](../../modules/observability-and-automation.md#logging-audit), [`webhooks`](../../modules/observability-and-automation.md#webhooks)
- **Guide:** [06. Operations and Observability](../../06-operations-and-observability.md#part-3-metrics-logs-traces-alerts-and-webhooks)

## Run

```bash
APERIO_SERVER_TOKEN=apr_observability_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
