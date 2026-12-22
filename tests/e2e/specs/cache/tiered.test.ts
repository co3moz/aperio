import { Test } from 'nole'
import assert from 'node:assert/strict'
import { waitFor } from '../../lib/env.js'
import { TieredCacheServer, TieredCacheBackend, TieredCacheClient } from './fixtures.js'

const HOST = 'tiered.e2e.local'

/**
 * End-to-end verification of two-tier memory + persistent disk caching,
 * path-keyed cache rules, ignore_cookies, conditional 304 origin revalidation,
 * aligned range-slice caching, server restart survival, and per-tier purge.
 */
export class TieredCacheSpec extends Test({
  timeout: 90_000,
  dependencies: {
    server: () => TieredCacheServer,
    backend: () => TieredCacheBackend,
    client: () => TieredCacheClient,
  },
}) {
  async pathRulesHonoredWithPriorityAndQueryIgnore() {
    // /cache/* caches in memory and ignores query strings.
    const r1 = await this.server._fetch('/cache/item?v=1', { host: HOST })
    assert.equal(r1.status, 200)
    assert.equal(r1.headers['x-aperio-cache'], 'miss')

    const r2 = await this.server._fetch('/cache/item?v=2', { host: HOST })
    assert.equal(r2.status, 200)
    assert.equal(r2.headers['x-aperio-cache'], 'hit')
    assert.equal(r2.headers['x-aperio-cache-tier'], 'memory')
    assert.equal(r2.body, r1.body)

    // /cache/bypass has higher priority (13) than /cache/* (7) and bypasses cache.
    const b1 = await this.server._fetch('/cache/bypass', { host: HOST })
    const b2 = await this.server._fetch('/cache/bypass', { host: HOST })
    assert.equal(b1.headers['x-aperio-cache'], undefined)
    assert.equal(b2.headers['x-aperio-cache'], undefined)
  }

  async largeStreamedFileTeesToPersistentDiskAndStripsCookies() {
    // 256 KiB exceeds the 32 KiB tunnel streaming threshold and 64 KiB memory object cap.
    const miss = await this.server._fetch('/blobs/large.bin', {
      host: HOST,
      headers: { cookie: 'session=visitor-secret' },
    })
    assert.equal(miss.status, 200)
    assert.equal(miss.headers['x-aperio-cache'], 'miss')
    assert.equal(miss.bytes.length, 256 * 1024)
    assert.equal(
      this.backend._lastCookieSeen,
      undefined,
      'ignore_cookies must strip visitor cookies before dispatching to origin',
    )

    // Second GET hits persistent disk tier even with a Cookie header.
    const hit = await this.server._fetch('/blobs/large.bin', {
      host: HOST,
      headers: { cookie: 'session=other-visitor' },
    })
    assert.equal(hit.status, 200)
    assert.equal(hit.headers['x-aperio-cache'], 'hit')
    assert.equal(hit.headers['x-aperio-cache-tier'], 'persistent')
    assert.equal(Buffer.compare(hit.bytes, this.backend._blob256k), 0)

    // Range request served directly from disk lease.
    const partial = await this.server._fetch('/blobs/large.bin', {
      host: HOST,
      headers: { range: 'bytes=1000-1999' },
    })
    assert.equal(partial.status, 206)
    assert.equal(partial.headers['x-aperio-cache'], 'hit')
    assert.equal(partial.headers['x-aperio-cache-tier'], 'persistent')
    assert.equal(partial.headers['content-range'], `bytes 1000-1999/${256 * 1024}`)
    assert.equal(partial.bytes.length, 1000)

    // HEAD served from cached disk entry with exact Content-Length and empty body.
    const head = await this.server._fetch('/blobs/large.bin', {
      host: HOST,
      method: 'HEAD',
    })
    assert.equal(head.status, 200)
    assert.equal(head.headers['x-aperio-cache'], 'hit')
    assert.equal(head.headers['content-length'], String(256 * 1024))
    assert.equal(head.bytes.length, 0)
  }

  async conditional304RevalidationRefreshesDiskEntryWithZeroBodyTransfer() {
    // First GET receives `Cache-Control: no-cache` + `ETag: "reval-v1"` (128 KiB).
    const first = await this.server._fetch('/blobs/reval.bin', { host: HOST })
    assert.equal(first.status, 200)
    assert.equal(first.headers['x-aperio-cache'], 'miss')
    assert.equal(first.bytes.length, 128 * 1024)

    // Second GET sends If-None-Match -> origin replies 304 -> server serves stored disk copy.
    const second = await this.server._fetch('/blobs/reval.bin', { host: HOST })
    assert.equal(second.status, 200)
    assert.equal(second.headers['x-aperio-cache'], 'revalidated')
    assert.equal(second.headers['x-aperio-cache-tier'], 'persistent')
    assert.equal(this.backend._reval304Count, 1)
    assert.equal(Buffer.compare(second.bytes, this.backend._reval128k), 0)

    // Third GET is now Fresh from disk without touching origin again.
    const third = await this.server._fetch('/blobs/reval.bin', { host: HOST })
    assert.equal(third.status, 200)
    assert.equal(third.headers['x-aperio-cache'], 'hit')
    assert.equal(this.backend._reval304Count, 1)
  }

  async alignedRangeSlicesCacheIndependentlyAndAssembleFullGet() {
    // 600 KiB object across three 256 KiB slices: request bytes 100_000..550_000 (spans slices 0, 1, 2).
    const before = this.backend._sliceOriginFetches
    const partial = await this.server._fetch('/slices/media.bin', {
      host: HOST,
      headers: { range: 'bytes=100000-549999' },
    })
    assert.equal(partial.status, 206)
    assert.equal(partial.headers['x-aperio-cache-tier'], 'persistent')
    assert.equal(partial.headers['content-range'], `bytes 100000-549999/${600 * 1024}`)
    assert.equal(
      Buffer.compare(partial.bytes, this.backend._slice600k.subarray(100_000, 550_000)),
      0,
    )
    assert.equal(this.backend._sliceOriginFetches - before, 3, 'three aligned slices fetched once')

    // Full GET now assembles all 600 KiB from the three cached slices with 0 origin hits.
    const full = await this.server._fetch('/slices/media.bin', { host: HOST })
    assert.equal(full.status, 200)
    assert.equal(full.headers['x-aperio-cache'], 'hit')
    assert.equal(Buffer.compare(full.bytes, this.backend._slice600k), 0)
    assert.equal(this.backend._sliceOriginFetches - before, 3, 'zero extra origin hits')
  }

  async aFileFromAnOriginWithoutRangeIsCachedWholeUnderASliceRule() {
    const first = await this.server._fetch('/slices/no-range.bin', { host: HOST })
    assert.equal(first.status, 200)
    assert.equal(first.headers['x-aperio-cache'], 'miss')
    assert.equal(Buffer.compare(first.bytes, this.backend._slice600k), 0)

    // Stored as the last byte leaves, so the hit may be a moment behind.
    await waitFor(
      async () => {
        const res = await this.server._fetch('/slices/no-range.bin', { host: HOST })
        return res.headers['x-aperio-cache'] === 'hit'
      },
      { timeoutMs: 5_000, intervalMs: 100, label: 'the whole file served from disk' },
    )
    const asked = this.backend._unslicedOriginFetches

    // A range is cut from the stored file, not asked of the origin.
    const partial = await this.server._fetch('/slices/no-range.bin', {
      host: HOST,
      headers: { range: 'bytes=1000-1999' },
    })
    assert.equal(partial.status, 206)
    assert.equal(partial.headers['x-aperio-cache'], 'hit')
    assert.equal(partial.headers['x-aperio-cache-tier'], 'persistent')
    assert.equal(
      Buffer.compare(partial.bytes, this.backend._slice600k.subarray(1_000, 2_000)),
      0,
    )
    assert.equal(this.backend._unslicedOriginFetches, asked)
  }

  async persistentDiskCacheSurvivesServerRestartAndSupportsTierPurge() {
    const hitsBeforeRestart = this.backend._hitsFor('/blobs/large.bin')
    await this.server._restart()

    // Wait for the client to reconnect and serve the route again.
    await waitFor(
      async () => {
        const res = await this.server._fetch('/__ready', { host: HOST })
        return res.status === 200
      },
      { timeoutMs: 15_000, intervalMs: 250, label: 'client reconnect after server restart' },
    )

    // The 256 KiB disk entry survived the restart and serves straight from disk!
    const afterRestart = await this.server._fetch('/blobs/large.bin', { host: HOST })
    assert.equal(afterRestart.status, 200)
    assert.equal(afterRestart.headers['x-aperio-cache'], 'hit')
    assert.equal(afterRestart.headers['x-aperio-cache-tier'], 'persistent')
    assert.equal(this.backend._hitsFor('/blobs/large.bin'), hitsBeforeRestart)

    // Warm one memory entry so both tiers are populated, then test tier-scoped purge.
    await this.server._fetch('/cache/item', { host: HOST })
    const cookie = await this.server._login()

    const statsBefore = await this.server._json<{
      memory: { entries: number }
      persistent: { enabled: boolean; entries: number }
    }>('/aperio/api/cache/stats', { headers: { cookie } })
    assert.ok(statsBefore.memory.entries >= 1)
    assert.equal(statsBefore.persistent.enabled, true)
    assert.ok(statsBefore.persistent.entries >= 1)

    const memPurge = await this.server._json<{ removed: number }>('/aperio/api/cache/purge', {
      method: 'POST',
      headers: { cookie, 'content-type': 'application/json' },
      body: JSON.stringify({ tier: 'memory' }),
    })
    assert.ok(memPurge.removed >= 1)

    const statsAfterMem = await this.server._json<{
      memory: { entries: number }
      persistent: { entries: number }
    }>('/aperio/api/cache/stats', { headers: { cookie } })
    assert.equal(statsAfterMem.memory.entries, 0)
    assert.ok(statsAfterMem.persistent.entries >= 1, 'persistent tier stays untouched')

    const diskPurge = await this.server._json<{ removed: number }>('/aperio/api/cache/purge', {
      method: 'POST',
      headers: { cookie, 'content-type': 'application/json' },
      body: JSON.stringify({ tier: 'persistent' }),
    })
    assert.ok(diskPurge.removed >= 1)

    const statsAfterDisk = await this.server._json<{
      entries: number
      persistent: { entries: number }
    }>('/aperio/api/cache/stats', { headers: { cookie } })
    assert.equal(statsAfterDisk.persistent.entries, 0)
  }
}
