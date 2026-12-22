//! Restoring a snapshot into its game's save folder ([ADR 0028] § Restore; desktop.md
//! § Restore).
//!
//! A restore runs in the steps of the ADR:
//!
//! 1. **Before the dialog.** The game has a config, and does not run: no running session and no
//!    session that the tracker holds and has not written yet. The restore takes the root lock
//!    ([`Admission::Refuse`], kind restore) and holds it to its end, also while the dialog is
//!    open. From then on the launcher refuses to start the game ([`RestoringGames`]). It builds
//!    the plan: the files it writes and, for an exact restore, the files it deletes, found by a
//!    walk that follows no link ([`super::walk`]). Every stored relative path and hash is
//!    checked here already, with the shared rules of the cloud ([`check_rows`], [ADR 0067]), so
//!    a bad row never reaches the dialog. For every restore, exact or
//!    not, the full save path check runs on the stored path and on its resolved form, against the
//!    known folders in the same form. The plan opens the save folder (or, when it is missing,
//!    its parent) by handle, never through a final link, keeps that handle to the end, and takes
//!    the resolved form from it ([`Folder::real_path`]: `/proc/self/fd` on Linux,
//!    `GetFinalPathNameByHandleW` on Windows; `canonicalize` elsewhere).
//! 2. **The native confirmation**, built by [`restore_confirm_request`]. It names the resolved
//!    folder too when it is not the stored one.
//! 3. **After an approval** the game must still not run, and the held folder must still resolve
//!    to the checked path: a parent renamed or swapped for a link while the dialog was open is
//!    refused (`backups.unsafe_path`). On Windows the folder's children are then opened from
//!    that real path. Then the `pre_restore` snapshot is made (none when the save folder holds no
//!    file in the scope).
//! 4. **Paths.** Every relative path is checked again, before any write. The `created_at` checks
//!    of the shared rules do not apply to a local snapshot ([`check_rows`]).
//! 5. **Folders** are opened one component at a time from the handle of their parent, never
//!    through a link ([`Folder::create_folder`]), starting at the handle of the plan. A missing
//!    save folder is created, but only the last component, from its parent's handle.
//! 6. **Files** are written to `<name>.gtt-restore.tmp` (created new, not through a link) from
//!    the blob, hashed as they are written, `fsync`ed and renamed over `<name>`. A `<name>` that
//!    is a link, a folder or a special file is refused (`backups.unsafe_path`). A stale `.tmp`
//!    file of a crashed restore is removed first, but only when it is a regular file.
//! 7. **Exact restore** deletes the files of the plan, one at a time through the handle of their
//!    folder, after reading their type again. Links and folders are never deleted. A file that the
//!    `pre_restore` snapshot does not hold (it could not be read) is not deleted either, because
//!    nothing could bring it back; the summary lists it. Names compare as the file system does
//!    (on Windows, NTFS's simple upper-casing: [`ntfs_name_key`]), and a file with the same file
//!    ID as one that this restore wrote is never deleted.
//!
//! A failure after the `pre_restore` snapshot names it in the details
//! (`pre_restore_snapshot_id`). The shutdown ([`Backups::stop`]) stops a restore between two
//! files.
//!
//! [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};

use jiff::tz::TimeZone;
use protocol::saves::{self as shared, Sha256, check_manifest, validate_snapshot_path};
use serde::{Deserialize, Serialize};

use super::blobs::{self, BlobStore};
use super::config::GlobScope;
use super::confirm::{BackupConfirmer, CloudSource, RestoreConfirmInfo, restore_confirm_request};
use super::folder::{FileKey, Folder, Kind, OpenError, file_key};
use super::lock::{Acquired, Admission, OperationKey, OperationKind};
use super::progress::Progress;
use super::root::BackupsRoot;
use super::save_path::{self, KnownFolders, SavePathContext, SavePathError};
use super::snapshot::{Snapshot, SnapshotFile};
use super::walk::{self, SnapshotSkipReason};
use super::{
    BackupConfig, BackupFailure, Backups, blocking, known, load_config, rejected, wire_time,
};
use crate::error::{CoreError, CoreResult, Entity};
use crate::events::BackupOperation;
use crate::games::validate::Platform;
use crate::ids::{GameId, SnapshotId};
use crate::launcher::Confirmation;
use crate::model::Timestamp;
use crate::tracker::UnwrittenSessions;

/// The most paths that `backups_restore_preview` lists of the files an exact restore deletes.
pub const MAX_PREVIEW_DELETES: usize = 1000;

/// The suffix of the file that a restore writes before it renames it over the real name.
pub const RESTORE_TMP_SUFFIX: &str = ".gtt-restore.tmp";

/// The games whose restore runs, from the moment it takes the root lock to its end. The launcher
/// refuses to start them (`launcher.restore_running`). Cheap to clone; clones share the set.
#[derive(Debug, Clone, Default)]
pub struct RestoringGames {
    inner: Arc<StdMutex<HashSet<GameId>>>,
}

impl RestoringGames {
    fn set(&self) -> std::sync::MutexGuard<'_, HashSet<GameId>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a restore of the game runs.
    #[must_use]
    pub fn contains(&self, game_id: GameId) -> bool {
        self.set().contains(&game_id)
    }

    /// Marks the game as restoring until the returned mark drops.
    pub(crate) fn mark(&self, game_id: GameId) -> RestoringMark {
        self.set().insert(game_id);
        RestoringMark {
            games: self.clone(),
            game_id,
        }
    }
}

/// A game marked as restoring; dropping it ends the mark.
#[derive(Debug)]
#[must_use = "the game is marked only while the mark lives"]
pub(crate) struct RestoringMark {
    games: RestoringGames,
    game_id: GameId,
}

impl Drop for RestoringMark {
    fn drop(&mut self) {
        self.games.set().remove(&self.game_id);
    }
}

/// A function that a test runs before each file that a restore writes, with its relative path.
#[cfg(test)]
pub(crate) type BeforeWrite = Arc<dyn Fn(&str) + Send + Sync>;

/// What restores share with the rest of the core: the tracker's unwritten sessions (for the
/// "game runs" check) and the set of games whose restore runs (for the launcher).
#[derive(Clone, Default)]
pub(crate) struct RestoreShared {
    pub(crate) unwritten: UnwrittenSessions,
    pub(crate) restoring: RestoringGames,
    #[cfg(test)]
    pub(crate) before_write: Arc<StdMutex<Option<BeforeWrite>>>,
}

impl std::fmt::Debug for RestoreShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestoreShared")
            .field("restoring", &self.restoring)
            .finish_non_exhaustive()
    }
}

impl RestoreShared {
    pub(crate) fn new(unwritten: UnwrittenSessions, restoring: RestoringGames) -> Self {
        Self {
            unwritten,
            restoring,
            #[cfg(test)]
            before_write: Arc::default(),
        }
    }
}

/// `backups_restore_preview`: what a restore would do. It decides nothing; the native dialog,
/// built from the plan under the root lock, is the authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RestorePreview {
    /// The files the restore writes, and their total size in bytes.
    pub write_count: u64,
    pub write_bytes: u64,
    /// For an exact restore: the files it deletes. 0 otherwise.
    pub delete_count: u64,
    /// The first [`MAX_PREVIEW_DELETES`] of them, in `relative_path` order.
    pub delete_paths: Vec<String>,
    /// For an exact restore: links in the scope, which it leaves in place (at most 100 listed).
    pub links_left: Vec<String>,
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RestoreSummary {
    pub files_written: u64,
    pub files_deleted: u64,
    /// Links in the scope, left in place: never followed, never deleted (at most 100 listed).
    pub links_left: Vec<String>,
    /// Files that an exact restore would delete but kept, because the `pre_restore` snapshot
    /// could not hold them (an unreadable file, for example).
    pub not_deleted: Vec<String>,
    /// The snapshot of the files as they were before the restore. `None` when the save folder
    /// held no file in the scope.
    pub pre_restore_snapshot_id: Option<SnapshotId>,
}

/// What `backups_restore` returns. In JSON: `{ "outcome": "restored", "summary": { … } }` or
/// `{ "outcome": "declined" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "outcome", content = "summary", rename_all = "snake_case")]
pub enum RestoreOutcome {
    Restored(RestoreSummary),
    /// The user declined, or the dialog could not open. Nothing was written.
    Declined,
}

/// A restore's plan ([ADR 0028] § Restore, step 1).
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
#[derive(Debug)]
struct Plan {
    snapshot: Snapshot,
    game_name: String,
    save_path: String,
    /// The save folder (or its parent when it is missing), open since the plan.
    target: SaveTarget,
    /// The save folder's resolved path, which the checks passed.
    resolved: PathBuf,
    root: BackupsRoot,
    /// The files to write, in `relative_path` order.
    rows: Vec<SnapshotFile>,
    write_bytes: u64,
    exact: bool,
    /// The files to delete, in `relative_path` order.
    deletes: Vec<String>,
    /// Links in the scope (at most 100).
    links: Vec<String>,
}

impl Plan {
    /// The resolved path, for the dialog, when it is not the stored path (compared as the save
    /// path check compares paths).
    fn resolved_path_shown(&self) -> Option<String> {
        let resolved = self.resolved.to_string_lossy();
        let same = save_path::relation(&self.save_path, &resolved, Platform::NATIVE)
            == Some(save_path::Relation::Same);
        (!same).then(|| resolved.into_owned())
    }

    fn confirm_info(&self, cloud: Option<CloudSource>) -> RestoreConfirmInfo {
        RestoreConfirmInfo {
            game_name: self.game_name.clone(),
            trigger: self.snapshot.trigger,
            created_at: self.snapshot.created_at,
            save_path: self.save_path.clone(),
            resolved_path: self.resolved_path_shown(),
            write_count: self.rows.len() as u64,
            write_bytes: self.write_bytes,
            exact: self.exact,
            deletes: self.deletes.clone(),
            cloud,
        }
    }
}

/// Why the stored rows of a snapshot break the shared rules ([`manifest_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowsProblem {
    /// The path of the row at this index breaks [`validate_snapshot_path`].
    Path(shared::PathProblem, usize),
    /// The hash of the row at this index cannot name a blob.
    Hash(usize),
    /// [`check_manifest`] refused the whole snapshot.
    Manifest(shared::InvalidManifestDetails),
}

/// The stored rows of a snapshot made at `created_at` as the shared manifest, checked with the
/// shared rules of the cloud, and only those ([ADR 0067]): each path with
/// [`validate_snapshot_path`], each hash as one that can name a blob, and then the whole snapshot
/// with [`check_manifest`] at `now` (the file count, the time, paths that clash). The restore
/// ([`check_rows`]) and the upload worker share it.
///
/// # Errors
///
/// The first problem.
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
pub(crate) fn manifest_of(
    created_at: Timestamp,
    rows: &[SnapshotFile],
    now: Timestamp,
) -> Result<Vec<shared::SnapshotFile>, RowsProblem> {
    for (index, row) in rows.iter().enumerate() {
        validate_snapshot_path(&row.relative_path)
            .map_err(|problem| RowsProblem::Path(problem, index))?;
    }
    let mut files = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let sha256 = match Sha256::parse(&row.sha256) {
            Ok(sha256) if blobs::is_sha256(&row.sha256) => sha256,
            _ => return Err(RowsProblem::Hash(index)),
        };
        files.push(shared::SnapshotFile {
            path: row.relative_path.clone(),
            sha256,
            // `check_manifest` does not look at sizes; a negative one is no size at all.
            size: u64::try_from(row.size).unwrap_or(0),
            mtime: wire_time(row.mtime),
        });
    }
    check_manifest(wire_time(created_at), &files, wire_time(now)).map_err(RowsProblem::Manifest)?;
    Ok(files)
}

/// Checks every stored row of a local snapshot before anything is written ([ADR 0028] § Restore,
/// step 4) with [`manifest_of`]. A snapshot made under older, looser rules is refused like any
/// other bad snapshot.
///
/// Both `created_at` checks are skipped ([ADR 0069] § L4): the snapshot exists, so whatever its
/// time says (a clock set back, or before 2000, when it was made) it stays restorable. The check
/// runs with a `created_at` and a `now` inside the valid range. A server manifest keeps them
/// (`checked_manifest` of the cloud restore).
///
/// # Errors
///
/// `backups.unsafe_path` for a bad path or a manifest that `check_manifest` refuses;
/// `backups.blob_corrupt` for a bad hash.
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
/// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
pub(crate) fn check_rows(rows: &[SnapshotFile]) -> CoreResult<()> {
    let valid = shared::SNAPSHOT_MIN_CREATED_AT.unix_ms();
    match manifest_of(valid, rows, valid) {
        Ok(_) => Ok(()),
        Err(RowsProblem::Path(problem, _)) => {
            tracing::warn!(
                problem = problem.as_str(),
                "a stored snapshot file has an unsafe relative path; nothing restored"
            );
            Err(BackupFailure::UnsafePath.into())
        }
        Err(RowsProblem::Hash(_)) => Err(BackupFailure::BlobCorrupt.into()),
        Err(RowsProblem::Manifest(details)) => {
            tracing::warn!(
                reason = details.reason.as_str(),
                index = details.index,
                "a stored snapshot breaks the manifest rules; nothing restored"
            );
            Err(BackupFailure::UnsafePath.into())
        }
    }
}

/// Runs the full save path check on `path` ([ADR 0028] § The save path check): an invalid path is
/// `backups.unsafe_path`, a refused one `backups.save_path_rejected`.
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
fn check_path(path: &str, context: &SavePathContext) -> CoreResult<()> {
    match save_path::check_save_path(path, context) {
        Ok(()) => Ok(()),
        Err(SavePathError::Invalid) => Err(BackupFailure::UnsafePath.into()),
        Err(SavePathError::Rejected(reason)) => Err(rejected(reason)),
    }
}

/// The save folder that a restore writes into. The plan opens it before the dialog, and the
/// writes after the approval go through the same handle, so a parent swapped for a link while the
/// dialog is open cannot redirect them.
#[derive(Debug)]
enum SaveTarget {
    /// The save folder exists.
    Existing(Folder),
    /// The save folder is missing: the handle of its parent, which must exist, and the name of
    /// the save folder in it. Only this last component is created, after the approval.
    Missing { parent: Folder, name: OsString },
}

impl SaveTarget {
    /// The open folder: the save folder, or its parent when it is missing.
    fn folder_mut(&mut self) -> &mut Folder {
        match self {
            Self::Existing(folder) | Self::Missing { parent: folder, .. } => folder,
        }
    }
}

/// The resolved form of the save folder: every link resolved. A missing save folder resolves
/// through its parent. Blocking.
///
/// # Errors
///
/// `backups.save_path_missing` when neither the folder nor its parent exists.
fn resolve(save_path: &Path) -> CoreResult<PathBuf> {
    let missing = || CoreError::from(BackupFailure::SavePathMissing);
    match std::fs::canonicalize(save_path) {
        Ok(resolved) => Ok(save_path::plain(resolved)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (save_path.parent(), save_path.file_name()) else {
                return Err(missing());
            };
            let parent = std::fs::canonicalize(parent).map_err(|_| missing())?;
            Ok(save_path::plain(parent).join(name))
        }
        Err(_) => Err(missing()),
    }
}

/// The resolved path of an open folder: as the OS names its handle ([`Folder::real_path`]), or,
/// where the OS has no such name, `canonicalize` of the path it was opened by. Blocking.
fn real_path_of(folder: &Folder, opened_as: &Path) -> CoreResult<PathBuf> {
    match folder.real_path() {
        Ok(Some(path)) => Ok(path),
        Ok(None) | Err(_) => std::fs::canonicalize(opened_as)
            .map(save_path::plain)
            .map_err(|_| BackupFailure::SavePathMissing.into()),
    }
}

/// Opens the save folder, or its parent when it is missing, never through a final link, and
/// returns it with the save folder's resolved path. Blocking.
///
/// # Errors
///
/// `backups.save_path_missing` when neither the folder nor its parent exists;
/// `backups.unsafe_path` when either is a link.
fn open_target(save_path: &Path) -> CoreResult<(SaveTarget, PathBuf)> {
    if let Some(folder) = open_existing_save_folder(save_path)? {
        let resolved = real_path_of(&folder, save_path)?;
        return Ok((SaveTarget::Existing(folder), resolved));
    }
    let missing = || CoreError::from(BackupFailure::SavePathMissing);
    let (Some(parent_path), Some(name)) = (save_path.parent(), save_path.file_name()) else {
        return Err(missing());
    };
    let parent = match Folder::open_path(parent_path) {
        Ok(parent) => parent,
        Err(OpenError::Link) => return Err(BackupFailure::UnsafePath.into()),
        Err(OpenError::WrongKind | OpenError::Io(_)) => return Err(missing()),
    };
    let resolved = real_path_of(&parent, parent_path)?.join(name);
    Ok((
        SaveTarget::Missing {
            parent,
            name: name.to_owned(),
        },
        resolved,
    ))
}

/// After the dialog: the open folder of the plan must still resolve to the path that the plan
/// checked. A parent that was renamed, or swapped for a link, while the dialog was open is
/// refused (`backups.unsafe_path`) before anything is written. On Windows the folder is then
/// pinned to its real path ([`Folder::pin_to_real_path`]). Blocking.
fn check_unchanged(target: &mut SaveTarget, resolved: &Path, save_path: &Path) -> CoreResult<()> {
    let (expected, opened_as) = match target {
        SaveTarget::Existing(_) => (resolved.to_path_buf(), save_path.to_path_buf()),
        SaveTarget::Missing { .. } => (
            resolved.parent().map(Path::to_path_buf).unwrap_or_default(),
            save_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        ),
    };
    let folder = target.folder_mut();
    if real_path_of(folder, &opened_as)? != expected {
        tracing::warn!("the save folder moved while the restore dialog was open; nothing written");
        return Err(BackupFailure::UnsafePath.into());
    }
    folder
        .pin_to_real_path()
        .map_err(|error| write_failed(&error))
}

/// Opens the save folder, never through a final link. `None` when it does not exist. Blocking.
fn open_existing_save_folder(save_path: &Path) -> CoreResult<Option<Folder>> {
    match Folder::open_path(save_path) {
        Ok(folder) => Ok(Some(folder)),
        Err(OpenError::Link) => Err(BackupFailure::UnsafePath.into()),
        Err(OpenError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(OpenError::WrongKind | OpenError::Io(_)) => Err(BackupFailure::SavePathMissing.into()),
    }
}

/// The error for a folder of a path that cannot be opened or created.
fn folder_error(error: OpenError) -> CoreError {
    match error {
        OpenError::Link | OpenError::WrongKind => BackupFailure::UnsafePath.into(),
        OpenError::Io(error) => write_failed(&error),
    }
}

fn write_failed(error: &io::Error) -> CoreError {
    tracing::warn!(%error, "a restore could not write");
    BackupFailure::WriteFailed.into()
}

/// A name as NTFS compares it ([ADR 0069] § L5): each character upper-cased on its own, by the
/// simple mapping, as NTFS's upcase table does. A character whose upper case is one other
/// character of the Basic Multilingual Plane becomes it (`σ` and `ς` both become `Σ`); one whose
/// upper case is longer (`ß` → `SS`), or outside that plane, stays as it is. No Unicode
/// normalization: NTFS keeps `é` and `e` + U+0301 apart.
///
/// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
pub(crate) fn ntfs_name_key(name: &str) -> String {
    name.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(one), None) if c <= '\u{FFFF}' && one <= '\u{FFFF}' => one,
                _ => c,
            }
        })
        .collect()
}

/// The deletes and links of an exact restore: the files in the scope that the snapshot does not
/// hold. On Windows names compare as NTFS compares them ([`ntfs_name_key`]). Blocking.
fn find_deletes(
    target: &SaveTarget,
    scope: &GlobScope,
    rows: &[SnapshotFile],
    max_files: usize,
) -> CoreResult<(Vec<String>, Vec<String>)> {
    let SaveTarget::Existing(folder) = target else {
        return Ok((Vec::new(), Vec::new()));
    };
    let key = |path: &str| {
        if Platform::NATIVE == Platform::Windows {
            // NTFS's own case rule. Not `path_conflict_key`: NTFS keeps two names that differ
            // only in Unicode normalization apart, so an exact restore deletes the one that the
            // snapshot does not hold.
            ntfs_name_key(path)
        } else {
            path.to_owned()
        }
    };
    let kept: HashSet<String> = rows.iter().map(|row| key(&row.relative_path)).collect();
    let found = match walk::walk(folder, scope, max_files) {
        Ok(found) => found,
        Err(CoreError::Backup {
            failure: BackupFailure::NothingToBackUp,
            ..
        }) => return Ok((Vec::new(), Vec::new())),
        Err(error) => return Err(error),
    };
    let deletes = found
        .files
        .iter()
        .filter(|file| !kept.contains(&key(&file.relative_path)))
        .map(|file| file.relative_path.clone())
        .collect();
    let links = found
        .skipped
        .listed
        .iter()
        .filter(|skipped| skipped.reason == SnapshotSkipReason::Link)
        .map(|skipped| skipped.relative_path.clone())
        .collect();
    Ok((deletes, links))
}

/// The open folders from the save folder down to the folder of the last file, by name.
#[derive(Default)]
struct FolderChain {
    stack: Vec<(String, Folder)>,
}

impl FolderChain {
    /// The folder of `folders` (the components of a relative path but its last), opened from
    /// `root` one component at a time; created when `create`, else `None` when one is missing.
    fn open<'a>(
        &'a mut self,
        root: &'a Folder,
        folders: &[&str],
        create: bool,
    ) -> Result<Option<&'a Folder>, OpenError> {
        let keep = self
            .stack
            .iter()
            .zip(folders)
            .take_while(|((open, _), wanted)| open == *wanted)
            .count();
        self.stack.truncate(keep);
        for &name in &folders[keep..] {
            let parent = self.stack.last().map_or(root, |(_, folder)| folder);
            let opened = if create {
                parent.create_folder(OsStr::new(name))
            } else {
                parent.open_folder(OsStr::new(name))
            };
            match opened {
                Ok(folder) => self.stack.push((name.to_owned(), folder)),
                Err(OpenError::Io(error)) if !create && error.kind() == io::ErrorKind::NotFound => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(Some(self.stack.last().map_or(root, |(_, folder)| folder)))
    }
}

/// `<name>.gtt-restore.tmp`.
fn tmp_name(name: &str) -> OsString {
    OsString::from(format!("{name}{RESTORE_TMP_SUFFIX}"))
}

/// The time of `ms` epoch milliseconds.
fn system_time(ms: i64) -> Option<std::time::SystemTime> {
    let epoch = std::time::UNIX_EPOCH;
    let offset = std::time::Duration::from_millis(ms.unsigned_abs());
    if ms >= 0 {
        epoch.checked_add(offset)
    } else {
        epoch.checked_sub(offset)
    }
}

/// Refuses a name that is a link, a folder or a special file: the restore writes only over a
/// regular file, or a free name.
fn require_free_or_file(folder: &Folder, name: &OsStr) -> CoreResult<()> {
    match folder.kind_of_name(name) {
        Ok(None | Some(Kind::File)) => Ok(()),
        Ok(Some(Kind::Link | Kind::Folder | Kind::Special)) => {
            Err(BackupFailure::UnsafePath.into())
        }
        Err(error) => Err(write_failed(&error)),
    }
}

/// Copies the blob into `file`. A read error is `backups.blob_corrupt`.
fn copy_blob(reader: &mut blobs::BlobReader, file: &mut std::fs::File) -> CoreResult<()> {
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                tracing::warn!(%error, "cannot read a blob");
                return Err(BackupFailure::BlobCorrupt.into());
            }
        };
        file.write_all(&buffer[..read])
            .map_err(|error| write_failed(&error))?;
    }
}

/// Writes one file ([ADR 0028] § Restore, step 6). Returns its [`FileKey`] when the OS gives one.
/// Blocking.
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
fn write_file(
    folder: &Folder,
    name: &str,
    store: &BlobStore,
    row: &SnapshotFile,
) -> CoreResult<Option<FileKey>> {
    let target = OsStr::new(name);
    require_free_or_file(folder, target)?;
    let tmp = tmp_name(name);
    // A `.tmp` file left by a crashed restore: removed when it is a regular file, never followed.
    match folder.kind_of_name(&tmp) {
        Ok(None) => {}
        Ok(Some(Kind::File)) => folder.remove_file(&tmp).map_err(folder_error)?,
        Ok(Some(_)) => return Err(BackupFailure::UnsafePath.into()),
        Err(error) => return Err(write_failed(&error)),
    }
    let mut reader = store.open(&row.sha256).map_err(|error| {
        tracing::warn!(%error, "cannot open a blob");
        CoreError::from(BackupFailure::BlobCorrupt)
    })?;
    let mut file = folder
        .create_new_file(&tmp)
        .map_err(|error| write_failed(&error))?;
    let written = copy_blob(&mut reader, &mut file)
        .and_then(|()| reader.finish().map(|_| ()))
        .and_then(|()| file.sync_all().map_err(|error| write_failed(&error)));
    if written.is_ok()
        && let Some(time) = system_time(row.mtime)
        && let Err(error) = file.set_modified(time)
    {
        tracing::debug!(%error, "cannot set the time of a restored file");
    }
    // The rename keeps it: the written file, whatever name it ends up under.
    let key = file_key(&file).ok();
    drop(file);
    let renamed = written
        // Read again right before the rename: a link put in place meanwhile is refused.
        .and_then(|()| require_free_or_file(folder, target))
        .and_then(|()| {
            folder
                .rename(&tmp, target)
                .map_err(|error| write_failed(&error))
        });
    if let Err(error) = renamed {
        let _ = folder.remove_file(&tmp);
        return Err(error);
    }
    folder.sync();
    Ok(key)
}

/// The relative path split into its folders and its name.
fn split(relative_path: &str) -> (Vec<&str>, &str) {
    let mut parts: Vec<&str> = relative_path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    (parts, name)
}

/// Everything the blocking part of a restore needs.
struct WriteInput {
    save_path: PathBuf,
    target: SaveTarget,
    resolved: PathBuf,
    root: BackupsRoot,
    rows: Vec<SnapshotFile>,
    deletes: Vec<String>,
    stop: Arc<AtomicBool>,
    progress: Progress,
    #[cfg(test)]
    before_write: Option<BeforeWrite>,
}

/// What the blocking part did.
#[derive(Debug, Default)]
struct WriteDone {
    written: u64,
    deleted: u64,
    /// Files of the plan that were links when they were to be deleted.
    links: Vec<String>,
}

fn stopped() -> CoreError {
    CoreError::Backup {
        failure: BackupFailure::WriteFailed,
        message: "The restore stopped because the app is closing".to_owned(),
        details: None,
    }
}

/// The blocking part of a restore: steps 5 to 7. See the module documentation.
fn write_all(mut input: WriteInput) -> CoreResult<WriteDone> {
    check_unchanged(&mut input.target, &input.resolved, &input.save_path)?;
    let save_folder = match input.target {
        SaveTarget::Existing(folder) => folder,
        // Only the last component is created, from its parent's handle.
        SaveTarget::Missing { parent, name } => {
            parent.create_folder(&name).map_err(folder_error)?
        }
    };
    let input = WriteRest {
        root: input.root,
        rows: input.rows,
        deletes: input.deletes,
        stop: input.stop,
        progress: input.progress,
        #[cfg(test)]
        before_write: input.before_write,
    };
    write_into(&save_folder, &input)
}

/// What [`write_into`] needs besides the save folder.
struct WriteRest {
    root: BackupsRoot,
    rows: Vec<SnapshotFile>,
    deletes: Vec<String>,
    stop: Arc<AtomicBool>,
    progress: Progress,
    #[cfg(test)]
    before_write: Option<BeforeWrite>,
}

/// Steps 6 and 7 into the open save folder.
fn write_into(save_folder: &Folder, input: &WriteRest) -> CoreResult<WriteDone> {
    let store = BlobStore::of(&input.root);
    let mut done = WriteDone::default();
    let mut chain = FolderChain::default();
    // The files this restore wrote: an exact delete never removes one of them, whatever its
    // name ([ADR 0069] § L5).
    let mut written: HashSet<FileKey> = HashSet::new();
    for row in &input.rows {
        if input.stop.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        #[cfg(test)]
        if let Some(hook) = &input.before_write {
            hook(&row.relative_path);
        }
        let (folders, name) = split(&row.relative_path);
        let folder = chain
            .open(save_folder, &folders, true)
            .map_err(folder_error)?
            .ok_or_else(|| CoreError::from(BackupFailure::WriteFailed))?;
        if let Some(key) = write_file(folder, name, &store, row)? {
            written.insert(key);
        }
        done.written += 1;
        input.progress.add(1, u64::try_from(row.size).unwrap_or(0));
        input.progress.tick();
    }
    let mut chain = FolderChain::default();
    for path in &input.deletes {
        if input.stop.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        // Checked again: a delete path comes from the walk, which keeps only valid ones.
        if validate_snapshot_path(path).is_err() {
            continue;
        }
        let (folders, name) = split(path);
        let folder = match chain.open(save_folder, &folders, false) {
            Ok(Some(folder)) => folder,
            // Gone since the plan.
            Ok(None) => continue,
            // A folder of the path became a link (or no folder): never followed.
            Err(OpenError::Link) => {
                done.links.push(path.clone());
                chain = FolderChain::default();
                continue;
            }
            Err(OpenError::WrongKind) => {
                chain = FolderChain::default();
                continue;
            }
            Err(OpenError::Io(error)) => return Err(write_failed(&error)),
        };
        match folder.remove_file_unless(OsStr::new(name), &written) {
            Ok(true) => {
                done.deleted += 1;
                folder.sync();
            }
            Ok(false) => {
                tracing::warn!("an exact restore kept a file that it had just written");
            }
            Err(OpenError::Link) => done.links.push(path.clone()),
            Err(OpenError::WrongKind) => {}
            Err(OpenError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(OpenError::Io(error)) => return Err(write_failed(&error)),
        }
    }
    Ok(done)
}

/// `error` with the `pre_restore` snapshot named in its details, so that the user can restore
/// it ([ADR 0028] § Restore: a failure half way).
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
fn with_undo(error: CoreError, pre_restore: Option<SnapshotId>) -> CoreError {
    let (failure, message, details) = match error {
        CoreError::Backup {
            failure,
            message,
            details,
        } => (failure, message, details),
        other => {
            tracing::warn!(code = other.code(), "a restore failed half way");
            (
                BackupFailure::WriteFailed,
                BackupFailure::WriteFailed.message().to_owned(),
                None,
            )
        }
    };
    let mut details = match details {
        Some(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    details.insert(
        "pre_restore_snapshot_id".to_owned(),
        pre_restore.map_or(serde_json::Value::Null, |id| {
            serde_json::Value::String(id.to_string())
        }),
    );
    // The fixed text of `unsafe_path` says that nothing was done, which is no longer true.
    let message = if failure == BackupFailure::UnsafePath {
        "A link or an unsafe path was found where none is allowed".to_owned()
    } else {
        message
    };
    let message = if pre_restore.is_some() {
        format!(
            "{message}. The restore stopped half way. The snapshot made before it holds the files as they were"
        )
    } else {
        format!("{message}. The restore stopped half way")
    };
    CoreError::Backup {
        failure,
        message,
        details: Some(serde_json::Value::Object(details)),
    }
}

impl Backups {
    /// The set of games whose restore runs, shared with the launcher.
    #[must_use]
    pub fn restoring(&self) -> &RestoringGames {
        &self.restore.restoring
    }

    /// Sets a function that runs before each file a restore writes, for tests.
    #[cfg(test)]
    pub(crate) fn set_before_write(&self, hook: Option<BeforeWrite>) {
        *self
            .restore
            .before_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hook;
    }

    /// Whether the game runs: a running session in the database, or a session that the tracker
    /// holds and has not written yet.
    async fn game_running(&self, game_id: GameId) -> CoreResult<bool> {
        let unwritten = self
            .restore
            .unwritten
            .lock()
            .iter()
            .any(|session| session.game_id == game_id);
        if unwritten {
            return Ok(true);
        }
        let mut conn = self.pool.acquire().await?;
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM game_session WHERE game_id = ?1 AND ended_at IS NULL)",
        )
        .bind(game_id)
        .fetch_one(&mut *conn)
        .await?)
    }

    pub(super) async fn refuse_running(&self, game_id: GameId) -> CoreResult<()> {
        if self.game_running(game_id).await? {
            return Err(BackupFailure::GameRunning.into());
        }
        Ok(())
    }

    /// The game's name (deleted or not) and config.
    pub(super) async fn game_and_config(
        &self,
        game_id: GameId,
    ) -> CoreResult<(String, BackupConfig)> {
        let mut conn = self.pool.acquire().await?;
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM game WHERE id = ?1")
            .bind(game_id)
            .fetch_optional(&mut *conn)
            .await?;
        let name = name.ok_or_else(|| CoreError::not_found(Entity::Game, game_id))?;
        let config = load_config(&mut conn, game_id)
            .await?
            .ok_or_else(|| CoreError::from(BackupFailure::NoConfig))?;
        Ok((name, config))
    }

    /// Builds the plan ([ADR 0028] § Restore, step 1). See the module documentation.
    ///
    /// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
    async fn plan(&self, snapshot: Snapshot, exact: bool, known: KnownFolders) -> CoreResult<Plan> {
        let (game_name, config) = self.game_and_config(snapshot.game_id).await?;
        let rows: Vec<SnapshotFile> = {
            let mut conn = self.pool.acquire().await?;
            sqlx::query_as(
                "SELECT relative_path, sha256, size, mtime FROM backup_snapshot_file
                 WHERE snapshot_id = ?1 ORDER BY relative_path",
            )
            .bind(snapshot.id)
            .fetch_all(&mut *conn)
            .await?
        };
        check_rows(&rows)?;
        let root = self.root().await?;
        let context = SavePathContext::new(
            known,
            self.data_folder.to_string_lossy().into_owned(),
            root.path.to_string_lossy().into_owned(),
        );
        let scope = config.scope(Platform::NATIVE)?;
        let save_path = PathBuf::from(&config.save_path);
        let stored = config.save_path.clone();
        let max_files = self.max_files.load(Ordering::Relaxed);
        let (rows, deletes, links, target, resolved) = blocking(move || {
            // The full check on the stored path, and on the resolved path of the folder that the
            // plan opens and keeps, against the known folders in the same form.
            check_path(&stored, &context)?;
            let context = context.with_resolved();
            let resolved = resolve(&save_path)?;
            let text = resolved
                .to_str()
                .ok_or_else(|| CoreError::from(BackupFailure::UnsafePath))?;
            check_path(text, context.resolved.as_deref().unwrap_or(&context))?;
            // The folder that the plan keeps open must be the one that was checked.
            let (target, opened) = open_target(&save_path)?;
            if opened != resolved {
                tracing::warn!("the save folder moved while the restore was planned");
                return Err(BackupFailure::UnsafePath.into());
            }
            let (deletes, links) = if exact {
                find_deletes(&target, &scope, &rows, max_files)?
            } else {
                (Vec::new(), Vec::new())
            };
            Ok((rows, deletes, links, target, resolved))
        })
        .await?;
        let write_bytes = rows
            .iter()
            .map(|row| u64::try_from(row.size).unwrap_or(0))
            .sum();
        Ok(Plan {
            snapshot,
            game_name,
            save_path: config.save_path,
            target,
            resolved,
            root,
            rows,
            write_bytes,
            exact,
            deletes,
            links,
        })
    }

    /// `backups_restore_preview`: the counts of a restore and, for an exact restore, the files
    /// it deletes (at most 1000 listed). It decides nothing.
    ///
    /// # Errors
    ///
    /// As [`restore`](Self::restore) before its dialog, but for `backups.game_running` and
    /// `backups.busy`.
    pub async fn restore_preview(
        &self,
        snapshot_id: SnapshotId,
        exact: bool,
    ) -> CoreResult<RestorePreview> {
        let known = blocking(|| Ok(known::from_os())).await?;
        self.restore_preview_with(snapshot_id, exact, known).await
    }

    /// [`restore_preview`](Self::restore_preview) with the known folders given, for tests.
    pub(crate) async fn restore_preview_with(
        &self,
        snapshot_id: SnapshotId,
        exact: bool,
        known: KnownFolders,
    ) -> CoreResult<RestorePreview> {
        let snapshot = self.snapshot_get(snapshot_id).await?;
        let plan = self.plan(snapshot, exact, known).await?;
        Ok(RestorePreview {
            write_count: plan.rows.len() as u64,
            write_bytes: plan.write_bytes,
            delete_count: plan.deletes.len() as u64,
            delete_paths: plan
                .deletes
                .iter()
                .take(MAX_PREVIEW_DELETES)
                .cloned()
                .collect(),
            links_left: plan.links,
        })
    }

    /// `backups_restore`: restores a snapshot into its game's save folder after the native
    /// confirmation ([ADR 0028] § Restore). See the module documentation. Emits
    /// `backup-progress`, and `backups-changed` for the `pre_restore` snapshot.
    ///
    /// # Errors
    ///
    /// - `backups.snapshot_not_found`, `game.not_found`, `backups.no_config`
    /// - `backups.game_running` before the dialog or after it; `backups.busy` while a restore of
    ///   the game waits or runs
    /// - `backups.save_path_rejected` (exact restore, or a save folder in GTT's data),
    ///   `backups.save_path_missing`, `backups.root_unavailable`, `backups.too_many_files`
    /// - `backups.unsafe_path` for a bad stored path or a link in the way, before any write or
    ///   half way
    /// - `backups.blob_corrupt`, `backups.write_failed`
    ///
    /// A failure after the `pre_restore` snapshot has `pre_restore_snapshot_id` in its details.
    ///
    /// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
    pub async fn restore<C: BackupConfirmer>(
        &self,
        snapshot_id: SnapshotId,
        exact: bool,
        confirmer: &C,
    ) -> CoreResult<RestoreOutcome> {
        let known = blocking(|| Ok(known::from_os())).await?;
        self.restore_with(snapshot_id, exact, confirmer, known)
            .await
    }

    /// [`restore`](Self::restore) with the known folders given, for tests.
    pub(crate) async fn restore_with<C: BackupConfirmer>(
        &self,
        snapshot_id: SnapshotId,
        exact: bool,
        confirmer: &C,
        known: KnownFolders,
    ) -> CoreResult<RestoreOutcome> {
        self.restore_from(snapshot_id, exact, confirmer, known, None)
            .await
    }

    /// The local restore of a cloud restore: [`restore_with`](Self::restore_with) of the new
    /// `cloud_restore` snapshot, whose dialog names the server snapshot (`source`). Its end runs
    /// the game's retention also without a `pre_restore` snapshot, for the `cloud_restore` one
    /// ([ADR 0069] § L1).
    ///
    /// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
    pub(crate) async fn restore_from_cloud<C: BackupConfirmer>(
        &self,
        snapshot_id: SnapshotId,
        exact: bool,
        confirmer: &C,
        known: KnownFolders,
        source: CloudSource,
    ) -> CoreResult<RestoreOutcome> {
        self.restore_from(snapshot_id, exact, confirmer, known, Some(source))
            .await
    }

    /// Fails with `backups.unsafe_path` when the game's save folder is no longer `save_path`.
    async fn same_save_path(&self, game_id: GameId, save_path: &str) -> CoreResult<()> {
        let (_, config) = self.game_and_config(game_id).await?;
        if config.save_path != save_path {
            tracing::warn!(%game_id, "the save folder changed during a restore; nothing written");
            return Err(BackupFailure::UnsafePath.into());
        }
        Ok(())
    }

    async fn restore_from<C: BackupConfirmer>(
        &self,
        snapshot_id: SnapshotId,
        exact: bool,
        confirmer: &C,
        known: KnownFolders,
        cloud: Option<CloudSource>,
    ) -> CoreResult<RestoreOutcome> {
        let from_cloud = cloud.is_some();
        let snapshot = self.snapshot_get(snapshot_id).await?;
        let game_id = snapshot.game_id;
        self.game_and_config(game_id).await?;
        self.refuse_running(game_id).await?;
        let key = OperationKey::game(game_id, OperationKind::Restore);
        let Acquired::Run(guard) = self.lock.acquire(key, Admission::Refuse).await? else {
            // `Refuse` never joins.
            return Err(BackupFailure::Busy.into());
        };
        let _mark = self.restore.restoring.mark(game_id);
        // Again under the lock: the game may have started while this waited.
        self.refuse_running(game_id).await?;
        let plan = self.plan(snapshot, exact, known).await?;

        let request = restore_confirm_request(&plan.confirm_info(cloud), &TimeZone::system());
        if confirmer.confirm(&request).await != Confirmation::Approved {
            return Ok(RestoreOutcome::Declined);
        }
        self.refuse_running(game_id).await?;
        // The save folder must still resolve to the folder that the dialog named, before even
        // the `pre_restore` snapshot reads it.
        let Plan {
            save_path,
            mut target,
            resolved,
            root,
            rows,
            write_bytes,
            deletes,
            links,
            ..
        } = plan;
        let (target, resolved) = {
            let save_path = PathBuf::from(&save_path);
            blocking(move || {
                check_unchanged(&mut target, &resolved, &save_path)?;
                Ok((target, resolved))
            })
            .await?
        };
        // The `pre_restore` snapshot reads the folder of the config. It must be the folder that
        // the restore writes to, or it is no undo: an import can change it while the dialog is open.
        self.same_save_path(game_id, &save_path).await?;
        let pre_restore = self
            .snapshot_pre_restore(&guard, game_id)
            .await?
            .map(|created| created.snapshot.id);
        let undo = |error| with_undo(error, pre_restore);
        self.same_save_path(game_id, &save_path)
            .await
            .map_err(undo)?;
        check_rows(&rows).map_err(undo)?;

        // Only the files that the `pre_restore` snapshot holds are deleted.
        let held: HashSet<String> = match pre_restore {
            Some(id) => {
                let mut conn = self.pool.acquire().await.map_err(|e| undo(e.into()))?;
                sqlx::query_scalar::<_, String>(
                    "SELECT relative_path FROM backup_snapshot_file WHERE snapshot_id = ?1",
                )
                .bind(id)
                .fetch_all(&mut *conn)
                .await
                .map_err(|e| undo(e.into()))?
                .into_iter()
                .collect()
            }
            None => HashSet::new(),
        };
        let (deletes, not_deleted): (Vec<String>, Vec<String>) =
            deletes.into_iter().partition(|path| held.contains(path));

        let progress = Progress::new(self.events.clone(), Some(game_id), BackupOperation::Restore);
        progress.set_totals(rows.len() as u64, write_bytes);
        let input = WriteInput {
            save_path: PathBuf::from(&save_path),
            target,
            resolved,
            root,
            rows,
            deletes,
            stop: Arc::clone(&self.stop),
            progress: progress.clone(),
            #[cfg(test)]
            before_write: self
                .restore
                .before_write
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        };
        let result = blocking(move || Ok(write_all(input))).await;
        progress.finish();
        let done = result.and_then(|done| done).map_err(undo)?;
        let mut links_left = links;
        for link in done.links {
            if !links_left.contains(&link) {
                links_left.push(link);
            }
        }
        tracing::info!(
            %game_id,
            written = done.written,
            deleted = done.deleted,
            links = links_left.len(),
            exact,
            "snapshot restored"
        );
        // The pre-restore snapshot (and the `cloud_restore` snapshot of a cloud restore) is a new
        // snapshot: apply the game's retention now, as after any snapshot (ADR 0029). Not before
        // the write: retention could then delete the snapshot that is being restored, and GC its
        // blobs. Not before the dialog either (ADR 0069 § L1).
        if pre_restore.is_some() || from_cloud {
            self.retention_after_snapshot(&guard, game_id).await;
        }
        drop(guard);
        Ok(RestoreOutcome::Restored(RestoreSummary {
            files_written: done.written,
            files_deleted: done.deleted,
            links_left,
            not_deleted,
            pre_restore_snapshot_id: pre_restore,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::ffi::OsStr;

    use super::super::folder::{Folder, file_key};
    use super::ntfs_name_key;

    #[test]
    fn names_compare_as_ntfs_upper_cases_them() {
        // ASCII.
        assert_eq!(ntfs_name_key("Save/slot1.SAV"), "SAVE/SLOT1.SAV");
        assert_eq!(ntfs_name_key("a.sav"), ntfs_name_key("A.Sav"));
        // Both lower-case sigmas are one name with the capital, as on NTFS.
        assert_eq!(ntfs_name_key("σ"), "Σ");
        assert_eq!(ntfs_name_key("ς"), "Σ");
        assert_eq!(ntfs_name_key("ὀδυσσεύς"), ntfs_name_key("ὈΔΥΣΣΕΎΣ"));
        // `ß` upper-cases to two characters: it stays, and is not `SS` or `ẞ`.
        assert_eq!(ntfs_name_key("ß"), "ß");
        assert_ne!(ntfs_name_key("straße"), ntfs_name_key("STRASSE"));
        assert_ne!(ntfs_name_key("ß"), ntfs_name_key("ẞ"));
        // Other characters with a longer upper case stay too.
        assert_eq!(ntfs_name_key("ŉ"), "ŉ");
        // No normalization: NTFS keeps these two apart.
        assert_ne!(ntfs_name_key("caf\u{e9}"), ntfs_name_key("cafe\u{301}"));
        // Outside the Basic Multilingual Plane nothing changes (NTFS's table has none).
        assert_eq!(ntfs_name_key("\u{10428}"), "\u{10428}");
        // The Kelvin sign is its own upper case; `k` is not it.
        assert_ne!(ntfs_name_key("k"), ntfs_name_key("\u{212a}"));
    }

    #[test]
    fn a_delete_keeps_a_file_with_a_key_it_is_told_to_keep() {
        let dir = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
        std::fs::write(dir.path().join("kept.sav"), b"x").expect("write");
        std::fs::write(dir.path().join("gone.sav"), b"y").expect("write");
        let folder = Folder::open_path(dir.path()).expect("folder");
        let kept = file_key(&folder.open_file(OsStr::new("kept.sav")).expect("open")).expect("key");
        let keep: HashSet<_> = [kept].into();
        assert!(
            !folder
                .remove_file_unless(OsStr::new("kept.sav"), &keep)
                .expect("kept")
        );
        assert!(dir.path().join("kept.sav").exists());
        assert!(
            folder
                .remove_file_unless(OsStr::new("gone.sav"), &keep)
                .expect("deleted")
        );
        assert!(!dir.path().join("gone.sav").exists());
        // The key follows the file through a rename.
        std::fs::rename(dir.path().join("kept.sav"), dir.path().join("other.sav")).expect("mv");
        assert!(
            !folder
                .remove_file_unless(OsStr::new("other.sav"), &keep)
                .expect("kept")
        );
    }
}
