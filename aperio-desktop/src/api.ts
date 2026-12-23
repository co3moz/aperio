// What the window can ask of the app, and what it gets back. The other side
// is src-tauri/src/commands.rs.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export type Source =
  | { kind: 'port'; port: number }
  | { kind: 'folder'; path: string }
  /** Something the client reaches that is no program here. */
  | { kind: 'address'; url: string }

export type Visitors =
  | { who: 'members' }
  | { who: 'password'; user: string; password: string }
  | { who: 'everyone' }
  /** Imported, and more than the window has words for. */
  | { who: 'custom'; access: unknown }

/** Settings as a configuration writes them, by key. */
export type Doc = Record<string, unknown>

export interface Service {
  id: string
  title: string
  source: Source
  /** Several have a comma and a space between them. */
  hostname: string | null
  visitors: Visitors
  /** The other keys of its entry: `cache`, `limits` and so on. Left out by the
   *  app when there are none. */
  settings?: Doc
  on: boolean
}

export type Status =
  | { state: 'connecting' }
  | { state: 'up' }
  | { state: 'problem'; reason: string; message: string }

export interface ServiceView extends Service {
  status: Status | null
  notice: string | null
  /** Shared, and nothing is running behind it. */
  asleep: boolean
}

export type Protocol = 'tcp' | 'udp' | 'tcp/udp'

/** A connection other computers may use. */
export interface Offer {
  id: string
  title: string
  /** `host:port`. */
  target: string
  protocol: Protocol
  encrypted: boolean
  secret: string | null
  settings?: Doc
  on: boolean
}

export interface OfferView extends Offer {
  status: Status | null
  asleep: boolean
}

/** Something another computer shares, used on this one. */
export interface Connection {
  /** What it is called on the server, with the organization. */
  tunnel: string
  title: string
  port: number | null
  encrypted: boolean
  secret: string | null
  settings?: Doc
  on: boolean
}

export interface ConnectionView extends Connection {
  status: Status | null
}

export interface View {
  server: string | null
  services: ServiceView[]
  offers: OfferView[]
  connections: ConnectionView[]
}

/** Something on the server that this token may use. */
export interface Tunnel {
  name: string
  custom_name: string | null
  client_name: string | null
  protocol: string
  encrypt: boolean
  available: boolean
}

export interface LocalProgram {
  port: number
  name: string
  /** The title of its front page. */
  title: string | null
}

/** Something another program can connect to. */
export interface LocalServer {
  /** What is at this port by custom. */
  known: string | null
  port: number
  protocol: Protocol
  name: string
}

export interface Import {
  added: number
  left_out: string[]
}

export interface About {
  version: string
  autostart: boolean
}

export interface Refusal {
  reason: string
  message: string
}

/** A command that failed rejects with a Refusal, or with a string when Tauri
 *  itself could not run it. */
export function refusalOf(error: unknown): Refusal {
  if (typeof error === 'object' && error !== null && 'reason' in error) return error as Refusal
  return { reason: String(error), message: '' }
}

export const api = {
  view: () => invoke<View>('view'),
  connect: (url: string, token: string) => invoke<void>('connect', { url, token }),
  disconnect: () => invoke<void>('disconnect'),
  serverRelease: () => invoke<string | null>('server_release'),
  saveService: (service: Service) => invoke<string>('save_service', { service }),
  removeService: (id: string) => invoke<void>('remove_service', { id }),
  switchService: (id: string, on: boolean) => invoke<void>('switch_service', { id, on }),
  saveOffer: (offer: Offer) => invoke<string>('save_offer', { offer }),
  removeOffer: (id: string) => invoke<void>('remove_offer', { id }),
  switchOffer: (id: string, on: boolean) => invoke<void>('switch_offer', { id, on }),
  sharedByOthers: () => invoke<Tunnel[]>('shared_by_others'),
  saveConnection: (connection: Connection) => invoke<void>('save_connection', { connection }),
  removeConnection: (tunnel: string) => invoke<void>('remove_connection', { tunnel }),
  switchConnection: (tunnel: string, on: boolean) =>
    invoke<void>('switch_connection', { tunnel, on }),
  localPrograms: () => invoke<LocalProgram[]>('local_programs'),
  localServers: () => invoke<LocalServer[]>('local_servers'),
  pickFolder: () => invoke<string | null>('pick_folder'),
  pickImport: () => invoke<Import | null>('pick_import'),
  settingsToYaml: (settings: Doc) => invoke<string>('settings_to_yaml', { settings }),
  settingsFromYaml: (text: string) => invoke<Doc>('settings_from_yaml', { text }),
  openService: (id: string) => invoke<void>('open_service', { id }),
  openDownload: (version: string) => invoke<void>('open_download', { version }),
  log: () => invoke<string>('log'),
  showLog: () => invoke<void>('show_log'),
  about: () => invoke<About>('about'),
  setAutostart: (on: boolean) => invoke<void>('set_autostart', { on }),
  nameTray: (open: string, quit: string) => invoke<void>('name_tray', { open, quit }),
  onChange: (tell: () => void) => listen('changed', tell),
}
