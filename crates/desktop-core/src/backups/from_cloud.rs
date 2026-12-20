//! The local half of a cloud restore ([ADR 0068] § Downloads under the root lock): the root lock
//! while the blobs download, the blobs that the store lacks, the `.tmp` files of the downloads,
//! and the `cloud_restore` snapshot. The network half is [`crate::cloud::Cloud::cloud_restore`].
//!
//! A [`CloudRestoreHold`] holds the root lock (kind restore, refused while a restore of the game
//! waits or runs), so no GC, snapshot, restore or root move runs while the blobs download. It
//! ends in one of two ways:
//!
//! - [`CloudRestoreHold::commit`] inserts the snapshot, its files and the rows of the new blobs in
//!   one transaction, and only then lets the lock go: GC deletes blob files without a row, so a
//!   downloaded blob gets its row before GC can run.
//! - [`CloudRestoreHold::abort`] removes the blobs that it stored and that have no row, so a
//!   failed restore stores nothing. A [`PartialBlob`] that is dropped removes its `.tmp` file.
//!
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::Ordering;

use super::blobs::{BlobStore, PartialBlob};
use super::lock::{Acquired, Admission, OperationGuard, OperationKey, OperationKind};
use super::snapshot::{Snapshot, SnapshotFile, insert_cloud_restore};
use super::{BackupFailure, Backups, blocking};
use crate::error::{CoreError, CoreResult};
use crate::ids::GameId;

/// The root lock of a cloud restore, with the prepared blob store and what was stored.
#[derive(Debug)]
#[must_use = "commit or abort the hold"]
pub(crate) struct CloudRestoreHold {
    backups: Backups,
    guard: OperationGuard,
    game_id: GameId,
    store: BlobStore,
    /// The blobs that this restore stored, with their sizes.
    stored: HashMap<String, i64>,
}

impl Backups {
    /// The checks of a restore before any download: the game exists and is not deleted, has a
    /// config, and does not run.
    ///
    /// # Errors
    ///
    /// `game.not_found`, `backups.no_config`, `backups.game_running`.
    pub(crate) async fn cloud_restore_check(&self, game_id: GameId) -> CoreResult<()> {
        {
            let mut conn = self.pool.acquire().await?;
            super::require_game(&mut conn, game_id).await?;
        }
        self.game_and_config(game_id).await?;
        self.refuse_running(game_id).await
    }

    /// Whether the backups are shutting down: a download stops.
    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Takes the root lock for a cloud restore of the game, checks the game again under it
    /// ([`cloud_restore_check`](Self::cloud_restore_check)), and prepares the blob store.
    ///
    /// # Errors
    ///
    /// `backups.busy` while a restore of the game waits or runs; the errors of
    /// [`cloud_restore_check`](Self::cloud_restore_check); `backups.root_unavailable`; the errors
    /// of [`BlobStore::prepare`].
    pub(crate) async fn begin_cloud_restore(
        &self,
        game_id: GameId,
    ) -> CoreResult<CloudRestoreHold> {
        let key = OperationKey::game(game_id, OperationKind::Restore);
        let Acquired::Run(guard) = self.lock.acquire(key, Admission::Refuse).await? else {
            // `Refuse` never joins.
            return Err(BackupFailure::Busy.into());
        };
        // Again under the lock: the config may be gone, or the game started, while this waited.
        self.cloud_restore_check(game_id).await?;
        let root = self.root().await?;
        let store = blocking(move || BlobStore::prepare(&root)).await?;
        Ok(CloudRestoreHold {
            backups: self.clone(),
            guard,
            game_id,
            store,
            stored: HashMap::new(),
        })
    }
}

impl CloudRestoreHold {
    /// Of `blobs` (hash and size), those that the local store lacks: no `backup_blob` row, or no
    /// regular file of that size under its name. In the order given.
    ///
    /// # Errors
    ///
    /// `internal.database`; `backups.write_failed` when the store cannot be read.
    pub(crate) async fn missing(&self, blobs: &[(String, u64)]) -> CoreResult<Vec<(String, u64)>> {
        let hashes: Vec<&str> = blobs.iter().map(|(hash, _)| hash.as_str()).collect();
        let rows: HashSet<String> = {
            let json = serde_json::to_string(&hashes).map_err(|e| CoreError::Internal {
                detail: e.to_string(),
            })?;
            let mut conn = self.backups.pool.acquire().await?;
            sqlx::query_scalar(
                "SELECT sha256 FROM backup_blob WHERE sha256 IN (SELECT value FROM json_each(?1))",
            )
            .bind(json)
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .collect()
        };
        let with_row: Vec<(String, u64)> = blobs
            .iter()
            .filter(|(hash, _)| rows.contains(hash))
            .cloned()
            .collect();
        let store = self.store.clone();
        let present: HashSet<String> = blocking(move || {
            let open = store
                .open_folders()
                .ok_or_else(|| CoreError::from(BackupFailure::WriteFailed))?;
            let mut present = HashSet::new();
            for (hash, size) in with_row {
                let found = open
                    .open_blob_file(&hash)
                    .and_then(|file| file.metadata())
                    .is_ok_and(|metadata| metadata.is_file() && metadata.len() == size);
                if found {
                    present.insert(hash);
                }
            }
            Ok(present)
        })
        .await?;
        Ok(blobs
            .iter()
            .filter(|(hash, _)| !present.contains(hash))
            .cloned()
            .collect())
    }

    /// Starts writing the blob `sha256`: its `.tmp` file in `<aa>/`. Blocking work, on the
    /// blocking pool.
    ///
    /// # Errors
    ///
    /// `backups.write_failed`.
    pub(crate) async fn begin_blob(&self, sha256: &str) -> CoreResult<PartialBlob> {
        let store = self.store.clone();
        let sha256 = sha256.to_owned();
        blocking(move || store.begin(&sha256).map_err(|error| write_failed(&error))).await
    }

    /// Records a blob that a [`PartialBlob::finish`] stored.
    pub(crate) fn stored(&mut self, sha256: &str, size: u64) {
        self.stored
            .insert(sha256.to_owned(), i64::try_from(size).unwrap_or(i64::MAX));
    }

    /// Inserts the `cloud_restore` snapshot with `rows` and the rows of the stored blobs, in one
    /// transaction, then lets the lock go. Emits `backups-changed`. Runs no retention: nothing may
    /// expire before the user has answered the restore's dialog ([ADR 0069] § L1); the restore's
    /// own end runs it, or else the next snapshot or the daily job.
    ///
    /// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
    ///
    /// # Errors
    ///
    /// `game.not_found`; `internal.database`. The stored blobs are then removed.
    pub(crate) async fn commit(self, rows: Vec<SnapshotFile>) -> CoreResult<Snapshot> {
        #[cfg(test)]
        self.backups.pause_before_insert().await;
        let inserted =
            insert_cloud_restore(&self.backups.pool, self.game_id, rows, self.stored.clone()).await;
        let snapshot = match inserted {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.abort().await;
                return Err(error);
            }
        };
        tracing::info!(
            game_id = %self.game_id,
            files = snapshot.file_count,
            new_blobs = self.stored.len(),
            "cloud restore snapshot created"
        );
        self.backups.emit_changed(self.game_id);
        drop(self.guard);
        Ok(snapshot)
    }

    /// Removes the blobs that this restore stored and that no row names, then lets the lock go.
    /// Failures are logged: GC's full scan removes what is left.
    pub(crate) async fn abort(self) {
        if self.stored.is_empty() {
            return;
        }
        let hashes: Vec<String> = self.stored.keys().cloned().collect();
        let rows: HashSet<String> = match serde_json::to_string(&hashes) {
            Ok(json) => match self.backups.pool.acquire().await {
                Ok(mut conn) => sqlx::query_scalar(
                    "SELECT sha256 FROM backup_blob
                     WHERE sha256 IN (SELECT value FROM json_each(?1))",
                )
                .bind(json)
                .fetch_all(&mut *conn)
                .await
                .map(|rows| rows.into_iter().collect())
                .unwrap_or_else(|_| hashes.iter().cloned().collect()),
                // Unsure: keep every blob; the full scan removes what has no row.
                Err(_) => hashes.iter().cloned().collect(),
            },
            Err(_) => hashes.iter().cloned().collect(),
        };
        let store = self.store.clone();
        let removed = blocking(move || {
            let mut failed = 0_u32;
            for hash in hashes.iter().filter(|hash| !rows.contains(*hash)) {
                if store.remove(hash).is_err() {
                    failed += 1;
                }
            }
            Ok(failed)
        })
        .await;
        match removed {
            Ok(0) => {}
            Ok(failed) => tracing::warn!(failed, "some blobs of a failed cloud restore stay"),
            Err(error) => {
                tracing::warn!(
                    code = error.code(),
                    "the blobs of a failed cloud restore stay"
                );
            }
        }
        drop(self.guard);
    }
}

fn write_failed(error: &io::Error) -> CoreError {
    tracing::warn!(%error, "a cloud restore could not write a blob");
    BackupFailure::WriteFailed.into()
}
