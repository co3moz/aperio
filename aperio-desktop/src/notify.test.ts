// What is worth telling somebody who is not looking.

import { expect, test } from 'vitest'
import type { Account, ServiceView, Status, View } from './api.ts'
import { news, type Memory } from './notify.ts'

const UP: Status = { state: 'up' }
const DOWN: Status = { state: 'connecting' }

const service = (id: string, status: Status | null, asleep = false) =>
  ({ id, title: id, on: true, status, asleep }) as ServiceView

const view = (services: ServiceView[], more: Partial<Account> = {}): View => ({
  notifications: true,
  language: null,
  accounts: [
    { id: 'home', url: 'https://a.example.com', proxy: null, services, offers: [], connections: [], ...more },
  ],
})

/** Goes through views at their times, and returns what was said when. */
function play(...steps: [number, View][]) {
  let memory: Memory = {}
  return steps.flatMap(([at, view]) => {
    const now = news(memory, view, at * 1000)
    memory = now.memory
    return now.said.map((n) => `${at} ${n.title} ${n.what}`)
  })
}

test('a program that stops is told once, and that it is back', () => {
  const asleep = view([service('shop', UP, true)])
  const fine = view([service('shop', UP)])
  expect(play([0, fine], [1, asleep], [15, asleep], [21, asleep], [60, asleep], [61, fine], [62, fine])).toEqual([
    '21 shop asleep',
    '61 shop back',
  ])
})

test('there is a next look only while something is about to be told', () => {
  const at = (seconds: number, status: Status, memory: Memory) =>
    news(memory, view([service('shop', status)]), seconds * 1000)
  const fine = at(1, UP, {})
  expect(fine.wait).toBeNull()
  const lost = at(10, DOWN, fine.memory)
  expect(lost.wait).toBe(20_000)
  const later = at(25, DOWN, lost.memory)
  expect(later.wait).toBe(5_000)
  const told = at(30, DOWN, later.memory)
  expect(told.said).toEqual([{ title: 'shop', what: 'lost' }])
  expect(told.wait).toBeNull()
  // What never worked is not waited for either.
  expect(at(10, DOWN, {}).wait).toBeNull()
})

test('what passes by itself is not mentioned', () => {
  expect(play([0, view([service('shop', UP)])], [1, view([service('shop', DOWN)])], [9, view([service('shop', UP)])], [60, view([service('shop', UP)])])).toEqual([])
})

test('what never worked did not stop working', () => {
  const never = view([service('shop', DOWN)])
  expect(play([0, never], [30, never], [90, never])).toEqual([])
  const unknown = view([service('shop', null)])
  expect(play([0, unknown], [1, never], [90, never])).toEqual([])
})

test('a server that goes is one thing, not one for each', () => {
  const both = (status: Status) => view([service('shop', status), service('blog', status)])
  expect(play([0, both(UP)], [1, both(DOWN)], [22, both(DOWN)], [50, both(DOWN)])).toEqual([
    '22 a.example.com lost',
  ])
})

test('a connection whose other computer is gone says so', () => {
  const used = (status: Status) =>
    view([], {
      connections: [
        { tunnel: 'pg', title: 'Database', on: true, status, port: 1, encrypted: false, secret: null },
      ],
    })
  const gone = used({ state: 'problem', reason: 'offline', message: '' })
  expect(play([0, used(UP)], [1, gone], [25, gone])).toEqual(['25 Database offline'])
})

test('something that is switched off is nobody’s problem', () => {
  const off = { ...service('shop', null), on: false }
  expect(play([0, view([service('shop', UP)])], [1, view([off])], [60, view([off])])).toEqual([])
})
