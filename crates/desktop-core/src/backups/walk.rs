//! The walk of a save folder ([ADR 0028] § Creating a snapshot, step 2).
//!
//! The walk starts from a [`Folder`] handle on the save folder and opens each subfolder from the
//! handle of its parent ([`super::folder`]), never by a path string and never through a link. It
//! keeps the regular files in the scope of the globs, and skips, counts and lists (at most
//! [`MAX_LISTED`]) links, special files, paths that break the shared path rules
//! ([`protocol::saves::validate_snapshot_path`], [ADR 0067]), paths that clash with a kept path
//! ([`protocol::saves::path_conflict_key`]) and folders it cannot open. Files that cannot be opened are found later, when
//! they are read, and skipped as `unreadable` then. A name that ends in `.gtt-restore.tmp` (the
//! leftover of a restore that crashed, [`RESTORE_TMP_SUFFIX`]) is skipped silently: it is neither
//! kept, nor counted, nor listed.
//!
//! [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md

use std::ffi::{OsStr, OsString};

use protocol::saves::{path_conflict_key, validate_snapshot_path};
use serde::{Deserialize, Serialize};

use super::BackupFailure;
use super::config::GlobScope;
use super::folder::{Folder, Kind, OpenError};
use super::restore::RESTORE_TMP_SUFFIX;
use crate::error::{CoreError, CoreResult};

/// The most files a snapshot takes: the cloud's limit for one manifest.
pub const MAX_FILES: usize = 100_000;

/// The most skipped files that a snapshot lists. All are counted.
pub const MAX_LISTED: usize = 100;

/// Why the walk skipped a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotSkipReason {
    /// A symbolic link, a junction or another reparse point. A link to a folder is not entered.
    Link,
    /// A FIFO, a socket or a device.
    Special,
    /// The relative path breaks the shared path rules ([`validate_snapshot_path`]): it could not
    /// be restored on Windows, and the cloud refuses it.
    InvalidPath,
    /// The path clashes with a file kept before it in sorted order: it differs only in case or
    /// Unicode normalization, or one of the two is named as a folder of the other
    /// ([`path_conflict_key`]). The name stays `case_clash`, as stored and shown.
    CaseClash,
    /// The file (or its folder) could not be opened or read.
    Unreadable,
}

/// A skipped file, as the snapshot lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SnapshotSkippedFile {
    /// `/`-separated. A name that is no valid Unicode is shown with U+FFFD in its place.
    pub relative_path: String,
    pub reason: SnapshotSkipReason,
}

/// The skipped files: all counted, the first [`MAX_LISTED`] listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub(crate) listed: Vec<SnapshotSkippedFile>,
    pub(crate) count: u64,
}

impl Skipped {
    pub(crate) fn add(&mut self, relative_path: String, reason: SnapshotSkipReason) {
        self.count += 1;
        if self.listed.len() < MAX_LISTED {
            self.listed.push(SnapshotSkippedFile {
                relative_path,
                reason,
            });
        }
    }
}

/// A folder that the walk found: its name in its parent, and its parent's index. The save folder
/// itself is index 0, with no parent.
#[derive(Debug, Clone)]
pub(crate) struct FolderNode {
    pub(crate) parent: Option<usize>,
    pub(crate) name: OsString,
}

/// A file that the walk keeps.
#[derive(Debug, Clone)]
pub(crate) struct WalkedFile {
    pub(crate) relative_path: String,
    /// The index of its folder in [`Walk::folders`].
    pub(crate) folder: usize,
    pub(crate) name: OsString,
    pub(crate) size: u64,
    pub(crate) mtime: i64,
}

/// What the walk found.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    pub(crate) folders: Vec<FolderNode>,
    /// In `relative_path` order (byte order).
    pub(crate) files: Vec<WalkedFile>,
    pub(crate) skipped: Skipped,
}

impl Walk {
    /// The indexes of the folders from the save folder (excluded) down to `folder` (included).
    pub(crate) fn chain(&self, folder: usize) -> Vec<usize> {
        let mut chain = Vec::new();
        let mut current = Some(folder);
        while let Some(index) = current {
            let node = &self.folders[index];
            if node.parent.is_none() {
                break;
            }
            chain.push(index);
            current = node.parent;
        }
        chain.reverse();
        chain
    }
}

/// The relative path of `name` in the folder at `prefix`, or `None` when the name is no valid
/// Unicode.
fn join(prefix: &str, name: &OsStr) -> Option<String> {
    let name = name.to_str()?;
    Some(if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    })
}

fn join_lossy(prefix: &str, name: &OsStr) -> String {
    let name = name.to_string_lossy();
    if prefix.is_empty() {
        name.into_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

/// Walks the folder `root`. `max_files` is [`MAX_FILES`] outside tests. Blocking.
///
/// # Errors
///
/// - `backups.too_many_files` when more than `max_files` files are in the scope
/// - `backups.nothing_to_back_up` when no file is in the scope
/// - `backups.save_path_missing` when the save folder itself cannot be listed
pub(crate) fn walk(root: &Folder, scope: &GlobScope, max_files: usize) -> CoreResult<Walk> {
    let mut walk = Walk {
        folders: vec![FolderNode {
            parent: None,
            name: OsString::new(),
        }],
        ..Walk::default()
    };
    let entries = root
        .entries()
        .map_err(|_| CoreError::from(BackupFailure::SavePathMissing))?;
    // Depth first: a folder's handle stays open only while its subfolders are walked.
    let mut files = Vec::new();
    visit(
        &mut walk, &mut files, root, 0, "", entries, scope, max_files, 0,
    )?;
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    drop_clashes(&mut files, &mut walk.skipped);
    if files.is_empty() {
        return Err(BackupFailure::NothingToBackUp.into());
    }
    walk.files = files;
    Ok(walk)
}

/// How deep the walk goes. Deeper folders are skipped as unreadable: no real save folder nests
/// this deep, and the cloud's 1024-byte path limit is reached long before.
const MAX_DEPTH: usize = 256;

#[allow(clippy::too_many_arguments)]
fn visit(
    walk: &mut Walk,
    files: &mut Vec<WalkedFile>,
    folder: &Folder,
    index: usize,
    prefix: &str,
    mut entries: Vec<super::folder::Entry>,
    scope: &GlobScope,
    max_files: usize,
    depth: usize,
) -> CoreResult<()> {
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for entry in entries {
        let Some(path) = join(prefix, &entry.name) else {
            // A name that is no Unicode cannot be stored: listed as an invalid path.
            if entry.kind != Kind::Folder {
                walk.skipped.add(
                    join_lossy(prefix, &entry.name),
                    SnapshotSkipReason::InvalidPath,
                );
            } else {
                walk.skipped.add(
                    format!("{}/", join_lossy(prefix, &entry.name)),
                    SnapshotSkipReason::InvalidPath,
                );
            }
            continue;
        };
        match entry.kind {
            Kind::Folder => {
                if depth + 1 >= MAX_DEPTH {
                    walk.skipped
                        .add(format!("{path}/"), SnapshotSkipReason::Unreadable);
                    continue;
                }
                let sub = match folder.open_folder(&entry.name) {
                    Ok(sub) => sub,
                    Err(OpenError::Link) => {
                        if scope.contains(&path) {
                            walk.skipped.add(path, SnapshotSkipReason::Link);
                        }
                        continue;
                    }
                    Err(OpenError::WrongKind | OpenError::Io(_)) => {
                        walk.skipped
                            .add(format!("{path}/"), SnapshotSkipReason::Unreadable);
                        continue;
                    }
                };
                let sub_entries = match sub.entries() {
                    Ok(entries) => entries,
                    Err(_) => {
                        walk.skipped
                            .add(format!("{path}/"), SnapshotSkipReason::Unreadable);
                        continue;
                    }
                };
                let sub_index = walk.folders.len();
                walk.folders.push(FolderNode {
                    parent: Some(index),
                    name: entry.name,
                });
                visit(
                    walk,
                    files,
                    &sub,
                    sub_index,
                    &path,
                    sub_entries,
                    scope,
                    max_files,
                    depth + 1,
                )?;
            }
            kind => {
                // A restore's leftover: never part of a snapshot, and not worth a line.
                if !scope.contains(&path) || path.ends_with(RESTORE_TMP_SUFFIX) {
                    continue;
                }
                match kind {
                    Kind::Link => walk.skipped.add(path, SnapshotSkipReason::Link),
                    Kind::Special => walk.skipped.add(path, SnapshotSkipReason::Special),
                    _ if validate_snapshot_path(&path).is_err() => {
                        walk.skipped.add(path, SnapshotSkipReason::InvalidPath);
                    }
                    _ => {
                        if files.len() >= max_files {
                            return Err(BackupFailure::TooManyFiles.into());
                        }
                        files.push(WalkedFile {
                            relative_path: path,
                            folder: index,
                            name: entry.name,
                            size: entry.size,
                            mtime: entry.mtime,
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

/// Drops the files whose path clashes with a file kept before it in `relative_path` order, as
/// [`protocol::saves::check_manifest`] would refuse the pair: their [`path_conflict_key`]s are
/// equal (`Save.dat` and `save.dat`, `é` in NFC and in NFD), or one key is a folder of the other
/// (`a` and `A/b`). The first of a clashing group is kept, the rest skipped as `case_clash`. Every
/// path here passed [`validate_snapshot_path`].
///
/// O(n log n) and O(total path bytes) memory. The keys are sorted as `check_manifest` sorts them,
/// with `/` as NUL: the files whose key is `K` or under `K/` then form one run that starts at `K`.
/// Two files clash when one lies in the other's run. Going through the files in order, two
/// Fenwick trees over the sorted positions answer, for each file, whether a kept file lies in its
/// run (a kept file with its key or under it) and whether its position lies in the run of a kept
/// file (a kept file with its key or one of its folders).
fn drop_clashes(files: &mut Vec<WalkedFile>, skipped: &mut Skipped) {
    let count = files.len();
    let keys: Vec<Vec<u8>> = files
        .iter()
        .map(|file| folded_key(&file.relative_path))
        .collect();
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_unstable_by(|&a, &b| keys[a].cmp(&keys[b]).then(a.cmp(&b)));
    // Each file's position in `order`, and the end (exclusive) of its run there.
    let mut position = vec![0; count];
    let mut run_end = vec![count; count];
    // The files whose run holds the current position: a chain of folders, the deepest last.
    let mut open: Vec<usize> = Vec::new();
    for (at, &file) in order.iter().enumerate() {
        position[file] = at;
        while let Some(&top) = open.last() {
            if is_self_or_folder(&keys[top], &keys[file]) {
                break;
            }
            run_end[top] = at;
            open.pop();
        }
        open.push(file);
    }
    // The positions of the kept files, and the runs of the kept files (+1 at the start, -1 at
    // the end, so that a prefix sum is the number of kept runs that hold a position).
    let mut kept_at = Fenwick::new(count);
    let mut kept_runs = Fenwick::new(count);
    let mut keep = vec![false; count];
    for file in 0..count {
        let (start, end) = (position[file], run_end[file]);
        let under = kept_at.prefix(end) > kept_at.prefix(start);
        let over = kept_runs.prefix(start + 1) > 0;
        if under || over {
            continue;
        }
        keep[file] = true;
        kept_at.add(start, 1);
        kept_runs.add(start, 1);
        if end < count {
            kept_runs.add(end, -1);
        }
    }
    let mut keep = keep.into_iter();
    files.retain(|file| {
        let kept = keep.next().unwrap_or(true);
        if !kept {
            skipped.add(file.relative_path.clone(), SnapshotSkipReason::CaseClash);
        }
        kept
    });
}

/// The [`path_conflict_key`] as bytes, with each `/` replaced by NUL, as `check_manifest` sorts
/// it. A valid path holds no NUL, and folding adds none, so NUL marks the separators only; being
/// the smallest byte, it sorts every `K/…` right after `K` and before every `K-…` or `K.…`.
fn folded_key(path: &str) -> Vec<u8> {
    let mut key = path_conflict_key(path).into_bytes();
    for byte in &mut key {
        if *byte == b'/' {
            *byte = 0;
        }
    }
    key
}

/// Whether `folder` is `key` or one of its folders. Both are [`folded_key`]s.
fn is_self_or_folder(folder: &[u8], key: &[u8]) -> bool {
    key.strip_prefix(folder)
        .is_some_and(|rest| rest.first().is_none_or(|&byte| byte == 0))
}

/// A Fenwick (binary indexed) tree of counts: add at a position, sum of a prefix, both in
/// O(log n).
struct Fenwick(Vec<i64>);

impl Fenwick {
    fn new(len: usize) -> Self {
        Self(vec![0; len + 1])
    }

    /// Adds `value` at `position`.
    fn add(&mut self, position: usize, value: i64) {
        let mut at = position + 1;
        while at < self.0.len() {
            self.0[at] += value;
            at += at & at.wrapping_neg();
        }
    }

    /// The sum of the positions before `end`.
    fn prefix(&self, end: usize) -> i64 {
        let mut sum = 0;
        let mut at = end;
        while at > 0 {
            sum += self.0[at];
            at &= at - 1;
        }
        sum
    }
}
