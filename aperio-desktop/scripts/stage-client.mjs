// Builds aperio-client and puts it where Tauri picks up the programs an app is
// bundled with. Tauri wants the target in the name and drops it again when it
// bundles, so the installed file is plain `aperio-client`.
//
// The client is always the one of this checkout. A server and a client pair
// only on the same minor release, and the app says which one it brings.

import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync } from 'node:fs'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '../..')
const run = (command, args) =>
  execFileSync(command, args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] })

const target = /^host: (.+)$/m.exec(run('rustc', ['-vV']))[1].trim()
const extension = target.includes('windows') ? '.exe' : ''
run('cargo', ['build', '--release', '--locked', '-p', 'aperio-client'])
const { target_directory } = JSON.parse(run('cargo', ['metadata', '--format-version', '1', '--no-deps']))

const binaries = join(root, 'aperio-desktop/src-tauri/binaries')
mkdirSync(binaries, { recursive: true })
const to = join(binaries, `aperio-client-${target}${extension}`)
copyFileSync(join(target_directory, 'release', `aperio-client${extension}`), to)
console.log(`staged ${to}`)
