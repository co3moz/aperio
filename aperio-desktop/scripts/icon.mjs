// Writes app-icon.svg from the dashboard's logo, for `npx tauri icon`.

import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { LOGO_PATHS } from '../../aperio-dashboard/src/lib/logo.ts'

const paths = LOGO_PATHS.map((d) => `<path d="${d}"/>`).join('')
const svg =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">' +
  '<rect width="1024" height="1024" rx="228" fill="#141414"/>' +
  `<g fill="#9ae600" transform="translate(152 152) scale(0.9)">${paths}</g></svg>`
writeFileSync(join(import.meta.dirname, '../app-icon.svg'), svg)
