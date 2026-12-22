import { Test } from 'nole'
import assert from 'node:assert/strict'
import { writeFile } from 'node:fs/promises'
import { WebSocket } from 'ws'
import { waitFor } from '../../lib/env.js'
import { ClientFor } from '../../lib/client.js'
import { WsEchoBase } from '../../lib/ws.js'
import { BaseServerFor, BaseBackendFor } from '../base/fixtures.js'

/** This file's own trio: the spec rewrites the client's config to drive a
 *  hot reload, which no other file should see. */
/** The stream below runs at forty requests a second for several seconds,
 *  past what the per-IP bucket refills; the reload is what is under test,
 *  not the limiter. */
class ReloadServer extends BaseServerFor() {
  _settings() {
    return { ...super._settings(), limits: { ip_rate: { burst: 100000, per_second: 10000 } } }
  }
}
class ReloadBackend extends BaseBackendFor() {}

const HOST = 'reload.e2e.local'

/** A client written with a config file, so the file can be rewritten. Two
 *  services, so there is one the edit does not mention. */
class ReloadClient extends ClientFor(() => ReloadServer, () => ReloadBackend) {
  _hostname() {
    return HOST
  }
  _config() {
    return this._yaml('v1')
  }
  _yaml(note: string) {
    return [
      'server:',
      `  url: ${this.server._url}`,
      `  token: ${this.server._token}`,
      'services:',
      '  web:',
      `    target: ${this.backend._url}`,
      `    hostname: ${HOST}`,
      '    access: public',
      '  second:',
      `    target: ${this.backend._url}`,
      `    hostname: second-${HOST}`,
      '    access: public',
      `    custom_name: "${note}"`,
      '',
    ].join('\n')
  }
}

/** A config reload is invisible to visitors (`planned_features.md` #156), and
 *  leaves no connection behind that nobody is on. */
export class ClientReloadSpec extends Test({
  timeout: 120_000,
  dependencies: { server: () => ReloadServer, client: () => ReloadClient },
}) {
  async aReloadUnderLoadFailsNoRequestAndLeavesNoGhost() {
    // A steady stream of requests, before, through and after the reload.
    let failures: string[] = []
    let sent = 0
    let stop = false
    const hammer = (async () => {
      while (!stop) {
        sent += 1
        const res = await this.server._fetch('/hello', { host: HOST })
        if (res.status !== 200) failures.push(`request ${sent} answered ${res.status}`)
        await new Promise((r) => setTimeout(r, 25))
      }
    })()
    // Let it warm up, then rewrite the config: the watcher sees the change
    // and the supervisor hands the connections over.
    await new Promise((r) => setTimeout(r, 500))
    const seenBefore = this.client._output.length
    await writeFile(this.client._configPath, this.client._yaml('v2'))
    await waitFor(
      () => this.client._output.slice(seenBefore).includes('Configuration reloaded'),
      { timeoutMs: 30_000, label: 'the client reloading its configuration' },
    )
    // Keep hammering a little past the handover, then stop.
    await new Promise((r) => setTimeout(r, 1_500))
    stop = true
    await hammer
    assert.ok(sent > 40, `the stream ran through the reload (${sent} requests)`)
    assert.deepEqual(failures, [], 'no request failed across the reload')
    // Two services sharing one connection, which is what a file with two
    // services gets, and no ghost holding a second slot.
    await waitFor(
      async () => {
        const health = await this.server._json<{ connected_clients: number }>('/aperio/health', {
          headers: { authorization: `Bearer ${this.server._token}` },
        })
        return health.connected_clients === 1
      },
      { timeoutMs: 15_000, label: 'exactly one connection' },
    )
  }
}

class SocketServer extends BaseServerFor() {}
/** Answers plain requests and echoes every WebSocket frame. */
class SocketBackend extends WsEchoBase() {}

/** A client whose services the spec writes, one line each. */
class SocketClient extends ClientFor(() => SocketServer, () => SocketBackend) {
  _hostname() {
    return 'game.reload.local'
  }
  // Not `/`, which a server answers by itself on a hostname nobody serves.
  _readyPath() {
    return '/ping'
  }
  /** The environment wins over the file, and the file's token is what one of
   *  the edits below gets wrong. */
  _env() {
    return { APERIO_SERVER_TOKEN: '' }
  }
  _config() {
    return this._file(['game', 'admin'])
  }
  _file(services: string[], { token = '', head = [] as string[], more = {} as Record<string, string> } = {}) {
    return [
      'server:',
      `  url: ${this.server._url}`,
      `  token: ${token || this.server._token}`,
      ...head,
      'services:',
      ...services.map(
        (name) =>
          `  ${name}: {target: '${this.backend._url}', hostname: ${name}.reload.local${more[name] ?? ', access: public'}}`,
      ),
      '',
    ].join('\n')
  }

  /** Writes the file and waits for the client to have taken it up. Answers
   *  what it logged from then on. */
  async _rewrite(yaml: string): Promise<() => string> {
    const from = this._output.length
    const since = () => this._output.slice(from)
    await writeFile(this._configPath, yaml)
    await waitFor(() => since().includes('Configuration reloaded'), {
      timeoutMs: 30_000,
      label: 'the client reloading its configuration',
    })
    return since
  }
}

/** A visitor's WebSocket, held open across whatever the spec does. */
class Visitor {
  private waiting: ((text: string) => void)[] = []
  closed = false
  private constructor(private socket: WebSocket) {
    socket.on('message', (data: Buffer) => this.waiting.shift()?.(data.toString()))
    socket.on('close', () => (this.closed = true))
    socket.on('error', () => (this.closed = true))
  }
  static async open(serverUrl: string, host: string): Promise<Visitor> {
    const socket = new WebSocket(`ws://${new URL(serverUrl).host}/ws`, { headers: { host } })
    await new Promise((resolve, reject) => {
      socket.once('open', resolve)
      socket.once('error', reject)
    })
    return new Visitor(socket)
  }
  /** Says something and waits for the backend's echo of it. */
  async says(text: string): Promise<void> {
    assert.equal(this.closed, false, `the socket is open before "${text}"`)
    const echoed = new Promise<string>((resolve) => this.waiting.push(resolve))
    this.socket.send(text)
    const late = new Promise<string>((resolve) => setTimeout(() => resolve('nothing'), 5_000))
    assert.equal(await Promise.race([echoed, late]), `echo:${text}`)
  }
  leaves() {
    this.socket.close()
  }
}

/** An edited file leaves open WebSockets alone: the ones on services it did
 *  not mention, and the ones on the service it changed. */
export class ReloadKeepsSocketsSpec extends Test({
  timeout: 180_000,
  dependencies: { server: () => SocketServer, client: () => SocketClient },
}) {
  private _visitor?: Visitor

  private async _connected(): Promise<number> {
    const health = await this.server._json<{ connected_clients: number }>('/aperio/health', {
      headers: { authorization: `Bearer ${this.server._token}` },
    })
    return health.connected_clients
  }

  private async _status(host: string): Promise<number> {
    return (await this.server._fetch('/ping', { host: `${host}.reload.local` })).status
  }

  async aNewServiceJoinsWithoutTouchingTheSocketNextToIt() {
    this._visitor = await Visitor.open(this.server._url, 'game.reload.local')
    await this._visitor.says('before')
    // Written first in the file, which used to shift every service after it.
    const log = await this.client._rewrite(this.client._file(['shop', 'game', 'admin']))
    assert.match(log(), /added shop/)
    await waitFor(async () => (await this._status('shop')) === 200, {
      timeoutMs: 10_000,
      label: 'the new service answering',
    })
    await this._visitor.says('after a service was added')
    assert.equal(await this._connected(), 1, 'on the connection that was up')
    assert.doesNotMatch(log(), /Draining|Connecting to/)
  }

  async aCommentChangesNothing() {
    const log = await this.client._rewrite(
      `# a note\n${this.client._file(['shop', 'game', 'admin'])}`,
    )
    assert.match(log(), /no service changed/)
    await this._visitor!.says('after a comment')
  }

  async aServiceIsChangedInPlace() {
    // The socket's own service, and the one beside it goes behind a login.
    const log = await this.client._rewrite(
      this.client._file(['shop', 'game', 'admin'], {
        more: {
          game: ', access: public, timeout: 90s',
          admin: ", access: {method: basic, users: 'ada:s3cret'}",
        },
      }),
    )
    assert.match(log(), /changed game, admin/)
    await waitFor(async () => (await this._status('admin')) === 302, {
      timeoutMs: 10_000,
      label: 'the login in front of the changed service',
    })
    await this._visitor!.says('after its own service changed')
    assert.equal(await this._connected(), 1)
  }

  async aRemovedServiceIsGoneAndTheOthersStay() {
    const log = await this.client._rewrite(this.client._file(['game', 'admin']))
    assert.match(log(), /removed shop/)
    await waitFor(async () => (await this._status('shop')) !== 200, {
      timeoutMs: 10_000,
      label: 'the removed service no longer answering',
    })
    await this._visitor!.says('after a service was removed')
  }

  async aFileTheServerRefusesCostsNothing() {
    const log = await this.client._rewrite(
      this.client._file(['game', 'admin'], { token: 'apr_not_a_token' }),
    )
    await waitFor(() => log().includes('the previous configuration keeps serving'), {
      timeoutMs: 30_000,
      label: 'the client saying which configuration is serving',
    })
    assert.match(log(), /Authentication failed/)
    assert.equal(await this._status('game'), 200)
    await this._visitor!.says('after a refused token')
    // Taken back, it is as if nothing had happened.
    const undone = await this.client._rewrite(this.client._file(['game', 'admin']))
    assert.match(undone(), /no service changed/)
    await this._visitor!.says('after taking it back')
  }

  async aReplacedConnectionStaysForItsSocketsAndNoLonger() {
    // Only a new connection can have another message size.
    const log = await this.client._rewrite(
      this.client._file(['game', 'admin'], { head: ['max_message_size: 24MB'] }),
    )
    await waitFor(() => log().includes('The new configuration of'), {
      timeoutMs: 30_000,
      label: 'the new connection taking over',
    })
    // Past the ten seconds an old connection used to get.
    for (let i = 0; i < 12; i += 1) {
      await this._visitor!.says(`second ${i} on the old connection`)
      assert.equal(await this._status('game'), 200)
      await new Promise((r) => setTimeout(r, 1_000))
    }
    assert.equal(await this._connected(), 2, 'the old one is there for the socket')
    this._visitor!.leaves()
    await waitFor(async () => (await this._connected()) === 1, {
      timeoutMs: 15_000,
      label: 'the old connection closing after its last socket',
    })
    assert.equal(await this._status('game'), 200)
  }
}
