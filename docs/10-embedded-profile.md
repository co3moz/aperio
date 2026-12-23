# 10. The Embedded Profile

The minimal subset of the Aperio tunnel protocol (`PROTOCOL_VERSION` 11) required to build a custom client on a memory-constrained device such as an ESP32.

The classification lives in `aperio-server/src/protocol_profile.rs`, and CI verifies that this page matches every variant of `TunnelMessage`.

## Connecting

Open `GET /aperio/ws` with `Authorization: Bearer <token>` and `x-aperio-release: <version>`. The server pairs strictly within its own minor release (`0.14.x` with `0.14.y`) and refuses mismatches (or a missing header) with `426` naming both releases. Check the server's `x-aperio-release` response header, then send `Ping` to announce what the device serves (nothing routes before the first `Ping`).

## What a Device Must Handle

Implement these 9 messages to serve HTTP through the tunnel:

| Message | Direction | What it is |
| --- | --- | --- |
| `Ping` | client to server | the client's whole declaration, sent on connect and as a heartbeat |
| `Pong` | server to client | the answer to a Ping |
| `Request` | server to client | a buffered request: the common case, and the only one a device with a small ceiling needs to accept |
| `Response` | client to server | the buffered answer to it |
| `RequestStart` | server to client | the head of a streamed request; a device may answer with an error status rather than assembling one, but it must not be confused by it |
| `RequestChunk` | server to client | a body piece of that request |
| `RequestEnd` | server to client | the end of it |
| `StreamPause` | server to client | flow control, and the one thing a device cannot ignore if it streams: ignoring a pause is how a 300 KB device meets a backlog it cannot hold |
| `StreamResume` | server to client | the other half of it |

> [!IMPORTANT]
> Respect `StreamPause` / `StreamResume` whenever you stream, and prefer v2 binary frames over base64 JSON (which costs 1.33x RAM all at once).

## What a Device May Ignore

Parse and discard, or skip entirely. Compression is an offer: never sending `CompressionAck` means the server never compresses frames to the device.

| Message | Direction | What it is |
| --- | --- | --- |
| `ResponseStart` | client to server | only produced by a client that chooses to stream a response; a device that always buffers never sends one |
| `ResponseChunk` | client to server | a piece of such a response |
| `ResponseEnd` | client to server | the end of one |
| `ResponseAbort` | both ways | a streamed response given up on, by the client when its backend failed and by the server when the visitor left; a device that does not stream has nothing to stop |
| `HostnameAssigned` | server to client | the random subdomain the server picked, for logging |
| `Notice` | server to client | a sentence about the client's own configuration the server acted on, for its log |
| `Draining` | client to server | the client is going and wants nothing new; a device that just closes the socket never sends it |
| `ServerShutdown` | server to client | the server is restarting; the socket closing says it too |
| `CompressionStart` | server to client | an offer, and a device that never answers it is never compressed to |
| `CompressionAck` | client to server | the acceptance a device simply never sends |

## What a Device Is Not Sent

These belong to optional client-declared features. A device serving a plain HTTP target never declares them and never receives them:

| Message | Direction | What it is |
| --- | --- | --- |
| `UpgradeRequest` | server to client | WebSocket relay |
| `UpgradeResponse` | client to server | WebSocket relay |
| `WsData` | both ways | WebSocket relay |
| `WsClose` | both ways | WebSocket relay |
| `AuthAsk` | server to client | a declared `forward` gate with `via: client` |
| `AuthVerdict` | client to server | a declared `forward` gate with `via: client` |
| `TcpOpen` | server to client | a declared TCP tunnel |
| `TcpData` | both ways | a declared TCP tunnel |
| `TcpClose` | both ways | a declared TCP tunnel |
| `TcpEof` | server to client | a declared TCP tunnel (protocol v10+) |
| `UdpOpen` | server to client | a declared UDP tunnel |
| `UdpDatagram` | both ways | a declared UDP tunnel |
| `UdpClose` | both ways | a declared UDP tunnel |
| `OtlpExport` | client to server | the OTel bridge |
| `Subscribe` | client to server | messaging |
| `Unsubscribe` | client to server | messaging |
| `SubscribeRefused` | server to client | messaging |
| `Publish` | both ways | messaging |
| `PublishAck` | client to server | messaging |
| `PublishRefused` | server to client | messaging |

## Design Notes

- **No negotiated profile gate yet:** Today, the device avoids the third table by not declaring those features.
- **Why WebSocket over HTTP long-poll:** Both need one TCP socket and one TLS session, and WebSocket framing adds only a few KB (built into ESP-IDF) while avoiding extra sockets, poll round trips, and repeated TLS handshakes. Deep-sleeping devices belong behind a local gateway that holds the tunnel open.

---

**Previous:** [09. Developing Modules](09-developing-modules.md) | **Reference:** [Settings & API Reference](reference.md)
