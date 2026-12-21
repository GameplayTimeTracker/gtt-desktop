import type { IpcError } from '../ipc'

// What to tell the user for a failed cloud command. The code decides the text; the core's message is only the
// fallback for a code that the UI has no text for.

const MESSAGES: Record<string, string> = {
  'cloud.url_invalid':
    'This is not a valid server address. Use an address such as https://gtt.example.com.',
  'cloud.scheme_downgrade':
    'The server answered on plain http, but you asked for https. GTT will not connect without encryption.',
  'cloud.account_exists':
    'This computer already has a server account. Disconnect or forget it first.',
  'cloud.unreachable': 'GTT cannot reach the server. Check the address and your connection.',
  'cloud.bad_response': 'The server sent an answer that GTT cannot use. Is this a GTT server?',
  'cloud.server_error': 'The server has a problem right now. Try again later.',
  'cloud.server_too_old': 'This server is too old for this version of GTT. Update the server.',
  'cloud.server_too_new': 'This server is newer than this version of GTT understands. Update GTT.',
  'cloud.desktop_too_old': 'This version of GTT is too old for the server. Update GTT.',
  'cloud.server_not_set_up':
    'The server has no admin yet. Open the server in a browser and finish its setup first.',
  'cloud.open_failed': 'GTT could not open your web browser.',
  'cloud.pairing_timeout': 'The connection was not approved in time. Press Connect to try again.',
  'cloud.pairing_failed': 'The connection could not be completed. Press Connect to try again.',
  'cloud.no_account': 'There is no server account on this computer.',
  'cloud.account_active': 'The account is still connected. Disconnect it first.',
  'cloud.not_connected': 'GTT is not connected to the server. Connect first.',
  'cloud.needs_reauth': 'The server no longer accepts this computer. Re-pair it first.',
  'cloud.https_required': 'The new address must use https.',
  'cloud.no_pending_pairing': 'No connection waits for an answer any more. Press Connect again.',
  'cloud.rate_limited': 'The server asks you to slow down. Try again in a minute.',
  'cloud.user_game_not_found': 'That game is no longer on the server. The list was reloaded.',
  'cloud.sgdb_unknown': 'The server does not know that SteamGridDB game.',
  'cloud.offset_out_of_range': 'The server refused the imported playtime of this game.',
  'cloud.not_mapped': 'This game is not linked to a game on the server yet.',
  'cloud.no_save_storage': 'This server does not store saves.',
  'cloud.download_not_allowed': 'The server does not allow this computer to download saves.',
  'pictures.choice_expired': 'The chosen picture is no longer available. Choose it again.',
  'pictures.too_large': 'The file is too large. Use a picture of at most 10 MiB.',
  'pictures.unsupported_type':
    'This file type is not supported. Use a JPEG, PNG, WebP or SVG file.',
  'pictures.invalid': 'GTT cannot read this file as a picture. Choose another file.',
  'pictures.upload_not_allowed':
    'This computer may not change your picture. Allow it in the web app’s Devices page.',
  'pictures.not_found': 'That picture is no longer in the history.',
  'pictures.unavailable': 'This server does not keep profile pictures.',
  'pictures.busy': 'Another picture is being prepared. Try again in a moment.',
  'game.not_found': 'This game no longer exists. It may have been deleted.',
}

export function describeCloudError(error: IpcError, failure: string): string {
  if (error.code === 'validation.invalid' || error.code === 'game.conflict') return error.message
  return MESSAGES[error.code] ?? `${failure} ${error.message}`
}

/** A code that the sync worker stored (`paused_reason`, `last_error`) as words. */
export function describeSyncCode(code: string): string {
  return MESSAGES[code] ?? `The server refused or failed with “${code}”.`
}

const KINDS: Record<string, string> = {
  'session.upsert': 'Session',
  'session.delete': 'Session delete',
  'game.resolve': 'Game identification',
  'snapshot.upload': 'Snapshot upload',
}

/** What the server refused, as words (`kind` of a rejection). A kind that this build does not know shows as it is. */
export const describeKind = (kind: string): string => KINDS[kind] ?? kind
