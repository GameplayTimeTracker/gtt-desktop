-- D2: social and pictures on the account (ADR 0090; docs/data/desktop-schema.md).
--
-- One row per account holds what the account's server said, as for `save_storage`. No build was
-- released, so no data is converted (ADR 0089 § Context).

-- The last `ServerInfo.social` and `ServerInfo.pictures` that the desktop read; 0 until then.
ALTER TABLE cloud_accounts ADD COLUMN social INTEGER NOT NULL DEFAULT 0
    CHECK (social IN (0, 1));
ALTER TABLE cloud_accounts ADD COLUMN pictures INTEGER NOT NULL DEFAULT 0
    CHECK (pictures IN (0, 1));
-- The last privacy settings that the desktop read or wrote; NULL until the first read.
ALTER TABLE cloud_accounts ADD COLUMN privacy_default TEXT
    CHECK (privacy_default IS NULL OR privacy_default IN ('public', 'private'));
ALTER TABLE cloud_accounts ADD COLUMN privacy_session TEXT
    CHECK (privacy_session IS NULL OR privacy_session IN ('off', 'on', 'until'));
-- The end of a timed private session; set exactly when `privacy_session` is 'until'.
ALTER TABLE cloud_accounts ADD COLUMN privacy_session_until INTEGER
    CHECK ((privacy_session_until IS NOT NULL) = (privacy_session IS 'until'));
-- When the desktop last stored the settings.
ALTER TABLE cloud_accounts ADD COLUMN privacy_read_at INTEGER;
-- The last time the stored settings went from private to public (the moment the desktop learned
-- it is public): a session that started at or before it is private. NULL = never.
ALTER TABLE cloud_accounts ADD COLUMN privacy_private_until INTEGER;
-- The server's picture that the local file shows; NULL = none, or not known.
ALTER TABLE cloud_accounts ADD COLUMN picture_id BLOB
    CHECK (picture_id IS NULL OR length(picture_id) = 16);

-- 1 while the presence task may have a live entry on the server for the session: set when it first
-- attempts a PUT, back to 0 when it sends the run's last DELETE. Crash recovery sends a DELETE only
-- for a session with 1. Local bookkeeping: exports and imports do not copy it.
ALTER TABLE game_session ADD COLUMN presence_sent INTEGER NOT NULL DEFAULT 0
    CHECK (presence_sent IN (0, 1));
