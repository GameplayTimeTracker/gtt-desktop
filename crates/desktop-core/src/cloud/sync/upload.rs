//! The upload step of a sync run: the `snapshot.upload` rows ([ADR 0068] § The upload step,
//! [sync.md § Snapshots]).
//!
//! **Which rows.** The due rows of the account, oldest snapshot first, while the server has save
//! storage and the global switch is on, and only of games whose toggle is on and that are mapped
//! and not deleted. A row whose snapshot is gone, or is a `cloud_restore` snapshot, is dropped.
//! While uploads are paused (`uploads_paused`), the step tries one snapshot only when an hour has
//! passed since `uploads_paused_at`, at **Sync now**, and at the first run after the core starts;
//! otherwise it sends nothing.
//!
//! **One snapshot.** The stored rows go through the shared rules first ([`manifest_of`], with
//! `now` the later of the local clock and the snapshot's time, so a local clock never rejects):
//! a snapshot that breaks them is a rejection without a request. Then `blobs:check`, at most
//! [`BLOBS_CHECK_MAX_HASHES`] distinct hashes per call; each missing blob, one at a time
//! ([`Cloud::upload_blob`]); and the commit, with the snapshot's ID as `client_snapshot_id`. A
//! commit that the server stores (`201`, or `200` for a retry) sets `cloud_synced_at` and deletes
//! the row in one transaction.
//!
//! **One blob.** The row's payload ([`Progress`]) holds, per hash, the open upload, the offset
//! that the server last confirmed, its `chunk_size` and `expires_at`; it is written after the
//! create and after each chunk the server accepted. A known upload that has not expired is asked
//! `HEAD` for the real offset; one that is gone (`404`, `409`) or expired is created again, and a
//! create answers the open upload of the same hash and size when the server still has it. The
//! chunks are read from the local blob through the store's folder handles, without the root
//! lock, at most `min(chunk_size, 4 MiB)` each. A chunk that takes longer than the chunk timeout
//! (30 s) halves the chunk size for the rest of the run, down to 256 KiB; one that still times out
//! at 256 KiB stops the run as `cloud.unreachable`.
//!
//! **Bounds of one blob** ([ADR 0069] § M2). A `chunk_size` below 64 KiB is `cloud.bad_response`.
//! The `offset_mismatch` answers of one blob are counted for the run and never reset: the fifth
//! fails the row. One blob sends at most 2 × its size + 4 chunks in a run; more fails the row as
//! `cloud.bad_response`, with backoff.
//!
//! **The time budget.** No new blob and no new chunk starts after the budget (10 minutes) of the
//! step: the row stays as it is (its progress was saved after the last chunk), and the worker runs
//! again a second later, sessions first.
//!
//! **The gates are read again** ([ADR 0069] § L3): before each row and before each new blob, the
//! account's switch and save storage and the game's toggle. A row whose switch is now off waits,
//! untouched.
//!
//! **Answers** ([ADR 0068] § The failure matrix, as built):
//!
//! | Answer | Here |
//! |--------|------|
//! | no answer, `401` after a refresh, `429`, `503` (`uploads.busy`, `snapshots.busy`) | the run stops ([`ApiError::classify`]), at least `Retry-After` |
//! | `503 storage.disk_full` | the run stops, at least 600 s |
//! | `403 devices.upload_not_allowed`, `403 storage.quota_exceeded` | the pause; the rows stay; the step ends |
//! | `409 uploads.offset_mismatch` | the next chunk goes from `details.offset` (or `Upload-Offset`) |
//! | `409 uploads.not_open`, `404` of an upload | the upload is forgotten and created again |
//! | `409 uploads.too_many_open` | the row fails, with backoff |
//! | `422 uploads.hash_mismatch` | the local blob is hashed again: damaged rejects the row, intact gets one new upload in the run |
//! | `422 uploads.blob_too_large`, `422 snapshots.invalid_manifest` | the row is rejected; `created_at_in_future` (the server's clock judges) fails the row, with backoff |
//! | `422 snapshots.missing_blobs` | those blobs, and the commit again, once per run |
//! | `404` of the commit, `games.not_mapped` | the mapping is cleared and `game.resolve` queued; the row waits |
//! | anything else | the row fails, with backoff |
//!
//! A blob that cannot be read (GC or a root move took it) fails the row with backoff; the next
//! run drops the row when the snapshot is gone. A successful blob or commit ends a pause.
//!
//! [ADR 0068]: ../../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
//! [ADR 0069]: ../../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
//! [sync.md § Snapshots]: ../../../../../docs/architecture/sync.md#snapshots

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use protocol::WireTime;
use protocol::codes;
use protocol::saves::{
    BLOBS_CHECK_MAX_HASHES, BlobsCheckRequest, BlobsCheckResponse, InvalidManifestDetails,
    ManifestProblem, MissingBlobsDetails, OffsetMismatchDetails, Sha256, SnapshotCommitRequest,
    TUS_RESUMABLE_HEADER, TUS_VERSION, UPLOAD_CHUNK_SIZE, UPLOAD_CONTENT_TYPE,
    UPLOAD_OFFSET_HEADER, UploadCreateRequest, UploadCreateResponse,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use tokio::time::Instant;
use uuid::Uuid;

use super::super::url::ServerUrl;
use super::{ApiError, RunContext, RunError, Trigger};
use crate::backups::{RowsProblem, SnapshotFile, SnapshotTrigger, manifest_of, wire_time};
use crate::cloud::accounts::{self, CloudAccount, CloudBackups, UploadsPaused};
use crate::cloud::http::{Answer, Exchange, HttpError, Payload};
use crate::cloud::outbox::{self, OutboxKind};
use crate::cloud::{Cloud, RemoteId, clean_server_text, mapping, rejections};
use crate::db;
use crate::error::{CloudFailure, CoreError, CoreResult};
use crate::ids::{CloudAccountId, GameId, OutboxEntryId, SnapshotId};
use crate::model::Timestamp;

/// The smallest chunk that the halving reaches.
pub(crate) const MIN_CHUNK: u64 = 256 * 1024;

/// The most rows that one run looks at.
const MAX_ROWS_PER_RUN: i64 = 500;

/// A pause tries one snapshot again after this long.
const PAUSE_RETRY_MS: i64 = 3_600_000;

/// The least wait after `storage.disk_full`.
const DISK_FULL_WAIT: Duration = Duration::from_secs(600);

/// How soon the worker runs again after the time budget stopped the step.
pub(super) const CONTINUE_AFTER: Duration = Duration::from_secs(1);

/// The body caps of the answers: a `blobs:check` answer holds up to 1 000 hashes; a
/// `missing_blobs` answer of the commit up to one per file of a manifest of 100 000.
const CHECK_MAX_ANSWER: usize = 256 * 1024;
const COMMIT_MAX_ANSWER: usize = 8 * 1024 * 1024;

/// How often one blob is created in one run (a lost upload, a hash mismatch), and how many
/// `offset_mismatch` answers of one blob in one run it takes (counted, never reset), before the
/// row fails.
const MAX_CREATES_PER_BLOB: u32 = 3;
const MAX_MISMATCHES: u32 = 4;

/// The smallest `chunk_size` taken from the server ([ADR 0069] § M2); a smaller one is
/// `cloud.bad_response`. [`SyncTiming`](super::SyncTiming) holds it, so tests can use small
/// chunks.
///
/// [ADR 0069]: ../../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
pub(crate) const MIN_SERVER_CHUNK: u64 = 64 * 1024;

/// The most bytes that one blob sends in one run: 2 × its size and 4 chunks of the chunk size in
/// use ([ADR 0069] § M2). More fails the row (`cloud.bad_response`).
///
/// [ADR 0069]: ../../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
const fn max_sent(size: u64, chunk: u64) -> u64 {
    size.saturating_mul(2)
        .saturating_add(chunk.saturating_mul(4))
}

/// The payload of a `snapshot.upload` row: the open uploads by hash ([ADR 0068] § The upload
/// state lives in the outbox row). In JSON:
/// `{ "uploads": { "<sha256>": { "upload_id", "offset", "chunk_size", "expires_at" } } }`.
///
/// [ADR 0068]: ../../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Progress {
    #[serde(default)]
    pub(crate) uploads: BTreeMap<String, OpenUpload>,
}

/// An upload that the server opened for a blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OpenUpload {
    pub(crate) upload_id: Uuid,
    /// The offset that the server last confirmed.
    pub(crate) offset: u64,
    /// The most bytes of one `PATCH`, as the create answered.
    pub(crate) chunk_size: u64,
    pub(crate) expires_at: WireTime,
}

impl Progress {
    /// The stored payload; `NULL` or a payload that does not parse is no progress.
    pub(crate) fn parse(payload: Option<&str>) -> Self {
        payload.map_or_else(Self::default, |text| {
            serde_json::from_str(text).unwrap_or_else(|_| {
                tracing::warn!(
                    "the upload progress of an outbox row does not parse; starting over"
                );
                Self::default()
            })
        })
    }

    fn text(&self) -> Option<String> {
        if self.uploads.is_empty() {
            None
        } else {
            serde_json::to_string(self).ok()
        }
    }

    /// Forgets the upload of `hash`; returns whether there was one.
    fn forget(&mut self, hash: &Sha256) -> bool {
        self.uploads.remove(hash.as_str()).is_some()
    }
}

/// A `snapshot.upload` row that the step may send.
#[derive(Debug, sqlx::FromRow)]
struct UploadRow {
    id: OutboxEntryId,
    entity_id: Uuid,
    payload: Option<String>,
}

/// The rows of the step: see the module documentation. With `paused` the rows of an account whose
/// uploads are paused count too (the one snapshot of a pause).
async fn due_rows(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    now: Timestamp,
    paused: bool,
    limit: i64,
) -> CoreResult<Vec<UploadRow>> {
    Ok(sqlx::query_as(
        "SELECT o.id, o.entity_id, o.payload
         FROM sync_outbox AS o
         JOIN cloud_accounts AS a ON a.id = o.cloud_account_id
         LEFT JOIN backup_snapshot AS s ON s.id = o.entity_id
         WHERE o.cloud_account_id = ?1 AND o.kind = 'snapshot.upload' AND o.next_attempt_at <= ?2
           AND a.save_storage = 1 AND a.cloud_backups = 'on'
           AND (?3 = 1 OR a.uploads_paused IS NULL)
           AND (s.id IS NULL OR (
                NOT EXISTS (SELECT 1 FROM game_backup_config AS c
                            WHERE c.game_id = s.game_id AND c.cloud_sync = 0)
                AND EXISTS (SELECT 1 FROM game AS g
                            JOIN game_cloud_mapping AS m
                              ON m.game_id = g.id AND m.cloud_account_id = ?1
                            WHERE g.id = s.game_id AND g.is_deleted = 0)))
         ORDER BY s.created_at, s.id, o.created_at, o.id
         LIMIT ?4",
    )
    .bind(account)
    .bind(now)
    .bind(paused)
    .bind(limit)
    .fetch_all(conn)
    .await?)
}

/// Whether a `snapshot.upload` row can be sent now, a pause not counted as "can".
pub(super) async fn has_due_upload(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    now: Timestamp,
) -> CoreResult<bool> {
    Ok(!due_rows(conn, account, now, false, 1).await?.is_empty())
}

/// The local snapshot of a row.
#[derive(Debug, sqlx::FromRow)]
struct LocalSnapshot {
    game_id: GameId,
    trigger: String,
    created_at: Timestamp,
}

/// What became of one row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// The server stored the snapshot: `cloud_synced_at`, and the row goes.
    Committed,
    /// The snapshot is gone, or never uploads: the row goes.
    Dropped,
    /// The row went away while the step worked on it (Forget server): nothing to write.
    Abandoned,
    /// The row waits, untouched (a switch was turned off, or its game lost its mapping, meanwhile).
    Waits,
    /// Refused for good: `sync_rejection`, and the row goes.
    Rejected { code: String, message: String },
    /// The usual backoff.
    Failed(String),
    /// Uploads pause for this reason; the step ends.
    Paused(UploadsPaused),
    /// The server lost the game's mapping: clear it, queue `game.resolve`; the row waits.
    NotMapped(GameId),
    /// The time budget is over: the row stays due; the step ends.
    OutOfTime,
}

/// A refused call of the step, after the failures that stop the run.
#[derive(Debug, Clone)]
struct Refusal {
    /// `0` for an answer that does not parse.
    status: u16,
    code: Option<String>,
    details: Option<serde_json::Value>,
    upload_offset: Option<u64>,
    /// For `last_error`.
    text: String,
}

impl Refusal {
    fn is(&self, code: &str) -> bool {
        self.code.as_deref() == Some(code)
    }

    /// The pause that a `403` asks for.
    fn pause(&self) -> Option<UploadsPaused> {
        if self.status != 403 {
            return None;
        }
        match self.code.as_deref() {
            Some(codes::DEVICES_UPLOAD_NOT_ALLOWED) => Some(UploadsPaused::UploadNotAllowed),
            Some(codes::STORAGE_QUOTA_EXCEEDED) => Some(UploadsPaused::QuotaExceeded),
            _ => None,
        }
    }

    /// The answer that no route handles itself: the pause, or the usual backoff.
    fn fallback(self) -> Outcome {
        self.pause()
            .map_or(Outcome::Failed(self.text), Outcome::Paused)
    }

    fn details<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        self.details
            .as_ref()
            .and_then(|details| serde_json::from_value(details.clone()).ok())
    }

    /// `details.reason` (and `details.index`), for the rejection's message; untrusted, so cleaned
    /// of control, format (bidi) and separator characters and cut ([`clean_server_text`]).
    fn reason(&self) -> Option<String> {
        let details = self.details.as_ref()?;
        let reason = clean_server_text(details.get("reason")?.as_str()?, 100)?;
        Some(
            match details.get("index").and_then(serde_json::Value::as_u64) {
                Some(index) => format!("{reason} (file {index})"),
                None => reason,
            },
        )
    }
}

/// Sorts a failed call of the step: the failures that stop the run ([`ApiError::classify`], and
/// `storage.disk_full` with at least 600 s), or a [`Refusal`].
fn refusal(error: ApiError) -> Result<Refusal, RunError> {
    if let ApiError::Http(HttpError::Status {
        status: 503,
        code: Some(code),
        retry_after,
        ..
    }) = &error
        && code == codes::STORAGE_DISK_FULL
    {
        return Err(RunError::Wait {
            code: code.clone(),
            at_least: Some(retry_after.unwrap_or_default().max(DISK_FULL_WAIT)),
        });
    }
    match error {
        ApiError::Http(HttpError::Status {
            status,
            code,
            details,
            upload_offset,
            ..
        }) if !matches!(status, 401 | 429 | 503) => {
            // The code is the server's text: cleaned for `last_error`, which the UI shows.
            let text = code
                .as_deref()
                .and_then(|code| clean_server_text(code, 100))
                .map_or_else(
                    || format!("HTTP {status}"),
                    |code| format!("HTTP {status} {code}"),
                );
            Ok(Refusal {
                status,
                code,
                details,
                upload_offset,
                text,
            })
        }
        other => other.classify().map(|text| Refusal {
            status: 0,
            code: None,
            details: None,
            upload_offset: None,
            text,
        }),
    }
}

/// The state of one upload step.
struct Step {
    account: CloudAccountId,
    started: Instant,
    budget: Duration,
    chunk_timeout: Duration,
    /// The chunk size after halvings; the server's `chunk_size` caps it too.
    chunk_cap: u64,
    /// The account's pause, as the step left it.
    paused: Option<UploadsPaused>,
    /// The smallest `chunk_size` taken from the server.
    min_server_chunk: u64,
    /// The game of the row being sent, for the gates before each blob.
    game: Option<GameId>,
}

/// A local blob, opened through the store's handles.
struct LocalBlob {
    file: Arc<File>,
    len: u64,
}

/// The `Tus-Resumable` header of every upload route.
fn tus() -> [(&'static str, String); 1] {
    [(TUS_RESUMABLE_HEADER, TUS_VERSION.to_owned())]
}

impl Cloud {
    /// The upload step: see the module documentation.
    pub(super) async fn upload_step(
        &self,
        account: CloudAccountId,
        trigger: Trigger,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        // `server-info` may have changed the account in this run.
        let account: CloudAccount = {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            match accounts::get(&mut conn, account).await? {
                Some(account) => account,
                None => return Ok(()),
            }
        };
        if !account.save_storage || account.cloud_backups == CloudBackups::Off {
            return Ok(());
        }
        let first = {
            let mut state = self.sync_shared().lock();
            !std::mem::replace(&mut state.upload_step_ran, true)
        };
        let now = db::now();
        let probe = match account.uploads_paused {
            None => false,
            Some(reason) => {
                let hour = account
                    .uploads_paused_at
                    .is_none_or(|at| now.saturating_sub(at) >= PAUSE_RETRY_MS);
                if !(trigger == Trigger::Manual || first || hour) {
                    return Ok(());
                }
                tracing::info!(?reason, "snapshot uploads are paused; trying one snapshot");
                true
            }
        };
        let rows = {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            due_rows(&mut conn, account.id, now, probe, MAX_ROWS_PER_RUN).await?
        };
        if rows.is_empty() {
            return Ok(());
        }
        let timing = self.timing().sync;
        let mut step = Step {
            account: account.id,
            started: Instant::now(),
            budget: timing.upload_budget,
            chunk_timeout: timing.chunk_timeout,
            chunk_cap: UPLOAD_CHUNK_SIZE,
            paused: account.uploads_paused,
            min_server_chunk: timing.min_server_chunk,
            game: None,
        };
        for row in &rows {
            let outcome = self.upload_row(row, &mut step).await?;
            if self.apply(row, outcome, &mut step, context).await? {
                break;
            }
            // A pause tries one snapshot; one that worked ends it, and the others go on.
            if step.paused.is_some() {
                break;
            }
        }
        Ok(())
    }

    /// Records what became of a row. Returns whether the step ends.
    async fn apply(
        &self,
        row: &UploadRow,
        outcome: Outcome,
        step: &mut Step,
        context: &mut RunContext,
    ) -> Result<bool, RunError> {
        let now = db::now();
        let snapshot = row.entity_id;
        match outcome {
            Outcome::Committed => {
                crate::games::write_tx(self.pool(), async |conn| {
                    sqlx::query("UPDATE backup_snapshot SET cloud_synced_at = ?2 WHERE id = ?1")
                        .bind(snapshot)
                        .bind(now)
                        .execute(&mut *conn)
                        .await?;
                    outbox::delete(conn, &[row.id]).await?;
                    Ok(())
                })
                .await?;
                tracing::info!(snapshot_id = %snapshot, "snapshot uploaded");
                self.emit_changed().await;
                Ok(false)
            }
            Outcome::Dropped => {
                let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
                outbox::delete(&mut conn, &[row.id]).await?;
                tracing::info!(snapshot_id = %snapshot, "the snapshot of an upload is gone or never uploads; dropped");
                Ok(false)
            }
            Outcome::Abandoned | Outcome::Waits => Ok(false),
            Outcome::Rejected { code, message } => {
                tracing::warn!(snapshot_id = %snapshot, code = %code, "a snapshot upload was refused for good");
                crate::games::write_tx(self.pool(), async |conn| {
                    rejections::insert(
                        conn,
                        step.account,
                        OutboxKind::SnapshotUpload,
                        snapshot,
                        &code,
                        Some(&message),
                        now,
                    )
                    .await?;
                    outbox::delete(conn, &[row.id]).await?;
                    Ok(())
                })
                .await?;
                Ok(false)
            }
            Outcome::Failed(text) => {
                tracing::warn!(snapshot_id = %snapshot, error = %text, "a snapshot upload failed; it is tried again later");
                super::fail_rows(self, &[row.id], &text).await?;
                context.error = Some(text);
                Ok(false)
            }
            Outcome::Paused(reason) => {
                tracing::warn!(
                    ?reason,
                    "the server refused uploads; snapshot uploads pause"
                );
                crate::games::write_tx(self.pool(), async |conn| {
                    accounts::set_uploads_paused(conn, step.account, Some(reason), now).await
                })
                .await?;
                step.paused = Some(reason);
                self.emit_changed().await;
                Ok(true)
            }
            Outcome::NotMapped(game) => {
                crate::games::write_tx(self.pool(), async |conn| {
                    if mapping::clear(conn, step.account, game).await? {
                        tracing::info!(game_id = %game, "the server lost the game's mapping; resolving it again");
                    }
                    outbox::enqueue(conn, step.account, OutboxKind::GameResolve, game.as_uuid(), now)
                        .await
                })
                .await?;
                context.queued = true;
                Ok(false)
            }
            Outcome::OutOfTime => {
                tracing::info!("the upload step used its time; the next run goes on");
                context.more_uploads = true;
                Ok(true)
            }
        }
    }

    /// A blob or a commit went through: a pause ends ([ADR 0068] § The pause).
    ///
    /// [ADR 0068]: ../../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
    async fn uploads_work(&self, step: &mut Step) -> Result<(), RunError> {
        if step.paused.take().is_some() {
            crate::games::write_tx(self.pool(), async |conn| {
                accounts::set_uploads_paused(conn, step.account, None, db::now()).await
            })
            .await?;
            tracing::info!("an upload went through; snapshot uploads resume");
            self.emit_changed().await;
        }
        Ok(())
    }

    /// One row: see the module documentation.
    async fn upload_row(&self, row: &UploadRow, step: &mut Step) -> Result<Outcome, RunError> {
        let id = SnapshotId::from_uuid(row.entity_id);
        let loaded = {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            load(&mut conn, step.account, id).await?
        };
        let (snapshot, files, user_game) = match loaded {
            Loaded::Gone => return Ok(Outcome::Dropped),
            Loaded::Waits => return Ok(Outcome::Waits),
            Loaded::Ready {
                snapshot,
                files,
                user_game,
            } => (snapshot, files, user_game),
        };
        let trigger = SnapshotTrigger::parse(&snapshot.trigger);
        if trigger == SnapshotTrigger::CloudRestore {
            return Ok(Outcome::Dropped);
        }
        step.game = Some(snapshot.game_id);
        // A local clock never rejects: only the server's clock judges `created_at`.
        let now = db::now().max(snapshot.created_at);
        let manifest = match manifest_of(snapshot.created_at, &files, now) {
            Ok(manifest) => manifest,
            Err(problem) => return Ok(local_rejection(problem)),
        };
        // The distinct blobs, in the manifest's order, with their sizes.
        let mut seen = HashSet::new();
        let blobs: Vec<(Sha256, u64)> = manifest
            .iter()
            .filter(|file| seen.insert(file.sha256.clone()))
            .map(|file| (file.sha256.clone(), file.size))
            .collect();
        let mut progress = Progress::parse(row.payload.as_deref());

        let mut missing = Vec::new();
        for chunk in blobs.chunks(BLOBS_CHECK_MAX_HASHES) {
            let hashes = chunk.iter().map(|(hash, _)| hash.clone()).collect();
            match self.blobs_check(hashes, step).await {
                Ok(answer) => missing.extend(answer),
                Err(error) => return Ok(refusal(error)?.fallback()),
            }
        }
        // Only what was asked, once each.
        let missing: Vec<(Sha256, u64)> = blobs
            .iter()
            .filter(|(hash, _)| missing.contains(hash))
            .cloned()
            .collect();
        // An open upload of a blob that the server has meanwhile is of no use.
        let stale: Vec<String> = progress
            .uploads
            .keys()
            .filter(|hash| !missing.iter().any(|(m, _)| m.as_str() == hash.as_str()))
            .cloned()
            .collect();
        if !stale.is_empty() {
            for hash in &stale {
                progress.uploads.remove(hash);
            }
            if !self.save_progress(row.id, &progress).await? {
                return Ok(Outcome::Abandoned);
            }
        }
        tracing::debug!(
            snapshot_id = %id,
            files = manifest.len(),
            blobs = blobs.len(),
            missing = missing.len(),
            "uploading a snapshot"
        );
        for (hash, size) in &missing {
            if let Some(outcome) = self
                .upload_blob(row.id, &mut progress, hash, *size, step)
                .await?
            {
                return Ok(outcome);
            }
        }

        let request = SnapshotCommitRequest {
            client_snapshot_id: id.as_uuid(),
            created_at: wire_time(snapshot.created_at),
            trigger: trigger.into(),
            files: manifest,
        };
        let mut again = false;
        loop {
            let refused = match self.commit(user_game, &request, step).await {
                Ok(()) => {
                    self.uploads_work(step).await?;
                    return Ok(Outcome::Committed);
                }
                Err(error) => refusal(error)?,
            };
            if refused.is(codes::SNAPSHOTS_MISSING_BLOBS) && !again {
                again = true;
                let named: Vec<Sha256> = refused
                    .details::<MissingBlobsDetails>()
                    .map(|d| d.missing)
                    .unwrap_or_default();
                let named: Vec<(Sha256, u64)> = blobs
                    .iter()
                    .filter(|(hash, _)| named.contains(hash))
                    .cloned()
                    .collect();
                if named.is_empty() {
                    return Ok(Outcome::Failed(refused.text));
                }
                tracing::info!(snapshot_id = %id, blobs = named.len(), "the commit misses blobs; uploading them");
                for (hash, size) in &named {
                    if let Some(outcome) = self
                        .upload_blob(row.id, &mut progress, hash, *size, step)
                        .await?
                    {
                        return Ok(outcome);
                    }
                }
                continue;
            }
            if refused.status == 422 && refused.is(codes::SNAPSHOTS_INVALID_MANIFEST) {
                let future = refused
                    .details::<InvalidManifestDetails>()
                    .is_some_and(|d| d.reason == ManifestProblem::CreatedAtInFuture);
                if future {
                    // The clocks disagree for now: tried again later, never refused for good.
                    tracing::warn!(snapshot_id = %id, "the server finds the snapshot's time in the future; tried again later");
                    return Ok(Outcome::Failed(format!(
                        "{}: created_at_in_future",
                        refused.text
                    )));
                }
                let reason = refused
                    .reason()
                    .unwrap_or_else(|| "no reason given".to_owned());
                return Ok(Outcome::Rejected {
                    code: codes::SNAPSHOTS_INVALID_MANIFEST.to_owned(),
                    message: format!("The server refused the snapshot: {reason}"),
                });
            }
            if refused.status == 404 || refused.is(codes::GAMES_NOT_MAPPED) {
                return Ok(Outcome::NotMapped(snapshot.game_id));
            }
            return Ok(refused.fallback());
        }
    }

    /// One missing blob: see the module documentation. `None` when the server has it now.
    async fn upload_blob(
        &self,
        row: OutboxEntryId,
        progress: &mut Progress,
        hash: &Sha256,
        size: u64,
        step: &mut Step,
    ) -> Result<Option<Outcome>, RunError> {
        if step.started.elapsed() >= step.budget {
            return Ok(Some(Outcome::OutOfTime));
        }
        if !self.gates_open(step).await? {
            return Ok(Some(Outcome::Waits));
        }
        let mut creates = 0_u32;
        let mut hash_retried = false;
        // For the whole blob in this run: never reset ([ADR 0069] § M2).
        let mut mismatches = 0_u32;
        let mut sent_bytes = 0_u64;
        'upload: loop {
            // The upload to go on with: a known one that the server still has, or a create.
            let known = progress
                .uploads
                .get(hash.as_str())
                .copied()
                .filter(|open| open.expires_at.unix_ms() > db::now());
            let mut open = if let Some(mut open) = known {
                match self.head(open.upload_id).await {
                    Ok(offset) if offset <= size => {
                        open.offset = offset;
                        open
                    }
                    Ok(_) => return Ok(Some(Outcome::Failed(CloudFailure::BadResponse.code()))),
                    Err(error) => {
                        let refused = refusal(error)?;
                        if !matches!(refused.status, 404 | 409) {
                            return Ok(Some(refused.fallback()));
                        }
                        tracing::debug!("the open upload is gone; creating it again");
                        progress.forget(hash);
                        if !self.save_progress(row, progress).await? {
                            return Ok(Some(Outcome::Abandoned));
                        }
                        continue 'upload;
                    }
                }
            } else {
                if progress.forget(hash) && !self.save_progress(row, progress).await? {
                    return Ok(Some(Outcome::Abandoned));
                }
                if creates >= MAX_CREATES_PER_BLOB {
                    return Ok(Some(Outcome::Failed(
                        "the upload of a blob could not be finished".to_owned(),
                    )));
                }
                creates += 1;
                match self.create(hash, size).await {
                    Ok(UploadCreateResponse::Exists { .. }) => {
                        self.uploads_work(step).await?;
                        return Ok(None);
                    }
                    Ok(UploadCreateResponse::Created {
                        upload_id,
                        offset,
                        chunk_size,
                        expires_at,
                    }) => {
                        if offset > size || chunk_size < step.min_server_chunk {
                            tracing::warn!(
                                chunk_size,
                                "the server opened an upload with a chunk size below the least; refused"
                            );
                            return Ok(Some(Outcome::Failed(CloudFailure::BadResponse.code())));
                        }
                        OpenUpload {
                            upload_id,
                            offset,
                            chunk_size,
                            expires_at,
                        }
                    }
                    Err(error) => {
                        let refused = refusal(error)?;
                        if refused.status == 422 && refused.is(codes::UPLOADS_BLOB_TOO_LARGE) {
                            let message = refused.reason().map_or_else(
                                || "A file is larger than the server takes".to_owned(),
                                |reason| {
                                    format!("A file is larger than the server takes: {reason}")
                                },
                            );
                            return Ok(Some(Outcome::Rejected {
                                code: codes::UPLOADS_BLOB_TOO_LARGE.to_owned(),
                                message,
                            }));
                        }
                        if refused.status == 422 && refused.is(codes::UPLOADS_HASH_MISMATCH) {
                            // Only an empty file with another hash: the local blob is damaged.
                            return Ok(Some(self.damaged_or(hash, size, refused.text).await));
                        }
                        return Ok(Some(refused.fallback()));
                    }
                }
            };
            if open.chunk_size < step.min_server_chunk {
                // A stored upload of an older run: its chunk size is refused as a new one would be.
                return Ok(Some(Outcome::Failed(CloudFailure::BadResponse.code())));
            }
            progress.uploads.insert(hash.as_str().to_owned(), open);
            if !self.save_progress(row, progress).await? {
                return Ok(Some(Outcome::Abandoned));
            }

            if open.offset == size {
                // Every byte is there: the last answer was lost.
                match self.complete(open.upload_id).await {
                    Ok(()) => {
                        progress.forget(hash);
                        if !self.save_progress(row, progress).await? {
                            return Ok(Some(Outcome::Abandoned));
                        }
                        self.uploads_work(step).await?;
                        return Ok(None);
                    }
                    Err(error) => {
                        let refused = refusal(error)?;
                        if refused.status == 404 || refused.is(codes::UPLOADS_NOT_OPEN) {
                            progress.forget(hash);
                            continue 'upload;
                        }
                        return Ok(Some(refused.fallback()));
                    }
                }
            }

            let blob = match self.open_local_blob(hash).await {
                Ok(blob) => blob,
                Err(error) => {
                    tracing::warn!(kind = ?error.kind(), "a blob of a snapshot cannot be read");
                    return Ok(Some(Outcome::Failed(
                        "a file of the snapshot cannot be read".to_owned(),
                    )));
                }
            };
            if blob.len != size {
                return Ok(Some(damaged()));
            }
            while open.offset < size {
                // The progress was saved after the last chunk: stopping here loses nothing.
                if step.started.elapsed() >= step.budget {
                    return Ok(Some(Outcome::OutOfTime));
                }
                let cap = step.chunk_cap.min(open.chunk_size).max(1);
                let len = (size - open.offset).min(cap);
                if sent_bytes.saturating_add(len) > max_sent(size, cap) {
                    tracing::warn!(
                        size,
                        sent = sent_bytes,
                        "a blob sent more than twice its size in one run; the row fails"
                    );
                    return Ok(Some(Outcome::Failed(CloudFailure::BadResponse.code())));
                }
                let bytes = match read_chunk(Arc::clone(&blob.file), open.offset, len).await {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "a blob of a snapshot cannot be read");
                        return Ok(Some(Outcome::Failed(
                            "a file of the snapshot cannot be read".to_owned(),
                        )));
                    }
                };
                sent_bytes = sent_bytes.saturating_add(len);
                let sent = tokio::time::timeout(
                    step.chunk_timeout,
                    self.patch(open.upload_id, open.offset, &bytes, step.chunk_timeout),
                )
                .await;
                let answer = match sent {
                    Err(_) => {
                        if cap <= MIN_CHUNK {
                            tracing::warn!(chunk = cap, "a chunk timed out at the smallest size");
                            return Err(RunError::Wait {
                                code: CloudFailure::Unreachable.code(),
                                at_least: None,
                            });
                        }
                        step.chunk_cap = (cap / 2).max(MIN_CHUNK);
                        tracing::info!(
                            chunk = step.chunk_cap,
                            "a chunk timed out; smaller chunks for this run"
                        );
                        continue;
                    }
                    Ok(answer) => answer,
                };
                match answer {
                    Ok(Some(offset)) if offset > open.offset && offset <= size => {
                        open.offset = offset;
                    }
                    Ok(_) => return Ok(Some(Outcome::Failed(CloudFailure::BadResponse.code()))),
                    Err(error) => {
                        let refused = refusal(error)?;
                        if refused.is(codes::UPLOADS_OFFSET_MISMATCH) {
                            let offset = refused
                                .details::<OffsetMismatchDetails>()
                                .map(|d| d.offset)
                                .or(refused.upload_offset);
                            mismatches += 1;
                            match offset {
                                Some(offset) if offset <= size && mismatches <= MAX_MISMATCHES => {
                                    tracing::debug!(
                                        "the server has another offset; going on from it"
                                    );
                                    open.offset = offset;
                                }
                                _ => return Ok(Some(Outcome::Failed(refused.text))),
                            }
                        } else if refused.status == 404 || refused.is(codes::UPLOADS_NOT_OPEN) {
                            tracing::debug!("the upload is no longer open; creating it again");
                            progress.forget(hash);
                            if !self.save_progress(row, progress).await? {
                                return Ok(Some(Outcome::Abandoned));
                            }
                            continue 'upload;
                        } else if refused.is(codes::UPLOADS_HASH_MISMATCH) {
                            progress.forget(hash);
                            if !self.save_progress(row, progress).await? {
                                return Ok(Some(Outcome::Abandoned));
                            }
                            match self.blob_intact(hash, size).await {
                                Ok(false) => return Ok(Some(damaged())),
                                Ok(true) if !hash_retried => {
                                    tracing::info!(
                                        "the server hashed the blob differently; the local copy is intact; uploading it again"
                                    );
                                    hash_retried = true;
                                    continue 'upload;
                                }
                                Ok(true) => return Ok(Some(Outcome::Failed(refused.text))),
                                Err(_) => {
                                    return Ok(Some(Outcome::Failed(
                                        "a file of the snapshot cannot be read".to_owned(),
                                    )));
                                }
                            }
                        } else {
                            return Ok(Some(refused.fallback()));
                        }
                    }
                }
                progress.uploads.insert(hash.as_str().to_owned(), open);
                if !self.save_progress(row, progress).await? {
                    return Ok(Some(Outcome::Abandoned));
                }
            }
            progress.forget(hash);
            if !self.save_progress(row, progress).await? {
                return Ok(Some(Outcome::Abandoned));
            }
            tracing::debug!(size, "a blob was uploaded");
            self.uploads_work(step).await?;
            return Ok(None);
        }
    }

    /// For a refusal that may mean a damaged local blob: hashes it again. Damaged rejects the
    /// row; intact (or unreadable) fails it with `text`.
    async fn damaged_or(&self, hash: &Sha256, size: u64, text: String) -> Outcome {
        match self.blob_intact(hash, size).await {
            Ok(false) => damaged(),
            _ => Outcome::Failed(text),
        }
    }

    /// The gates of the row being sent, read again before a new blob ([`gates_open`]).
    async fn gates_open(&self, step: &Step) -> Result<bool, RunError> {
        let Some(game) = step.game else {
            return Ok(true);
        };
        let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
        Ok(gates_open(&mut conn, step.account, game).await?)
    }

    /// Writes the row's progress. `false` when the row is gone.
    async fn save_progress(
        &self,
        row: OutboxEntryId,
        progress: &Progress,
    ) -> Result<bool, RunError> {
        let text = progress.text();
        let updated = crate::games::write_tx(self.pool(), async |conn| {
            Ok(
                sqlx::query("UPDATE sync_outbox SET payload = ?2 WHERE id = ?1")
                    .bind(row)
                    .bind(text.as_deref())
                    .execute(conn)
                    .await?
                    .rows_affected(),
            )
        })
        .await?;
        Ok(updated > 0)
    }

    /// Opens the local blob through the store's handles, with its length.
    async fn open_local_blob(&self, hash: &Sha256) -> io::Result<LocalBlob> {
        let root = {
            let mut conn = self.pool().acquire().await.map_err(io::Error::other)?;
            crate::backups::root::read(&mut conn, self.data_folder())
                .await
                .map_err(|error| io::Error::other(error.code()))?
        };
        let hash = hash.as_str().to_owned();
        tokio::task::spawn_blocking(move || {
            let store = crate::backups::blobs::open_existing(&root)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let file = store.open_blob_file(&hash)?;
            let len = file.metadata()?.len();
            Ok(LocalBlob {
                file: Arc::new(file),
                len,
            })
        })
        .await
        .map_err(|_| io::Error::other("the blob task failed"))?
    }

    /// Hashes the local blob again ([`crate::backups::blobs::BlobReader`]): whether its content
    /// matches its name and `size`.
    async fn blob_intact(&self, hash: &Sha256, size: u64) -> io::Result<bool> {
        let root = {
            let mut conn = self.pool().acquire().await.map_err(io::Error::other)?;
            crate::backups::root::read(&mut conn, self.data_folder())
                .await
                .map_err(|error| io::Error::other(error.code()))?
        };
        let hash = hash.as_str().to_owned();
        tokio::task::spawn_blocking(move || {
            let store = crate::backups::blobs::open_existing(&root)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let mut reader = store.open_blob(&hash)?;
            io::copy(&mut reader, &mut io::sink())?;
            Ok(reader.finish().is_ok_and(|read| read == size))
        })
        .await
        .map_err(|_| io::Error::other("the hash task failed"))?
    }

    // The calls.

    /// A call of the step, with one refresh and one retry on `401`, as [`Cloud::api`].
    pub(in crate::cloud) async fn exchange(
        &self,
        exchange: &Exchange<'_>,
    ) -> Result<Answer, ApiError> {
        self.exchange_at(None, exchange).await
    }

    /// [`exchange`](Self::exchange), but only while the account is at the address `at`, also for
    /// the retry.
    pub(in crate::cloud) async fn exchange_at(
        &self,
        at: Option<&ServerUrl>,
        exchange: &Exchange<'_>,
    ) -> Result<Answer, ApiError> {
        let (server, token) = self.access_token_at(at).await.map_err(ApiError::Core)?;
        match self
            .client()
            .exchange(&server, exchange, Some(&token))
            .await
        {
            Err(error) if error.has_status(401) => {
                tracing::info!(
                    code = error.code().unwrap_or("none"),
                    "the server refused the access token; refreshing once"
                );
                drop(token);
                self.refresh().await.map_err(ApiError::Core)?;
                let (server, token) = self.access_token_at(at).await.map_err(ApiError::Core)?;
                self.client()
                    .exchange(&server, exchange, Some(&token))
                    .await
                    .map_err(ApiError::Http)
            }
            other => other.map_err(ApiError::Http),
        }
    }

    async fn blobs_check(&self, hashes: Vec<Sha256>, step: &Step) -> Result<Vec<Sha256>, ApiError> {
        let body = serde_json::to_vec(&BlobsCheckRequest { hashes })
            .map_err(|_| ApiError::Http(HttpError::BadResponse))?;
        let answer = self
            .exchange(&Exchange {
                method: Method::POST,
                path: "/api/v1/blobs:check",
                query: &[],
                headers: &[],
                body: Payload::Json(body),
                max_body: Some(CHECK_MAX_ANSWER),
                timeout: Some(step.chunk_timeout),
            })
            .await?;
        Ok(answer
            .json::<BlobsCheckResponse>()
            .map_err(ApiError::Http)?
            .missing)
    }

    async fn create(&self, hash: &Sha256, size: u64) -> Result<UploadCreateResponse, ApiError> {
        let body = serde_json::to_vec(&UploadCreateRequest {
            sha256: hash.clone(),
            size,
        })
        .map_err(|_| ApiError::Http(HttpError::BadResponse))?;
        let headers = tus();
        let answer = self
            .exchange(&Exchange {
                method: Method::POST,
                path: "/api/v1/uploads",
                query: &[],
                headers: &headers,
                body: Payload::Json(body),
                max_body: None,
                timeout: None,
            })
            .await?;
        answer.json().map_err(ApiError::Http)
    }

    /// `HEAD`: the offset that the server has.
    async fn head(&self, upload: Uuid) -> Result<u64, ApiError> {
        let path = format!("/api/v1/uploads/{upload}");
        let headers = tus();
        let answer = self
            .exchange(&Exchange {
                method: Method::HEAD,
                path: &path,
                query: &[],
                headers: &headers,
                body: Payload::Empty,
                max_body: None,
                timeout: None,
            })
            .await?;
        answer
            .upload_offset
            .ok_or(ApiError::Http(HttpError::BadResponse))
    }

    /// One chunk at `offset`: the new offset of the answer (`None` without one).
    async fn patch(
        &self,
        upload: Uuid,
        offset: u64,
        bytes: &[u8],
        timeout: Duration,
    ) -> Result<Option<u64>, ApiError> {
        let path = format!("/api/v1/uploads/{upload}");
        let headers = [
            (TUS_RESUMABLE_HEADER, TUS_VERSION.to_owned()),
            (UPLOAD_OFFSET_HEADER, offset.to_string()),
        ];
        let answer = self
            .exchange(&Exchange {
                method: Method::PATCH,
                path: &path,
                query: &[],
                headers: &headers,
                body: Payload::Bytes {
                    content_type: UPLOAD_CONTENT_TYPE,
                    bytes,
                },
                max_body: None,
                // The step's own limit comes first; this one only bounds a lost answer.
                timeout: Some(timeout.saturating_mul(2)),
            })
            .await?;
        Ok(answer.upload_offset)
    }

    async fn complete(&self, upload: Uuid) -> Result<(), ApiError> {
        let path = format!("/api/v1/uploads/{upload}/complete");
        let headers = tus();
        self.exchange(&Exchange {
            method: Method::POST,
            path: &path,
            query: &[],
            headers: &headers,
            body: Payload::Empty,
            max_body: None,
            timeout: None,
        })
        .await
        .map(drop)
    }

    async fn commit(
        &self,
        user_game: RemoteId,
        request: &SnapshotCommitRequest,
        step: &Step,
    ) -> Result<(), ApiError> {
        let path = format!("/api/v1/user-games/{user_game}/snapshots");
        let body =
            serde_json::to_vec(request).map_err(|_| ApiError::Http(HttpError::BadResponse))?;
        self.exchange(&Exchange {
            method: Method::POST,
            path: &path,
            query: &[],
            headers: &[],
            body: Payload::Json(body),
            max_body: Some(COMMIT_MAX_ANSWER),
            timeout: Some(step.chunk_timeout),
        })
        .await
        .map(drop)
    }
}

/// What [`load`] found.
enum Loaded {
    /// The snapshot is gone.
    Gone,
    /// A switch is off, or the game is not mapped (any more) or is deleted: the row waits.
    Waits,
    Ready {
        snapshot: LocalSnapshot,
        files: Vec<SnapshotFile>,
        user_game: RemoteId,
    },
}

/// The snapshot of a row, its files and the user game of its game, read in one transaction.
async fn load(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    id: SnapshotId,
) -> CoreResult<Loaded> {
    let snapshot: Option<LocalSnapshot> =
        sqlx::query_as("SELECT game_id, trigger, created_at FROM backup_snapshot WHERE id = ?1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(snapshot) = snapshot else {
        return Ok(Loaded::Gone);
    };
    if !gates_open(conn, account, snapshot.game_id).await? {
        return Ok(Loaded::Waits);
    }
    let deleted: Option<bool> = sqlx::query_scalar("SELECT is_deleted FROM game WHERE id = ?1")
        .bind(snapshot.game_id)
        .fetch_optional(&mut *conn)
        .await?;
    if deleted != Some(false) {
        return Ok(Loaded::Waits);
    }
    let Some(mapping) = mapping::get(conn, account, snapshot.game_id).await? else {
        return Ok(Loaded::Waits);
    };
    let files: Vec<SnapshotFile> = sqlx::query_as(
        "SELECT relative_path, sha256, size, mtime FROM backup_snapshot_file
         WHERE snapshot_id = ?1 ORDER BY relative_path",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Loaded::Ready {
        snapshot,
        files,
        user_game: mapping.remote_user_game_id,
    })
}

/// Whether the switches still let the game's snapshots upload ([ADR 0069] § L3): the account has
/// save storage and cloud backups on, and the game's toggle is not off. Read again before each
/// row and each new blob, so that a switch turned off stops a run that has started.
///
/// [ADR 0069]: ../../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
async fn gates_open(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    game: GameId,
) -> CoreResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM cloud_accounts AS a
                        WHERE a.id = ?1 AND a.save_storage = 1 AND a.cloud_backups = 'on')
            AND NOT EXISTS (SELECT 1 FROM game_backup_config AS c
                            WHERE c.game_id = ?2 AND c.cloud_sync = 0)",
    )
    .bind(account)
    .bind(game)
    .fetch_one(conn)
    .await?)
}

/// A local blob whose content no longer matches its name.
fn damaged() -> Outcome {
    Outcome::Rejected {
        code: codes::UPLOADS_HASH_MISMATCH.to_owned(),
        message: "A file of the snapshot is damaged on this PC".to_owned(),
    }
}

/// A snapshot that the shared rules refuse before any request.
fn local_rejection(problem: RowsProblem) -> Outcome {
    let reason = match problem {
        RowsProblem::Path(problem, index) => {
            format!("path_invalid: {} (file {index})", problem.as_str())
        }
        RowsProblem::Hash(index) => format!("sha256_invalid (file {index})"),
        RowsProblem::Manifest(InvalidManifestDetails { reason, index }) => match index {
            Some(index) => format!("{} (file {index})", reason.as_str()),
            None => reason.as_str().to_owned(),
        },
    };
    Outcome::Rejected {
        code: codes::SNAPSHOTS_INVALID_MANIFEST.to_owned(),
        message: format!("Refused on this PC before sending: {reason}"),
    }
}

/// Reads `len` bytes of `file` at `offset`. Blocking work, on the blocking pool.
async fn read_chunk(file: Arc<File>, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    tokio::task::spawn_blocking(move || {
        let len = usize::try_from(len).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut bytes = vec![0_u8; len];
        let mut reader = &*file;
        reader.seek(SeekFrom::Start(offset))?;
        reader.read_exact(&mut bytes)?;
        Ok(bytes)
    })
    .await
    .map_err(|_| io::Error::other("the read task failed"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: &str, details: serde_json::Value) -> Refusal {
        refusal(ApiError::Http(HttpError::Status {
            status: 422,
            code: Some(code.to_owned()),
            details: Some(details),
            upload_offset: None,
            retry_after: None,
        }))
        .expect("a refusal")
    }

    #[test]
    fn the_reason_and_the_code_of_a_refusal_lose_control_and_bidi_characters() {
        let refusal = refused(
            "snapshots.\u{202e}invalid\u{200b}_manifest\n",
            serde_json::json!({ "reason": "path\u{202e}_in\u{2066}valid\u{7}\u{2028}", "index": 3 }),
        );
        assert_eq!(refusal.reason().as_deref(), Some("path_invalid (file 3)"));
        assert_eq!(refusal.text, "HTTP 422 snapshots.invalid_manifest");
        let long = refused("x", serde_json::json!({ "reason": "r".repeat(500) }));
        assert_eq!(long.reason().map(|r| r.chars().count()), Some(100));
    }
}
