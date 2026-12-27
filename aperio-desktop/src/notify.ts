// What the system is told to say while nobody is looking at the window: that
// something stopped working, once, and that it works again if that was said.

import type { Account, View } from './api.ts'
import { hostOf } from './api.ts'

/** Something that was fine, or was not, and since when. */
interface Known {
  fine: boolean
  /** When it stopped being fine. */
  since: number
  told: boolean
}

export type Memory = Record<string, Known>

export interface News {
  title: string
  /** One of the sentences below. */
  what: 'asleep' | 'lost' | 'offline' | 'back'
}

/** What passes by itself is no news: a server that restarts, a laptop that
 *  changes its network, a program that is started again. */
const PATIENCE = 20_000

interface Thing {
  key: string
  title: string
  /** null when nothing is known about it yet. */
  what: 'asleep' | 'lost' | 'offline' | 'fine' | null
}

function things(account: Account): Thing[] {
  const found: Thing[] = []
  const put = (kind: string, id: string, title: string, what: Thing['what']) =>
    found.push({ key: `${account.id}/${kind}/${id}`, title, what })
  for (const s of [...account.services, ...account.offers]) {
    if (!s.on || !s.status) continue
    const up = s.status.state === 'up'
    put('shared', s.id, s.title, up ? (s.asleep ? 'asleep' : 'fine') : 'lost')
  }
  for (const c of account.connections) {
    if (!c.on || !c.status) continue
    const { status } = c
    const gone = status.state === 'problem' && ['missing', 'offline'].includes(status.reason)
    put('used', c.tunnel, c.title, status.state === 'up' ? 'fine' : gone ? 'offline' : 'lost')
  }
  // Everything over one server goes when the server does, and that is one
  // thing to say rather than one for each.
  const all = found.length > 1 && found.every((one) => one.what === 'lost')
  if (all) return [{ key: account.id, title: hostOf(account.url), what: 'lost' }]
  return found
}

/** What to say now, what to remember for the next time, and in how many
 *  milliseconds that has to be: null when there is nothing to come back for
 *  before the view changes. */
export function news(
  memory: Memory,
  view: View,
  now: number,
): { said: News[]; memory: Memory; wait: number | null } {
  const next: Memory = {}
  const said: News[] = []
  let wait: number | null = null
  for (const { key, title, what } of view.accounts.flatMap(things)) {
    const known = memory[key]
    if (what === 'fine' || what === null) {
      if (known?.told) said.push({ title, what: 'back' })
      next[key] = { fine: true, since: 0, told: false }
      continue
    }
    // Only what worked can stop working. For a whole server that is whether
    // anything over it did.
    const worked = known?.fine ?? Object.keys(memory).some((k) => k.startsWith(`${key}/`))
    const since = known && !known.fine ? known.since : now
    let told = known?.told ?? false
    const waited = known !== undefined && !known.fine && now - since >= PATIENCE
    if (waited && !told && known.since > 0) {
      said.push({ title, what })
      told = true
    }
    // One that never worked is remembered as such, by having no time.
    const stopped = worked || (known?.since ?? 0) > 0
    next[key] = { fine: false, since: stopped ? since : 0, told }
    if (stopped && !told) wait = Math.min(wait ?? PATIENCE, since + PATIENCE - now)
  }
  return { said, memory: next, wait }
}
