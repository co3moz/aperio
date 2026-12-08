# gRPC (`h2c://`)

Forward HTTP/2 gRPC traffic (including trailers) with native `grpc.health.v1.Health/Check` backend probes.

- **Modules:** Base (no extra modules required)
- **Guide:** [02. Configuration](../../02-configuration.md#service-types)

## Run

```bash
APERIO_SERVER_TOKEN=apr_grpc_change_me aperio-server
aperio-client
```
