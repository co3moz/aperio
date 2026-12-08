import type { Lang, TFn } from '@/i18n'

/** Per-language translation dictionary contributed by a module manifest. */
export type ModuleI18nMap = Record<string, Record<string, string>>

function interpolate(template: string, vars?: Record<string, string | number>): string {
  if (!vars) return template
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    name in vars ? String(vars[name]) : match,
  )
}

/**
 * Resolves a module-supplied label or message key against:
 * 1. The module's own dictionary for the active language (`moduleI18n[lang][key]`),
 * 2. The module's English dictionary (`moduleI18n.en[key]`) for symbolic keys,
 * 3. The dashboard's global `t(key, vars)` dictionary (so common labels like
 *    `Delete`, `Refresh`, or `Status` translate automatically without duplication).
 */
export function translateModuleText(
  key: string,
  lang: Lang,
  moduleI18n: ModuleI18nMap | undefined,
  fallbackT: TFn,
  vars?: Record<string, string | number>,
): string {
  const localized = moduleI18n?.[lang]?.[key]
  if (typeof localized === 'string') {
    return interpolate(localized, vars)
  }
  const english = moduleI18n?.en?.[key]
  if (typeof english === 'string') {
    return interpolate(english, vars)
  }
  return fallbackT(key, vars)
}

/**
 * Creates a `t(key, vars)` translator scoped to a specific module for ESM UIs.
 */
export function createModuleTranslator(
  lang: Lang,
  moduleI18n: ModuleI18nMap | undefined,
  fallbackT: TFn,
): TFn {
  return (key, vars) => translateModuleText(key, lang, moduleI18n, fallbackT, vars)
}

/**
 * Flattens a module's translation map for the active language (falling back
 * per key to `en`), suitable for passing to ESM or sandboxed iframe bundles.
 */
export function localeMessagesFor(
  lang: Lang,
  moduleI18n: ModuleI18nMap | undefined,
): Record<string, string> {
  if (!moduleI18n) return {}
  return {
    ...(moduleI18n.en ?? {}),
    ...(moduleI18n[lang] ?? {}),
  }
}
