// What the window can ask of the app, and what it gets back. The other side
// is src-tauri/src/lib.rs.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export type Source = { kind: 'port'; port: number } | { kind: 'folder'; path: string }

export type Visitors =
  | { who: 'members' }
  | { who: 'password'; user: string; password: string }
  | { who: 'everyone' }

export interface Service {
  id: string
  title: string
  source: Source
  hostname: string | null
  visitors: Visitors
  on: boolean
}

export type Status =
  | { state: 'connecting' }
  | { state: 'up' }
  | { state: 'problem'; reason: string; message: string }

export interface ServiceView extends Service {
  status: Status | null
  notice: string | null
}

/** Something another computer shares, used on this one. */
export interface Connection {
  /** What it is called on the server, with the organization. */
  tunnel: string
  title: string
  port: number | null
  encrypted: boolean
  secret: string | null
  on: boolean
}

export interface ConnectionView extends Connection {
  status: Status | null
}

export interface View {
  server: string | null
  services: ServiceView[]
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
  saveService: (service: Service) => invoke<string>('save_service', { service }),
  removeService: (id: string) => invoke<void>('remove_service', { id }),
  switchService: (id: string, on: boolean) => invoke<void>('switch_service', { id, on }),
  sharedByOthers: () => invoke<Tunnel[]>('shared_by_others'),
  saveConnection: (connection: Connection) => invoke<void>('save_connection', { connection }),
  removeConnection: (tunnel: string) => invoke<void>('remove_connection', { tunnel }),
  switchConnection: (tunnel: string, on: boolean) =>
    invoke<void>('switch_connection', { tunnel, on }),
  localPrograms: () => invoke<LocalProgram[]>('local_programs'),
  pickFolder: () => invoke<string | null>('pick_folder'),
  openService: (id: string) => invoke<void>('open_service', { id }),
  nameTray: (open: string, quit: string) => invoke<void>('name_tray', { open, quit }),
  onChange: (tell: () => void) => listen('changed', tell),
}
