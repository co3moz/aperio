# The Embedded Profile

The minimal subset of the Aperio tunnel protocol (`PROTOCOL_VERSION` 11) required to build a custom client on a memory-constrained device such as an ESP32.

## At a Glance

| Aspect | Value |
| --- | --- |
| **Target use case** | Microcontrollers and custom clients that cannot embed `aperio-client`'s full stack |
| **Source of truth** | Exhaustive classifier in `aperio-server/src/protocol_profile.rs` (CI-verified against this page) |
| **Required messages** | 9 (`Ping`, `Pong`, `Request`, `Response`, `RequestStart`, `RequestChunk`, `RequestEnd`, `StreamPause`, `StreamResume`) |
| **Transport** | Standard WebSocket upgrade to `GET /aperio/ws` |

## Connecting

```mermaid
sequenceDiagram
  participant D as Embedded Device
  participant S as aperio-server
  D->>S: GET /aperio/ws (Authorization: Bearer <token>, x-aperio-release: 0.14.x)
  S-->>D: 101 Switching Protocols (x-aperio-release: 0.14.y)
  D->>S: Ping (ServiceDecl list)
  S-->>D: Pong
  S->>D: Request (buffered)
  D-->>S: Response (buffered)
```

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
> - **Respect `StreamPause` / `StreamResume` if you stream:** a 300 KB RAM device cannot absorb an unbounded write backlog. A device that only ever sends buffered `Response` frames never has to originate a pause, but must still pause transmission if asked.
> - **Prefer v2 binary frames:** JSON with base64 payloads carries a 1.33x memory penalty all at once; binary envelopes avoid that overhead on small MCUs.

## What a Device May Ignore

Parse and discard, or skip entirely. Compression is an *offer*: never sending `CompressionAck` guarantees the server never compresses frames to the device.

| Message | Direction | What it is |
| --- | --- | --- |
| `ResponseStart` | client to server | only produced by a client that chooses to stream a response; a device that always buffers never sends one |
| `ResponseChunk` | client to server | a piece of such a response |
| `ResponseEnd` | client to server | the end of one |
| `ResponseAbort` | both ways | a streamed response given up on; a device that does not stream neither sends nor receives it |
| `HostnameAssigned` | server to client | the random subdomain the server picked, for logging |
| `Notice` | server to client | a sentence about the client's own configuration the server acted on, for its log |
| `Draining` | server to client | the server is going away; reconnecting on close covers it |
| `ServerShutdown` | server to client | the same, at the end; the socket closing says it too |
| `CompressionStart` | server to client | an offer, and a device that never answers it is never compressed to |
| `CompressionAck` | client to server | the acceptance a device simply never sends |

## What a Device Is Not Sent

These messages belong to optional client-declared capabilities. A device serving a plain HTTP target never declares them and therefore never receives them:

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
| `PublishAck` | server to client | messaging |
| `PublishRefused` | server to client | messaging |

## Current Guarantees and Design Rationale

- **No negotiated profile gate yet:** Today, the server avoids the third table because the device never declares those features, rather than enforcing an explicit handshake profile. Adding a negotiated capability gate is small additive work if a reference C client and conformance suite are built.
- **Why WebSocket instead of HTTP long-poll:** Both require one TCP socket and one TLS session, and WebSocket framing adds only a few KB (standard in ESP-IDF). Long-polling burns extra sockets per in-flight request, adds a round trip per request, and repeats expensive TLS handshakes unless kept open anyway. Devices that cannot maintain persistent connections due to deep sleep belong behind a local gateway that can.

## Examples and Next Steps

- **Related guides:** [Architecture](architecture.md#the-tunnel-protocol) for full tunnel wire details; [Reference](reference.md) for server settings.
