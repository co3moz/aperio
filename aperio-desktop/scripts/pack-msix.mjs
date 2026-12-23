// Packs a built app for the Microsoft Store: `npm run build` first, then this.
//
// The package is not signed. The Store does that with what it accepts, and
// nobody can install it before; scripts/try-store.ps1 signs a copy with a
// certificate of its own to try it.
//
// Needs the Windows SDK, for makeappx and makepri.

import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const app = resolve(import.meta.dirname, '..')
const tauri = join(app, 'src-tauri')
const run = (command, args, options = {}) =>
  execFileSync(command, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], ...options })

/** The newest of the SDKs that are installed. */
function sdk(tool) {
  const kits = 'C:/Program Files (x86)/Windows Kits/10/bin'
  const found = readdirSync(kits)
    .filter((v) => /^10\./.test(v) && existsSync(join(kits, v, 'x64', tool)))
    .sort((a, b) => a.localeCompare(b, 'en', { numeric: true }))
  if (!found.length) throw new Error(`no Windows SDK with ${tool}`)
  return join(kits, found.at(-1), 'x64', tool)
}

const { target_directory, packages } = JSON.parse(
  run('cargo', ['metadata', '--format-version', '1', '--no-deps'], { cwd: tauri }),
)
const version = packages.find((p) => p.name === 'aperio-desktop').version
// The Store takes no version that starts with a 0, and keeps the fourth number
// for itself. One more in front keeps the order, also past 1.0.0.
const [major, minor, patch] = version.split('-')[0].split('.').map(Number)
const packageVersion = `${major + 1}.${minor}.${patch}.0`

const built = join(target_directory, 'release')
const work = join(built, 'msix')
const stage = join(work, 'package')
const assets = join(stage, 'Assets')
rmSync(work, { recursive: true, force: true })
mkdirSync(assets, { recursive: true })

for (const program of ['aperio-desktop.exe', 'aperio-client.exe']) {
  copyFileSync(join(built, program), join(stage, program))
}
copyFileSync(join(app, '../LICENSE'), join(stage, 'LICENSE.txt'))
const manifest = readFileSync(join(tauri, 'store/AppxManifest.xml'), 'utf8')
writeFileSync(join(stage, 'AppxManifest.xml'), manifest.replace('{version}', packageVersion))

// The icon at every size Windows has a place for. Without the ones for a
// target size it puts the icon small on a coloured plate in the taskbar.
const sizes = { StoreLogo: [50, 100], Square150x150Logo: [150, 300], Square44x44Logo: [44, 88] }
const targets = [16, 24, 32, 48, 256]
const icons = join(work, 'icons')
run(process.execPath, [join(app, 'scripts/icon.mjs')])
run(process.execPath, [
  join(app, 'node_modules/@tauri-apps/cli/tauri.js'),
  'icon',
  join(app, 'app-icon.svg'),
  '--output',
  icons,
  ...[...new Set([...Object.values(sizes).flat(), ...targets])].flatMap((s) => ['--png', String(s)]),
])
const icon = (size, name) => copyFileSync(join(icons, `${size}x${size}.png`), join(assets, name))
for (const [name, [once, twice]] of Object.entries(sizes)) {
  icon(once, `${name}.scale-100.png`)
  icon(twice, `${name}.scale-200.png`)
}
for (const size of targets) {
  for (const form of ['', '_altform-unplated', '_altform-lightunplated']) {
    icon(size, `Square44x44Logo.targetsize-${size}${form}.png`)
  }
}

const config = join(work, 'priconfig.xml')
const makepri = sdk('makepri.exe')
run(makepri, ['createconfig', '/cf', config, '/dq', 'en-US', '/o'])
// It would put the large icons in a file for a package of their own, and there
// is only this one.
writeFileSync(config, readFileSync(config, 'utf8').replace(/<packaging>[^]*?<\/packaging>/, ''))
run(makepri, ['new', '/pr', stage, '/cf', config, '/mn', join(stage, 'AppxManifest.xml'), '/of', join(stage, 'resources.pri'), '/o'])

const bundle = join(built, 'bundle/msix')
mkdirSync(bundle, { recursive: true })
const file = join(bundle, `Aperio_${version}_x64.msix`)
run(sdk('makeappx.exe'), ['pack', '/d', stage, '/p', file, '/o'])
console.log(`packed ${file}, which is ${packageVersion} in the Store`)
