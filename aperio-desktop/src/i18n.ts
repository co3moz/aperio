// The window's languages, which are the dashboard's. As there, the key is the
// English sentence, so one without a translation shows in English.

import { de } from './languages/de.ts'
import { es } from './languages/es.ts'
import { fr } from './languages/fr.ts'
import { ja } from './languages/ja.ts'
import { ru } from './languages/ru.ts'
import { tr } from './languages/tr.ts'
import { zh } from './languages/zh.ts'

/** Each by the name it has for itself, for whoever cannot read the others. */
export const LANGUAGES = [
  { code: 'en', label: 'English' },
  { code: 'de', label: 'Deutsch' },
  { code: 'es', label: 'Español' },
  { code: 'fr', label: 'Français' },
  { code: 'tr', label: 'Türkçe' },
  { code: 'ru', label: 'Русский' },
  { code: 'zh', label: '中文' },
  { code: 'ja', label: '日本語' },
]

export const DICTIONARIES: Record<string, Record<string, string>> = { de, es, fr, ja, ru, tr, zh }

/** The first of these languages that this app has, or English. */
export function pickLanguage(preferred: readonly string[]): string {
  for (const raw of preferred) {
    const code = raw.slice(0, 2).toLowerCase()
    if (LANGUAGES.some((l) => l.code === code)) return code
  }
  return 'en'
}

const system = pickLanguage(typeof navigator === 'undefined' ? [] : navigator.languages)
let language = system

/** What the system's language is called. */
export const systemLanguage = () => LANGUAGES.find((l) => l.code === system)!.label

/** Has the window speak the language somebody chose, or the system's. What is
 *  on screen already has to be drawn again. */
export function speak(chosen: string | null) {
  language = pickLanguage(chosen === null ? [system] : [chosen, system])
  // Also what decides between Chinese and Japanese shapes of one character.
  if (typeof document !== 'undefined') document.documentElement.lang = language
}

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
