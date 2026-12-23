import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, test } from 'vitest'
import { LANGUAGES } from '../i18n'

const desktop = (file: string) =>
  readFileSync(join(import.meta.dirname, '../../../aperio-desktop/src', file), 'utf8')

// Aperio Desktop speaks the languages of the dashboard. It checks that itself
// as well, but a change that is only made here does not run its tests.
test('Aperio Desktop has every language of the dashboard', () => {
  const there = [...desktop('i18n.ts').matchAll(/\{ code: '(\w+)', label: '(.+)' \}/g)]
  expect(there.map(([, code, label]) => ({ code, label }))).toEqual([...LANGUAGES])
})

test('Aperio Desktop calls the button of the dashboard what it is called here', () => {
  for (const { code } of LANGUAGES) {
    if (code === 'en') continue
    const here = readFileSync(join(import.meta.dirname, `../i18n/${code}.ts`), 'utf8')
    const name = /'Open in Aperio Desktop': '(.+)'/.exec(here)?.[1]
    expect(name, code).toBeTruthy()
    expect(desktop(`languages/${code}.ts`), code).toContain(name)
  }
})
