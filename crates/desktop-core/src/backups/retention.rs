//! Retention ([ADR 0029] § Policies, § When the policies run).
//!
//! The decision is the shared one of the cloud, [`protocol::saves::snapshots_to_expire`]
//! ([ADR 0067]): the desktop has none of its own. [`Backups::retention_locked`] runs it for one
//! game under the root lock, deletes the rows in one transaction, and emits `backups-changed`.
//! The blobs go with the next garbage collection ([`super::gc`]). A local snapshot is never
//! `kept` (the server's "keep" flag): every candidate has `kept: false`.
//!
//! [`is_stricter`] and [`describe`] are the confirmation of a policy change, not the decision.
//!
//! [ADR 0029]: ../../../../docs/decisions/0029-retention-and-blob-garbage-collection.md
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md

use protocol::saves::{
    GameRetention, RetentionCandidate, RetentionPolicy, RetentionRule, snapshots_to_expire,
};
use sqlx::SqliteConnection;

use super::lock::OperationGuard;
use super::{BackupConfig, Backups, SnapshotTrigger, load_config, wire_time};
use crate::error::CoreResult;
use crate::ids::{GameId, SnapshotId};
use crate::model::Timestamp;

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
            let Some(config) = load_config(conn, game_id).await? else {
                return Ok(0);
            };
            let snapshots = snapshots_of(conn, game_id).await?;
            let ids = to_delete(&snapshots, &retention_of(&config), now);
            for id in &ids {
                sqlx::query("DELETE FROM backup_snapshot WHERE id = ?1")
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
            }
            Ok(ids.len())
        })
        .await?;
        if deleted > 0 {
            tracing::info!(%game_id, deleted, "retention deleted snapshots");
            self.emit_changed(game_id);
        }
        Ok(deleted)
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
