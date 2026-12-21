//! `sync_outbox`: the changes that wait for the sync worker ([ADR 0047]).
//!
//! **Written in the change's transaction.** The session and game writes call the hooks at the end
//! of this file with their own connection, inside their own transaction, so a change and its
//! outbox row commit together or not at all:
//!
//! | Change                                        | Kind             | Accounts                                     |
//! | --------------------------------------------- | ---------------- | -------------------------------------------- |
//! | a tracked session ends (also crash recovery)  | `session.upsert` | `active` or `needs_reauth`, `session_sync = 'on'` |
//! | a manual session is added                     | `session.upsert` | as above                                     |
//! | a session is deleted (also by a purge or a replace import) | `session.delete` | every account, any status and `session_sync` |
//! | a game is created or restored (also by an import) | `game.resolve` | `active` or `needs_reauth`              |
//! | the `sgdb_id` of a game changes               | `game.resolve`   | `active` or `needs_reauth`                   |
//! | the first pairing with a server               | `game.resolve`   | that account: every game that is not deleted |
//! | a new pairing with the same server            | `game.resolve`   | that account: every game not deleted and not mapped |
//! | a local snapshot is created (not `cloud_restore`) | `snapshot.upload` | `active` or `needs_reauth`, `save_storage`, `cloud_backups = 'on'`, and the game's `cloud_sync` |
//! | a game's `cloud_sync` turns on                | `snapshot.upload` | as above: the game's newest snapshot ([`newest_snapshots`]) |
//! | the global switch turns on                    | `snapshot.upload` | that account: the newest snapshot of each game ([`newest_snapshots`]) |
//! | the cloud backups modal is answered **Upload** | `snapshot.upload` | that account: the existing snapshots ([ADR 0067]) |
//! | the private session toggle while the server cannot be reached | `privacy.update` | that account (`active`, `social`); `entity_id` is the account's ID |
//! | a picture change that the server cannot take now | `profile.update` | the `active` account with `pictures` (`cloud::pictures`) |
//!
//! Running sessions never go in. A session of a soft-deleted game does: it waits until the game is
//! mapped. The payload of the M6 kinds is `NULL`: the worker reads the row at send time, so the
//! outbox holds no copy that can go stale. A `snapshot.upload` row starts with a `NULL` payload too;
//! the upload step stores its open uploads there (`Progress` of `sync::upload`, [ADR 0068]). A
//! `privacy.update` row holds the `PrivacyUpdate` JSON to send and the base of its compare-and-set
//! (the server's private session mode that the desktop last read, `sync::privacy`); a newer
//! toggle replaces the change and keeps the base ([`enqueue_replacing`], [ADR 0090] § Privacy), so
//! one row per account carries the newest choice.
//!
//! **Rows that wait.** A `snapshot.upload` row waits, due and untouched, while the account has no
//! save storage, its switch is off, its uploads are paused, or the game's `cloud_sync` is off
//! (`snapshot_upload_waits!`). Such a row does not count in [`count_pending`]. The rows stay, so
//! that turning a switch on again sends them ([ADR 0067]).
//!
//! **Coalescing.** One row per account, kind and entity (a unique index). Enqueuing work that is
//! already queued keeps the one row, with its attempts, and makes it due now if it was waiting.
//!
//! **Backoff.** A failed attempt moves the row to `now + min(30 s × 2^attempts, 1 h)`, with ±20 %
//! jitter ([`backoff_ms`]), where `attempts` counts the failures before this one: the first
//! failure waits about 30 s, the second about 60 s, and from the eighth on about an hour. The
//! jitter applies after the cap, so a row waits at most 72 minutes.
//!
//! [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::error::CoreResult;
use crate::ids::{CloudAccountId, GameId, OutboxEntryId, SessionId, SnapshotId};
use crate::model::Timestamp;

/// What an outbox row asks the worker to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT")]
pub enum OutboxKind {
    /// Send the session (`entity_id`) with `sessions:batch`.
    #[serde(rename = "session.upsert")]
    #[sqlx(rename = "session.upsert")]
    SessionUpsert,
    /// Delete the session (`entity_id`) on the server with `sessions:delete`.
    #[serde(rename = "session.delete")]
    #[sqlx(rename = "session.delete")]
    SessionDelete,
    /// Map the game (`entity_id`) with `games:resolve`.
    #[serde(rename = "game.resolve")]
    #[sqlx(rename = "game.resolve")]
    GameResolve,
    /// Upload the local snapshot (`entity_id`) and commit it ([ADR 0068]). The payload holds the
    /// upload progress; `NULL` until the upload starts.
    ///
    /// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
    #[serde(rename = "snapshot.upload")]
    #[sqlx(rename = "snapshot.upload")]
    SnapshotUpload,
    /// Send the privacy change in the payload (a `PrivacyUpdate` with the base of its
    /// compare-and-set) with `PATCH /api/v1/me/privacy`, while the server's private session mode
    /// is still the base ([ADR 0090] § Privacy). `entity_id` is the account's ID: one row per
    /// account.
    ///
    /// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
    #[serde(rename = "privacy.update")]
    #[sqlx(rename = "privacy.update")]
    PrivacyUpdate,
    /// Send the local user's (`entity_id`) picture change that the server could not take at
    /// once ([ADR 0090] § Pictures). The payload is `{ "action": "upload", "content_type",
    /// "crop" }`, `{ "action": "pick", "picture_id" }` or `{ "action": "remove" }`, replaced by
    /// the newest change; an upload's original waits in `<data>/cloud/pending-picture`.
    ///
    /// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
    #[serde(rename = "profile.update")]
    #[sqlx(rename = "profile.update")]
    ProfileUpdate,
}

impl OutboxKind {
    /// The stored name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionUpsert => "session.upsert",
            Self::SessionDelete => "session.delete",
            Self::GameResolve => "game.resolve",
            Self::SnapshotUpload => "snapshot.upload",
            Self::PrivacyUpdate => "privacy.update",
            Self::ProfileUpdate => "profile.update",
        }
    }
}

/// A row of `sync_outbox`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct OutboxEntry {
    pub id: OutboxEntryId,
    pub cloud_account_id: CloudAccountId,
    pub kind: OutboxKind,
    /// The session or game the row is about. It may no longer exist.
    pub entity_id: Uuid,
    pub payload: Option<String>,
    /// Failed attempts so far.
    pub attempts: i64,
    pub next_attempt_at: Timestamp,
    pub last_error: Option<String>,
    pub created_at: Timestamp,
}

/// The first delay after a failure: 30 s.
pub const BACKOFF_BASE_MS: i64 = 30_000;

/// The longest delay before the jitter: 1 hour.
pub const BACKOFF_MAX_MS: i64 = 3_600_000;

/// The jitter: the delay is multiplied by a factor from `1 − JITTER` to `1 + JITTER`.
pub const BACKOFF_JITTER: f64 = 0.2;

/// The most characters of `last_error` that are kept.
const MAX_ERROR_CHARS: usize = 1000;

/// A source of jitter for the backoff. The worker uses [`SystemJitter`]; tests pass a fixed value.
pub trait Jitter: Send + Sync {
    /// A number from 0 to 1. 0 is the shortest delay (−20 %), 0.5 none, 1 the longest (+20 %).
    fn unit(&self) -> f64;
}

/// Random jitter from the system's random source (through a UUIDv4).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemJitter;

impl Jitter for SystemJitter {
    fn unit(&self) -> f64 {
        // The top 53 bits of 122 random ones: every value from 0 to 1 that an f64 can hold evenly.
        #[allow(clippy::cast_precision_loss)] // 53 bits fit an f64 exactly.
        let bits = (Uuid::new_v4().as_u128() >> 75) as f64;
        bits / (1_u64 << 53) as f64
    }
}

/// The delay after a failure, in milliseconds: `min(30 s × 2^attempts, 1 h)`, times a factor from
/// 0.8 to 1.2 that `unit` (0 to 1, clamped) picks. `attempts` counts the failures before this one.
#[must_use]
pub fn backoff_ms(attempts: i64, unit: f64) -> i64 {
    // 30 s × 2^7 is already past the cap.
    let base = match attempts {
        ..=0 => BACKOFF_BASE_MS,
        1..7 => (BACKOFF_BASE_MS << attempts).min(BACKOFF_MAX_MS),
        _ => BACKOFF_MAX_MS,
    };
    let factor = 1.0 - BACKOFF_JITTER + 2.0 * BACKOFF_JITTER * unit.clamp(0.0, 1.0);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    // At most 72 minutes in milliseconds: far inside both types.
    let delay = (base as f64 * factor).round() as i64;
    delay
}

/// Queues work for the account, due at `now`. Work that is already queued (the same account,
/// kind and entity) keeps its row and its attempts, and becomes due at `now` if it was later.
pub async fn enqueue(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    kind: OutboxKind,
    entity: Uuid,
    now: Timestamp,
) -> CoreResult<()> {
    sqlx::query(
        "INSERT INTO sync_outbox (id, cloud_account_id, kind, entity_id, payload, attempts,
                                  next_attempt_at, last_error, created_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 0, ?5, NULL, ?5)
         ON CONFLICT (cloud_account_id, kind, entity_id) DO UPDATE SET
             next_attempt_at = min(next_attempt_at, excluded.next_attempt_at)",
    )
    .bind(OutboxEntryId::generate())
    .bind(account)
    .bind(kind)
    .bind(entity)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Queues work with a payload for the account, due at `now`. Work that is already queued (the
/// same account, kind and entity) keeps its row and its attempts, takes the new payload, and
/// becomes due at `now` if it was later: the newest change is the one to send (`privacy.update`).
pub async fn enqueue_replacing(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    kind: OutboxKind,
    entity: Uuid,
    payload: &str,
    now: Timestamp,
) -> CoreResult<()> {
    sqlx::query(
        "INSERT INTO sync_outbox (id, cloud_account_id, kind, entity_id, payload, attempts,
                                  next_attempt_at, last_error, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, NULL, ?6)
         ON CONFLICT (cloud_account_id, kind, entity_id) DO UPDATE SET
             payload = excluded.payload,
             next_attempt_at = min(next_attempt_at, excluded.next_attempt_at)",
    )
    .bind(OutboxEntryId::generate())
    .bind(account)
    .bind(kind)
    .bind(entity)
    .bind(payload)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// The rows of `kind` for the account that are due at `now`, oldest first, at most `limit`.
pub async fn due(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    kind: OutboxKind,
    now: Timestamp,
    limit: i64,
) -> CoreResult<Vec<OutboxEntry>> {
    Ok(sqlx::query_as(
        "SELECT id, cloud_account_id, kind, entity_id, payload, attempts, next_attempt_at,
                last_error, created_at
         FROM sync_outbox
         WHERE cloud_account_id = ?1 AND kind = ?2 AND next_attempt_at <= ?3
         ORDER BY created_at, id
         LIMIT ?4",
    )
    .bind(account)
    .bind(kind)
    .bind(now)
    .bind(limit)
    .fetch_all(conn)
    .await?)
}

/// Records a failed attempt: one more attempt, the error, and the next attempt after
/// [`backoff_ms`]. Returns the new `next_attempt_at`, or `None` if the row is gone.
pub async fn mark_attempt(
    conn: &mut SqliteConnection,
    id: OutboxEntryId,
    error: &str,
    now: Timestamp,
    jitter: &dyn Jitter,
) -> CoreResult<Option<Timestamp>> {
    let attempts: Option<i64> =
        sqlx::query_scalar("SELECT attempts FROM sync_outbox WHERE id = ?1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(attempts) = attempts else {
        return Ok(None);
    };
    let next = now.saturating_add(backoff_ms(attempts, jitter.unit()));
    let error: String = error.chars().take(MAX_ERROR_CHARS).collect();
    sqlx::query(
        "UPDATE sync_outbox SET attempts = attempts + 1, next_attempt_at = ?2, last_error = ?3
         WHERE id = ?1",
    )
    .bind(id)
    .bind(next)
    .bind(error)
    .execute(conn)
    .await?;
    Ok(Some(next))
}

/// Deletes rows (sent, or refused for good). Returns how many were there.
pub async fn delete(conn: &mut SqliteConnection, ids: &[OutboxEntryId]) -> CoreResult<u64> {
    let mut deleted = 0;
    for id in ids {
        deleted += sqlx::query("DELETE FROM sync_outbox WHERE id = ?1")
            .bind(id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
    }
    Ok(deleted)
}

/// Whether the row `o` of the account `a` waits behind a switch, a pause or a server without save
/// storage ([ADR 0068] § Rows that wait): a `snapshot.upload` row while the account has no save
/// storage, its global switch is off, its uploads are paused, or the game of the snapshot has
/// `cloud_sync` off. A snapshot whose game has no config (it was cleared) does not wait for a
/// toggle: the row was written while the toggle was on. SQL, with the aliases `o`
/// (`sync_outbox`) and `a` (`cloud_accounts`).
///
/// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
macro_rules! snapshot_upload_waits {
    () => {
        "(o.kind = 'snapshot.upload'
          AND (a.save_storage = 0 OR a.cloud_backups = 'off' OR a.uploads_paused IS NOT NULL
               OR EXISTS (SELECT 1 FROM backup_snapshot AS ws
                          JOIN game_backup_config AS wc ON wc.game_id = ws.game_id
                          WHERE ws.id = o.entity_id AND wc.cloud_sync = 0)))"
    };
}

/// The rows that wait for the account, due or not ("N changes waiting"), without the rows that
/// wait behind a switch or a pause (`snapshot_upload_waits!`).
pub async fn count_pending(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
) -> CoreResult<i64> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT count(*) FROM sync_outbox AS o
         JOIN cloud_accounts AS a ON a.id = o.cloud_account_id
         WHERE o.cloud_account_id = ?1 AND NOT ",
        snapshot_upload_waits!()
    ))
    .bind(account)
    .fetch_one(conn)
    .await?)
}

/// Every row of the account, also those that wait behind a switch: what **Forget server** and a
/// replacing pairing drop, for their native dialogs.
pub async fn count_all(conn: &mut SqliteConnection, account: CloudAccountId) -> CoreResult<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM sync_outbox WHERE cloud_account_id = ?1")
            .bind(account)
            .fetch_one(conn)
            .await?,
    )
}

// The hooks of the writes that reach the cloud. Each runs in the caller's transaction.

/// The accounts that take changes: `active` or `needs_reauth`, and with `sessions` also
/// `session_sync = 'on'`.
async fn queuing_accounts(
    conn: &mut SqliteConnection,
    sessions: bool,
) -> CoreResult<Vec<CloudAccountId>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM cloud_accounts
         WHERE status IN ('active', 'needs_reauth') AND (?1 = 0 OR session_sync = 'on')
         ORDER BY created_at, id",
    )
    .bind(sessions)
    .fetch_all(conn)
    .await?)
}

/// Sessions ended (the tracker's end, crash recovery, a manual session): `session.upsert` for
/// every account that takes sessions. The caller passes only ended sessions.
pub(crate) async fn sessions_ended(
    conn: &mut SqliteConnection,
    sessions: &[SessionId],
    now: Timestamp,
) -> CoreResult<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    for account in queuing_accounts(conn, true).await? {
        for session in sessions {
            enqueue(
                conn,
                account,
                OutboxKind::SessionUpsert,
                session.as_uuid(),
                now,
            )
            .await?;
        }
    }
    Ok(())
}

/// Sessions deleted: their pending `session.upsert` rows go, and a `session.delete` goes in for
/// every account, in any status and with either `session_sync` value. An earlier attempt of the
/// upsert may have reached the server, so the tombstone is always written ([ADR 0047]).
///
/// [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
pub(crate) async fn sessions_deleted(
    conn: &mut SqliteConnection,
    sessions: &[SessionId],
    now: Timestamp,
) -> CoreResult<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    let accounts: Vec<CloudAccountId> =
        sqlx::query_scalar("SELECT id FROM cloud_accounts ORDER BY created_at, id")
            .fetch_all(&mut *conn)
            .await?;
    if accounts.is_empty() {
        return Ok(());
    }
    for session in sessions {
        sqlx::query("DELETE FROM sync_outbox WHERE kind = ?1 AND entity_id = ?2")
            .bind(OutboxKind::SessionUpsert)
            .bind(session.as_uuid())
            .execute(&mut *conn)
            .await?;
        for account in &accounts {
            enqueue(
                conn,
                *account,
                OutboxKind::SessionDelete,
                session.as_uuid(),
                now,
            )
            .await?;
        }
    }
    Ok(())
}

/// A game created or restored: `game.resolve` for every account that takes changes ([ADR 0045]
/// § When the desktop resolves).
///
/// [ADR 0045]: ../../../../docs/decisions/0045-game-identity-and-mapping.md
pub(crate) async fn game_needs_resolve(
    conn: &mut SqliteConnection,
    game: GameId,
    now: Timestamp,
) -> CoreResult<()> {
    for account in queuing_accounts(conn, false).await? {
        enqueue(conn, account, OutboxKind::GameResolve, game.as_uuid(), now).await?;
    }
    Ok(())
}

/// The game's `sgdb_id` changed: `game.resolve` for every account that takes changes, mapped or
/// not ([ADR 0045]). A mapped game is remapped by the server; an unmapped game that waited for a
/// decision gets a new chance with the new ID.
///
/// [ADR 0045]: ../../../../docs/decisions/0045-game-identity-and-mapping.md
pub(crate) async fn game_sgdb_id_changed(
    conn: &mut SqliteConnection,
    game: GameId,
    now: Timestamp,
) -> CoreResult<()> {
    game_needs_resolve(conn, game, now).await
}

/// A pairing: `game.resolve` for the account and every game that is not deleted, or with
/// `unmapped_only` (a new pairing with the same server, whose mappings stay) every such game
/// that the account has not mapped. Returns how many rows were queued.
pub(crate) async fn games_on_pairing(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    unmapped_only: bool,
    now: Timestamp,
) -> CoreResult<usize> {
    let games: Vec<GameId> = sqlx::query_scalar(
        "SELECT g.id FROM game AS g
         WHERE g.is_deleted = 0
           AND (?2 = 0 OR NOT EXISTS (SELECT 1 FROM game_cloud_mapping AS m
                                      WHERE m.cloud_account_id = ?1 AND m.game_id = g.id))
         ORDER BY g.created_at, g.id",
    )
    .bind(account)
    .bind(unmapped_only)
    .fetch_all(&mut *conn)
    .await?;
    for game in &games {
        enqueue(conn, account, OutboxKind::GameResolve, game.as_uuid(), now).await?;
    }
    Ok(games.len())
}

/// A game purged: its pending `game.resolve` rows go. Its mappings go by cascade, and its
/// sessions' tombstones come from [`sessions_deleted`].
pub(crate) async fn game_purged(conn: &mut SqliteConnection, game: GameId) -> CoreResult<()> {
    sqlx::query("DELETE FROM sync_outbox WHERE kind = ?1 AND entity_id = ?2")
        .bind(OutboxKind::GameResolve)
        .bind(game.as_uuid())
        .execute(conn)
        .await?;
    Ok(())
}

// Snapshot uploads ([ADR 0067]).

/// Queues work for the account unless the same work is queued: an existing row keeps its
/// attempts, its payload (the upload progress) and its `next_attempt_at`. Returns whether a row
/// was written.
async fn enqueue_if_absent(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    kind: OutboxKind,
    entity: Uuid,
    now: Timestamp,
) -> CoreResult<bool> {
    let inserted = sqlx::query(
        "INSERT INTO sync_outbox (id, cloud_account_id, kind, entity_id, payload, attempts,
                                  next_attempt_at, last_error, created_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 0, ?5, NULL, ?5)
         ON CONFLICT (cloud_account_id, kind, entity_id) DO NOTHING",
    )
    .bind(OutboxEntryId::generate())
    .bind(account)
    .bind(kind)
    .bind(entity)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(inserted > 0)
}

/// Queues `snapshot.upload` for each snapshot, oldest first, unless it is queued already.
/// Returns how many rows were written.
pub(crate) async fn enqueue_snapshots(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    snapshots: &[SnapshotId],
    now: Timestamp,
) -> CoreResult<u32> {
    let mut queued: u32 = 0;
    for snapshot in snapshots {
        if enqueue_if_absent(
            conn,
            account,
            OutboxKind::SnapshotUpload,
            snapshot.as_uuid(),
            now,
        )
        .await?
        {
            queued = queued.saturating_add(1);
        }
    }
    Ok(queued)
}

/// The accounts that take snapshots: `active` or `needs_reauth`, with save storage and the
/// global switch on ([ADR 0067]).
async fn snapshot_accounts(conn: &mut SqliteConnection) -> CoreResult<Vec<CloudAccountId>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM cloud_accounts
         WHERE status IN ('active', 'needs_reauth') AND save_storage = 1 AND cloud_backups = 'on'
         ORDER BY created_at, id",
    )
    .fetch_all(conn)
    .await?)
}

/// A local snapshot was inserted (in the caller's transaction): `snapshot.upload` for every
/// account that takes snapshots, when the game's config has `cloud_sync` on. A `cloud_restore`
/// snapshot never uploads; the caller does not call this for one. Returns whether a row was
/// written.
pub(crate) async fn snapshot_created(
    conn: &mut SqliteConnection,
    snapshot: SnapshotId,
    game: GameId,
    now: Timestamp,
) -> CoreResult<bool> {
    let toggle_on: Option<bool> =
        sqlx::query_scalar("SELECT cloud_sync FROM game_backup_config WHERE game_id = ?1")
            .bind(game)
            .fetch_optional(&mut *conn)
            .await?;
    if toggle_on != Some(true) {
        return Ok(false);
    }
    let mut queued = false;
    for account in snapshot_accounts(conn).await? {
        queued |= enqueue_if_absent(
            conn,
            account,
            OutboxKind::SnapshotUpload,
            snapshot.as_uuid(),
            now,
        )
        .await?;
    }
    Ok(queued)
}

/// The newest snapshot of each game that is not deleted and has `cloud_sync` on (only `game`,
/// when given), when that snapshot is not synced, is not a `cloud_restore` snapshot, and has no
/// `snapshot.upload` row of the account: what a switch that turns on again uploads ([ADR 0067]).
/// Oldest first.
pub(crate) async fn newest_snapshots(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    game: Option<GameId>,
) -> CoreResult<Vec<SnapshotId>> {
    Ok(sqlx::query_scalar(
        "SELECT s.id FROM backup_snapshot AS s
         JOIN game AS g ON g.id = s.game_id AND g.is_deleted = 0
         JOIN game_backup_config AS c ON c.game_id = s.game_id AND c.cloud_sync = 1
         WHERE (?2 IS NULL OR s.game_id = ?2)
           AND s.id = (SELECT n.id FROM backup_snapshot AS n WHERE n.game_id = s.game_id
                       ORDER BY n.created_at DESC, n.id DESC LIMIT 1)
           AND s.trigger != 'cloud_restore' AND s.cloud_synced_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM sync_outbox AS o
                           WHERE o.cloud_account_id = ?1 AND o.kind = 'snapshot.upload'
                             AND o.entity_id = s.id)
         ORDER BY s.created_at, s.id",
    )
    .bind(account)
    .bind(game)
    .fetch_all(conn)
    .await?)
}

/// A game's `cloud_sync` turned on (in the caller's transaction): its newest snapshot for every
/// account that takes snapshots ([`newest_snapshots`]). Returns how many rows were written.
pub(crate) async fn game_cloud_sync_on(
    conn: &mut SqliteConnection,
    game: GameId,
    now: Timestamp,
) -> CoreResult<u32> {
    let mut queued: u32 = 0;
    for account in snapshot_accounts(conn).await? {
        let snapshots = newest_snapshots(conn, account, Some(game)).await?;
        queued = queued.saturating_add(enqueue_snapshots(conn, account, &snapshots, now).await?);
    }
    Ok(queued)
}
