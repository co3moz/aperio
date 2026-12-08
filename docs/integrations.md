# Integrations

Connect Aperio to surrounding systems using three optional modules: client-to-client pub/sub messaging (`pubsub`), demand-driven autoscaling hooks (`scaling`), and dynamic edge proxy discovery for Traefik and Caddy (`edge`).

## At a Glance

| Aspect | Value |
| --- | --- |
| **Layer** | Optional modules: `pubsub`, `scaling`, `edge` |
| **Meta-pack** | Enable individually or via `@full` |
| **Configured via** | `aperio.yaml` (`subscribe:`, `messages:`, `scaling:`), Server Settings (`scaling.*`, `edge.*`) |
| **Primary commands** | `aperio-client api publish`, `aperio-client api subscribers`, `aperio-client api scaling list\|disarm` |

## How It Works

```mermaid
flowchart LR
  subgraph PubSub ["pubsub module"]
    Pub["Publisher (API / HTTP / MQTT)"] --> Srv["aperio-server"] --> Sub["Subscribed Clients (SSE / MQTT / run:)"]
  end
  subgraph Scaling ["scaling module"]
    V["Visitor Burst"] --> Srv2["aperio-server"] -- "POST cold_start / scale_out" --> Prov["Your Orchestrator"]
  end
  subgraph Edge ["edge module"]
    Proxy["Caddy / Traefik"] -- "GET /aperio/api/edge/*" --> Srv3["aperio-server"]
  end
```

- **Zero overhead when unused:** Each integration lives in its own optional module, so servers that do not enable them pay no memory, route, or background-task cost.
- **Organization-scoped:** Messages and scaling records never cross tenant boundaries, and outbound scaling callbacks obey the server's `outbound` SSRF policy.

## Quick Setup

1. **Enable the module(s) you need on the server:**
   ```bash
   APERIO_MODULES=pubsub,scaling,edge APERIO_SERVER_TOKEN=... aperio-server
   ```
2. **Test pub/sub messaging in two commands:**
   ```bash
   # Publish to any client subscribed to deploy/# in this organization:
   aperio-client api publish deploy/web --payload v1.9.2
   # -> {"topic":"deploy/web","clients":3,"connections":3}
   ```

## Messages Between Clients

**Module:** `pubsub` (optional).

Clients in the same organization publish and subscribe over their existing tunnel WebSocket with no extra open ports or credentials.

### Subscribing and Running Commands

```yaml
subscribe:
  - deploy/#
  - topic: deploy/api
    run: ./deploy.sh
    timeout: 120
    max_concurrent: 1
    env: { DEPLOY_ENV: staging }
```

- Uses MQTT filter syntax (`+` single level, `#` remainder; max 64 filters per client; delivered once per client regardless of connection count).
- `run:` commands receive the payload on **stdin** (never on the command line) plus `APERIO_MESSAGE_TOPIC` and `APERIO_MESSAGE_ID`. `run:` is accepted only in config files, never via `APERIO_SUBSCRIBE`.
- Max payload size is 256 KB (`payload_base64` for binary). Unsubscribed topics succeed silently.

### Local HTTP and MQTT Faces

Expose the tunnel bus to local apps on loopback:

```yaml
messages:
  listen: 127.0.0.1:1888        # HTTP: GET /subscribe (SSE, base64) and POST /publish
  mqtt_listen: 127.0.0.1:1883   # Local MQTT 3.1.1 translator (QoS 0 sub, QoS 1 pub)
```

```bash
curl -N 'http://127.0.0.1:1888/subscribe?topic=deploy%2F%23'
curl -X POST 'http://127.0.0.1:1888/publish?topic=deploy%2Fweb' --data 'v1.9.2'
```

- **Topic permissions:** A token's `topics` allowlist governs both publish and subscribe (empty allows neither; e.g. `aperio-client api token create --topic 'deploy/#'`). Narrowing a token withdraws uncovered subscriptions immediately.
- **Server events (`$aperio/`):** Every webhook event is also published under `$aperio/` (e.g. `$aperio/client/connected`, `$aperio/alert/triggered`). Clients cannot publish there, bare `#` never matches it, and tokens must grant it explicitly.
- **Delivery:** `qos: 0` (default) is fire-and-forget; `qos: 1` retries every 3 s up to 30 s with subscriber deduplication. Messages are not persisted for offline clients, and slow consumers drop rather than stalling others (`aperio_messages_dropped_total`). Inspect live subscribers under **Settings -> Messages**.

## Autoscaling

**Module:** `scaling` (optional).

Because the server sees live visitor demand and connected backend capacity simultaneously, it decides when to scale and POSTs to an orchestrator endpoint you control:

| Reason | Trigger Condition |
| --- | --- |
| `cold_start` | Request arrives for a sleeping hostname (`min: 0`); held up to `cold_start` until a client connects |
| `scale_out` | Pool utilization stays above `target_utilization` for `window` |
| `scale_in` | Pool utilization stays under half of `target_utilization` for four `window`s (never below `min` or `1`; scale-to-zero uses client `idle_timeout`) |

Enable `scaling.enabled: true` on the server, then declare the hook in `aperio.yaml`:

```yaml
scaling:
  url: https://api.provider.example/apps/web/scale
  secret: ${SCALE_SECRET}      # sent as Authorization: Bearer
  min: 0
  max: 8
  cold_start: 45s
  target_utilization: 0.8
  window: 15s
  cooldown: 60s
idle_timeout: 5m
defaults:
  limits:
    concurrent_requests: 10    # per-instance capacity used to compute utilization
```

Payload sent to your endpoint (make handlers idempotent; any `2xx` succeeds):

```json
{
  "reason": "cold_start",
  "hostname": "app.example.com",
  "path": null,
  "org_id": null,
  "current": 0,
  "desired": 1,
  "min": 0,
  "max": 8
}
```

> [!IMPORTANT]
> Because clients declare scaling URLs, endpoints are fenced: HTTPS and public IPs only (unless `scaling.allow_http` or `scaling.allow_private` is enabled), redirects are never followed, and the server's `outbound` policy applies. Five consecutive failures disarm a record until the client updates it. Maintenance and IP-blocked visitors never trigger a cold start.

![The Autoscaling page: armed records with the live utilisation of each pool](images/dashboard-scaling.png)

## Behind a Dynamic Edge Proxy

**Module:** `edge` (optional).

When Caddy or Traefik terminates TLS in front of Aperio (instead of using Aperio's built-in [`tls.acme.on_demand`](deployment.md#in-front-of-the-server)), enable `edge.token` so the proxy discovers newly connected customer hostnames safely:

- **Wildcard domain:** Needs no edge module; configure one wildcard route and wildcard certificate.
- **Caddy (`on_demand_tls` ask endpoint):**
  ```text
  {
    on_demand_tls {
      ask http://aperio:8080/aperio/api/edge/ask?token=YOUR_EDGE_TOKEN
    }
  }
  https:// {
    tls { on_demand }
    reverse_proxy aperio:8080
  }
  ```
- **Traefik (HTTP dynamic config provider):**
  ```yaml
  providers:
    http:
      endpoint: "http://aperio:8080/aperio/api/edge/traefik"
      pollInterval: 10s
      headers:
        Authorization: "Bearer YOUR_EDGE_TOKEN"
  ```

Connected hostnames remain published even while a backend health probe fails so routes do not flap mid-incident. `edge.include_offline: true` also exposes token-granted offline hostnames (pair with [hostname fences](tokens-and-organizations.md#fences-panels-and-quotas) on multi-tenant servers to protect ACME rate limits).

## Troubleshooting

| Symptom | Likely Cause | Fix |
| --- | --- | --- |
| Client receives `SubscribeRefused` / `PublishRefused` | Token's `topics` list is empty or does not cover the requested filter | Recreate/update token with `--topic 'deploy/#'` (or `$aperio/#` for server events) |
| Autoscaling triggers `cold_start` but never `scale_out` | Service does not declare `limits.concurrent_requests` | Set `limits.concurrent_requests` so utilization can be calculated |
| Autoscaling record stopped firing | 5 consecutive callback failures disarmed it, or URL points to private IP/HTTP | Check `aperio-client api scaling list`, audit log (`scaling_failed`), and `outbound` policy |
| Edge endpoints return `404` or `401` | `edge.token` unset (restart required) or wrong Bearer/`?token=` | Set `edge.token`, restart server, and verify `edge` module is active |

## Examples and Next Steps

- **Runnable examples:** [`messaging`](examples/messaging/) (pub/sub, `run:` hook, HTTP/MQTT faces), [`autoscaling`](examples/autoscaling/) (scale-to-zero and `idle_timeout`).
- **Related guides:** [Deployment](deployment.md#in-front-of-the-server) for built-in ACME TLS vs reverse proxies; [Observability](observability.md#webhooks) for server events.
