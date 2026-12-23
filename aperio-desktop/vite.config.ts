import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // Where tauri.conf.json looks for the page. The logo is the dashboard's.
  server: { port: 1420, strictPort: true, fs: { allow: ['.', '../aperio-dashboard/src/lib'] } },
  // The webview is the system's: Edge's on Windows, Safari's on a Mac.
  build: { target: ['chrome111', 'safari16.4'], assetsInlineLimit: 0 },
})
