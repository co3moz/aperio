# Behind a Proxy or CDN

Trust reverse proxy / CDN CIDRs (`proxy.trusted`) so visitor IPs resolve safely from `X-Forwarded-For`, while `aperio-server` listens on loopback only.

- **Modules:** Base (no extra modules required)
- **Guide:** [07. Deployment](../../07-deployment.md#in-front-of-the-server-https)

## Run

```bash
HOST=127.0.0.1 APERIO_SERVER_TOKEN=apr_behind_proxy_change_me APERIO_INIT_FILE=server-init.yaml aperio-server
aperio-client
```
