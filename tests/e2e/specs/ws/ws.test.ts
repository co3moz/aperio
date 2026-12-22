import { Test } from 'nole'
import assert from 'node:assert/strict'
import { AperioServerBase } from '../../lib/server.js'
import { ClientFor } from '../../lib/client.js'
import { WsEchoBase, wsProbe } from '../../lib/ws.js'
import { waitFor } from '../../lib/env.js'
import { WebSocket } from 'ws'

export class WsServer extends AperioServerBase() {}
export class GreetingServer extends AperioServerBase() {}

export class EchoWsBackend extends WsEchoBase() {}

/** Speaks first, right after the 101. */
export class GreetingWsBackend extends WsEchoBase() {
  _greeting() {
    return 'greeting-first'
  }
}

export class EchoWsClient extends ClientFor(() => WsServer, () => EchoWsBackend) {
  _hostname() {
    return 'ws.e2e.local'
  }
  _readyPath() {
    return '/ping'
  }
  _env() {
    return { APERIO_HOSTNAME: 'ws.e2e.local' }
  }
}

export class GreetingWsClient extends ClientFor(() => GreetingServer, () => GreetingWsBackend) {
  _hostname() {
    return 'wsgreet.e2e.local'
  }
  _readyPath() {
    return '/ping'
  }
  _env() {
    return { APERIO_HOSTNAME: 'wsgreet.e2e.local' }
  }
}

export class WebSocketPassThroughSpec extends Test({
  timeout: 60_000,
  dependencies: {
    server: () => WsServer,
    backend: () => EchoWsBackend,
    client: () => EchoWsClient,
  },
}) {
  async aFrameIsEchoedThroughTheTunnel() {
    const echoed = await wsProbe(this.server._url, 'ws.e2e.local', 'hello-ws')
    assert.equal(echoed, 'echo:hello-ws')
  }
}

export class WebSocketGreetingSpec extends Test({
  timeout: 60_000,
  dependencies: {
    server: () => GreetingServer,
    backend: () => GreetingWsBackend,
    client: () => GreetingWsClient,
  },
}) {
  async aBackendThatSpeaksFirstReachesTheVisitor() {
    // Nothing is sent: the frame can only arrive if the greeting the backend
    // emitted right after its 101 survived the window in which the visitor's
    // own handshake was still completing.
    const greeting = await wsProbe(this.server._url, 'wsgreet.e2e.local', null)
    assert.equal(greeting, 'greeting-first')
  }
}

export class CrowdServer extends AperioServerBase() {}
export class CrowdBackend extends WsEchoBase() {}

/** Two services on one connection, and room for two WebSockets on the first. */
export class CrowdClient extends ClientFor(() => CrowdServer, () => CrowdBackend) {
  _hostname() {
    return 'crowd.e2e.local'
  }
  _readyPath() {
    return '/ping'
  }
  _config() {
    return [
      'services:',
      `  crowd: {target: '${this.backend._url}', hostname: crowd.e2e.local, access: public, limits: {websockets: 2}}`,
      `  quiet: {target: '${this.backend._url}', hostname: quiet.e2e.local, access: public}`,
      '',
    ].join('\n')
  }
}

/** Opens a socket, or answers how the server turned it down. */
function open(serverUrl: string, host: string): Promise<WebSocket | { status?: number; limit?: string }> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(`ws://${new URL(serverUrl).host}/ws`, { headers: { host } })
    socket.once('open', () => resolve(socket))
    socket.once('unexpected-response', (req, res) => {
      resolve({ status: res.statusCode, limit: res.headers['x-aperio-limit'] as string | undefined })
      // Done with the connection, which would otherwise stay open and report
      // the server going away to nobody.
      res.on('error', () => {})
      req.destroy()
    })
    // Kept for the socket's whole life: one that is still closing when the
    // server goes has nobody else to tell.
    socket.on('error', reject)
  })
}

/** Closes a socket and waits until it is. */
function leave(socket: unknown): Promise<void> {
  return new Promise((resolve) => {
    ;(socket as WebSocket).once('close', () => resolve())
    ;(socket as WebSocket).close()
  })
}

/** `limits.websockets` on a service: a number of its own, for sockets alone. */
export class WebSocketLimitSpec extends Test({
  timeout: 60_000,
  dependencies: { server: () => CrowdServer, client: () => CrowdClient },
}) {
  async oneMoreThanTheServiceAllowsIsRefusedUntilOneLeaves() {
    const url = this.server._url
    const [one, two] = [await open(url, 'crowd.e2e.local'), await open(url, 'crowd.e2e.local')]
    assert.ok(one instanceof WebSocket && two instanceof WebSocket)
    assert.deepEqual(await open(url, 'crowd.e2e.local'), {
      status: 503,
      limit: 'service-websockets; setting=service.limits.websockets',
    })
    await this.client._waitForLog("which is this service's limits.websockets")
    // Requests to the same service, and sockets to the one beside it, are not
    // what the number counts.
    const res = await this.server._fetch('/ping', { host: 'crowd.e2e.local' })
    assert.equal(res.status, 200)
    assert.equal(await wsProbe(url, 'quiet.e2e.local', 'hi'), 'echo:hi')

    await leave(one)
    let third: unknown
    await waitFor(
      async () => {
        third = await open(url, 'crowd.e2e.local')
        return third instanceof WebSocket
      },
      { timeoutMs: 10_000, label: 'the place of the socket that left' },
    )
    await leave(third)
    await leave(two)
  }
}
