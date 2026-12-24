// A sentence for every word the app or the client gives as a reason. Written
// for somebody who has never seen a status code: what is wrong, then what to
// do about it.
//
// The words come from Rust: `Reason` in aperio-client/src/events.rs, whose
// tests read this file, and `check` and `server_url` in
// src-tauri/src/settings.rs.

import type { Refusal } from './api.ts'

export const REASONS: Record<string, string> = {
  // From the client.
  token: 'The server does not accept this token. It may be mistyped, expired or revoked.',
  full: 'The server has no room for another connection right now.',
  release: 'This app and the server are from different releases. One of them has to be updated.',
  modules: 'The server is missing a feature this needs.',
  access: 'This token may not decide who gets in. Ask whoever runs the server for one that may.',
  answer: 'The server refused the connection.',
  unreachable: 'The server cannot be reached. Check its address and your internet connection.',
  missing: 'Nobody is sharing this right now, or your token may not use it.',
  offline: 'The computer sharing this is not connected right now.',
  port: 'Another program on this computer is using this port. Choose another one.',
  // From the server, about a public port.
  expose_forbidden: 'This token may not open public ports. Whoever runs the server can allow it.',
  expose_unknown: 'The server does not see this connection yet. Try again in a moment.',
  expose_encrypted: 'An encrypted connection cannot be open to everyone.',
  expose_no_ports: 'The server has no public ports set aside for you. Whoever runs it can do that.',
  expose_outside: 'This port is not one of those set aside for you. Leave it empty to get one that is.',
  expose_taken: 'Something else on the server is using this port. Choose another one.',
  expose_full: 'All of the public ports set aside for you are in use.',
  expose_port_needed: 'Enter the port that should be open on the server.',
  expose_failed: 'The server could not open the port.',
  expose_unsupported: 'This server is too old to open public ports. It has to be updated.',
  settings_unusable: 'These settings cannot be used.',
  // From the app.
  client_ended: 'Aperio stopped unexpectedly and is starting again.',
  client_broken: 'This app could not start a part of itself. Security software may be holding it back.',
  server_missing: 'Enter the address of your server.',
  server_unusable: 'That is not an address. It looks like aperio.example.com.',
  token_missing: 'Enter your token.',
  title_missing: 'Give it a name.',
  port_missing: 'Choose a program, or enter its port.',
  startup_off:
    'This was switched off in the settings of Windows. Switch it on there, under Apps, Startup.',
  folder_missing: 'That folder does not exist any more.',
  page_missing: 'There is no such page in this folder.',
  link_unusable: 'This link does not work. Make a new token on the dashboard and try again.',
  target_unusable: 'That is not an address. It looks like http://192.168.1.20:8080.',
  offered_already: 'This is shared already.',
  settings_twice: 'These have fields of their own above. Take them out of the settings.',
  file_unusable: 'This file cannot be read.',
  password_missing: 'Enter a user name and a password.',
  password_unusable: 'A user name cannot contain ":", and neither one can contain "${".',
  port_unusable: 'A port is a number up to 65535.',
  tunnel_missing: 'Choose what to use.',
  secret_unusable: 'A secret cannot contain "${".',
  address_unusable: 'That is not an address. It looks like photos.example.com.',
}

/** Reasons whose sentence says it all: what the client adds is how it looked. */
const COMPLETE = ['missing', 'offline', 'port']

/** What to tell the person, and the detail under it when there is one. */
export function explain(refusal: Refusal): { sentence: string; detail: string } {
  const sentence = REASONS[refusal.reason]
  return sentence
    ? { sentence, detail: COMPLETE.includes(refusal.reason) ? '' : refusal.message }
    : { sentence: refusal.reason, detail: refusal.message }
}
