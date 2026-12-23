// The window's languages. As in the dashboard, the key is the English
// sentence, so one without a translation shows in English.

import { tr } from './tr.ts'

const DICTIONARIES: Record<string, Record<string, string>> = { tr }

/** The first language of the system this app has, or English. */
export function pickLanguage(preferred: readonly string[]): string {
  for (const raw of preferred) {
    const code = raw.slice(0, 2).toLowerCase()
    if (code === 'en' || code in DICTIONARIES) return code
  }
  return 'en'
}

const language = pickLanguage(typeof navigator === 'undefined' ? [] : navigator.languages)
if (typeof document !== 'undefined') document.documentElement.lang = language

export function translate(
  code: string,
  text: string,
  values: Record<string, string | number> = {},
): string {
  const found = DICTIONARIES[code]?.[text] ?? text
  return found.replace(/\{(\w+)\}/g, (whole, name) => String(values[name] ?? whole))
}

export const t = (text: string, values?: Record<string, string | number>) =>
  translate(language, text, values)
