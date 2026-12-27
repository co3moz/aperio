// What the window can ask of the app, and what it gets back. The other side
// is src-tauri/src/commands.rs.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { createContext, useContext } from 'react'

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
  /** A port of the server that leads here, for people without Aperio. */
  public?: Public | null
  settings?: Doc
  on: boolean
}

export interface Public {
  /** null until the server has chosen one. */
  port: number | null
  /** What people connect to when it is not the server's own name. */
  host: string | null
}

export type PublicPort =
  | { state: 'opening' }
  | { state: 'open'; host: string; port: number }
  | { state: 'refused'; reason: string; message: string }

export interface OfferView extends Offer {
  status: Status | null
  asleep: boolean
  /** For one that is on and is to have one. */
  port: PublicPort | null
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

/** A server this computer is signed in to, and what goes over it. */
export interface Account {
  id: string
  url: string
  proxy: string | null
  services: ServiceView[]
  offers: OfferView[]
  connections: ConnectionView[]
}

export interface View {
  accounts: Account[]
  notifications: boolean
  /** The one somebody chose, or null for the system's. */
  language: string | null
}

/** A request a visitor made. */
export interface Request {
  id: number
  service: string
  /** Milliseconds since 1970. */
  at: number
  /** `WS` for a WebSocket. */
  method: string
  path: string
  visitor: string | null
  /** null while there is no answer, and for good when the visitor left. */
  status: number | null
  /** Milliseconds until the answer began. */
  took: number | null
}

/** A link of the dashboard that asks to sign this computer in. */
export interface Link {
  url: string
  /** Whether it is signed in there already. */
  known: boolean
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
  /** Whether the Microsoft Store keeps it up to date. */
  from_store: boolean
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
  /** An empty token keeps the one there is. Resolves to the account's id. */
  connect: (url: string, token: string, proxy: string) =>
    invoke<string>('connect', { url, token, proxy }),
  leave: (account: string) => invoke<void>('leave', { account }),
  link: () => invoke<Link | null>('link'),
  answerLink: (accept: boolean) => invoke<string | null>('answer_link', { accept }),
  localPrograms: () => invoke<LocalProgram[]>('local_programs'),
  localServers: () => invoke<LocalServer[]>('local_servers'),
  pickFolder: () => invoke<string | null>('pick_folder'),
  pickFile: () => invoke<boolean>('pick_file'),
  settingsToYaml: (settings: Doc) => invoke<string>('settings_to_yaml', { settings }),
  settingsFromYaml: (text: string) => invoke<Doc>('settings_from_yaml', { text }),
  openDownload: (version: string) => invoke<void>('open_download', { version }),
  notify: (title: string, body: string) => invoke<void>('notify', { title, body }),
  /** A timer that is on time in a window nobody sees, which the browser's own
   *  are not. */
  wait: (milliseconds: number) => invoke<void>('wait', { milliseconds }),
  log: () => invoke<string>('log'),
  showLog: () => invoke<void>('show_log'),
  about: () => invoke<About>('about'),
  setAutostart: (on: boolean) => invoke<void>('set_autostart', { on }),
  setNotifications: (on: boolean) => invoke<void>('set_notifications', { on }),
  setLanguage: (language: string | null) => invoke<void>('set_language', { language }),
  nameTray: (open: string, quit: string) => invoke<void>('name_tray', { open, quit }),
  onChange: (tell: () => void) => listen('changed', tell),
  onLink: (tell: () => void) => listen('link', tell),
}

/** What is asked of one server. */
export const accountApi = (account: string) => ({
  serverRelease: () => invoke<string | null>('server_release', { account }),
  saveService: (service: Service) => invoke<string>('save_service', { account, service }),
  saveOffer: (offer: Offer) => invoke<string>('save_offer', { account, offer }),
  saveConnection: (connection: Connection) =>
    invoke<void>('save_connection', { account, connection }),
  remove: (kind: Kind, id: string) => invoke<void>('remove', { account, kind, id }),
  switch: (kind: Kind, id: string, on: boolean) =>
    invoke<void>('switch', { account, kind, id, on }),
  sharedByOthers: () => invoke<Tunnel[]>('shared_by_others', { account }),
  requests: () => invoke<Request[] | null>('requests', { account }),
  importPicked: () => invoke<Import | null>('import_picked', { account }),
  openService: (id: string) => invoke<void>('open_service', { account, id }),
})

/** What a card is of. */
export type Kind = 'service' | 'offer' | 'connection'

export type AccountApi = ReturnType<typeof accountApi>

/** The server whose things are on screen. */
export const CurrentAccount = createContext<AccountApi>(accountApi(''))
export const useAccount = () => useContext(CurrentAccount)

/** A server's address as people say it. */
export const hostOf = (url: string) => url.replace(/^https?:\/\//, '')
