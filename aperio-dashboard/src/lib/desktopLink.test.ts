import { expect, test } from 'vitest'
import { desktopLink } from './desktopLink'

// The same link is read back by a test of the app.
test('the link has the server and the token in it', () => {
  expect(desktopLink('https://aperio.example.com:8443', 'apr_a+b&c=d')).toBe(
    'aperio://connect?server=https%3A%2F%2Faperio.example.com%3A8443&token=apr_a%2Bb%26c%3Dd',
  )
})
