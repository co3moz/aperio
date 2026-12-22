import { describe, expect, it } from 'vitest'
import { mustLeavePage } from './pageAccess'

// The session and the module list arrive from two requests, in either order.
// What is pinned here is what the page does in between.
describe('mustLeavePage', () => {
  const running = (id: string) => id === 'maintenance'
  const nothing = () => false

  it('stays on a module page until the module list has arrived', () => {
    expect(mustLeavePage({ module: 'maintenance' }, false, nothing)).toBe(false)
    expect(mustLeavePage({ module: 'maintenance' }, true, running)).toBe(false)
  })

  it('leaves a module page once the module is known not to run', () => {
    expect(mustLeavePage({ module: 'inbox' }, true, running)).toBe(true)
  })

  it('leaves a page the role may not see without waiting for the modules', () => {
    expect(mustLeavePage(undefined, false, nothing)).toBe(true)
  })

  it('never leaves a page that belongs to no module', () => {
    expect(mustLeavePage({}, false, nothing)).toBe(false)
    expect(mustLeavePage({}, true, nothing)).toBe(false)
  })
})
