import type {
  CloudSnapshot_Serialize,
  CloudStatus_Serialize,
  UserGame_Serialize,
} from '../bindings'

export const cloudStatus = (
  overrides: Partial<CloudStatus_Serialize> = {},
): CloudStatus_Serialize => ({
  server_url: 'https://gtt.example.com',
  display_name: 'Ada',
  status: 'active',
  session_sync: 'on',
  plain_http: false,
  token_storage: 'keyring',
  pending_changes: 0,
  last_connected_at: 1_700_000_000_000,
  last_synced_at: null,
  reachable: true,
  last_answer_at: 1_700_000_000_000,
  backfill_choice: 'all',
  paused_reason: null,
  last_error: null,
  save_storage: false,
  cloud_backups: 'off',
  uploads_paused: null,
  cloud_backups_prompt: false,
  ...overrides,
})

export const userGame = (overrides: Partial<UserGame_Serialize> = {}): UserGame_Serialize => ({
  id: 'u1',
  display_name: 'Hades',
  game_id: 'c1',
  sgdb_id: 5254,
  verified: true,
  created_at: '2026-01-01T00:00:00Z',
  snapshot_count: 0,
  latest_snapshot_at: null,
  ...overrides,
})

/** A status of a server with save storage and the switch on. */
export const savesStatus = (
  overrides: Partial<CloudStatus_Serialize> = {},
): CloudStatus_Serialize => cloudStatus({ save_storage: true, cloud_backups: 'on', ...overrides })

/** A server snapshot of 12 files and 3 MB on 2026-12-14, 20:00 UTC, from the device "Desk". */
export const cloudSnapshot = (
  overrides: Partial<CloudSnapshot_Serialize> = {},
): CloudSnapshot_Serialize => ({
  id: 'r1',
  created_at: Date.UTC(2026, 11, 14, 20, 0),
  trigger: 'manual',
  file_count: 12,
  total_size: 3 * 1024 * 1024,
  device_name: 'Desk',
  ...overrides,
})
