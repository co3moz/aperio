import { Test } from 'nole'
import assert from 'node:assert/strict'
import { request, type ClientRequest } from 'node:http'
import { writeFile } from 'node:fs/promises'
import { AperioServerBase } from '../../lib/server.js'
import { MockBackendBase } from '../../lib/backend.js'
import { ClientFor } from '../../lib/client.js'
import { waitFor } from '../../lib/env.js'

const HOST = 'events.e2e.local'

class EventsServer extends AperioServerBase() {}

/** Event streams that never end: one says something every 100 ms, the other
 *  says one thing and goes quiet. */
class EventsBackend extends MockBackendBase() {
  _open = 0

  _routes() {
    return { '/hello': () => ({ body: 'hello' }) }
  }
  _rawRoutes() {
    const events = (every: number | null) => (_req: unknown, res: import('node:http').ServerResponse) => {
      this._open += 1
      res.writeHead(200, { 'content-type': 'text/event-stream' })
      res.write('data: first\n\n')
      const timer = every === null ? undefined : setInterval(() => res.write('data: more\n\n'), every)
      res.on('close', () => {
        clearInterval(timer)
        this._open -= 1
      })
    }
    return { '/chatty': events(100), '/quiet': events(null) }
  }
}

/** Room for two requests, so two streams nobody reads leave none. */
class EventsClient extends ClientFor(() => EventsServer, () => EventsBackend) {
  _hostname() {
    return HOST
  }
  _config() {
    return this._file('')
  }
  _file(head: string) {
    return [
      'server:',
      `  url: ${this.server._url}`,
      `  token: ${this.server._token}`,
      ...(head ? [head] : []),
      'services:',
      `  events: {target: '${this.backend._url}', hostname: ${HOST}, access: public, limits: {concurrent_requests: 2}}`,
      `  other: {target: '${this.backend._url}', hostname: other.e2e.local, access: public}`,
      '',
    ].join('\n')
  }
}

/** Opens an event stream and waits for its first event. */
async function listen(serverUrl: string, path: string): Promise<ClientRequest> {
  const url = new URL(path, serverUrl)
  return new Promise((resolve, reject) => {
    const req = request({ hostname: url.hostname, port: url.port, path, headers: { host: HOST } }, (res) => {
      res.on('error', () => {})
      res.once('data', () => resolve(req))
    })
    req.on('error', reject)
    req.end()
  })
}

/** A visitor who leaves an event stream leaves it for good: the backend is
 *  told, and the request gives its place back. */
export class VisitorLeftSpec extends Test({
  timeout: 90_000,
  dependencies: { server: () => EventsServer, backend: () => EventsBackend, client: () => EventsClient },
}) {
  private async _allClosed() {
    await waitFor(() => this.backend._open === 0, {
      timeoutMs: 10_000,
      label: 'the backend seeing every stream closed',
    })
  }

  async theirStreamsCloseAtTheBackendAndLeaveRoom() {
    const streams = [await listen(this.server._url, '/chatty'), await listen(this.server._url, '/quiet')]
    assert.equal(this.backend._open, 2)
    for (const stream of streams) stream.destroy()
    await this._allClosed()
    const res = await this.server._fetch('/hello', { host: HOST })
    assert.equal(res.status, 200)
  }

  async aReplacedConnectionClosesOnceTheyAreGone() {
    const stream = await listen(this.server._url, '/quiet')
    // Only a new connection can have another message size.
    await writeFile(this.client._configPath, this.client._file('max_message_size: 24MB'))
    await this.client._waitForLog('closes when what is open on it has finished')
    assert.equal(this.backend._open, 1, 'somebody is still reading')
    assert.doesNotMatch(this.client._log(), /Connection closed/)
    stream.destroy()
    await this._allClosed()
    await this.client._waitForLog('Connection closed', 10_000)
  }
}
