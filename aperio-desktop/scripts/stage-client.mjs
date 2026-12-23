// Builds aperio-client and puts it where Tauri picks up the programs an app is
// bundled with. Tauri wants the target in the name and drops it again when it
// bundles, so the installed file is plain `aperio-client`.
//
// The client is always the one of this checkout. A server and a client pair
// only on the same minor release, and the app says which one it brings.
//
//   node scripts/stage-client.mjs                          # for this computer
//   node scripts/stage-client.mjs universal-apple-darwin   # for every Mac

import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync } from 'node:fs'
import { join, resolve } from 'node:path'

const UNIVERSAL = 'universal-apple-darwin'

const root = resolve(import.meta.dirname, '../..')
const run = (command, args) =>
  execFileSync(command, args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] })

const { target_directory } = JSON.parse(run('cargo', ['metadata', '--format-version', '1', '--no-deps']))
const binaries = join(root, 'aperio-desktop/src-tauri/binaries')
mkdirSync(binaries, { recursive: true })
const staged = (target) =>
  join(binaries, `aperio-client-${target}${target.includes('windows') ? '.exe' : ''}`)

/** Builds one and answers where it was put. */
function stage(target, ...choice) {
  run('cargo', ['build', '--release', '--locked', '-p', 'aperio-client', ...choice])
  const built = join(target_directory, choice.length ? target : '', 'release')
  copyFileSync(join(built, `aperio-client${target.includes('windows') ? '.exe' : ''}`), staged(target))
  console.log(`staged ${staged(target)}`)
  return staged(target)
}

if (process.argv[2] === UNIVERSAL) {
  // Tauri builds the app once for each kind of Mac and wants the client of
  // that kind beside it, and then the two in one file for the bundle.
  const both = ['aarch64-apple-darwin', 'x86_64-apple-darwin'].map((t) => stage(t, '--target', t))
  run('lipo', ['-create', '-output', staged(UNIVERSAL), ...both])
  console.log(`staged ${staged(UNIVERSAL)}`)
} else {
  stage(/^host: (.+)$/m.exec(run('rustc', ['-vV']))[1].trim())
}
