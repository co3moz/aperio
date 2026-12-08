# End-to-End Encrypted Tunnels

Encrypt a private TCP tunnel with X25519 + ChaCha20-Poly1305 and a shared `psk` so the server relays only ciphertext.

- **Modules:** [`tunnels`](../../modules/starter.md#tunnels) (enabled by default)
- **Guide:** [05. Traffic and Tunnels](../../05-traffic-and-tunnels.md#part-2-private-tcpudp-tunnels)

## Run

Set the same long random `psk` on both sides before starting:

```bash
aperio-client
aperio-client --config aperio-binder.yaml bind
```
