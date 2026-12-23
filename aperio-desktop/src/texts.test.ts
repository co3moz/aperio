// Every sentence the window can show is there in every language, and nothing is
// translated that is no longer shown.

import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, test } from 'vitest'
import { DICTIONARIES, LANGUAGES, pickLanguage, speak, t, translate } from './i18n.ts'
import { explain, REASONS } from './reasons.ts'

const source = readdirSync(import.meta.dirname)
  .filter((f) => /\.tsx?$/.test(f) && !f.endsWith('.test.ts'))
  .map((f) => readFileSync(join(import.meta.dirname, f), 'utf8'))
  .join('\n')

const dashboard = (file: string, kind = 'ts') =>
  readFileSync(join(import.meta.dirname, `../../aperio-dashboard/src/i18n/${file}.${kind}`), 'utf8')

/** The first argument of every `t('...')`, and the two tables whose entries
 *  are translated where they are shown. */
const shown = new Set([
  ...[...source.matchAll(/\bt\(\s*'((?:[^'\\]|\\.)*)'/g)].map((m) => m[1]!),
  ...[...source.matchAll(/\b(?:title|hint): '((?:[^'\\]|\\.)*)'/g)].map((m) => m[1]!),
  ...Object.values(REASONS),
])

test('there is something to translate, into every language but its own', () => {
  expect(shown.size).toBeGreaterThan(50)
  expect(['en', ...Object.keys(DICTIONARIES)].sort()).toEqual(LANGUAGES.map((l) => l.code).sort())
  // They are the dashboard's, which has the other half of this check.
  for (const { code, label } of LANGUAGES) {
    expect(dashboard('index', 'tsx')).toContain(`{ code: '${code}', label: '${label}' }`)
  }
})

describe.each(Object.entries(DICTIONARIES))('%s', (code, dictionary) => {
  test('every sentence is translated', () => {
    expect([...shown].filter((s) => !dictionary[s])).toEqual([])
  })

  test('nothing is translated that is not shown', () => {
    expect(Object.keys(dictionary).filter((s) => !shown.has(s))).toEqual([])
  })

  test('a translation keeps the values of its sentence, and what is typed as it is', () => {
    const kept = (s: string) =>
      (s.match(/\{\w+\}|aperio\.yaml|index\.html|https?:[\w./:]*\w|\$\{|\d{4,}|Aperio Desktop/g) ?? []).sort()
    for (const [english, translated] of Object.entries(dictionary)) {
      expect(kept(translated), english).toEqual(kept(english))
    }
  })

  // The button is on the dashboard, in the dashboard's words.
  test('the button of the dashboard is called what it says', () => {
    const [name] = /[„“«「"]([^„“”«»「」"]*Aperio Desktop[^„“”«»「」"]*)/.exec(
      dictionary['Or make a token on the dashboard and press "Open in Aperio Desktop" there.']!,
    )!.slice(1)
    expect(dashboard(code)).toContain(`'Open in Aperio Desktop': '${name!.trim()}'`)
  })
})

test('the language is the first of the system that there is', () => {
  expect(pickLanguage(['tr-TR', 'en'])).toBe('tr')
  expect(pickLanguage(['nl', 'tr'])).toBe('tr')
  expect(pickLanguage(['en-US', 'tr'])).toBe('en')
  expect(pickLanguage(['nl'])).toBe('en')
})

test('the language somebody chose comes before that of the system', () => {
  speak('tr')
  expect(t('Quit')).toBe('Çıkış')
  speak('ja')
  expect(t('Quit')).toBe('終了')
  // One that is gone from here, in a file of another release.
  speak('xx')
  expect(LANGUAGES.map((l) => translate(l.code, 'Quit'))).toContain(t('Quit'))
  speak('en')
  expect(t('Quit')).toBe('Quit')
  speak(null)
})

test('values are put in, and unknown sentences pass through', () => {
  expect(translate('tr', 'port {port}', { port: 3000 })).toBe('port 3000')
  expect(translate('tr', 'No such sentence')).toBe('No such sentence')
})

test('a reason without a sentence is shown as it came', () => {
  expect(explain({ reason: 'disk full', message: '' }).sentence).toBe('disk full')
  expect(explain({ reason: 'token', message: 'HTTP 401' }).detail).toBe('HTTP 401')
})
