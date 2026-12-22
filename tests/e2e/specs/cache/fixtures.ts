import { AperioServerBase } from '../../lib/server.js'
import { MockBackendBase, type Reply, type Route } from '../../lib/backend.js'
import { ClientFor } from '../../lib/client.js'
import { sleep } from '../../lib/env.js'

/** The server every cache spec shares: one process, one port, named once. */
export class CacheServer extends AperioServerBase({
  settings: { cache: { enabled: true, max_stale: '1m' } },
}) {}

/** Answers anything, and allows shared caching for a second. */
export class CacheBackend extends MockBackendBase() {
  _routes(): Record<string, Route> {
    return {
      '*': (_req: unknown, url: URL) => ({
        body: `cacheable ${url.pathname}`,
        headers: { 'cache-control': 'max-age=1' },
      }),
    }
  }
}

/** Slow, and counts what reaches it: for coalescing. */
export class SingleFlightBackend extends MockBackendBase() {
  _routes(): Record<string, Route> {
    return {
      '*': async (_req: unknown, url: URL) => {
        await sleep(1_000)
        return {
          body: `slow ${url.pathname}`,
          headers: { 'cache-control': 'max-age=60' },
        }
      },
    }
  }
}

/** A new body on every fetch, so a refresh is visible in what comes back. */
export class SwrBackend extends MockBackendBase() {
  _version = 0
  _routes(): Record<string, Route> {
    return {
      '*': () => ({
        body: `swr v${++this._version}`,
        headers: { 'cache-control': 'max-age=1, stale-while-revalidate=60' },
      }),
    }
  }
}

class CacheClient extends ClientFor(() => CacheServer, () => CacheBackend) {}

/** Caching plus `resilience`: may serve a cached body while it is offline. */
export class ResilientClient extends CacheClient {
  _hostname() {
    return 'cache.e2e.local'
  }
  _env() {
    return {
      APERIO_HOSTNAME: 'cache.e2e.local',
      APERIO_CACHE_ENABLED: '1',
      APERIO_CACHE_OFFLINE: '1',
    }
  }
}

/** Caching without it: must fail closed while offline. */
export class PlainClient extends CacheClient {
  _hostname() {
    return 'plain.e2e.local'
  }
  _env() {
    return { APERIO_HOSTNAME: 'plain.e2e.local', APERIO_CACHE_ENABLED: '1' }
  }
}

export class SingleFlightClient extends ClientFor(() => CacheServer, () => SingleFlightBackend) {
  _hostname() {
    return 'sf.e2e.local'
  }
  _env() {
    return { APERIO_HOSTNAME: 'sf.e2e.local', APERIO_CACHE_ENABLED: '1' }
  }
}

export class SwrClient extends ClientFor(() => CacheServer, () => SwrBackend) {
  _hostname() {
    return 'swr.e2e.local'
  }
  _env() {
    return { APERIO_HOSTNAME: 'swr.e2e.local', APERIO_CACHE_ENABLED: '1' }
  }
}

/** Dedicated server with both memory and persistent disk caching enabled. */
export class TieredCacheServer extends AperioServerBase({
  settings: {
    cache: {
      enabled: true,
      size: '16MB',
      max_object_size: '64KB',
      max_stale: '1m',
      persistent: {
        enabled: true,
        size: '32MB',
        max_file_size: '16MB',
      },
    },
  },
}) {}

/** Backend serving small API payloads, large blobs, conditional 304s, and Range slices. */
export class TieredCacheBackend extends MockBackendBase() {
  _blob256k = Buffer.alloc(256 * 1024, 0x42)
  _reval128k = Buffer.alloc(128 * 1024, 0x52)
  _slice600k = Buffer.from(
    Array.from({ length: 600 * 1024 }, (_, i) => i % 251),
  )
  _lastCookieSeen: string | undefined
  _reval304Count = 0
  _sliceOriginFetches = 0
  _unslicedOriginFetches = 0

  _routes(): Record<string, Route> {
    return {
      '/cache/item': (_req, url) => ({
        body: `mem:${url.pathname}${url.search}`,
        headers: { 'cache-control': 'public, max-age=300' },
      }),
      '/cache/bypass': () => ({
        body: 'never-cached',
        headers: { 'cache-control': 'public, max-age=300' },
      }),
      '/blobs/large.bin': (req) => {
        this._lastCookieSeen = req.headers['cookie']
        return {
          body: this._blob256k,
          headers: {
            'content-type': 'application/octet-stream',
            'cache-control': 'public, max-age=300',
            etag: '"large-v1"',
          },
        }
      },
      '/blobs/reval.bin': (req): Reply => {
        const inm = req.headers['if-none-match']
        if (inm === '"reval-v1"') {
          this._reval304Count++
          return {
            status: 304,
            headers: {
              etag: '"reval-v1"',
              'cache-control': 'public, max-age=300',
            },
          }
        }
        return {
          body: this._reval128k,
          headers: {
            'content-type': 'application/octet-stream',
            'cache-control': 'no-cache',
            etag: '"reval-v1"',
          },
        }
      },
      // An origin that has never heard of `Range`: always the whole file.
      '/slices/no-range.bin': () => {
        this._unslicedOriginFetches++
        return {
          body: this._slice600k,
          headers: {
            'content-type': 'application/octet-stream',
            'cache-control': 'public, max-age=300',
            etag: '"no-range-v1"',
          },
        }
      },
      '/slices/media.bin': (req): Reply => {
        this._sliceOriginFetches++
        const range = req.headers['range']
        const total = this._slice600k.length
        if (range && range.startsWith('bytes=')) {
          const [sRaw, eRaw] = range.slice('bytes='.length).split('-')
          const start = Number(sRaw)
          const end = Math.min(eRaw ? Number(eRaw) : total - 1, total - 1)
          const chunk = this._slice600k.subarray(start, end + 1)
          return {
            status: 206,
            body: chunk,
            headers: {
              'content-type': 'application/octet-stream',
              'cache-control': 'public, max-age=300',
              etag: '"slice-v1"',
              'content-range': `bytes ${start}-${end}/${total}`,
            },
          }
        }
        return {
          body: this._slice600k,
          headers: {
            'content-type': 'application/octet-stream',
            'cache-control': 'public, max-age=300',
            etag: '"slice-v1"',
          },
        }
      },
    }
  }
}

export class TieredCacheClient extends ClientFor(
  () => TieredCacheServer,
  () => TieredCacheBackend,
) {
  _hostname() {
    return 'tiered.e2e.local'
  }
  _config() {
    return [
      'services:',
      '  app:',
      '    access: public',
      `    target: ${this.backend._url}`,
      '    hostname: tiered.e2e.local',
      '    cache:',
      '      enabled: false',
      '      rules:',
      "        '*':",
      '          enabled: false',
      "        '/cache/*':",
      '          enabled: true',
      '          storage: memory',
      '          query: ignore',
      "        '/cache/bypass':",
      '          enabled: false',
      "        '/blobs/**':",
      '          enabled: true',
      '          storage: persistent',
      '          ignore_cookies: true',
      '          revalidate: true',
      "        '/slices/**':",
      '          enabled: true',
      '          storage: persistent',
      '          range:',
      '            mode: slice',
      '            slice_size: 256KB',
      '',
    ].join('\n')
  }
}
