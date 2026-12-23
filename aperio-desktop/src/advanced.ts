// What the forms for a service's other settings do to them. The settings are
// kept as a configuration writes them, so whatever a form has no field for
// passes through it untouched.

import { client } from '../../aperio-dashboard/src/lib/__schemas.json'
import {
  fieldsOf,
  getAt,
  setAt,
  type Field,
  type JsonSchema,
} from '../../aperio-dashboard/src/lib/configSchema.ts'
import type { Doc } from './api.ts'

export { getAt, setAt, type Field }

/** The value at `path` when it is a block of settings, else an empty one. */
export function blockAt(doc: Doc, path: string): Doc {
  const block = getAt(doc, path)
  return typeof block === 'object' && block !== null && !Array.isArray(block) ? (block as Doc) : {}
}

/** Something typed into a field for a number, a size or a time. `100` is a
 *  number to a configuration and `10MB` is a text. */
export function typed(text: string): string | number | undefined {
  const plain = text.trim()
  if (!plain) return undefined
  return /^\d+$/.test(plain) ? Number(plain) : plain
}

/** One rule of `cache.rules`, by the paths it is for. */
export interface Rule {
  path: string
  rule: Doc
}

export function rulesOf(settings: Doc): Rule[] {
  return Object.entries(blockAt(settings, 'cache.rules')).map(([path, rule]) => ({
    path,
    rule: blockAt({ rule }, 'rule'),
  }))
}

/** A rule without a path is one that is still being written. */
export function withRules(settings: Doc, rules: Rule[]): Doc {
  const written = rules.filter((r) => r.path.trim())
  const block = Object.fromEntries(written.map((r) => [r.path.trim(), r.rule]))
  return setAt(settings, 'cache.rules', written.length ? block : undefined)
}

/** Keys of a rule the form has fields for. */
const RULE_FIELDS = ['enabled', 'storage', 'offline', 'query', 'ignore_cookies', 'ttl']

/** What else a rule says, which the form names so that nobody thinks it lost. */
export function restOfRule(rule: Doc): string[] {
  const rest = Object.keys(rule).filter((k) => !RULE_FIELDS.includes(k))
  if (typeof rule.query === 'object') rest.push('query')
  const ttl = Object.keys(blockAt(rule, 'ttl')).filter((k) => k !== 'default' && k !== 'mode')
  return [...rest, ...ttl.map((k) => `ttl.${k}`)]
}

/** How long to keep an answer whose program does not say. By itself a server
 *  keeps only those that do, so the mode has to change with it. */
export function withLifetime(rule: Doc, lifetime: string): Doc {
  const time = typed(lifetime)
  const mode = getAt(rule, 'ttl.mode')
  if (time === undefined) {
    const without = setAt(rule, 'ttl.default', undefined)
    return mode === 'default' ? setAt(without, 'ttl.mode', undefined) : without
  }
  return setAt(setAt(rule, 'ttl.mode', mode ?? 'default'), 'ttl.default', time)
}

/** One change to a header, on the way in or on the way out. */
export interface HeaderEdit {
  side: 'request' | 'response'
  what: 'add' | 'remove'
  name: string
  value: string
}

export function headersOf(settings: Doc): HeaderEdit[] {
  const edits: HeaderEdit[] = []
  for (const side of ['request', 'response'] as const) {
    for (const [name, value] of Object.entries(blockAt(settings, `headers.${side}.add`))) {
      edits.push({ side, what: 'add', name, value: String(value) })
    }
    const removed = getAt(settings, `headers.${side}.remove`)
    for (const name of Array.isArray(removed) ? removed : []) {
      edits.push({ side, what: 'remove', name: String(name), value: '' })
    }
  }
  return edits
}

export function withHeaders(settings: Doc, edits: HeaderEdit[]): Doc {
  let next = setAt(settings, 'headers', undefined)
  for (const side of ['request', 'response'] as const) {
    const here = edits.filter((e) => e.side === side && e.name.trim())
    const add = here.filter((e) => e.what === 'add').map((e) => [e.name.trim(), e.value])
    const remove = here.filter((e) => e.what === 'remove').map((e) => e.name.trim())
    if (add.length) next = setAt(next, `headers.${side}.add`, Object.fromEntries(add))
    if (remove.length) next = setAt(next, `headers.${side}.remove`, remove)
  }
  return next
}

/** Keys of a `services:` entry that have a place in the window already. */
export const PLACED = [
  'target',
  'serve',
  'serve_spa',
  'serve_404',
  'tcp_target',
  'hostname',
  'custom_name',
  'access',
  'cache',
  'limits',
  'headers',
  'timeout',
]

/** Everything else a service can say, from the schema the client is built
 *  with, so that a setting added there is here as well. */
export const OTHERS: Field[] = (() => {
  const root = client as unknown as JsonSchema
  const entry = root.$defs?.ServiceEntry
  if (!entry) return []
  return fieldsOf(entry, root).filter((f) => !PLACED.includes(f.key) && !f.deprecated)
})()

/** The groups of settings a service has, for one line on its card. */
export function groupsOf(settings: Doc): string[] {
  const named: Record<string, string> = {
    cache: 'Cache',
    limits: 'Limits',
    timeout: 'Limits',
    headers: 'Headers',
    serve_spa: 'SPA',
    serve_404: '404',
  }
  return [...new Set(Object.keys(settings).map((key) => named[key] ?? key))]
}
