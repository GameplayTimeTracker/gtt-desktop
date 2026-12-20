# 0067: D1 cloud backups: a global switch and a per-game toggle, the newest existing snapshot after one confirmation, only the shared path and retention rules, and cloud restore in the game page

**Status:** Accepted (2026-12-20)

## Context

D1 is the desktop side of save sync: snapshot upload, cloud restore, the add-game restore step and the private DACL on
`blobs/` ([ROADMAP.md](https://github.com/GameplayTimeTracker/gtt-desktop/blob/rewrite/ROADMAP.md)). S1 built the
server side ([ADR 0059] to [ADR 0066]), and `gtt-common` `v0.2.1` holds the wire types and the shared rules.

Earlier docs left these points open or described them only roughly:

- `game_backup_config.cloud_sync` was planned as a per-game column with the default `false`, and nothing said how the
  user turns cloud backups on, or what happens to the snapshots that exist before the first sync.
- [ADR 0059] put the path rules, the manifest check and the retention decision into `protocol` as pure functions, and
  left the desktop's own copies in place until D1. The desktop's copies also refuse two things that the shared rules
  accept: the characters `< > " | ? *`, and the device names `COM0` and `LPT0`.
- [sync.md § Snapshots] says how a cloud restore works, not where the user starts it.
- Pairing was never tested against the real server ([ROADMAP.md], "Left open").

The desktop has no release and no users. No desktop snapshot exists that must keep working.

Items marked (lead) were decided by the lead engineer during the D1 planning, with the reason. The other items were
decided by the project owner.

## Decision

### Cloud backups: a global switch and a per-game toggle

- Settings → Cloud has a global **Cloud backups** switch. Each game has its own toggle, `game_backup_config.cloud_sync`,
  which defaults to **on**. A snapshot goes into the outbox (`snapshot.upload`) only when both are on, the account is
  `active` or `needs_reauth`, and the server has save storage.
- When the desktop first sees a server with save storage (`ServerInfo.save_storage`, [ADR 0059]), the global switch
  turns on, and a modal says so: cloud backups are now on, they can be turned off in Settings → Cloud, and each game
  has its own toggle.
- The modal belongs to the first-connect flow. (lead) It never opens while the backfill question of [ADR 0047] waits:
  the backfill question comes first, and the modal opens when it is answered. When the backfill question is answered
  already (the server got save storage later), the modal opens on its own. Reason: the user then answers one question
  at a time, and both questions are about what the new connection uploads.
- (lead) **Turning the global switch off keeps the waiting `snapshot.upload` rows.** The worker does not send them
  while the switch is off, and they do not count in "N changes waiting". Turning the switch on again sends them.
  Reason: the rows say which snapshots the user wanted in the cloud; dropping them would silently lose that, and
  keeping them costs nothing. The same holds for a game's toggle: its rows wait while it is off.
- (lead) **Turning a switch on again** (the global switch, or a game's toggle) enqueues, for each game that it affects,
  the game's newest snapshot when that snapshot is not synced and not queued. It asks nothing. Reason: the user asked
  for cloud backups just now, and the rule of decision 2 (the newest snapshot, then every new one) then holds after
  every pause too. Older snapshots made while the switch was off do not upload.
- (lead) The global switch and the facts below are columns of `cloud_accounts`, not settings, like `session_sync`.
  Reason: they belong to one server connection, and a new pairing for another user starts over.

### Existing snapshots: only the newest of each game, after one confirmation

- Only the newest snapshot of each game that exists when the global switch first turns on can upload, and every
  snapshot made after it. Nothing older uploads.
- The modal of the global switch asks once whether to upload those newest snapshots. It names the number of games and
  their total size. (lead) The size is the sum of the distinct blob sizes of those snapshots, from one query; it counts
  a blob that two of them share once and does not know which blobs the server has. Reason: it is cheap and an upper
  bound of what the upload sends.
- **Upload** enqueues them. **Not now** enqueues nothing, and only new snapshots upload. The answer is stored, so the
  modal does not come back. With no existing snapshot, the modal shows the notice alone.
- (lead) Only games whose toggle is on count, and a snapshot with the `cloud_restore` trigger never counts (below).

### The shared rules, and only those

- The desktop deletes its own copies of the path rules (`backups/paths.rs`), the retention decision
  (`backups/retention.rs`, the decision part) and the matching checks in `backups/restore.rs`. It calls the pure
  functions of `protocol::saves` instead: `validate_snapshot_path` for each path, `check_manifest` for a whole manifest,
  `snapshots_to_expire` for retention. It then refuses and keeps exactly what the server does. This brings the rules of
  [ADR 0066] to the desktop: names that are equal after NFC normalization and lower-casing conflict, and look-alike
  characters that Windows maps to a traversal are refused.
- **The two stricter rules move into `gtt-common`.** `validate_snapshot_path` refuses `< > " | ? *` and the device names
  `COM0` and `LPT0` from `v0.2.2` on. The server pins `v0.2.2` and refuses them too. Reason: Windows cannot create such
  a name, so a snapshot that holds one fails when it is restored on Windows; the server should not store what no
  Windows desktop can restore, and the desktop must not refuse more than the server.
- (lead) `protocol` also offers the folded key of a path (`path_conflict_key`), the key that `check_manifest` compares.
  The walk uses it to skip the files that clash, as it skipped the files that differ only in case before. Reason: the
  walk keeps every other file of a snapshot and skips the clashing one; `check_manifest` only reports the first
  conflict.
- **No compatibility with the old rules.** A local snapshot that breaks the new rules is refused like any other invalid
  snapshot. No migration, fallback or repair exists for snapshots made under the old rules.
- The checks that need the real disk stay in the desktop: folder handles, links and reparse points, and the save path
  check.
- The desktop's tests that describe wanted behavior stay, now as tests against the shared functions. The tests that
  only tested the old rules are gone.

### Cloud restore in the game page

- The game page has a **Cloud** section (the "game's settings" are the sections of the game page). It holds the game's
  cloud sync toggle, the game's server snapshots (newest first, paged) with their dates, triggers and sizes, and
  **Restore** on each.
- A restore downloads the snapshot, makes a local snapshot with the `cloud_restore` trigger, and then runs the normal
  local restore, with its native confirmation and its `pre_restore` snapshot.
- (lead) **A `cloud_restore` snapshot never uploads.** It gets `cloud_synced_at` when it is created. Reason: it is a copy
  of a snapshot that the server already has; uploading it would only add a second server snapshot with the same files.
  The `pre_restore` snapshot that the restore makes does upload, like any new snapshot.
- (lead) When the user declines the native dialog, the `cloud_restore` snapshot stays in the local list. Reason: it is
  a complete local backup, made with the same checks; the manual retention policy covers it, and the user can delete it.

### The add-game step

The add-game flow asks "Restore saves from an existing game?" while an account is `active`, the server has save
storage, cloud backups are on, and at least one of the user's games on the server has snapshots (`snapshot_count`
above 0). The list shows those games with `latest_snapshot_at`. Picking one maps the new game to it (`:map` with
`user_game_id`; the local `sgdb_id` is copied when the user game has one). The game page then offers the newest
snapshot in its Cloud section, once the game has a save path.

### State on the account row

(lead) Migration 0010 adds to `cloud_accounts`:

- `save_storage`: the last `ServerInfo.save_storage` that the worker read; `0` until then. The UI hides cloud backups
  while it is `0`, also offline.
- `cloud_backups`: `on` or `off`, default `off`.
- `cloud_backups_since`: when the global switch first turned on; `NULL` = never. It marks which snapshots are
  "existing" (made before it) and makes the switch turn on only once.
- `existing_snapshots_choice`: `upload` or `skip`; `NULL` = the modal is not answered.
- `uploads_paused`: `NULL`, `upload_not_allowed` or `quota_exceeded`, with `uploads_paused_at`
  ([ADR 0068]).

It also adds `game_backup_config.cloud_sync` (default `1`), `backup_snapshot.cloud_synced_at`, and `cloud_restore` to
the `trigger` CHECK of `backup_snapshot` (a table rebuild, since SQLite cannot change a CHECK). (lead) The cloud
columns come in a new migration, not by editing 0007: the developers' databases already ran 0007, and `sqlx` refuses a
changed migration. No data is converted.

### Retention in `games:resolve` and `:map`

(lead) Each resolve item and each `:map` body carries `retention`: the game's two policies from its backup config.
A game without a backup config sends none, and the server uses its defaults, which are the desktop's defaults.
Reason: the server uses the value only when the call creates the user game ([ADR 0062]); a game without a config has
no policy of its own to send.

### A server without save storage

With `save_storage: false` (an M6 server), the desktop keeps session sync and hides every cloud backup control: the
global switch, the game's Cloud section, the add-game step and the modal. No `snapshot.upload` row is written.

### The end-to-end test

A script in `gtt-desktop` starts `gtt-server` with docker compose, with its test Postgres and a data volume, and runs
the desktop core against it: it gets a device token, uploads a snapshot, commits it, lists it and restores it. It runs
locally, not in CI. Its use is in [docs/guides](../guides/).

## Consequences

- A new connection to a server with save storage backs up every game with a save path, from the next snapshot on,
  unless the user turns it off. The first sync sends at most one old snapshot per game, and only after the user said
  so.
- The desktop and the server share one set of path and retention rules. A rule change is a `gtt-common` tag, pinned by
  both. The server now refuses `< > " | ? *`, `COM0` and `LPT0` in a path, which no desktop could have uploaded.
- A Linux save folder with such names, or with two names that differ only in Unicode normalization, is backed up
  without those files; the snapshot lists them as skipped.
- The developers' databases get migration 0010; no installed desktop needs anything.

[ADR 0047]: 0047-session-sync-outbox-worker-batch-api-tombstones.md
[ADR 0059]: 0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0066]: 0066-s1-security-review-decisions.md
[ADR 0068]: 0068-the-upload-worker-and-cloud-restore.md
[ROADMAP.md]: https://github.com/GameplayTimeTracker/gtt-desktop/blob/rewrite/ROADMAP.md
[sync.md § Snapshots]: ../architecture/sync.md#snapshots
