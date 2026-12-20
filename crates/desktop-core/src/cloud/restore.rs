//! Cloud restore ([ADR 0068] § Cloud restore, [ADR 0067] § Cloud restore in the game page,
//! § The add-game step; [sync.md § Snapshots]).
//!
//! - [`Cloud::cloud_snapshots`]: one page of the server snapshots of a mapped game, newest first.
//! - [`Cloud::cloud_restore`]: downloads a server snapshot into the local blob store, makes the
//!   local `cloud_restore` snapshot of it, then runs the normal local restore of [ADR 0028] (its
//!   native confirmation, its `pre_restore` snapshot, exact or not).
//! - [`Cloud::restorable_user_games`]: the add-game step's list, the user games with snapshots.
//!   Picking one is [`Cloud::game_map`] with the user game, which copies its SGDB ID.
//!
//! **The desktop does not trust the server.** The manifest (`GET /api/v1/snapshots/{id}`) is
//! read with a cap and checked before anything is written ([`checked_manifest`]): it is the
//! snapshot that was asked for, of the mapped user game; its counts and sums match its files;
//! every size fits a local row; one hash has one size and one blob ID, and one blob ID one hash;
//! and the rows pass the local restore's checks ([`manifest_of`]: the shared path rules and
//! `check_manifest`, with `now` the later of the local clock and the snapshot's `created_at`). A
//! failure is `cloud.bad_response`, and nothing is downloaded.
//!
//! **Downloads** run under the backups root lock ([`CloudRestoreHold`]), one blob at a time, only
//! for the blobs that the local store lacks (a row and a file of the right size). Each blob is
//! streamed (`GET /api/v1/blobs/{id}`, [`CloudClient::download`](super::http::CloudClient)) into a
//! `.tmp` file in its `<aa>/` folder through the folder handles, hashed while it is written, in
//! pieces of at most 1 MiB written on the blocking pool:
//!
//! - A `Content-Length`, or a body, longer than the manifest's size stops the blob at once
//!   (`cloud.bad_response`).
//! - At the end the size and the SHA-256 must match the manifest; then the file is renamed to its
//!   hash. Otherwise it is removed and the restore fails with `cloud.bad_response`.
//! - A dropped connection (or a stall of 30 s) is resumed with one `Range: bytes=<n>-` from the
//!   length of the `.tmp` file, the hash going on from the bytes already written: up to 3 times
//!   per blob, then `cloud.unreachable`. A `206` must start at `n` (`Content-Range`); a `200`
//!   starts the blob again from its first byte.
//! - `416` starts the blob again without `Range` (up to 3 times).
//! - `429` waits `Retry-After` (at most 60 s; 5 s without one) and tries again, up to 3 times per
//!   blob and at most 3 minutes in all for the restore, then `cloud.rate_limited`.
//! - Each blob must arrive within 60 s + its size at 64 KiB/s, its `429` waits not counted
//!   ([ADR 0069] § L2); else the restore fails with `cloud.unreachable`. The restore holds the
//!   root lock, which every snapshot, GC and root move waits for.
//! - `403 devices.download_not_allowed` is `cloud.download_not_allowed`.
//!
//! A restore that fails removes its `.tmp` files and the blobs it stored that have no row: it
//! stores nothing. One that succeeds inserts the `cloud_restore` snapshot (synced from the start,
//! never uploaded), its files and the rows of the new blobs in one transaction before it lets the
//! lock go, so GC never sees a downloaded blob without its row. Progress goes out as
//! `backup-progress` with the operation `cloud_download`: files are blobs, bytes their sizes.
//!
//! The dialog of the local restore names the server snapshot ([ADR 0069] § M1): its time, the
//! device that uploaded it and the game's name on the server (from one `GET /api/v1/user-games`;
//! without it that line is left out), cleaned of control and format characters. When the user
//! declines it, the `cloud_restore` snapshot stays ([ADR 0067]); its insert runs no retention.
//!
//! [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
//! [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
//! [sync.md § Snapshots]: ../../../../docs/architecture/sync.md#snapshots

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use protocol::UserGame;
use protocol::codes;
use protocol::saves::{SnapshotListPage, SnapshotManifest};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::accounts::{AccountStatus, CloudAccount, CloudBackups};
use super::http::{Exchange, HttpError, Payload, Request};
use super::sync::ApiError;
use super::{Cloud, RemoteId, mapping};
use crate::backups::blobs::{PartialBlob, Written};
use crate::backups::progress::Progress;
use crate::backups::save_path::KnownFolders;
use crate::backups::{
    BackupConfirmer, BackupFailure, Backups, CloudRestoreHold, CloudSource, RestoreOutcome,
    SnapshotFile, SnapshotTrigger, known, manifest_of,
};
use crate::db;
use crate::error::{CloudFailure, CoreError, CoreResult};
use crate::events::BackupOperation;
use crate::ids::{GameId, SnapshotId};
use crate::model::Timestamp;

/// The snapshots of one page of [`Cloud::cloud_snapshots`].
pub const CLOUD_SNAPSHOTS_PAGE: u32 = 50;

/// The cap of a snapshot list answer: 50 snapshots of under 1 KiB each, with room.
const LIST_ANSWER_CAP: usize = 256 * 1024;

/// The cap of a manifest answer: 100 000 files of a path of at most 1 024 bytes and their hashes
/// would pass it in the worst case; real saves are far below.
const MANIFEST_ANSWER_CAP: usize = 32 * 1024 * 1024;

/// The time limit of the manifest call, head and body.
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(120);

/// The most retries of one blob for each kind of failure: a dropped connection, `416`, `429`.
const MAX_RETRIES: u32 = 3;

/// The wait after a `429` without `Retry-After`.
const DEFAULT_WAIT: Duration = Duration::from_secs(5);

/// The bytes of a download that are gathered before one write to the `.tmp` file.
const WRITE_PIECE: usize = 1024 * 1024;

/// The longest `next_before` cursor taken from the server.
const MAX_CURSOR_BYTES: usize = 512;

/// The longest device name kept from the server, in characters.
const MAX_DEVICE_NAME_CHARS: usize = 100;

/// The longest game name of the server that the restore dialog shows, in characters.
const MAX_GAME_NAME_CHARS: usize = 200;

/// The time limits of a cloud restore. [`RestoreTiming::default`] holds the values of
/// [ADR 0068]; tests use short ones.
///
/// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RestoreTiming {
    /// The longest wait for the head of a download answer, and for each piece of its body.
    pub(crate) stall: Duration,
    /// The longest `Retry-After` that a restore waits.
    pub(crate) max_wait: Duration,
    /// The part of a blob's deadline that does not depend on its size ([ADR 0069] § L2).
    ///
    /// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
    pub(crate) blob_base: Duration,
    /// The slowest rate that a blob may arrive at, in bytes per second: its size at this rate is
    /// the rest of its deadline.
    pub(crate) min_rate: u64,
    /// The longest that one restore waits in all for `429` answers.
    pub(crate) max_total_wait: Duration,
}

impl Default for RestoreTiming {
    fn default() -> Self {
        Self {
            stall: Duration::from_secs(30),
            max_wait: Duration::from_secs(60),
            blob_base: Duration::from_secs(60),
            min_rate: 64 * 1024,
            max_total_wait: Duration::from_secs(3 * 60),
        }
    }
}

impl RestoreTiming {
    /// How long a blob of `size` bytes may take, its `429` waits not counted: [`blob_base`]
    /// + `size` at [`min_rate`].
    ///
    /// [`blob_base`]: Self::blob_base
    /// [`min_rate`]: Self::min_rate
    pub(crate) fn blob_deadline(&self, size: u64) -> Duration {
        let ms = size.saturating_mul(1000) / self.min_rate.max(1);
        self.blob_base.saturating_add(Duration::from_millis(ms))
    }
}

/// One server snapshot of a game (`cloud_snapshots`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CloudSnapshot {
    /// The server's ID, for [`Cloud::cloud_restore`].
    pub id: Uuid,
    /// The time of the snapshot on the device that made it, epoch milliseconds.
    pub created_at: Timestamp,
    pub trigger: SnapshotTrigger,
    pub file_count: u32,
    /// The sum of the file sizes, in bytes.
    #[specta(type = f64)]
    pub total_size: u64,
    /// The name of the device that uploaded it; `None` once the device is gone. Control, format
    /// (bidi) and separator characters are removed, and it is cut at 100 characters.
    pub device_name: Option<String>,
}

/// One page of `cloud_snapshots`: newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CloudSnapshotPage {
    pub snapshots: Vec<CloudSnapshot>,
    /// The `before` of the next (older) page; `None` on the last page.
    pub next_before: Option<String>,
}

/// What `cloud_restore` did: the local `cloud_restore` snapshot, which stays also when the
/// user declines, and the outcome of the local restore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CloudRestored {
    pub snapshot_id: SnapshotId,
    pub restore: RestoreOutcome,
}

/// A device name from the server, for the UI: no control, format (bidi) or separator characters,
/// at most 100 characters ([`super::clean_server_text`]).
fn clean_device_name(name: &str) -> Option<String> {
    super::clean_server_text(name, MAX_DEVICE_NAME_CHARS)
}

/// The error of a cloud restore call.
fn restore_error(error: ApiError) -> CoreError {
    match error {
        ApiError::Core(error) => error,
        ApiError::Http(HttpError::Status {
            status: 403,
            code: Some(code),
            ..
        }) if code == codes::DEVICES_DOWNLOAD_NOT_ALLOWED => {
            CloudFailure::DownloadNotAllowed.into()
        }
        ApiError::Http(HttpError::Status {
            status: 404, code, ..
        }) if code.as_deref() == Some(codes::GAMES_NOT_MAPPED) => CloudFailure::NotMapped.into(),
        ApiError::Http(HttpError::Status {
            status: 429 | 503,
            retry_after,
            ..
        }) => CoreError::Cloud {
            failure: CloudFailure::RateLimited,
            details: retry_after
                .map(|after| serde_json::json!({ "retry_after_secs": after.as_secs() })),
        },
        ApiError::Http(error) => error.into(),
    }
}

fn bad_response() -> CoreError {
    CloudFailure::BadResponse.into()
}

/// `cloud.rate_limited`, with the server's `Retry-After` when it sent one.
fn rate_limited(retry_after: Option<Duration>) -> CoreError {
    CoreError::Cloud {
        failure: CloudFailure::RateLimited,
        details: retry_after
            .map(|after| serde_json::json!({ "retry_after_secs": after.as_secs() })),
    }
}

/// A blob to download: its hash, size and server ID.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteBlob {
    sha256: String,
    size: u64,
    id: Uuid,
}

/// A manifest that passed [`checked_manifest`].
#[derive(Debug)]
struct Checked {
    rows: Vec<SnapshotFile>,
    /// The distinct blobs, in the manifest's order.
    blobs: Vec<RemoteBlob>,
}

/// Checks a manifest of the server before anything is written (see the module documentation).
/// `now` is the local clock. Returns the reason of a refusal, for the log.
fn checked_manifest(
    manifest: &SnapshotManifest,
    requested: Uuid,
    user_game: RemoteId,
    now: Timestamp,
) -> Result<Checked, &'static str> {
    let snapshot = &manifest.snapshot;
    if snapshot.id != requested {
        return Err("another snapshot");
    }
    if snapshot.user_game_id != user_game {
        return Err("a snapshot of another user game");
    }
    if snapshot.deleted_at.is_some() {
        return Err("a snapshot in the trash");
    }
    if usize::try_from(snapshot.file_count).ok() != Some(manifest.files.len()) {
        return Err("file_count does not match the files");
    }
    let mut total = 0_u64;
    let mut by_hash: HashMap<&str, (u64, Uuid)> = HashMap::new();
    let mut by_id: HashMap<Uuid, &str> = HashMap::new();
    let mut blobs = Vec::new();
    let mut rows = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        total = total.checked_add(file.size).ok_or("the sizes overflow")?;
        let size = i64::try_from(file.size).map_err(|_| "a size is too large")?;
        let hash = file.sha256.as_str();
        match by_hash.get(hash) {
            Some(&(known_size, known_id)) => {
                if known_size != file.size || known_id != file.blob_id {
                    return Err("one hash with two sizes or blob IDs");
                }
            }
            None => {
                if by_id.insert(file.blob_id, hash).is_some() {
                    return Err("one blob ID with two hashes");
                }
                by_hash.insert(hash, (file.size, file.blob_id));
                blobs.push(RemoteBlob {
                    sha256: hash.to_owned(),
                    size: file.size,
                    id: file.blob_id,
                });
            }
        }
        rows.push(SnapshotFile {
            relative_path: file.path.clone(),
            sha256: hash.to_owned(),
            size,
            mtime: file.mtime.unix_ms(),
        });
    }
    if total != snapshot.total_size {
        return Err("total_size does not match the files");
    }
    // The local restore's checks, with `now` no earlier than the snapshot: the server bounded
    // `created_at` with its own clock, and this clock may lag.
    let created_at = snapshot.created_at.unix_ms();
    manifest_of(created_at, &rows, now.max(created_at)).map_err(|_| "the shared rules")?;
    Ok(Checked { rows, blobs })
}

/// What [`Cloud::fetch_blob`] tells after one request.
enum Attempt {
    /// The blob is complete in the `.tmp` file.
    Done,
    /// Go on with the next request: the counters say whether it may.
    Again,
    /// The server asked to wait this long (`429`) before the next request; its `Retry-After`.
    Wait(Duration, Option<Duration>),
}

/// The retries left of one blob.
#[derive(Debug, Default)]
struct Retries {
    drops: u32,
    restarts: u32,
    waits: u32,
}

/// Runs `work` on the blob on the blocking pool, and gives the blob back.
async fn on_blob<T: Send + 'static>(
    mut blob: PartialBlob,
    work: impl FnOnce(&mut PartialBlob) -> std::io::Result<T> + Send + 'static,
) -> CoreResult<(PartialBlob, T)> {
    tokio::task::spawn_blocking(move || {
        let value = work(&mut blob).map_err(|error| {
            tracing::warn!(%error, "a cloud restore could not write a blob");
            CoreError::from(BackupFailure::WriteFailed)
        })?;
        Ok((blob, value))
    })
    .await
    .map_err(|error| CoreError::Internal {
        detail: error.to_string(),
    })?
}

/// Writes the gathered bytes to the end of the blob.
async fn flush(blob: PartialBlob, piece: &mut Vec<u8>) -> CoreResult<PartialBlob> {
    if piece.is_empty() {
        return Ok(blob);
    }
    let bytes = std::mem::take(piece);
    let (blob, ()) = on_blob(blob, move |blob| blob.append(&bytes)).await?;
    Ok(blob)
}

fn stopped() -> CoreError {
    CoreError::Backup {
        failure: BackupFailure::WriteFailed,
        message: "The restore stopped because the app is closing".to_owned(),
        details: None,
    }
}

impl Cloud {
    /// The account, its save storage and the game's user game: what every call here needs.
    async fn restore_target(&self, game: GameId) -> CoreResult<(CloudAccount, RemoteId)> {
        let account = self
            .current_account()
            .await?
            .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
        if !account.save_storage {
            return Err(CloudFailure::NoSaveStorage.into());
        }
        let mut conn = self.pool().acquire().await?;
        let mapping = mapping::get(&mut conn, account.id, game)
            .await?
            .ok_or_else(|| CoreError::from(CloudFailure::NotMapped))?;
        Ok((account, mapping.remote_user_game_id))
    }

    /// `cloud_snapshots`: one page of the game's server snapshots, newest first, 50 a page
    /// ([ADR 0068] § Cloud restore). `before` is the `next_before` of the page before.
    ///
    /// # Errors
    ///
    /// - `cloud.no_account`, `cloud.no_save_storage`, `cloud.not_mapped`
    /// - `cloud.download_not_allowed`, `cloud.user_game_not_found` (`404`)
    /// - `cloud.not_connected`, `cloud.needs_reauth`, `cloud.unreachable`, `cloud.rate_limited`,
    ///   `cloud.server_error`, `cloud.bad_response`
    ///
    /// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
    pub async fn cloud_snapshots(
        &self,
        game: GameId,
        before: Option<String>,
    ) -> CoreResult<CloudSnapshotPage> {
        let (_, user_game) = self.restore_target(game).await?;
        if before
            .as_deref()
            .is_some_and(|b| b.is_empty() || b.len() > MAX_CURSOR_BYTES)
        {
            return Err(CoreError::invalid_field(
                "before",
                "Not a page of this list",
            ));
        }
        let path = format!("/api/v1/user-games/{user_game}/snapshots");
        let limit = CLOUD_SNAPSHOTS_PAGE.to_string();
        let mut query = vec![("limit", limit.as_str())];
        if let Some(before) = before.as_deref() {
            query.push(("before", before));
        }
        let request = Request {
            method: Method::GET,
            path: &path,
            query: &query,
            max_body: Some(LIST_ANSWER_CAP),
        };
        let page: SnapshotListPage = match self.api(&request, None::<&()>).await {
            Ok(page) => page,
            Err(ApiError::Http(HttpError::Status {
                status: 404, code, ..
            })) if code.as_deref() != Some(codes::GAMES_NOT_MAPPED) => {
                return Err(CloudFailure::UserGameNotFound.into());
            }
            Err(error) => return Err(restore_error(error)),
        };
        if page.snapshots.len() > CLOUD_SNAPSHOTS_PAGE as usize
            || page
                .snapshots
                .iter()
                .any(|s| s.user_game_id != user_game || s.deleted_at.is_some())
            || page
                .next_before
                .as_deref()
                .is_some_and(|b| b.is_empty() || b.len() > MAX_CURSOR_BYTES)
        {
            tracing::warn!("the server sent a snapshot list that is not of this game");
            return Err(bad_response());
        }
        Ok(CloudSnapshotPage {
            snapshots: page
                .snapshots
                .into_iter()
                .map(|s| CloudSnapshot {
                    id: s.id,
                    created_at: s.created_at.unix_ms(),
                    trigger: SnapshotTrigger::from_shared(s.trigger),
                    file_count: s.file_count,
                    total_size: s.total_size,
                    device_name: s.device_name.as_deref().and_then(clean_device_name),
                })
                .collect(),
            next_before: page.next_before,
        })
    }

    /// The add-game step's list ([ADR 0067] § The add-game step): the user's games on the server
    /// that have snapshots, newest snapshot first, their names cleaned of control and format
    /// characters. Empty unless the account is `active`, the
    /// server has save storage and cloud backups are on. Picking one is
    /// [`game_map`](Self::game_map) with [`MapChoice::UserGame`](super::MapChoice::UserGame).
    ///
    /// # Errors
    ///
    /// As [`user_games`](Self::user_games).
    ///
    /// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
    pub async fn restorable_user_games(&self) -> CoreResult<Vec<UserGame>> {
        let Some(account) = self.current_account().await? else {
            return Ok(Vec::new());
        };
        if account.status != AccountStatus::Active
            || !account.save_storage
            || account.cloud_backups != CloudBackups::On
        {
            return Ok(Vec::new());
        }
        let mut games: Vec<UserGame> = self
            .user_games()
            .await?
            .into_iter()
            .filter(|game| game.snapshot_count > 0)
            .map(|mut game| {
                // Shown in the add-game step: no control, format (bidi) or separator characters.
                game.display_name =
                    super::clean_server_text(&game.display_name, MAX_GAME_NAME_CHARS)
                        .unwrap_or_else(|| "(no name)".to_owned());
                game
            })
            .collect();
        games.sort_by(|a, b| {
            b.latest_snapshot_at
                .cmp(&a.latest_snapshot_at)
                .then_with(|| a.display_name.cmp(&b.display_name))
        });
        Ok(games)
    }

    /// `cloud_restore`: restores the server snapshot `remote` into the game's save folder (see
    /// the module documentation). Emits `backup-progress` (`cloud_download`, then `restore`) and
    /// `backups-changed`.
    ///
    /// # Errors
    ///
    /// - `cloud.no_account`, `cloud.no_save_storage`, `cloud.not_mapped`
    /// - `game.not_found`, `backups.no_config`, `backups.game_running`, `backups.busy`,
    ///   `backups.root_unavailable` before any download
    /// - `backups.snapshot_not_found` when the server has no such snapshot (`404`)
    /// - `cloud.download_not_allowed`; `cloud.bad_response` for a manifest or a blob that the
    ///   checks refuse; `cloud.unreachable` after 3 dropped connections of one blob, or for a
    ///   blob past its deadline; `cloud.rate_limited` after 3 waits of one blob or 3 minutes of
    ///   waits in all; `cloud.not_connected`, `cloud.needs_reauth`,
    ///   `cloud.server_error`
    /// - `backups.write_failed` when a blob cannot be written
    /// - after the `cloud_restore` snapshot exists: the errors of `Backups::restore`
    pub async fn cloud_restore<C: BackupConfirmer>(
        &self,
        backups: &Backups,
        game: GameId,
        remote: Uuid,
        exact: bool,
        confirmer: &C,
    ) -> CoreResult<CloudRestored> {
        let known = tokio::task::spawn_blocking(known::from_os)
            .await
            .map_err(|error| CoreError::Internal {
                detail: error.to_string(),
            })?;
        self.cloud_restore_with(backups, game, remote, exact, confirmer, known)
            .await
    }

    /// [`cloud_restore`](Self::cloud_restore) with the known folders given, for tests.
    pub(crate) async fn cloud_restore_with<C: BackupConfirmer>(
        &self,
        backups: &Backups,
        game: GameId,
        remote: Uuid,
        exact: bool,
        confirmer: &C,
        known: KnownFolders,
    ) -> CoreResult<CloudRestored> {
        let (_, user_game) = self.restore_target(game).await?;
        backups.cloud_restore_check(game).await?;
        let manifest = self.manifest(remote).await?;
        let checked =
            checked_manifest(&manifest, remote, user_game, db::now()).map_err(|reason| {
                tracing::warn!(reason, "the server sent a manifest that the checks refuse");
                bad_response()
            })?;
        let source = CloudSource {
            created_at: manifest.snapshot.created_at.unix_ms(),
            device_name: manifest
                .snapshot
                .device_name
                .as_deref()
                .and_then(clean_device_name),
            game_name: self.server_game_name(user_game).await,
        };
        drop(manifest);

        let mut hold = backups.begin_cloud_restore(game).await?;
        let mut waited = Duration::ZERO;
        let wanted: Vec<(String, u64)> = checked
            .blobs
            .iter()
            .map(|blob| (blob.sha256.clone(), blob.size))
            .collect();
        let missing: HashSet<String> = match hold.missing(&wanted).await {
            Ok(missing) => missing.into_iter().map(|(hash, _)| hash).collect(),
            Err(error) => {
                hold.abort().await;
                return Err(error);
            }
        };
        let downloads: Vec<&RemoteBlob> = checked
            .blobs
            .iter()
            .filter(|blob| missing.contains(&blob.sha256))
            .collect();
        tracing::info!(
            %game,
            files = checked.rows.len(),
            blobs = checked.blobs.len(),
            downloads = downloads.len(),
            "restoring a snapshot from the cloud"
        );
        let progress = Progress::new(
            self.events().clone(),
            Some(game),
            BackupOperation::CloudDownload,
        );
        progress.set_totals(
            downloads.len() as u64,
            downloads.iter().map(|blob| blob.size).sum(),
        );
        for blob in downloads {
            if let Err(error) = self
                .download_blob(backups, &mut hold, blob, &progress, &mut waited)
                .await
            {
                progress.finish();
                hold.abort().await;
                return Err(error);
            }
            progress.add(1, 0);
            progress.tick();
        }
        progress.finish();
        let snapshot = hold.commit(checked.rows).await?;

        let restore = backups
            .restore_from_cloud(snapshot.id, exact, confirmer, known, source)
            .await?;
        Ok(CloudRestored {
            snapshot_id: snapshot.id,
            restore,
        })
    }

    /// The name of `user_game` on the server, for the restore dialog, cleaned; `None` when the
    /// list cannot be read or does not hold it (the dialog then leaves the line out).
    async fn server_game_name(&self, user_game: RemoteId) -> Option<String> {
        match self.user_games().await {
            Ok(games) => games
                .into_iter()
                .find(|g| g.id == user_game)
                .and_then(|g| super::clean_server_text(&g.display_name, MAX_GAME_NAME_CHARS)),
            Err(error) => {
                tracing::info!(
                    code = error.code(),
                    "the server's game name could not be read; the dialog goes without it"
                );
                None
            }
        }
    }

    /// `GET /api/v1/snapshots/{id}`, with a refresh on `401`.
    async fn manifest(&self, remote: Uuid) -> CoreResult<SnapshotManifest> {
        let path = format!("/api/v1/snapshots/{remote}");
        let answer = self
            .exchange(&Exchange {
                method: Method::GET,
                path: &path,
                query: &[],
                headers: &[],
                body: Payload::Empty,
                max_body: Some(MANIFEST_ANSWER_CAP),
                timeout: Some(MANIFEST_TIMEOUT),
            })
            .await;
        match answer {
            Ok(answer) => answer.json().map_err(|_| bad_response()),
            Err(ApiError::Http(HttpError::Status {
                status: 404, code, ..
            })) if code.as_deref() != Some(codes::GAMES_NOT_MAPPED) => {
                Err(BackupFailure::SnapshotNotFound.into())
            }
            Err(error) => Err(restore_error(error)),
        }
    }

    /// One blob into the store (see the module documentation). `waited` is the time that the
    /// restore has waited for `429` answers so far.
    async fn download_blob(
        &self,
        backups: &Backups,
        hold: &mut CloudRestoreHold,
        remote: &RemoteBlob,
        progress: &Progress,
        waited: &mut Duration,
    ) -> CoreResult<()> {
        let timing = self.timing().restore;
        let mut blob = hold.begin_blob(&remote.sha256).await?;
        let mut retries = Retries::default();
        // The deadline of the blob; a `429` wait moves it on by the wait.
        let mut deadline = tokio::time::Instant::now() + timing.blob_deadline(remote.size);
        loop {
            // A blob dropped here (the deadline passed) removes its `.tmp` file.
            let fetched = tokio::time::timeout_at(
                deadline,
                self.fetch_blob(backups, blob, remote, &mut retries, progress),
            )
            .await;
            let Ok(fetched) = fetched else {
                tracing::warn!(
                    size = remote.size,
                    "a blob did not arrive within its deadline; the restore stops"
                );
                return Err(CloudFailure::Unreachable.into());
            };
            let (back, attempt) = fetched?;
            blob = back;
            match attempt {
                Attempt::Again => {}
                Attempt::Done => break,
                Attempt::Wait(wait, retry_after) => {
                    if waited.saturating_add(wait) > timing.max_total_wait {
                        tracing::warn!("the restore waited too long for the server; it stops");
                        return Err(rate_limited(retry_after));
                    }
                    *waited += wait;
                    tracing::info!(secs = wait.as_secs(), "the server asks to wait; waiting");
                    tokio::time::sleep(wait).await;
                    deadline += wait;
                }
            }
        }
        let written = tokio::task::spawn_blocking(move || blob.finish())
            .await
            .map_err(|error| CoreError::Internal {
                detail: error.to_string(),
            })?
            .map_err(|error| {
                tracing::warn!(%error, "a cloud restore could not store a blob");
                CoreError::from(BackupFailure::WriteFailed)
            })?;
        match written {
            Written::Stored { size } if size == remote.size => {
                hold.stored(&remote.sha256, size);
                Ok(())
            }
            // A blob of the right hash and another size cannot be: the length was counted.
            Written::Stored { .. } | Written::Mismatch { .. } => {
                tracing::warn!("a downloaded blob does not match its hash; nothing stored");
                Err(bad_response())
            }
        }
    }

    /// One request of a blob: from the start, or from the length of the `.tmp` file. Returns the
    /// blob, and whether it is complete or the next request should go.
    async fn fetch_blob(
        &self,
        backups: &Backups,
        mut blob: PartialBlob,
        remote: &RemoteBlob,
        retries: &mut Retries,
        progress: &Progress,
    ) -> CoreResult<(PartialBlob, Attempt)> {
        let timing = self.timing().restore;
        let offset = blob.len();
        let path = format!("/api/v1/blobs/{}", remote.id);
        let range = [("Range", format!("bytes={offset}-"))];
        let headers: &[(&'static str, String)] = if offset > 0 { &range } else { &[] };
        let mut download = match self.download(&path, headers, timing.stall).await {
            Ok(download) => download,
            Err(ApiError::Http(HttpError::Network)) => {
                retries.drops += 1;
                if retries.drops > MAX_RETRIES {
                    return Err(CloudFailure::Unreachable.into());
                }
                tracing::info!(offset, "a blob download found no answer; trying again");
                return Ok((blob, Attempt::Again));
            }
            Err(ApiError::Http(HttpError::Status { status: 416, .. })) => {
                retries.restarts += 1;
                if retries.restarts > MAX_RETRIES {
                    return Err(bad_response());
                }
                tracing::info!(
                    offset,
                    "the server refused the range; the blob starts again"
                );
                progress.take_back(offset);
                let (blob, ()) = on_blob(blob, PartialBlob::restart).await?;
                return Ok((blob, Attempt::Again));
            }
            Err(ApiError::Http(HttpError::Status {
                status: 429,
                retry_after,
                ..
            })) => {
                retries.waits += 1;
                if retries.waits > MAX_RETRIES {
                    return Err(rate_limited(retry_after));
                }
                let wait = retry_after.unwrap_or(DEFAULT_WAIT).min(timing.max_wait);
                return Ok((blob, Attempt::Wait(wait, retry_after)));
            }
            Err(error) => return Err(restore_error(error)),
        };
        // The answer must go on from the length of the `.tmp` file, or start over.
        match (download.status, offset) {
            (200, 0) => {}
            (200, _) => {
                tracing::info!(offset, "the server sent the whole blob; it starts again");
                progress.take_back(offset);
                let (back, ()) = on_blob(blob, PartialBlob::restart).await?;
                blob = back;
            }
            (206, _) if offset > 0 => {
                let fits = download.content_range.is_some_and(|range| {
                    range.first == offset && range.size.is_none_or(|size| size == remote.size)
                });
                if !fits {
                    tracing::warn!("the server answered another range than was asked");
                    return Err(bad_response());
                }
            }
            _ => return Err(bad_response()),
        }
        let start = blob.len();
        if download
            .content_length
            .is_some_and(|length| start.saturating_add(length) > remote.size)
        {
            tracing::warn!("a blob download is longer than its manifest says; stopped");
            return Err(bad_response());
        }
        let mut piece = Vec::with_capacity(
            WRITE_PIECE.min(usize::try_from(remote.size).unwrap_or(WRITE_PIECE)),
        );
        loop {
            if backups.stopping() {
                return Err(stopped());
            }
            match download.chunk_into(&mut piece).await {
                Ok(Some(read)) => {
                    let total = blob.len() + piece.len() as u64;
                    if total > remote.size {
                        tracing::warn!("a blob download is longer than its manifest says; stopped");
                        return Err(bad_response());
                    }
                    progress.add(0, read as u64);
                    progress.tick();
                    if piece.len() >= WRITE_PIECE {
                        blob = flush(blob, &mut piece).await?;
                    }
                }
                Ok(None) => {
                    blob = flush(blob, &mut piece).await?;
                    if blob.len() == remote.size {
                        return Ok((blob, Attempt::Done));
                    }
                    // A body that ended short: as a dropped connection.
                    break;
                }
                Err(_) => {
                    blob = flush(blob, &mut piece).await?;
                    break;
                }
            }
        }
        retries.drops += 1;
        if retries.drops > MAX_RETRIES {
            return Err(CloudFailure::Unreachable.into());
        }
        tracing::info!(
            offset = blob.len(),
            "a blob download broke off; resuming it"
        );
        Ok((blob, Attempt::Again))
    }

    /// A streamed `GET`, with one refresh and one retry on `401`.
    async fn download(
        &self,
        path: &str,
        headers: &[(&'static str, String)],
        stall: Duration,
    ) -> Result<super::http::Download, ApiError> {
        let (server, token) = self.access_token().await.map_err(ApiError::Core)?;
        match self
            .client()
            .download(&server, path, headers, Some(&token), stall)
            .await
        {
            Err(error) if error.has_status(401) => {
                drop(token);
                self.refresh().await.map_err(ApiError::Core)?;
                let (server, token) = self.access_token().await.map_err(ApiError::Core)?;
                self.client()
                    .download(&server, path, headers, Some(&token), stall)
                    .await
                    .map_err(ApiError::Http)
            }
            other => other.map_err(ApiError::Http),
        }
    }
}

#[cfg(test)]
mod tests {
    use protocol::WireTime;
    use protocol::saves::{Sha256, Snapshot, SnapshotManifestFile, SnapshotTrigger as Shared};

    use super::*;

    fn hash(n: u8) -> Sha256 {
        Sha256::from_bytes([n; 32])
    }

    fn manifest(files: Vec<SnapshotManifestFile>) -> SnapshotManifest {
        let total = files.iter().map(|f| f.size).sum();
        SnapshotManifest {
            snapshot: Snapshot {
                id: Uuid::from_bytes([1; 16]),
                user_game_id: Uuid::from_bytes([2; 16]),
                device_id: None,
                device_name: None,
                trigger: Shared::Manual,
                file_count: u32::try_from(files.len()).unwrap_or(u32::MAX),
                total_size: total,
                created_at: WireTime::from_unix_ms(1_700_000_000_000).expect("time"),
                uploaded_at: WireTime::from_unix_ms(1_700_000_000_000).expect("time"),
                deleted_at: None,
                kept: false,
            },
            files,
        }
    }

    fn file(path: &str, n: u8, size: u64, id: u8) -> SnapshotManifestFile {
        SnapshotManifestFile {
            path: path.to_owned(),
            sha256: hash(n),
            size,
            mtime: WireTime::from_unix_ms(1_600_000_000_000).expect("time"),
            blob_id: Uuid::from_bytes([id; 16]),
        }
    }

    fn check(manifest: &SnapshotManifest) -> Result<Checked, &'static str> {
        checked_manifest(
            manifest,
            Uuid::from_bytes([1; 16]),
            Uuid::from_bytes([2; 16]),
            1_700_000_000_000,
        )
    }

    #[test]
    fn a_good_manifest_gives_rows_and_distinct_blobs() {
        let m = manifest(vec![
            file("a.sav", 1, 3, 10),
            file("b/c.sav", 2, 4, 11),
            file("d.sav", 1, 3, 10),
        ]);
        let checked = check(&m).expect("good");
        assert_eq!(checked.rows.len(), 3);
        assert_eq!(checked.rows[1].relative_path, "b/c.sav");
        assert_eq!(checked.rows[1].mtime, 1_600_000_000_000);
        assert_eq!(checked.blobs.len(), 2);
        assert_eq!(checked.blobs[0].size, 3);
    }

    #[test]
    fn the_checks_refuse_what_does_not_add_up() {
        let mut other = manifest(vec![file("a", 1, 3, 10)]);
        other.snapshot.user_game_id = Uuid::from_bytes([9; 16]);
        assert!(check(&other).is_err());
        let mut other = manifest(vec![file("a", 1, 3, 10)]);
        other.snapshot.id = Uuid::from_bytes([9; 16]);
        assert!(check(&other).is_err());
        let mut count = manifest(vec![file("a", 1, 3, 10)]);
        count.snapshot.file_count = 2;
        assert!(check(&count).is_err());
        let mut total = manifest(vec![file("a", 1, 3, 10)]);
        total.snapshot.total_size = 4;
        assert!(check(&total).is_err());
        assert!(check(&manifest(vec![file("a", 1, 3, 10), file("b", 1, 4, 10)])).is_err());
        assert!(check(&manifest(vec![file("a", 1, 3, 10), file("b", 1, 3, 11)])).is_err());
        assert!(check(&manifest(vec![file("a", 1, 3, 10), file("b", 2, 3, 10)])).is_err());
        assert!(check(&manifest(vec![file("a", 1, u64::MAX, 10)])).is_err());
        for path in ["a?b", "CON", "../x", "/x", "a\\b", "COM0.txt", ""] {
            assert!(
                check(&manifest(vec![file(path, 1, 3, 10)])).is_err(),
                "{path}"
            );
        }
        let clash = manifest(vec![
            file("caf\u{e9}", 1, 3, 10),
            file("cafe\u{301}", 2, 3, 11),
        ]);
        assert!(check(&clash).is_err());
    }

    #[test]
    fn a_snapshot_ahead_of_the_local_clock_is_restorable() {
        let mut ahead = manifest(vec![file("a", 1, 3, 10)]);
        // An hour after the local "now" of `check`.
        ahead.snapshot.created_at = WireTime::from_unix_ms(1_700_003_600_000).expect("time");
        assert!(check(&ahead).is_ok());
    }

    #[test]
    fn device_names_are_cleaned() {
        assert_eq!(clean_device_name("Laptop"), Some("Laptop".to_owned()));
        assert_eq!(
            clean_device_name("La\u{7}p\ntop "),
            Some("Laptop".to_owned())
        );
        assert_eq!(clean_device_name(" \u{1b} "), None);
        assert_eq!(
            clean_device_name("\u{202e}Lap\u{200e}top\u{2066}\u{200b}\u{feff}"),
            Some("Laptop".to_owned())
        );
        assert_eq!(clean_device_name("\u{202a}\u{2069}"), None);
        assert_eq!(
            clean_device_name(&"x".repeat(300)).map(|n| n.chars().count()),
            Some(100)
        );
    }
}
