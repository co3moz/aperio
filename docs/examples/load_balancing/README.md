# Load Balancing (Primary/Standby and Sticky Sessions)

Route traffic to primary (`priority: 0`) clients and fail over automatically to standbys (`priority: 1`), or switch `lb_strategy` to `round-robin` or `sticky`.

- **Modules:** Base (no extra modules required)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#routing)

## Run

```bash
APERIO_SERVER_TOKEN=apr_load_balancing_multi_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
