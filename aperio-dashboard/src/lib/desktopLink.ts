/**
 * The link that signs Aperio Desktop in to this server.
 *
 * The browser hands it to the app on this computer and nobody else gets to see
 * it, which is why a token may be in it. The app asks before it signs in. Its
 * end is `sign_in_link` in aperio-desktop/src-tauri/src/link.rs.
 */
export function desktopLink(server: string, token: string): string {
  return `aperio://connect?${new URLSearchParams({ server, token })}`
}
