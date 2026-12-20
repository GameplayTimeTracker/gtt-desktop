-- no-transaction
--
-- D1: cloud backups (ADR 0067, ADR 0068; docs/data/desktop-schema.md).
--
-- - `cloud_accounts`: the server's save storage flag, the global Cloud backups switch, its
--   one-time modal and the upload pauses. They belong to one server connection, like
--   `session_sync`.
-- - `game_backup_config.cloud_sync`: the game's toggle, on by default.
-- - `backup_snapshot`: `cloud_restore` in the `trigger` CHECK, and `cloud_synced_at`. SQLite cannot
--   change a CHECK, so the table is rebuilt and its rows are copied. No data is converted.
--
-- Why no transaction of sqlx: `backup_snapshot_file` refers to `backup_snapshot` with ON DELETE
-- CASCADE. With foreign keys on, `DROP TABLE backup_snapshot` deletes every row first and the
-- cascade would delete every snapshot file. `PRAGMA foreign_keys` cannot change inside a
-- transaction, so this script turns them off first and runs its own transaction (the procedure of
-- https://sqlite.org/lang_altertable.html#otheralter). The rename of the new table keeps the
-- reference of `backup_snapshot_file`, which names `backup_snapshot`.

PRAGMA foreign_keys = OFF;

BEGIN;

CREATE TABLE backup_snapshot_new (
    id              BLOB    NOT NULL PRIMARY KEY CHECK (length(id) = 16),
    game_id         BLOB    NOT NULL CHECK (length(game_id) = 16)
                            REFERENCES game (id) ON DELETE RESTRICT,
    -- The session that triggered an auto snapshot.
    session_id      BLOB    CHECK (session_id IS NULL OR length(session_id) = 16)
                            REFERENCES game_session (id) ON DELETE SET NULL,
    -- `cloud_restore`: the local copy of a server snapshot that a cloud restore downloads.
    trigger         TEXT    NOT NULL
                            CHECK (trigger IN ('auto', 'manual', 'pre_restore', 'cloud_restore')),
    -- 0 to 200 characters, manual snapshots only.
    note            TEXT    CHECK (note IS NULL OR (trigger = 'manual' AND length(note) <= 200)),
    file_count      INTEGER NOT NULL CHECK (file_count >= 0),
    total_size      INTEGER NOT NULL CHECK (total_size >= 0),
    -- Files the walk skipped: links, special files, invalid paths, case clashes, unreadable files.
    skipped_count   INTEGER NOT NULL DEFAULT 0 CHECK (skipped_count >= 0),
    created_at      INTEGER NOT NULL,
    -- When the server stored it; set at creation for `cloud_restore` (ADR 0067). NULL: not synced.
    cloud_synced_at INTEGER
) STRICT;

INSERT INTO backup_snapshot_new (id, game_id, session_id, trigger, note, file_count, total_size,
                                 skipped_count, created_at, cloud_synced_at)
    SELECT id, game_id, session_id, trigger, note, file_count, total_size, skipped_count,
           created_at, NULL
    FROM backup_snapshot;

DROP TABLE backup_snapshot;

ALTER TABLE backup_snapshot_new RENAME TO backup_snapshot;

CREATE INDEX backup_snapshot_game_created ON backup_snapshot (game_id, created_at);
-- `sessions_delete` sets `session_id` to NULL through the foreign key,
-- and without an index every session delete would read the whole table.
CREATE INDEX backup_snapshot_session ON backup_snapshot (session_id) WHERE session_id IS NOT NULL;

-- The game's Cloud backups toggle. A snapshot uploads only when it and
-- `cloud_accounts.cloud_backups` are on.
ALTER TABLE game_backup_config ADD COLUMN cloud_sync INTEGER NOT NULL DEFAULT 1
    CHECK (cloud_sync IN (0, 1));

-- The last `ServerInfo.save_storage` that the desktop read; 0 until then.
ALTER TABLE cloud_accounts ADD COLUMN save_storage INTEGER NOT NULL DEFAULT 0
    CHECK (save_storage IN (0, 1));
-- The global Cloud backups switch.
ALTER TABLE cloud_accounts ADD COLUMN cloud_backups TEXT NOT NULL DEFAULT 'off'
    CHECK (cloud_backups IN ('on', 'off'));
-- When the switch first turned on; NULL = never. Snapshots made before it are "existing".
ALTER TABLE cloud_accounts ADD COLUMN cloud_backups_since INTEGER;
-- The answer of the cloud backups modal; NULL = not answered.
ALTER TABLE cloud_accounts ADD COLUMN existing_snapshots_choice TEXT
    CHECK (existing_snapshots_choice IS NULL OR existing_snapshots_choice IN ('upload', 'skip'));
-- Why snapshot uploads wait (ADR 0068); NULL = not paused.
ALTER TABLE cloud_accounts ADD COLUMN uploads_paused TEXT
    CHECK (uploads_paused IS NULL OR uploads_paused IN ('upload_not_allowed', 'quota_exceeded'));
ALTER TABLE cloud_accounts ADD COLUMN uploads_paused_at INTEGER;

COMMIT;

PRAGMA foreign_keys = ON;
