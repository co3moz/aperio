import { describe, expect, it } from 'vitest'
import type { TFn } from '@/i18n'
import { createModuleTranslator, localeMessagesFor, translateModuleText } from './moduleI18n'

const mockHostT: TFn = (key, vars) => {
  const hostDict: Record<string, string> = {
    Delete: 'Sil',
    Refresh: 'Yenile',
  }
  const tpl = hostDict[key] ?? key
  if (!vars) return tpl
  return tpl.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m))
}

describe('moduleI18n', () => {
  const dict = {
    en: {
      'menu.title': 'Hello Module',
      'stats.seen': 'Seen {count} requests',
    },
    tr: {
      'menu.title': 'Merhaba Modülü',
      'stats.seen': '{count} istek görüldü',
      'Hello Module': 'Merhaba Modülü',
    },
  }

  it('prefers the active locale entry from module i18n with interpolation', () => {
    expect(translateModuleText('stats.seen', 'tr', dict, mockHostT, { count: 42 })).toBe(
      '42 istek görüldü',
    )
    expect(translateModuleText('Hello Module', 'tr', dict, mockHostT)).toBe('Merhaba Modülü')
  })

  it('falls back to module English dictionary for symbolic keys when active locale is missing', () => {
    expect(translateModuleText('menu.title', 'de', dict, mockHostT)).toBe('Hello Module')
  })

  it('falls back to dashboard global translator when module does not define the key', () => {
    const translate = createModuleTranslator('tr', dict, mockHostT)
    expect(translate('Delete')).toBe('Sil')
    expect(translate('Unknown Label')).toBe('Unknown Label')
  })

  it('merges English and active locale messages for iframe and ESM bundles', () => {
    expect(localeMessagesFor('tr', dict)).toEqual({
      'menu.title': 'Merhaba Modülü',
      'stats.seen': '{count} istek görüldü',
      'Hello Module': 'Merhaba Modülü',
    })
    expect(localeMessagesFor('de', dict)).toEqual({
      'menu.title': 'Hello Module',
      'stats.seen': 'Seen {count} requests',
    })
    expect(localeMessagesFor('tr', undefined)).toEqual({})
  })
})
