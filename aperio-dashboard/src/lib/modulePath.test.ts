import { describe, expect, it } from 'vitest'
import { modulePath } from './api'

// The server serves a module's root at `/modules/{id}` and nowhere else, while
// manifests spell that root `/`. Getting this wrong is a silent 404.
describe('modulePath', () => {
  it('adds no trailing slash for the root', () => {
    expect(modulePath('alerts', '/')).toBe('/modules/alerts')
    expect(modulePath('alerts', '')).toBe('/modules/alerts')
    expect(modulePath('inbox', '/?limit=5')).toBe('/modules/inbox?limit=5')
  })

  it('joins a path with or without its leading slash', () => {
    expect(modulePath('alerts', '/firing')).toBe('/modules/alerts/firing')
    expect(modulePath('alerts', 'firing')).toBe('/modules/alerts/firing')
    expect(modulePath('webhooks', '/a/b?c=1')).toBe('/modules/webhooks/a/b?c=1')
  })
})
