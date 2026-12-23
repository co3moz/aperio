// Uses the page of an app that scripts/try-store.ps1 has installed, through the
// browser that shows it.
//
//   node scripts/try-store.mjs <debugging port> <what> <folder for the pictures>

import { createRequire } from 'node:module'
import { join, resolve } from 'node:path'

const dashboard = resolve(import.meta.dirname, '../../aperio-dashboard/package.json')
const { chromium } = createRequire(dashboard)('@playwright/test')
const [port, what, pictures] = process.argv.slice(2)

async function connect() {
  for (let left = 60; ; left--) {
    try {
      return await chromium.connectOverCDP(`http://127.0.0.1:${port}`)
    } catch (e) {
      if (!left) throw e
      await new Promise((r) => setTimeout(r, 500))
    }
  }
}

const browser = await connect()
const page = browser.contexts()[0].pages()[0]
page.setDefaultTimeout(20_000)
const invoke = (command, args) =>
  page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [command, args])
const say = (ok, text) => {
  console.log(`${ok ? 'ok' : 'FAILED'}: ${text}`)
  if (!ok) process.exit(1)
}

const steps = {
  async about() {
    await page.locator('.home').waitFor()
    const about = await invoke('about')
    say(about.from_store, `it knows that it is the Store's: ${JSON.stringify(about)}`)
    say(!about.autostart, 'it does not start with the computer before anybody asks')
    await page.screenshot({ path: join(pictures, 'page-home.png') })
  },
  async link() {
    await page.locator('.sheet').waitFor()
    say(true, `the link asks: ${(await page.locator('.sheet p').first().innerText()).trim()}`)
    await page.locator('.sheet button').first().click()
    await page.locator('.sheet').waitFor({ state: 'detached' })
  },
  async autostart() {
    await page.locator('.bar .quiet').click()
    const toggle = page.locator('.editor .switch').first()
    await toggle.waitFor()
    await toggle.click()
    await page.waitForFunction(
      () => document.querySelector('.editor .switch')?.getAttribute('aria-checked') === 'true',
    )
    say((await invoke('about')).autostart, 'the switch for it stays on')
    await page.screenshot({ path: join(pictures, 'page-preferences.png') })
  },
  async notify() {
    say(!(await page.evaluate(() => document.hasFocus())), 'nobody is looking at the window')
    await invoke('notify', { title: 'My folder', body: 'It works again.' })
    say(true, 'a notification is asked for')
  },
}
await steps[what]()
process.exit(0)
