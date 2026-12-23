// Which release is offered: the newest that works with the server, not the
// newest there is.

import { expect, test } from 'vitest'
import { pickUpdate, type Release } from './update.ts'

const release = (tag_name: string, more: Partial<Release> = {}): Release => ({
  tag_name,
  draft: false,
  prerelease: false,
  assets: [{ name: 'app' }],
  ...more,
})

const all = [
  release('v0.15.2'),
  release('v0.15.10'),
  release('v0.16.0', { draft: true }),
  release('v0.14.9', { prerelease: true }),
  release('v0.14.8', { assets: [] }),
  release('v0.14.7'),
  release('v0.14.6'),
  release('nightly'),
]
const pick = (app: string, server: string | null) =>
  pickUpdate(all, app, server, (r) => r.assets.length > 0)

test('the newest of the line the server is of', () => {
  expect(pick('0.14.5', '0.14.5')).toBe('0.14.7')
  expect(pick('0.14.7', '0.14.5')).toBeNull()
})

test('a server that moved on takes the app along, and an older one back', () => {
  expect(pick('0.14.7', '0.15.0')).toBe('0.15.10')
  expect(pick('0.15.10', '0.14.7')).toBe('0.14.7')
})

test('an unknown server is taken to be of the line of the app', () => {
  expect(pick('0.14.5', null)).toBe('0.14.7')
  expect(pick('0.13.4', null)).toBeNull()
})

test('nothing is offered for a server no release fits', () => {
  expect(pick('0.14.5', '0.16.0')).toBeNull()
})
