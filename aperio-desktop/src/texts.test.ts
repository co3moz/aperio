// Every sentence the window can show has a Turkish one, and nothing is
// translated that is no longer shown.

import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, test } from 'vitest'
import { pickLanguage, translate } from './i18n.ts'
import { explain, REASONS } from './reasons.ts'
import { tr } from './tr.ts'

const source = readdirSync(import.meta.dirname)
  .filter((f) => /\.tsx?$/.test(f) && !f.endsWith('.test.ts') && f !== 'tr.ts')
  .map((f) => readFileSync(join(import.meta.dirname, f), 'utf8'))
  .join('\n')

/** The first argument of every `t('...')`, and the two tables whose entries
 *  are translated where they are shown. */
const shown = new Set([
  ...[...source.matchAll(/\bt\(\s*'((?:[^'\\]|\\.)*)'/g)].map((m) => m[1]!),
  ...[...source.matchAll(/\b(?:title|hint): '((?:[^'\\]|\\.)*)'/g)].map((m) => m[1]!),
  ...Object.values(REASONS),
])

test('every sentence is translated', () => {
  expect(shown.size).toBeGreaterThan(50)
  expect([...shown].filter((s) => !(s in tr))).toEqual([])
})

test('nothing is translated that is not shown', () => {
  expect(Object.keys(tr).filter((s) => !shown.has(s))).toEqual([])
})

test('a translation keeps the values of its sentence', () => {
  const values = (s: string) => (s.match(/\{\w+\}/g) ?? []).sort()
  for (const [english, turkish] of Object.entries(tr)) {
    expect(values(turkish), english).toEqual(values(english))
  }
})

test('the language is the first of the system that there is', () => {
  expect(pickLanguage(['tr-TR', 'en'])).toBe('tr')
  expect(pickLanguage(['de', 'tr'])).toBe('tr')
  expect(pickLanguage(['en-US', 'tr'])).toBe('en')
  expect(pickLanguage(['de'])).toBe('en')
})

test('values are put in, and unknown sentences pass through', () => {
  expect(translate('tr', 'port {port}', { port: 3000 })).toBe('port 3000')
  expect(translate('tr', 'No such sentence')).toBe('No such sentence')
})

test('a reason without a sentence is shown as it came', () => {
  expect(explain({ reason: 'disk full', message: '' }).sentence).toBe('disk full')
  expect(explain({ reason: 'token', message: 'HTTP 401' }).detail).toBe('HTTP 401')
})
