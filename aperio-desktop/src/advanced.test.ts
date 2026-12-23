// What the forms do to a service's settings: they show what is there, change
// what was changed, and leave alone what they have no field for.

import { expect, test } from 'vitest'
import {
  groupsOf,
  headersOf,
  OTHERS,
  PLACED,
  restOfRule,
  rulesOf,
  typed,
  withHeaders,
  withLifetime,
  withRules,
} from './advanced.ts'

const cached = {
  cache: {
    enabled: true,
    storage: 'persistent',
    rules: {
      '*': { enabled: false },
      '/folders/**': { query: 'ignore', range: 'slice' },
    },
  },
  headers: { request: { remove: ['Origin'], add: { 'X-A': '1' } } },
}

test('what a form shows and writes back is what was there', () => {
  expect(withRules(cached, rulesOf(cached))).toEqual(cached)
  // In their order, which decides between two that fit equally well.
  expect(JSON.stringify(withRules(cached, rulesOf(cached)))).toBe(JSON.stringify(cached))
  expect(withHeaders(cached, headersOf(cached))).toEqual(cached)
})

test('a rule that is still being written is not one yet', () => {
  const rules = [...rulesOf(cached), { path: ' ', rule: {} }]
  expect(withRules(cached, rules)).toEqual(cached)
  expect(withRules(cached, [])).toEqual({
    ...cached,
    cache: { enabled: true, storage: 'persistent' },
  })
  // The last thing a block had takes the block with it.
  expect(withRules({ cache: { rules: { '*': {} } } }, [])).toEqual({})
})

test('what a rule says beyond its fields is named', () => {
  expect(restOfRule({ enabled: true, query: 'all', range: 'slice' })).toEqual(['range'])
  expect(restOfRule({ query: { mode: 'include' }, ttl: { default: '1h', max: '1d' } })).toEqual([
    'query',
    'ttl.max',
  ])
})

test('how long an answer is kept counts when the program does not say', () => {
  expect(withLifetime({}, '1h')).toEqual({ ttl: { mode: 'default', default: '1h' } })
  expect(withLifetime({ ttl: { mode: 'default', default: '1h' } }, '')).toEqual({})
  const overriding = { ttl: { mode: 'override', default: '1h', max: '2h' } }
  expect(withLifetime(overriding, '5m').ttl).toEqual({ ...overriding.ttl, default: '5m' })
  expect(withLifetime(overriding, '').ttl).toEqual({ mode: 'override', max: '2h' })
})

test('headers are changed on both ways', () => {
  const edits = [
    { side: 'response', what: 'add', name: 'X-B', value: '' },
    { side: 'response', what: 'remove', name: ' Server ', value: '' },
    { side: 'request', what: 'add', name: '', value: 'x' },
  ] as const
  expect(withHeaders(cached, [...edits]).headers).toEqual({
    response: { add: { 'X-B': '' }, remove: ['Server'] },
  })
  expect(withHeaders({ headers: cached.headers }, [])).toEqual({})
})

test('a number is a number and a size is a text', () => {
  expect([typed('1000'), typed(' 500MB '), typed('')]).toEqual([1000, '500MB', undefined])
})

test('every setting of a service has a place', () => {
  const keys = OTHERS.map((f) => f.key)
  expect(keys).toEqual(expect.arrayContaining(['health', 'allowed_ips', 'path', 'bandwidth']))
  expect(keys.filter((k) => PLACED.includes(k))).toEqual([])
})

test('a card names the groups there are settings of', () => {
  expect(groupsOf({ ...cached, limits: {}, timeout: '5s', path: '/a' })).toEqual([
    'Cache',
    'Headers',
    'Limits',
    'path',
  ])
})
