//! Retention ([ADR 0029] § Policies, § When the policies run).
//!
//! The decision is the shared one of the cloud, [`protocol::saves::snapshots_to_expire`]
//! ([ADR 0067]): the desktop has none of its own. [`Backups::retention_locked`] runs it for one
//! game under the root lock, deletes the rows in one transaction, and emits `backups-changed`.
//! The blobs go with the next garbage collection ([`super::gc`]). A local snapshot is never
//! `kept` (the server's "keep" flag): every candidate has `kept: false`.
//!
//! [`stricter`], [`newly_expired`] and [`describe`] are the confirmation of a policy change, not the
//! decision. [`fewer_snapshots`] is the same for the config of an import, which its review shows.
//!
//! [ADR 0029]: ../../../../docs/decisions/0029-retention-and-blob-garbage-collection.md
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md

use std::collections::HashSet;
use std::time::Duration;

use protocol::saves::{
    GameRetention, RetentionCandidate, RetentionPolicy, RetentionRule, snapshots_to_expire,
};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::lock::{Acquired, Admission, OperationGuard, OperationKey, OperationKind};
use super::{BackupConfig, BackupFailure, Backups, SnapshotTrigger, load_config, wire_time};
use crate::error::{CoreError, CoreResult};
use crate::ids::{GameId, SnapshotId};
use crate::model::Timestamp;

/// How long `backups_config_update` waits for the root lock before it leaves the snapshots to the
/// next clean-up: the page waits for its answer. A snapshot of the same game that runs meanwhile
/// ends with a retention run of its own.
const LOCK_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(400)
} else {
    Duration::from_secs(10)
};

/// Why the snapshots that a stricter retention deletes wait for the next clean-up
/// (`backups_config_update`, [ADR 0097] § 2). The config is stored in every case.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotsWait {
    /// The user chose to keep them for now.
    Kept,
    /// Another operation on the backups root (a snapshot, a restore, a root move) took too long.
    Busy,
    /// The backups root that the user chose is missing.
    RootUnavailable,
    /// The delete failed. Nothing was deleted.
    Failed,
}

/// A limit of a config as the shared policy's `u32`. The database's CHECK keeps the limits in
/// range (1 to 1000 snapshots, 1 to 3650 days); a value outside `u32` is clamped, which keeps
/// what the value said.
fn limit(value: Option<i64>) -> Option<u32> {
    value.map(|n| u32::try_from(n.max(0)).unwrap_or(u32::MAX))
}

/// The two retention policies of a config.
pub(crate) fn retention_of(config: &BackupConfig) -> GameRetention {
    GameRetention {
        auto: RetentionPolicy {
            keep_last: limit(config.auto_keep_last),
            keep_days: limit(config.auto_keep_days),
            rule: config.auto_keep_rule.into(),
        },
        manual: RetentionPolicy {
            keep_last: limit(config.manual_keep_last),
            keep_days: limit(config.manual_keep_days),
            rule: config.manual_keep_rule.into(),
        },
    }
}

/// Whether `new` can delete a snapshot that `old` keeps: the change of a policy that needs the
/// native confirmation (M4 of the security review). Pure.
///
/// That is the case for a limit added where there was none (but not a second limit that `or`
/// joins to the first: that keeps more), a lower `keep_last`, a lower `keep_days`, the rule
/// changed from `or` to `and` while both limits are set, and a limit taken away while the rule
/// was `or` with both set (the other limit alone keeps fewer). It is decided
/// by testing both policies on the snapshots at the edges of every limit (rank `n - 1` and `n`,
/// age just under and just over `d` days, and very old and very far down): both policies are
/// threshold rules, so a snapshot that only `old` keeps exists if and only if one of these does.
pub(crate) fn is_stricter(old: RetentionPolicy, new: RetentionPolicy) -> bool {
    // Ranks and ages in half days, so that "just under" and "just over" a limit of `d` days
    // are whole numbers: `2d - 1` and `2d + 1`.
    let mut ranks = vec![0_i64, i64::MAX];
    let mut ages = vec![0_i64, i64::MAX];
    for policy in [old, new] {
        if let Some(n) = policy.keep_last {
            let n = i64::from(n);
            ranks.extend([n.saturating_sub(1).max(0), n]);
        }
        if let Some(days) = policy.keep_days {
            let half = i64::from(days) * 2;
            ages.extend([half.saturating_sub(1).max(0), half + 1]);
        }
    }
    // As the shared policy decides for one snapshot; ages instead of times.
    let keeps = |policy: RetentionPolicy, rank: i64, age_half_days: i64| {
        let in_last = policy.keep_last.map(|n| rank < i64::from(n));
        let in_days = policy
            .keep_days
            .map(|days| age_half_days < i64::from(days) * 2);
        match (in_last, in_days) {
            (None, None) => true,
            (Some(kept), None) | (None, Some(kept)) => kept,
            (Some(last), Some(days)) => match policy.rule {
                RetentionRule::Or => last || days,
                RetentionRule::And => last && days,
            },
        }
    };
    ranks.iter().any(|&rank| {
        ages.iter()
            .any(|&age| keeps(old, rank, age) && !keeps(new, rank, age))
    })
}

/// [`is_stricter`] for one of a game's two policies.
pub(crate) fn stricter(old: &GameRetention, new: &GameRetention) -> bool {
    is_stricter(old.auto, new.auto) || is_stricter(old.manual, new.manual)
}

/// A policy in words, for the confirmation: `keep all`, `keep the newest 5`, …
pub(crate) fn describe(policy: RetentionPolicy) -> String {
    let plural = |n: u32, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    match (policy.keep_last, policy.keep_days) {
        (None, None) => "keep every snapshot".to_owned(),
        (Some(n), None) => format!("keep the newest {}", plural(n, "snapshot", "snapshots")),
        (None, Some(days)) => format!(
            "keep the snapshots of the last {}",
            plural(days, "day", "days")
        ),
        (Some(n), Some(days)) => match policy.rule {
            RetentionRule::Or => format!(
                "keep the newest {}, and every snapshot of the last {}",
                plural(n, "snapshot", "snapshots"),
                plural(days, "day", "days")
            ),
            RetentionRule::And => format!(
                "keep the newest {}, but only those of the last {}",
                plural(n, "snapshot", "snapshots"),
                plural(days, "day", "days")
            ),
        },
    }
}

/// The snapshots of **one game** that `retention` deletes at `now`: the shared decision
/// ([`snapshots_to_expire`]), newest first.
pub(crate) fn to_delete(
    snapshots: &[RetentionCandidate],
    retention: &GameRetention,
    now: Timestamp,
) -> Vec<SnapshotId> {
    snapshots_to_expire(snapshots, retention, wire_time(now))
        .into_iter()
        .map(SnapshotId::from_uuid)
        .collect()
}

/// The snapshots of **one game** that `new` deletes at `now` and `old` keeps. What the old
/// policies delete too is no result of the change.
pub(crate) fn newly_expired(
    snapshots: &[RetentionCandidate],
    old: &GameRetention,
    new: &GameRetention,
    now: Timestamp,
) -> HashSet<SnapshotId> {
    let expired_before: HashSet<_> = to_delete(snapshots, old, now).into_iter().collect();
    to_delete(snapshots, new, now)
        .into_iter()
        .filter(|id| !expired_before.contains(id))
        .collect()
}

/// A stricter retention that an import gives a game with snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FewerSnapshots {
    /// The name that the game has now, not the one in the file: the user knows it.
    pub(crate) game_name: String,
    pub(crate) retention: GameRetention,
    /// The snapshots that the next clean-up deletes because of it.
    pub(crate) deletes: HashSet<SnapshotId>,
}

/// What `new` changes for the snapshots of a game, against the config that it has in the database.
/// `None` when it has no snapshots, or when the new policies keep all that the old ones keep. A
/// game without a config has no policies: every snapshot stays, so any limit is stricter.
pub(crate) async fn fewer_snapshots(
    conn: &mut SqliteConnection,
    game_id: GameId,
    new: &BackupConfig,
    now: Timestamp,
) -> CoreResult<Option<FewerSnapshots>> {
    let snapshots = snapshots_of(&mut *conn, game_id).await?;
    if snapshots.is_empty() {
        return Ok(None);
    }
    let old = load_config(&mut *conn, game_id).await?.map_or(
        GameRetention {
            auto: RetentionPolicy::KEEP_ALL,
            manual: RetentionPolicy::KEEP_ALL,
        },
        |config| retention_of(&config),
    );
    let retention = retention_of(new);
    if !stricter(&old, &retention) {
        return Ok(None);
    }
    let game_name = sqlx::query_scalar("SELECT name FROM game WHERE id = ?1")
        .bind(game_id)
        .fetch_one(conn)
        .await?;
    Ok(Some(FewerSnapshots {
        game_name,
        retention,
        deletes: newly_expired(&snapshots, &old, &retention, now),
    }))
}

#[derive(sqlx::FromRow)]
struct Row {
    id: SnapshotId,
    trigger: String,
    created_at: i64,
}

/// The snapshots of a game, as retention sees them. None is `kept`.
pub(crate) async fn snapshots_of(
    conn: &mut SqliteConnection,
    game_id: GameId,
) -> CoreResult<Vec<RetentionCandidate>> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT id, trigger, created_at FROM backup_snapshot WHERE game_id = ?1")
            .bind(game_id)
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|row| RetentionCandidate {
            id: row.id.as_uuid(),
            trigger: SnapshotTrigger::parse(&row.trigger).into(),
            created_at: wire_time(row.created_at),
            kept: false,
        })
        .collect())
}

/// Deletes the snapshots of a game that its stored policies expire at `now`; with `only`, no other
/// than those. Returns how many it deleted. A game without a config has no policies: nothing goes.
/// Call it in a transaction, under the root lock.
async fn expire(
    conn: &mut SqliteConnection,
    game_id: GameId,
    now: Timestamp,
    only: Option<&HashSet<SnapshotId>>,
) -> CoreResult<usize> {
    let Some(config) = load_config(conn, game_id).await? else {
        return Ok(0);
    };
    let snapshots = snapshots_of(conn, game_id).await?;
    let mut ids = to_delete(&snapshots, &retention_of(&config), now);
    if let Some(only) = only {
        ids.retain(|id| only.contains(id));
    }
    for id in &ids {
        sqlx::query("DELETE FROM backup_snapshot WHERE id = ?1")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(ids.len())
}

impl Backups {
    /// Runs the retention policies of one game, deleted or not, under the root lock (`_guard`):
    /// deletes the snapshots that [`to_delete`] names, in one transaction, and emits
    /// `backups-changed` when it deleted any. Returns how many it deleted. A game without a
    /// config has no policies: nothing is deleted. The caller runs garbage collection after it.
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub(crate) async fn retention_locked(
        &self,
        _guard: &OperationGuard,
        game_id: GameId,
        now: Timestamp,
    ) -> CoreResult<usize> {
        let deleted = crate::games::write_tx(&self.pool, async |conn: &mut SqliteConnection| {
            expire(conn, game_id, now, None).await
        })
        .await?;
        if deleted > 0 {
            tracing::info!(%game_id, deleted, "retention deleted snapshots");
            self.emit_changed(game_id);
        }
        Ok(deleted)
    }

    /// Deletes the snapshots that the retention question `counted`, after its answer **Save and
    /// delete now** and after the new config is stored ([ADR 0097] § 2), then runs GC step 1.
    ///
    /// The decision runs again under the root lock, with the stored policies and the snapshots of
    /// now, and a snapshot goes only when it is in both lists. One that became old, or was made,
    /// while the question was open therefore stays for the next clean-up, and so does one that the
    /// policies keep again. The newest snapshot of the game never goes (the shared decision).
    /// All of them go in one transaction, or none.
    ///
    /// Returns how many of the counted snapshots are gone. That includes those that a clean-up
    /// deleted while this waited for the lock: a snapshot of the game that ran meanwhile ends with
    /// a retention run, which already used the new policies.
    ///
    /// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
    pub(super) async fn delete_counted(
        &self,
        game_id: GameId,
        counted: &HashSet<SnapshotId>,
    ) -> Result<usize, SnapshotsWait> {
        let waits = |error: &CoreError| {
            tracing::warn!(
                %game_id,
                code = error.code(),
                "the snapshots of a stricter retention wait for the next clean-up"
            );
            let is = |failure: BackupFailure| error.code() == CoreError::from(failure).code();
            if is(BackupFailure::Busy) {
                SnapshotsWait::Busy
            } else if is(BackupFailure::RootUnavailable) {
                SnapshotsWait::RootUnavailable
            } else {
                SnapshotsWait::Failed
            }
        };
        let key = OperationKey::game(game_id, OperationKind::Retention);
        let acquired =
            tokio::time::timeout(LOCK_WAIT, self.lock.acquire(key, Admission::Refuse)).await;
        let guard = match acquired {
            Ok(Ok(Acquired::Run(guard))) => guard,
            // `Refuse` never joins.
            Ok(Ok(Acquired::Joined)) | Err(_) => {
                return Err(waits(&BackupFailure::Busy.into()));
            }
            Ok(Err(error)) => return Err(waits(&error)),
        };
        // Without the root the blobs cannot go, so the snapshots stay too. A root move needs the
        // lock, so the answer holds until the end.
        self.root().await.map_err(|error| waits(&error))?;
        let (deleted, gone) =
            crate::games::write_tx(&self.pool, async |conn: &mut SqliteConnection| {
                let deleted = expire(conn, game_id, crate::db::now(), Some(counted)).await?;
                let left = snapshots_of(conn, game_id)
                    .await?
                    .iter()
                    .filter(|snapshot| counted.contains(&SnapshotId::from_uuid(snapshot.id)))
                    .count();
                Ok((deleted, counted.len().saturating_sub(left)))
            })
            .await
            .map_err(|error| waits(&error))?;
        if deleted > 0 {
            tracing::info!(%game_id, deleted, "a stricter retention deleted snapshots");
            self.emit_changed(game_id);
        }
        // The rows are gone. Blobs that stay go with the next garbage collection.
        if let Err(error) = self.gc_db_locked(&guard).await {
            tracing::warn!(code = error.code(), "garbage collection failed");
        }
        Ok(gone)
    }

    /// Retention for one game and then GC step 1, under the root lock: after a new snapshot of
    /// the game. Failures are logged; the snapshot stays. A restore calls it after its
    /// `pre_restore` snapshot once it no longer reads blobs.
    pub(crate) async fn retention_after_snapshot(&self, guard: &OperationGuard, game_id: GameId) {
        if let Err(error) = self
            .retention_locked(guard, game_id, crate::db::now())
            .await
        {
            tracing::warn!(%game_id, code = error.code(), "retention failed");
        }
        if let Err(error) = self.gc_db_locked(guard).await {
            tracing::warn!(code = error.code(), "garbage collection failed");
        }
    }

    /// Retention for every game that has a snapshot, soft-deleted games too, under the root lock.
    /// A failure for one game is logged, and the others still run. Returns how many snapshots
    /// it deleted.
    pub(crate) async fn retention_all_locked(
        &self,
        guard: &OperationGuard,
        now: Timestamp,
    ) -> CoreResult<usize> {
        let games: Vec<GameId> = {
            let mut conn = self.pool.acquire().await?;
            sqlx::query_scalar("SELECT DISTINCT game_id FROM backup_snapshot")
                .fetch_all(&mut *conn)
                .await?
        };
        let mut deleted = 0;
        for game_id in games {
            match self.retention_locked(guard, game_id, now).await {
                Ok(count) => deleted += count,
                Err(error) => tracing::warn!(
                    %game_id,
                    code = error.code(),
                    "retention failed for a game"
                ),
            }
        }
        Ok(deleted)
    }
}
