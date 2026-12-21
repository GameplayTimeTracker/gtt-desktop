# Cloud schema (Postgres)

This schema is based on the original plan. The tables after it list each change and the reason for it.

- All IDs are UUIDv7, made in Rust, and all times are `timestamptz`. Seeded roles and permissions have fixed UUIDs
  written in the migration.
- Each milestone adds one migration with its own tables ([§ Migrations and tests](#migrations-and-tests),
  [ADR 0036]). This file shows the full schema of every milestone.
- "Ownership-scoped" tables have a `user_id` column, and every query on them filters by it
  ([cloud.md § Roles and permissions](../architecture/cloud.md#roles-and-permissions)).

```dbml
Table users {
  id uuid [primary key]
  email varchar [unique, not null, note: 'trimmed, NFC-normalized and stored lower-cased; at most 254 bytes; the login name. S2: nullable, NULL exactly when deleted_at is set (CHECK users_tombstone_has_no_login)']
  username varchar [not null, note: 'display handle, stored after NFKC; unique on its NFKC, lower-cased form. S2: nullable, like email']
  password_hash varchar [not null, note: 'Argon2id PHC string. S2: nullable, like email']
  display_name varchar
  profile_picture_blob_id uuid [null, note: 'M5 to S2 only. Created in M5 without its foreign key; the M7 migration (0003) adds it, NO ACTION, with a partial index. S3, migration 0005, drops the column with its foreign key and index']
  profile_picture_id uuid [null, note: 'S3, migration 0005: the current picture. Composite foreign key (profile_picture_id, id) to profile_pictures (id, user_id), NO ACTION, so a user cannot point at another user\'s picture. CHECK: set only when profile_picture_updated_at is set']
  profile_picture_updated_at timestamptz [null, note: 'the time of the last change of the picture, a removal too; the server sets it, in whole milliseconds, always later than before (ADR 0083)']
  default_visibility varchar [not null, default: 'public', note: 'public | private (CHECK since 0001)']
  private_mode_until timestamptz [null, note: 'private session; NULL = off, infinity = until turned off']
  storage_quota_bytes bigint [null, note: 'NULL = unlimited; at least 0. The M7 migration sets every NULL to 10 GiB; from M7 only an admin sets NULL. 0 to 2^53 - 1 through the API']
  must_change_password boolean [not null, default: false, note: 'set when an admin resets the password']
  is_active boolean [not null, default: true]
  deletion_requested_at timestamptz [null, note: 'S2: a pending deletion; the purge runs GTT_TRASH_RETENTION_DAYS later']
  deleted_at timestamptz [null, note: 'S2: set by the purge; the row stays as an anonymous tombstone. The purge also clears profile_picture_updated_at and private_mode_until']
  created_at timestamptz [not null]
  updated_at timestamptz

  indexes {
    `lower(normalize(username, NFKC))` [unique]
    profile_picture_id [note: 'S3, migration 0005']
  }
}

Table profile_pictures {
  id uuid [primary key]
  user_id uuid [not null]
  source_type varchar [not null, note: 'S3, migration 0005. jpeg | png | webp | svg (CHECK); for the log and the admin\'s view only']
  created_at timestamptz [not null]

  indexes {
    (user_id, created_at) [note: 'S3, migration 0005: the history, newest first']
    (id, user_id) [unique, note: 'the target of the composite foreign key of users']
  }
}

Table private_mode_periods {
  user_id uuid [not null]
  started_at timestamptz [not null]
  ended_at timestamptz [null, note: 'NULL while the end is not known (a private default, or a private session until turned off); else the end, which may be in the future. CHECK: ended_at > started_at. One row per span in which the user is private, whatever the reason (ADR 0073)']

  indexes {
    (user_id, started_at) [pk]
  }
}

Table roles {
  id uuid [primary key]
  name varchar [unique, not null]
  description varchar
}

Table permissions {
  id uuid [primary key]
  name varchar [unique, not null]
  description varchar
}

Table user_roles {
  user_id uuid [not null]
  role_id uuid [not null]

  indexes {
    (user_id, role_id) [pk]
    role_id
  }
}

Table role_permissions {
  role_id uuid [not null]
  permission_id uuid [not null]

  indexes {
    (role_id, permission_id) [pk]
    permission_id
  }
}

Table invites {
  id uuid [primary key]
  token_hash varchar [unique, not null, note: 'sha256 hex of the token; the token itself is never stored']
  created_by_user_id uuid [not null]
  role_id uuid [not null]
  expires_at timestamptz [not null]
  used_by_user_id uuid [null]
  used_at timestamptz [null]
  created_at timestamptz [not null]

  indexes {
    created_by_user_id
    role_id
    used_by_user_id
  }
}

Table devices {
  id uuid [primary key]
  user_id uuid [not null]
  name varchar [not null]
  platform varchar [null, note: 'windows | linux']
  client_version varchar [null]
  can_upload boolean [not null, default: true]
  can_download boolean [not null, default: true]
  last_seen timestamptz
  revoked_at timestamptz
  created_at timestamptz [not null]

  indexes {
    user_id
  }
}

Table auth_sessions {
  id uuid [primary key]
  user_id uuid [not null]
  device_id uuid [null, note: 'NULL for web sessions; created in M5 without its foreign key; M6 adds it with devices']
  session_type varchar [not null, note: 'web | device; a web session never has a device_id, and (M6) a device session always has one (CHECK)']
  token_hash varchar [null, note: 'sha256 hex of the secret. web: cookie token; device: current access token']
  access_expires_at timestamptz [null]
  refresh_token_hash varchar [null, note: 'device only; rotated on every use (compare-and-swap)']
  previous_refresh_token_hash varchar [null, note: 'the token replaced by the last rotation; replay detection']
  refresh_rotated_at timestamptz [null, note: 'start of the 2-minute retry grace']
  expires_at timestamptz [not null, note: 'web: 30 days sliding; device: 90 days sliding, renewed on every refresh']
  last_used_at timestamptz [note: 'written at most every 5 minutes']
  last_ip inet
  user_agent varchar [note: 'stored at login, at most 256 bytes']
  revoked_at timestamptz
  created_at timestamptz [not null]

  indexes {
    user_id
    device_id
  }
}

Table oauth_authorization_codes {
  code_hash varchar [primary key]
  user_id uuid [not null]
  device_name varchar [not null]
  redirect_uri varchar [not null]
  code_challenge varchar [not null, note: 'S256 only']
  expires_at timestamptz [not null, note: '60 s']
  used_at timestamptz [null]
  session_id uuid [null, note: 'session created by the exchange; revoked if the code is reused']
  created_at timestamptz [not null]

  indexes {
    expires_at
    user_id
  }
}

Table oauth_refresh_grace {
  session_id uuid [primary key]
  replaced_hash varchar [not null, note: 'sha256 hex of the refresh secret that the rotation replaced']
  nonce bytea [not null, note: '96-bit ChaCha20-Poly1305 nonce']
  ciphertext bytea [not null, note: 'the token response, encrypted under a key derived from the old refresh secret']
  expires_at timestamptz [not null, note: 'the rotation time plus 2 minutes']
  created_at timestamptz [not null]

  indexes {
    expires_at
  }
}

Table server_settings {
  key varchar [primary key, note: 'M5: registration_mode, setup_token.<sha256 hex>']
  value jsonb [not null]
  updated_at timestamptz
}

Table games {
  id uuid [primary key]
  name varchar [not null, note: 'SGDB name, or the name sent without a key (at most 200 characters); 1 to 500 characters (CHECK)']
  release_year int
  merged_into_game_id uuid [null, note: 'set by admin merge; row kept as a redirect']
  verified_at timestamptz [null, note: 'NULL = SGDB ID not checked yet; excluded from shared stats']
  created_at timestamptz [not null]
  updated_at timestamptz

  indexes {
    merged_into_game_id
  }
}

Table game_external_ids {
  id uuid [primary key]
  game_id uuid [not null]
  provider varchar [not null, note: 'sgdb (authoritative); steam, gog… later. CHECK: sgdb only until a migration widens it']
  external_id varchar [not null, note: 'for sgdb: a positive integer of at most 2^53 - 1, as decimal text (CHECK)']

  indexes {
    (provider, external_id) [unique]
    game_id
  }
}

Table user_games {
  id uuid [primary key]
  user_id uuid [not null]
  game_id uuid [null, note: 'NULL = unidentified']
  display_name varchar [not null]
  auto_keep_last int [null]
  auto_keep_days int [null, default: 30]
  auto_keep_rule varchar [not null, default: 'or']
  manual_keep_last int [null]
  manual_keep_days int [null]
  manual_keep_rule varchar [not null, default: 'or']
  deleted_at timestamptz [null]
  created_at timestamptz [not null]
  updated_at timestamptz

  indexes {
    (user_id, game_id) [unique, note: 'partial: WHERE game_id IS NOT NULL AND deleted_at IS NULL']
    user_id
    game_id [note: 'per-game rankings and shared stats']
  }
}

Table device_game_mappings {
  id uuid [primary key]
  device_id uuid [not null]
  local_game_id uuid [not null]
  user_game_id uuid [not null]
  created_at timestamptz [not null]

  indexes {
    (device_id, local_game_id) [unique]
    user_game_id
  }
}

Table blobs {
  id uuid [primary key]
  user_id uuid [not null]
  sha256 char(64) [not null, note: 'lower-case hex (CHECK)']
  size bigint [not null, note: 'at least 0 (CHECK)']
  storage_key uuid [unique, not null, note: 'server-generated; file name on disk']
  unreferenced_since timestamptz [null, note: 'set when the blob is stored, when the last reference goes, and when a client is told it exists; NULL while something references it. GC waits 24 h']
  created_at timestamptz [not null]

  indexes {
    (user_id, sha256) [unique]
    unreferenced_since [note: 'partial: WHERE unreferenced_since IS NOT NULL']
  }
}

Table save_snapshots {
  id uuid [primary key]
  user_id uuid [not null]
  user_game_id uuid [not null]
  device_id uuid [null, note: 'NULL: made on the server, not by a desktop. S1 makes no such snapshot']
  client_snapshot_id uuid [null, note: 'the desktop\'s idempotency key; CHECK: set whenever device_id is set']
  trigger varchar [not null, note: 'auto | manual | pre_restore | cloud_restore (CHECK)']
  file_count int [not null, note: 'at least 0 (CHECK). Each entry counts 256 bytes against the quota (ADR 0066)']
  total_size bigint [not null, note: 'at least 0 (CHECK)']
  client_created_at timestamptz [not null, note: 'the desktop\'s time; retention decides on it. CHECK: 2000-01-01 or later']
  deleted_at timestamptz [null, note: 'trash']
  kept boolean [not null, default: false, note: 'set by undelete; retention never expires a kept snapshot']
  created_at timestamptz [not null]

  indexes {
    (device_id, client_snapshot_id) [unique]
    (user_game_id, client_created_at)
    user_id [note: 'for deletes and per-user counts']
    deleted_at [note: 'partial: WHERE deleted_at IS NOT NULL, for the trash purge']
  }
}

Table save_snapshot_entries {
  snapshot_id uuid [not null, note: 'ON DELETE CASCADE']
  path varchar [not null, note: '1 to 1 024 bytes (CHECK, octet_length); the path rules of protocol are checked by the server']
  blob_id uuid [not null]
  mtime timestamptz [not null]

  indexes {
    (snapshot_id, path) [pk]
    blob_id
  }
}

Table upload_sessions {
  id uuid [primary key]
  user_id uuid [not null]
  device_id uuid [not null, note: 'S3, migration 0005: NOT NULL. Until S2 it was nullable for web uploads, and none was ever written: pictures leave the blob store (ADR 0081)']
  expected_size bigint [not null, note: 'at least 0 (CHECK)']
  expected_sha256 char(64) [not null, note: 'lower-case hex (CHECK)']
  received_size bigint [not null, default: 0, note: 'CHECK: 0 to expected_size']
  hash_state bytea [not null, note: 'serialized SHA-256 state after received_size bytes; any replica can take the next chunk']
  status varchar [not null, note: 'open | completed | failed | expired (CHECK)']
  blob_id uuid [null, note: 'set on completion; CHECK: set when status is completed']
  expires_at timestamptz [not null, note: '24 h after creation, whatever the progress']
  created_at timestamptz [not null]

  indexes {
    (user_id, status)
    (user_id, expected_sha256) [note: 'partial: WHERE status = \'open\'; a repeated create finds the open upload']
    device_id
    blob_id
    expires_at [note: 'partial: WHERE status = \'open\'']
  }
}

Table game_sessions {
  id uuid [primary key]
  user_id uuid [not null]
  user_game_id uuid [not null]
  device_id uuid
  local_session_id uuid [null, note: 'idempotency key from the desktop; UUIDv5 from the v2 data for imported sessions']
  started_at timestamptz [not null]
  ended_at timestamptz [not null]
  source varchar [not null, default: 'tracked', note: 'tracked | manual | imported']
  visibility varchar [not null, default: 'private']
  created_at timestamptz [not null]

  indexes {
    (device_id, local_session_id) [unique]
    (user_id, local_session_id) [unique, note: 'partial: WHERE source = \'imported\'; the same v2 data counts once per user']
    (user_game_id, started_at)
    (user_id, started_at)
  }
}

Table live_sessions {
  id uuid [unique, not null, note: 'made when the row is inserted, kept by every heartbeat; the key of a feed entry (ADR 0075)']
  device_id uuid [not null]
  user_game_id uuid [not null]
  user_id uuid [not null]
  started_at timestamptz [not null]
  last_heartbeat_at timestamptz [not null]
  visibility varchar [not null, note: 'public | private (CHECK). Once private, it stays private (ADR 0073)']

  indexes {
    (device_id, user_game_id) [pk]
    user_id
    user_game_id
    last_heartbeat_at [note: 'the stale sweep']
  }
}

Table imported_offsets {
  user_id uuid [not null]
  legacy_key uuid [not null, note: 'UUIDv5 from the v2 entry; see legacy-import.md']
  user_game_id uuid [not null]
  device_id uuid [not null, note: 'the device that sent it first; the offset follows its mapping']
  seconds bigint [not null]
  created_at timestamptz [not null]

  indexes {
    (user_id, legacy_key) [pk]
    user_game_id
    device_id
  }
}

Table user_game_daily_totals {
  user_id uuid [not null]
  user_game_id uuid [not null]
  game_id uuid [null, note: 'copied from user_games; updated on identify and merge']
  day date [not null, note: 'UTC']
  public_tracked_seconds bigint [not null, default: 0, note: 'public play only; overlaps merged, then attributed tracked > manual > imported']
  public_manual_seconds bigint [not null, default: 0]
  public_imported_seconds bigint [not null, default: 0, note: 'the dated v2 last session; offsets are in imported_offsets']
  all_tracked_seconds bigint [not null, default: 0, note: 'every visibility, merged the same way; only the user\'s own totals read all_* (ADR 0055)']
  all_manual_seconds bigint [not null, default: 0]
  all_imported_seconds bigint [not null, default: 0, note: 'CHECK: every seconds column is 0 to 86 400, and each set (public_*, all_*) sums to at most 86 400 (ADR 0074)']
  all_session_count int [not null, default: 0, note: 'the sessions that start on this day, every visibility; the user\'s own totals only (ADR 0074)']
  all_last_ended_at timestamptz [null, note: 'the latest ended_at of those sessions. CHECK: (all_session_count = 0) = (all_last_ended_at IS NULL)']

  indexes {
    (user_game_id, day) [pk]
    (game_id, day)
    (user_id, day)
    (day) [note: 'the weekly overall ranking']
  }
}

Table admin_save_unlocks {
  id uuid [primary key]
  admin_user_id uuid [not null]
  user_game_id uuid [not null]
  expires_at timestamptz [not null, note: '15 minutes after the unlock']
  created_at timestamptz [not null]

  indexes {
    (admin_user_id, user_game_id)
    user_game_id
    expires_at [note: 'for the job that deletes unlocks that expired a day ago']
  }
}

Table sgdb_cache {
  cache_key varchar [primary key, note: 'CHECK: starts with search:, game: or, from S3 (migration 0005), assets: (assets:<sgdb_id>:<kind>)']
  response jsonb [not null]
  fetched_at timestamptz [not null]

  indexes {
    fetched_at
  }
}

Table sgdb_images {
  asset_id bigint [primary key, note: 'S3, migration 0005: the SGDB asset ID']
  sgdb_game_id bigint [not null]
  kind varchar [not null, note: 'icon | hero']
  format varchar [not null, note: 'png | jpeg | webp, as found in the bytes']
  size_bytes bigint [not null]
  storage_key uuid [unique, not null, note: 'the file is <data>/sgdb-images/<k0k1>/<storage_key>']
  fetched_at timestamptz [not null, note: 'a row older than the 7-day TTL is a miss']
  last_used_at timestamptz [not null, note: 'set on a hit when more than an hour old; the LRU eviction orders by it']

  indexes {
    last_used_at
    fetched_at
  }
}

Table audit_log {
  id uuid [primary key]
  actor_user_id uuid [null]
  action varchar [not null, note: 'user.create, role.set, invite.create, device.revoke, catalog.merge, …']
  target_type varchar
  target_id uuid
  details jsonb [null, note: 'for example the snapshot ID of an admin download']
  ip inet
  created_at timestamptz [not null, note: 'append-only: triggers refuse UPDATE, DELETE and TRUNCATE']

  indexes {
    created_at
    (target_type, target_id)
    actor_user_id
    (action, created_at) [note: 'S3, migration 0005: the audit view\'s action filter']
  }
}

Ref: user_roles.user_id > users.id [delete: cascade]
Ref: user_roles.role_id > roles.id [delete: restrict]
Ref: role_permissions.role_id > roles.id [delete: cascade]
Ref: role_permissions.permission_id > permissions.id [delete: cascade]
Ref: invites.created_by_user_id > users.id [delete: cascade]
Ref: invites.role_id > roles.id [delete: restrict]
Ref: invites.used_by_user_id > users.id [delete: set null]

Ref: devices.user_id > users.id
Ref: auth_sessions.user_id > users.id [delete: cascade]
Ref: auth_sessions.device_id > devices.id // added by the M6 migration
Ref: oauth_authorization_codes.user_id > users.id
Ref: oauth_refresh_grace.session_id - auth_sessions.id [delete: cascade]

Ref: game_external_ids.game_id > games.id
Ref: games.merged_into_game_id > games.id
Ref: user_games.user_id > users.id
Ref: user_games.game_id > games.id
Ref: device_game_mappings.device_id > devices.id
Ref: device_game_mappings.user_game_id > user_games.id

Ref: blobs.user_id > users.id
Ref: users.profile_picture_blob_id - blobs.id // added by the M7 migration, dropped by the S3 migration
Ref: users.(profile_picture_id, id) > profile_pictures.(id, user_id) // S3, migration 0005, NO ACTION
Ref: profile_pictures.user_id > users.id // S3, migration 0005, NO ACTION
Ref: save_snapshots.user_id > users.id
Ref: save_snapshots.user_game_id > user_games.id
Ref: save_snapshots.device_id > devices.id
Ref: save_snapshot_entries.snapshot_id > save_snapshots.id [delete: cascade]
Ref: save_snapshot_entries.blob_id > blobs.id
Ref: upload_sessions.user_id > users.id
Ref: upload_sessions.device_id > devices.id
Ref: upload_sessions.blob_id > blobs.id

Ref: game_sessions.user_id > users.id
Ref: game_sessions.user_game_id > user_games.id
Ref: game_sessions.device_id > devices.id
Ref: live_sessions.device_id > devices.id
Ref: live_sessions.user_game_id > user_games.id
Ref: live_sessions.user_id > users.id
Ref: audit_log.actor_user_id > users.id [delete: no action]
Ref: private_mode_periods.user_id > users.id
Ref: imported_offsets.user_id > users.id
Ref: imported_offsets.user_game_id > user_games.id
Ref: imported_offsets.device_id > devices.id
Ref: user_game_daily_totals.user_id > users.id
Ref: user_game_daily_totals.user_game_id > user_games.id
Ref: user_game_daily_totals.game_id > games.id
Ref: admin_save_unlocks.admin_user_id > users.id
Ref: admin_save_unlocks.user_game_id > user_games.id
```

Postgres does not index foreign keys on its own. Every foreign key that a delete, a join or a cleanup job uses has an
index above. Without one, deleting a user or a device scans the whole child table. The M7 tables follow the same rule:
every foreign key column has an index or is the first column of one. The indexes on `upload_sessions.device_id`,
`upload_sessions.blob_id`, `save_snapshots.user_id`, `save_snapshot_entries.blob_id`,
`admin_save_unlocks.user_game_id` and `admin_save_unlocks.expires_at`, and the partial index on
`users.profile_picture_blob_id`, serve the deletes and jobs that use those columns ([ADR 0062]). S3 drops the last one
with its column and adds indexes on `users.profile_picture_id`, `profile_pictures (user_id, created_at)` and
`sgdb_images (last_used_at)` and `(fetched_at)` ([ADR 0083], [ADR 0084]).

The M6 migration also repeats the server's input rules as `CHECK` constraints, where a bad row would be a bug:

- Names: `devices.name` 1 to 64 characters, `user_games.display_name` 1 to 200, `games.name` 1 to 500
  (`char_length`).
- Enums: `devices.platform` (`windows` or `linux`), `game_sessions.source`, `game_sessions.visibility`,
  `user_games.auto_keep_rule` and `manual_keep_rule`, `game_external_ids.provider` (`sgdb`).
- Ranges: `devices.client_version` 1 to 32 characters, `games.release_year` 1 to 9999, the keep counts and days of
  `user_games`, `imported_offsets.seconds` 0 to 360 000 000.
- Shapes: an SGDB `external_id`, `oauth_authorization_codes.code_challenge` (43 characters), `redirect_uri` (at most
  64), `oauth_refresh_grace.nonce` (12 bytes) and `replaced_hash` (64), `sgdb_cache.cache_key` (`search:` or `game:`
  prefix; S3 adds `assets:`).
- Sessions: `started_at` from 2000-01-01, `ended_at > started_at`, and at most 7 days long.
- `games.merged_into_game_id` is not the row's own `id`.
- No `ON DELETE` rule except `oauth_refresh_grace.session_id` (`CASCADE`): M6 deletes no user, device, game or user
  game, so everything else is `NO ACTION`.

The M7 migration (`0003_save_storage.sql`) adds `CHECK` constraints that repeat the rules of [ADR 0061] and [ADR 0062]
as follows:

- `blobs`: `sha256` is 64 lower-case hex digits, `size >= 0`.
- `save_snapshots`: the `trigger` values, `file_count >= 0`, `total_size >= 0`, `client_created_at` from
  2000-01-01, and a snapshot with a `device_id` has a `client_snapshot_id`.
- `save_snapshot_entries`: `octet_length(path)` from 1 to 1 024.
- `upload_sessions`: the `status` values, `expected_size >= 0`, `expected_sha256` as lower-case hex,
  `0 <= received_size <= expected_size`, and a `completed` upload has a `blob_id`.

It also adds the one `ON DELETE` rule for saves: `save_snapshot_entries.snapshot_id` is `CASCADE`, so purging a
snapshot deletes its entries in one statement. Every other new foreign key, among them `save_snapshot_entries.blob_id`
to `blobs` and `users.profile_picture_blob_id` to `blobs`, is `NO ACTION`: a blob that an entry, an upload or a
profile picture references cannot be deleted, so the foreign keys are the last guard behind blob GC.

## Migrations and tests

The server embeds its migrations (`sqlx::migrate!`) and runs them at start, then the bootstrap, under one
session-level advisory lock, so several replicas can start at once ([ADR 0036]). Each milestone adds one migration
in `crates/cloud-server/migrations/` with its own tables. The M5 tables already have every column shown above, so a
later migration adds tables, foreign keys and checks, not columns to them. The exceptions are the deletion columns of
`users` in S2 ([ADR 0056]) and, planned for S3, `users.profile_picture_id`, which replaces `profile_picture_blob_id`
([ADR 0083]). The M7 migration also changes data: it sets the `NULL` quotas of existing users to 10 GiB.
It adds one foreign key to a table that already exists, `users.profile_picture_blob_id`, and seeds nothing. S3 is a
second exception to the rule that M5 tables get no new columns: `users.profile_picture_id` replaces
`profile_picture_blob_id` ([ADR 0083]).

| Migration    | Tables                                                                                                 |
|--------------|--------------------------------------------------------------------------------------------------------|
| M5 (`0001`)  | `users`, `roles`, `permissions`, `user_roles`, `role_permissions`, `invites`, `auth_sessions`, `server_settings`, `audit_log` |
| M6 (`0002`)  | `devices`, `oauth_authorization_codes`, `oauth_refresh_grace`, `games`, `game_external_ids`, `user_games`, `device_game_mappings`, `game_sessions`, `imported_offsets`, `sgdb_cache` (moved from M8, [ADR 0046]); the foreign key `auth_sessions.device_id` (`NO ACTION`) and a `CHECK` that a `device` session has a `device_id` ([ADR 0043]) |
| M7 (`0003`, built in S1) | `blobs`, `save_snapshots` (with `kept`), `save_snapshot_entries`, `upload_sessions` (with `hash_state`), `admin_save_unlocks`; the foreign key `users.profile_picture_blob_id`; the `CHECK` constraints and indexes of [ADR 0061] and [ADR 0062]; and an `UPDATE` that sets every `users.storage_quota_bytes` that is `NULL` to 10 GiB ([ADR 0061]) |
| M8 (S2, `0004_social.sql`, built in S2) | `private_mode_periods`, `live_sessions`, `user_game_daily_totals`; the deletion columns of `users` ([ADR 0056]) and the `CHECK` `users_tombstone_has_no_login`; the `CHECK`s and indexes of [ADR 0074]; and an `INSERT` of a private-mode period for each user who is private at the upgrade ([ADR 0079]). The `CHECK` on `users.default_visibility` is older: it is in `0001` |
| M8 (S3, `0005_pictures_sgdb_admin.sql`, planned, not built) | `profile_pictures` and `sgdb_images`; `users.profile_picture_blob_id` (with its foreign key and partial index) is dropped and `users.profile_picture_id` added, with its composite foreign key, an index and a `CHECK` that a current picture implies `profile_picture_updated_at` ([ADR 0083]); `upload_sessions.device_id` becomes `NOT NULL`; the `CHECK` on `sgdb_cache.cache_key` also allows `assets:` ([ADR 0084]); an index on `audit_log (action, created_at)` ([ADR 0086]) |

The tables of M7 are built (S1), and so are the S2 tables of M8. They and the deletion columns of `users` are in one
migration, S2's `0004_social.sql` ([ADR 0074]). S3 plans one more, `0005_pictures_sgdb_admin.sql`, with every schema
change of [ADR 0083], [ADR 0084] and [ADR 0086]. The plan of S3 is in the server's `ROADMAP.md`
([where the unfinished milestones went](../roadmap.md#where-the-unfinished-milestones-went)).

The purge (S3, planned) clears `users.profile_picture_id` and deletes the user's `profile_pictures` rows in its
transaction, and deletes `avatars/<user_id>/` in its file step. The test of the foreign keys that the purge covers lists
the new ones ([ADR 0083]). The migration `0005` changes no data.

The migration `0004` leaves `user_game_daily_totals` empty. A server that already holds sessions from M6 or S1 runs
`cloud-server rebuild-totals` once after the upgrade, and that fills it ([ADR 0074]). Until then the user's own totals,
which read the rollup, are too low.

`0004` also changes data once. A user who is private when the migration runs gets a period that starts at the
migration's time: with no end for a private default or a private session until turned off, else ending at
`private_mode_until`. The rule "a session is public only if no period overlaps it" needs the period, and before S2
none existed. Sessions that are stored already keep their visibility ([ADR 0079]).

The constraints and indexes of `0004` that are easy to miss:

- `users_tombstone_has_no_login`: `email`, `username` and `password_hash` are all `NULL` when `deleted_at` is set, and
  all set when it is not.
- `user_game_daily_totals_last_ended_with_sessions`: `(all_session_count = 0) = (all_last_ended_at IS NULL)`. The two
  sum `CHECK`s keep each set of seconds at 86 400 or less.
- `live_sessions` has indexes on `user_id`, on `user_game_id` and on `last_heartbeat_at`, next to its primary key
  `(device_id, user_game_id)` and the unique `id`.

- **Seed data.** The M5 migration seeds the roles `admin` and `user` and the permissions `users.manage`,
  `server.settings`, `audit.read`, `catalog.merge`, `stats.view_public`, `files.read_any` and `storage.view`.
  `admin` gets all of them, `user` gets `stats.view_public`. Later milestones only add grants.
- **Append-only audit log.** `audit_log` has a `BEFORE UPDATE OR DELETE … FOR EACH ROW` trigger and a
  `BEFORE TRUNCATE … FOR EACH STATEMENT` trigger that raise an exception. The server uses one database user that owns
  the tables, so a `REVOKE` would not bind it; the trigger does. It guards against app bugs and SQL injection through
  the app, not against the owner or a superuser, who can drop it. The example setup connects as a role that is not a
  superuser, and the server logs a warning at start when its role is one ([ADR 0042]).
- **Delete rules.** No row of `users` is ever deleted. From M8 a deleted user becomes an anonymous tombstone: the purge
  clears the personal columns, sets `deleted_at`, and deletes every row that belongs to the user itself, so no rule
  below ever runs for a user ([ADR 0056], [ADR 0077]). The migration `0004` adds `deletion_requested_at` and
  `deleted_at`, makes
  `email`, `username` and `password_hash` nullable, and adds a `CHECK` that they are set exactly when `deleted_at` is
  not: the one exception to the rule that M5 tables get no new columns. The rules still say what a delete would do:
  - What belongs to a user goes with it: `user_roles`, `auth_sessions` and the invites that the user created
    (`CASCADE`).
  - An invite that a user redeemed stays, without the user (`SET NULL`). The row of the user is never deleted, so the
    rule never runs: the purge clears `invites.used_by_user_id` itself ([ADR 0079]).
  - Audit entries are history. A user with audit entries cannot be deleted (`NO ACTION`), and the trigger refuses to
    change the entries.
  - A role that users or invites hold cannot be deleted (`RESTRICT`). Its grants go with it (`CASCADE`).
- **Queries** are runtime `sqlx::query` and `query_as` with binds, not the `query!` macros, so the build needs no
  database.
- **Pool.** `GTT_DB_MAX_CONNECTIONS` connections (default 10); acquiring one times out after 5 s.

### Running the DB tests

DB tests use `#[sqlx::test]`: each test gets a fresh database, and the tests run in parallel. They need a running
Postgres named by `DATABASE_URL`. `docker/compose.test.yml` runs the pinned Postgres 17 image, the same one as the
Linux CI job, on `127.0.0.1:55432`, with its data on a tmpfs and a fixed, test-only password. It is for tests only.

```sh
docker compose -f docker/compose.test.yml up -d
DATABASE_URL=postgres://gtt_test:gtt_test@127.0.0.1:55432/gtt_test cargo test -p cloud-server
docker compose -f docker/compose.test.yml down
```

Without `DATABASE_URL`, `cargo test` passes without Docker: the build script of `cloud-server` then compiles each
DB test with `#[ignore]`, and the test output lists it as `ignored, DB test: set DATABASE_URL …`. Setting or clearing
`DATABASE_URL` rebuilds the crate. A DB test is written inside the `db_test!` macro
(`crates/cloud-server/src/testing.rs`), which adds `#[sqlx::test]` and the ignore rule. The Linux CI job sets
`DATABASE_URL` and runs the DB tests against the same image as a service container. The Windows CI job skips them,
because the server runs only on Linux.

## Changes from the original plan

| Table / column                                     | Change   | Reason                                                                                                 |
|----------------------------------------------------|----------|--------------------------------------------------------------------------------------------------------|
| `stored_files`, `file_versions`                    | replaced | Content-addressed snapshots ([ADR 0006]): `blobs` + `save_snapshots` + `save_snapshot_entries`. A snapshot is a version, and versioning and soft-delete work at snapshot level. |
| `users.profile_picture_file_id` → `profile_picture_blob_id` | changed | Avatars are blobs too. The timestamp drives two-way sync. (Replaced in S3, next rows.)          |
| `users.profile_picture_blob_id` → `profile_picture_id`; `profile_pictures` | changed, new (S3) | A picture is no longer a blob: it is a row of `profile_pictures` with files in `avatars/`, a history of 5 and a current pick, outside the quota ([ADR 0081], [ADR 0083]) |
| `upload_sessions.device_id` not null (S3)          | changed  | No web upload uses the table any more ([ADR 0081])                                                     |
| `sgdb_images`; `sgdb_cache` key `assets:` (S3)     | new, changed | The SGDB image cache with LRU eviction, and the cached asset lists ([ADR 0084])                    |
| `audit_log (action, created_at)` index (S3)        | added    | The audit view filters by action ([ADR 0086])                                                          |
| `users.default_visibility`, `private_mode_until`   | added    | Spotify-like private session; the server is authoritative                                              |
| `users.storage_quota_bytes`                        | added    | Optional admin quota                                                                                   |
| `devices.public_key`                               | removed  | PKCE plus opaque rotating tokens need no device key. Bring it back if device-bound tokens (DPoP) are added later. |
| `devices.can_upload`, `can_download`, `platform`, `client_version` | added | Per-device permissions; support and diagnostics                                     |
| `auth_sessions.token_hash`, `access_expires_at`, `last_used_at`, `last_ip`, `user_agent` | added | One table for web and device sessions. Lets users see "where am I logged in". |
| `oauth_authorization_codes`                        | new      | Short-lived PKCE codes                                                                                 |
| `invites`, `server_settings`, `audit_log`          | new      | Registration modes, admin-editable settings, record of admin actions                                    |
| `games.merged_into_game_id`                        | added    | Admin merge keeps old IDs resolvable                                                                   |
| `user_games.auto_keep_*`, `manual_keep_*`, `deleted_at`; unique `(user_id, game_id)` | added | Cloud retention, with the same policy shape as the desktop; one `user_game` per identified game per user |
| `users.must_change_password`                       | added    | Admins reset passwords by hand (no email); the user must pick a new one at next login |
| `upload_sessions.expected_sha256` not null, `received_size`, `blob_id` | changed | The hash is needed for deduplication and verification; tracks resume offset          |
| `upload_sessions.hash_state`                       | added    | The running SHA-256 state lives in the row, not in one process's memory, so any replica takes the next chunk, a restart loses nothing and completion never re-reads the file ([ADR 0061]) |
| `save_snapshots.kept`                              | added    | An undeleted snapshot must not be expired by the next retention run ([ADR 0062])                       |
| `users.storage_quota_bytes` of existing users      | changed  | The M7 migration sets `NULL` (unlimited) to 10 GiB: before S1 no `NULL` was a choice, and an uncapped account could fill the volume ([ADR 0061]) |
| `blobs.unreferenced_since` refreshed                | changed  | Also set when a client is told that the blob exists (`exists` answer, `blobs:check`), so GC cannot delete it under the client ([ADR 0062]) |
| `save_snapshots.file_count` counts for the quota   | changed  | No new column: used storage is the blob sizes plus 256 bytes per entry of every live and trashed snapshot, so the database growth is bounded too ([ADR 0066]) |
| `save_snapshots` `CHECK` device has an idempotency key | added | A desktop snapshot without `client_snapshot_id` could be stored twice by a retried commit ([ADR 0062]) |
| `upload_sessions` `CHECK` a completed upload has a blob, and a partial index `(user_id, expected_sha256)` | added | A repeated create finds the open upload of the same hash again, and a completed row always names its blob ([ADR 0061]) |
| `users.profile_picture_blob_id` foreign key and partial index | added, then dropped in S3 | The foreign key that M5 left out, for GC's "not a profile picture" check ([ADR 0036]). S3 drops it with the column, and GC loses the check ([ADR 0083]) |
| `game_sessions.local_session_id`, `source`; `ended_at` not null | changed | Idempotent sync. Only finished sessions are stored here.                                 |
| `live_sessions`                                    | new      | Presence data for running sessions, kept apart from history                                            |
| `sgdb_cache`                                       | new      | SGDB proxy cache                                                                                       |
| `users.username` unique on normalized form         | changed  | `Admin` and `admin` must not both exist on the public feed                                             |
| `auth_sessions.previous_refresh_token_hash`, `refresh_rotated_at` | added | A retried refresh is not mistaken for theft, and a random secret cannot revoke a session |
| `oauth_authorization_codes.session_id`             | added    | A reused code revokes the session it created (RFC 6749 §4.1.2)                                         |
| `oauth_refresh_grace`                              | new      | The new token pair of the 2-minute retry grace, encrypted, so a lost refresh answer works on every replica and after a restart, and a dump cannot decrypt it ([ADR 0043]) |
| `auth_sessions`: a `device` session has a `device_id` (CHECK) | added | Bearer auth and revocation join the device; a device session without one would escape a device revoke ([ADR 0043]) |
| `games.verified_at`                                | added    | Catalog rows that were not checked against SGDB stay out of shared stats                               |
| `blobs.unreferenced_since`                         | added    | GC grace period, so GC never deletes a blob that a commit is about to reference                        |
| `audit_log.details`, append-only                   | changed  | Records what was downloaded; admins cannot erase their own entries. A trigger enforces it ([ADR 0036]) |
| `private_mode_periods`                             | new      | The server can tell whether private mode covered a session that synced late                            |
| `user_game_daily_totals`                           | new      | Rankings and public totals read a rollup instead of scanning every session. Seconds per source, overlaps merged ([ADR 0010]). Also every visibility, for the user's own totals ([ADR 0055]) |
| `imported_offsets`                                 | new      | Legacy v2 playtime ([ADR 0009]), deduplicated per user by `legacy_key`, so the same data imported on two PCs counts once ([ADR 0010]) |
| `game_sessions` partial unique `(user_id, local_session_id)` for imported sessions | added | The imported v2 last session counts once per user ([ADR 0010]) |
| `admin_save_unlocks`                               | new      | The 15-minute save unlock works with several replicas                                                  |
| indexes on foreign keys and cleanup columns        | added    | Postgres does not create them on its own                                                               |

## Token format

Web, access and refresh tokens use the format `<session_id>.<256-bit random secret, base64url>`, and only
`sha256(secret)` is stored, as lower-case hex. `session_id` is the hyphenated UUID of the `auth_sessions` row, and the
secret is 32 random bytes in base64url without padding (43 characters). The hash is taken over the secret's base64url
text as sent, not over the decoded bytes; setup and invite tokens are hashed the same way. A malformed token counts as
no session ([ADR 0038]).

The session ID prefix makes the lookup a primary-key read. The secret is then compared in constant time:

| Secret matches                     | Result                                                                    |
|------------------------------------|---------------------------------------------------------------------------|
| `refresh_token_hash`               | Normal rotation: a compare-and-swap on `refresh_token_hash`, plus the grace row, in one transaction. If the swap changes no row, a concurrent refresh won: read the session again and go on as for the previous hash |
| `previous_refresh_token_hash`, within 2 minutes of `refresh_rotated_at` | A retry after a lost response: decrypt the `oauth_refresh_grace` row and return the same new pair again. A missing row, or one that does not decrypt, is `401`, and nothing is revoked |
| `previous_refresh_token_hash`, later | The old token was replayed: revoke the session and its device         |
| neither                            | `401`, and nothing is revoked                                             |

**The grace row.** Its key comes from HKDF-SHA256 over the old refresh secret's base64url text as sent, with the session
ID's 16 bytes as the salt and `"gtt refresh grace v1"` as the info (32 bytes). The cipher is ChaCha20-Poly1305 with a
random 96-bit nonce, and the associated data is the session ID's bytes followed by `replaced_hash`. The server never
stores the old secret, so only a client that presents it can make the server decrypt the row; a database dump or an
SQL read cannot. A cleanup task deletes expired rows every 10 minutes ([ADR 0043]).

Only a match with a hash that was really issued can revoke a session. If any wrong secret revoked it, anyone who knows
a session ID could log its user out.

[ADR 0006]: ../decisions/0006-content-addressed-backups.md
[ADR 0009]: ../decisions/0009-legacy-import-v2-only-with-last-session.md
[ADR 0010]: ../decisions/0010-rankings-count-every-source.md
[ADR 0036]: ../decisions/0036-postgres-schema-migrations-and-test-database.md
[ADR 0038]: ../decisions/0038-web-sessions-csrf-and-permission-checks.md
[ADR 0042]: ../decisions/0042-m5-security-review-decisions.md
[ADR 0043]: ../decisions/0043-desktop-pairing-oauth-devices-token-rotation-revocation.md
[ADR 0046]: ../decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
[ADR 0055]: ../decisions/0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md
[ADR 0056]: ../decisions/0056-disabled-and-deleted-users.md
[ADR 0061]: ../decisions/0061-uploads-the-blob-store-and-quotas.md
[ADR 0062]: ../decisions/0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0066]: ../decisions/0066-s1-security-review-decisions.md
[ADR 0074]: ../decisions/0074-migration-0004-and-the-rollup.md
[ADR 0077]: ../decisions/0077-disabling-and-deleting-users-as-built.md
[ADR 0079]: ../decisions/0079-s2-security-review-and-implementation-details.md
[ADR 0081]: ../decisions/0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0083]: ../decisions/0083-profile-pictures-files-conversion-history-and-sync.md
[ADR 0084]: ../decisions/0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md
[ADR 0086]: ../decisions/0086-the-audit-log-view-and-its-csv-export.md
