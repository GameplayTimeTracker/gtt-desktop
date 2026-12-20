//! Cloud backups: the global switch and the existing snapshots ([ADR 0067]).
//!
//! - **The global switch** (`cloud_accounts.cloud_backups`) turns on by itself the first time the
//!   desktop sees a server with save storage ([`accounts::record_save_storage`]), and the user
//!   turns it on and off in Settings → Cloud ([`Cloud::set_cloud_backups`]). The game's toggle is
//!   `game_backup_config.cloud_sync` (`Backups::set_cloud_sync`).
//! - **The existing snapshots** are the snapshots made before the switch first turned on
//!   (`cloud_backups_since`). Of each game, only the newest can upload, after the one question of
//!   the cloud backups modal ([`Cloud::existing_snapshots`], [`Cloud::answer_existing_snapshots`]).
//!
//! Which `snapshot.upload` rows the writes queue, and which rows wait behind a switch, is in
//! [`super::outbox`].
//!
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md

use serde::Serialize;
use sqlx::SqliteConnection;

use super::Cloud;
use super::accounts::{self, CloudBackups, ExistingSnapshotsChoice};
use super::outbox;
use crate::db;
use crate::error::{CloudFailure, CoreError, CoreResult};
use crate::ids::{CloudAccountId, SnapshotId};
use crate::model::Timestamp;

/// What the cloud backups modal shows (`Cloud::existing_snapshots`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
pub struct ExistingSnapshots {
    /// The modal waits: the same value as `cloud_backups_prompt` of `cloud_status`.
    pub waits: bool,
    /// The games whose newest existing snapshot would upload. 0: the modal shows the notice alone.
    pub games: u32,
    /// The sum of the distinct blob sizes of those snapshots, in bytes: a blob that two of them
    /// share counts once. An upper bound of what the upload sends; the server may have some.
    #[specta(type = f64)]
    pub total_size: u64,
}

/// The `existing` CTE: the snapshots of [`existing_snapshot_ids`], with `?1` = `since`. One
/// query reads them with their sizes ([`Cloud::existing_snapshots`]).
macro_rules! existing_snapshots_cte {
    () => {
        "WITH ranked AS (
             SELECT s.id, s.game_id, s.created_at, s.cloud_synced_at,
                    row_number() OVER (PARTITION BY s.game_id
                                       ORDER BY s.created_at DESC, s.id DESC) AS rank
             FROM backup_snapshot AS s
             JOIN game AS g ON g.id = s.game_id AND g.is_deleted = 0
             JOIN game_backup_config AS c ON c.game_id = s.game_id AND c.cloud_sync = 1
             WHERE s.created_at < ?1 AND s.trigger != 'cloud_restore'
         ),
         existing AS (
             SELECT id, game_id, created_at FROM ranked
             WHERE rank = 1 AND cloud_synced_at IS NULL
         )"
    };
}

/// The existing snapshots of the account whose switch first turned on at `since`: of each game
/// that is not deleted and has `cloud_sync` on, the newest snapshot made before `since` that is
/// not a `cloud_restore` snapshot, when it is not synced. Oldest first.
async fn existing_snapshot_ids(
    conn: &mut SqliteConnection,
    since: Timestamp,
) -> CoreResult<Vec<SnapshotId>> {
    Ok(sqlx::query_scalar(concat!(
        existing_snapshots_cte!(),
        " SELECT id FROM existing ORDER BY created_at, id"
    ))
    .bind(since)
    .fetch_all(conn)
    .await?)
}

impl Cloud {
    /// The account that takes changes (`active` or `needs_reauth`).
    async fn snapshot_account(&self) -> CoreResult<accounts::CloudAccount> {
        let account = self
            .current_account()
            .await?
            .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
        if !account.status.queues_changes() {
            return Err(CloudFailure::NotConnected.into());
        }
        Ok(account)
    }

    /// Turns the global **Cloud backups** switch on or off (Settings → Cloud, [ADR 0067]).
    /// Turning it on (from off) queues, for each game that is not deleted and has `cloud_sync`
    /// on, the game's newest snapshot when it is not synced, not a `cloud_restore` snapshot and
    /// not queued already; it asks nothing. That needs an account that takes changes and a server
    /// with save storage: otherwise only the switch changes. Turning it off keeps the waiting
    /// rows. Returns how many rows were queued. Emits `cloud-sync-changed`.
    ///
    /// # Errors
    ///
    /// `cloud.no_account`.
    ///
    /// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
    pub async fn set_cloud_backups(&self, on: bool) -> CoreResult<u32> {
        let account = self
            .current_account()
            .await?
            .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
        let now = db::now();
        let queued = crate::games::write_tx(self.pool(), async |conn| {
            let before =
                accounts::set_cloud_backups(conn, account.id, CloudBackups::from_bool(on), now)
                    .await?
                    .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
            let fresh = accounts::get(conn, account.id)
                .await?
                .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
            if !on
                || before == CloudBackups::On
                || !fresh.status.queues_changes()
                || !fresh.save_storage
            {
                return Ok(0);
            }
            let snapshots = outbox::newest_snapshots(conn, account.id, None).await?;
            outbox::enqueue_snapshots(conn, account.id, &snapshots, now).await
        })
        .await?;
        tracing::info!(on, queued, "cloud backups changed");
        self.emit_changed().await;
        self.events().outbox_written();
        Ok(queued)
    }

    /// What the cloud backups modal shows ([ADR 0067]): whether it waits, and the number of games
    /// and the total size of the existing snapshots that **Upload** would queue. Without the
    /// switch ever on, nothing is existing yet.
    ///
    /// # Errors
    ///
    /// `cloud.no_account`; `internal.database`.
    ///
    /// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
    pub async fn existing_snapshots(&self) -> CoreResult<ExistingSnapshots> {
        let account = self
            .current_account()
            .await?
            .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
        let waits = account.cloud_backups_prompt();
        let Some(since) = account.cloud_backups_since else {
            return Ok(ExistingSnapshots {
                waits,
                games: 0,
                total_size: 0,
            });
        };
        let mut conn = self.pool().acquire().await?;
        let (games, total_size): (i64, i64) = sqlx::query_as(concat!(
            existing_snapshots_cte!(),
            " SELECT (SELECT count(*) FROM existing),
                     (SELECT coalesce(sum(b.size), 0) FROM backup_blob AS b
                      WHERE b.sha256 IN (SELECT f.sha256 FROM backup_snapshot_file AS f
                                         JOIN existing AS e ON e.id = f.snapshot_id))"
        ))
        .bind(since)
        .fetch_one(&mut *conn)
        .await?;
        Ok(ExistingSnapshots {
            waits,
            games: u32::try_from(games).unwrap_or(u32::MAX),
            total_size: u64::try_from(total_size).unwrap_or(0),
        })
    }

    /// Answers the cloud backups modal ([ADR 0067]): **Upload** queues the existing snapshots
    /// ([`existing_snapshots`](Self::existing_snapshots)), **Not now** (`skip`) queues nothing.
    /// The answer is kept, so the modal does not come back. Returns how many rows were queued.
    /// Emits `cloud-sync-changed`.
    ///
    /// # Errors
    ///
    /// `cloud.no_account`; `cloud.not_connected` for a disconnected account.
    ///
    /// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
    pub async fn answer_existing_snapshots(
        &self,
        choice: ExistingSnapshotsChoice,
    ) -> CoreResult<u32> {
        let account = self.snapshot_account().await?;
        let now = db::now();
        let queued = crate::games::write_tx(self.pool(), async |conn| {
            accounts::set_existing_snapshots_choice(conn, account.id, choice, now).await?;
            queue_existing(conn, account.id, choice, now).await
        })
        .await?;
        tracing::info!(?choice, queued, "the cloud backups modal was answered");
        self.emit_changed().await;
        self.events().outbox_written();
        Ok(queued)
    }
}

/// The rows of an answer: with **Upload**, the existing snapshots of the account (read again in
/// the transaction).
async fn queue_existing(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    choice: ExistingSnapshotsChoice,
    now: Timestamp,
) -> CoreResult<u32> {
    if choice == ExistingSnapshotsChoice::Skip {
        return Ok(0);
    }
    let since: Option<Timestamp> =
        sqlx::query_scalar("SELECT cloud_backups_since FROM cloud_accounts WHERE id = ?1")
            .bind(account)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    let Some(since) = since else {
        return Ok(0);
    };
    let snapshots = existing_snapshot_ids(conn, since).await?;
    outbox::enqueue_snapshots(conn, account, &snapshots, now).await
}
