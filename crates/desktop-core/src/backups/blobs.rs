//! The blob store: `<root>/blobs/<aa>/<sha256>`, one file for each unique content ([ADR 0006],
//! [ADR 0028] § Creating a snapshot, step 4).
//!
//! - [`BlobStore::prepare`] opens the root (following a link: the user chose it) and then
//!   `blobs/` and every `<aa>/` folder by handle ([`Folder`]), never through a link; a missing one
//!   is created from its parent's handle.
//! - A blob is written to `<aa>/<sha256>.<random>.tmp`, created new (`O_EXCL`) from the folder's
//!   handle and not through a link, hashed while it is written, `fsync`ed, and renamed to its name
//!   in the same folder. On Unix the folder is `fsync`ed after the rename. A blob is never visible
//!   half-written.
//! - When the hash of the bytes is not the expected one, the `.tmp` file is removed and the
//!   caller learns the real hash ([`Written::Mismatch`]): the source changed while it was copied,
//!   or a server sent other bytes than its manifest names.
//! - The bytes come from a reader ([`BlobStore::write`], a snapshot) or in pieces
//!   ([`BlobStore::begin`] and [`PartialBlob`], a cloud restore's download, which can also empty
//!   the file and start again).
//! - On every failure the `.tmp` file is removed.
//! - On Unix, blobs have mode `0600` and the folders of the store `0700`, whatever the umask. On
//!   Windows `blobs/` is created with a private DACL that its folders and files inherit, and each
//!   open to write checks it again ([`ensure_private`], [ADR 0052]).
//! - [`BlobStore::open`] opens a blob for a restore; [`BlobReader`] hashes what it reads, and
//!   [`BlobReader::finish`] says whether the content matched its name.
//!
//! [ADR 0006]: ../../../../docs/decisions/0006-content-addressed-backups.md
//! [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
//! [ADR 0052]: ../../../../docs/decisions/0052-a-private-blob-store-on-windows.md

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use super::BackupFailure;
use super::acl::{self, PrivateError};
use super::folder::{Folder, OpenError};
use super::root::{BLOBS_DIR, BackupsRoot};
use crate::error::{CoreError, CoreResult};

/// The size of a read while hashing or copying.
const BUFFER_BYTES: usize = 64 * 1024;

/// The hex digits of a hash, in lower case.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Whether `text` is a SHA-256 as the store names blobs: 64 lower-case hex digits.
pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Why a copy or a hash stopped.
#[derive(Debug)]
pub(crate) enum CopyError {
    /// Reading the source failed.
    Read(io::Error),
    /// Writing the blob failed.
    Write(io::Error),
    /// The core is shutting down.
    Stopped,
}

/// Reads `reader` to its end through SHA-256: the hash and the number of bytes.
pub(crate) fn hash_reader(
    mut reader: impl Read,
    stop: &AtomicBool,
) -> Result<(String, u64), CopyError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; BUFFER_BYTES];
    let mut size = 0_u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(CopyError::Stopped);
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(CopyError::Read(error)),
        };
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    Ok((hex(&hasher.finalize()), size))
}

/// What [`BlobStore::write`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Written {
    /// The blob is in the store, `size` bytes.
    Stored { size: u64 },
    /// The bytes did not hash to the expected hash; nothing was stored.
    Mismatch { actual: String, size: u64 },
}

/// The open folders of a store that is ready for writing.
#[derive(Debug)]
pub(crate) struct OpenStore {
    /// The root, opened following a link (the user chose it).
    pub(crate) root: Folder,
    /// `blobs/`, opened from the root's handle, never through a link.
    pub(crate) blobs: Folder,
}

impl OpenStore {
    /// Opens the blob `sha256` for reading through the folder handles: `<aa>/` and the file are
    /// opened from `blobs/`, never through a link. For the upload worker, which holds no root
    /// lock ([ADR 0068]): a blob that GC or a root move took away is an error here. Blocking.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a name that is no hash, `InvalidData` for a link or no plain file,
    /// `NotFound` when it is gone, and any other error of the opens.
    ///
    /// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
    pub(crate) fn open_blob_file(&self, sha256: &str) -> io::Result<File> {
        if !is_sha256(sha256) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let open_error = |error: OpenError| match error {
            OpenError::Io(error) => error,
            OpenError::Link | OpenError::WrongKind => io::Error::from(io::ErrorKind::InvalidData),
        };
        let shard = self
            .blobs
            .open_folder(shard_of(sha256))
            .map_err(open_error)?;
        shard.open_file(OsStr::new(sha256)).map_err(open_error)
    }

    /// [`open_blob_file`](Self::open_blob_file) as a [`BlobReader`], which hashes what it reads.
    /// Blocking.
    ///
    /// # Errors
    ///
    /// As [`open_blob_file`](Self::open_blob_file).
    pub(crate) fn open_blob(&self, sha256: &str) -> io::Result<BlobReader> {
        Ok(BlobReader {
            file: self.open_blob_file(sha256)?,
            hasher: Sha256::new(),
            expected: sha256.to_owned(),
            size: 0,
        })
    }
}

/// The blob store of a root.
#[derive(Debug, Clone)]
pub(crate) struct BlobStore {
    blobs: PathBuf,
    /// The open folders, after [`prepare`](Self::prepare).
    open: Option<Arc<OpenStore>>,
}

/// The name of the `<aa>/` folder of a blob.
pub(crate) fn shard_of(sha256: &str) -> &OsStr {
    OsStr::new(&sha256[..2])
}

/// `blobs/` of `root`, opened by handle: the root following a link, `blobs/` never through one.
/// `Ok(None)` when either is missing. Blocking.
///
/// # Errors
///
/// [`OpenError::Link`] when `blobs/` is a link; any other error of the opens.
pub(crate) fn open_existing(root: &BackupsRoot) -> Result<Option<OpenStore>, OpenError> {
    let not_found = |error: &OpenError| matches!(error, OpenError::Io(e) if e.kind() == io::ErrorKind::NotFound);
    let root = match Folder::open_path_following(&root.path) {
        Ok(root) => root,
        Err(error) if not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    match root.open_folder(OsStr::new(BLOBS_DIR)) {
        Ok(blobs) => Ok(Some(OpenStore { root, blobs })),
        Err(error) if not_found(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Checks `blobs/`, opened to write (a snapshot, GC, a root move), and sets its private DACL
/// again when it was changed ([ADR 0052]). Nothing to do on Unix. Blocking.
///
/// # Errors
///
/// `backups.unsafe_path` when another account owns the folder; `backups.write_failed` when its
/// permissions cannot be read or set.
///
/// [ADR 0052]: ../../../../docs/decisions/0052-a-private-blob-store-on-windows.md
pub(crate) fn ensure_private(blobs: &Folder) -> CoreResult<()> {
    match acl::ensure_private(blobs) {
        Ok(()) => Ok(()),
        Err(PrivateError::ForeignOwner) => {
            tracing::warn!("another account owns the folder of the blob store");
            Err(BackupFailure::UnsafePath.into())
        }
        Err(PrivateError::Io(error)) => {
            tracing::warn!(%error, "cannot make the blob store private");
            Err(BackupFailure::WriteFailed.into())
        }
    }
}

impl BlobStore {
    /// The store of `root`, for reading: nothing is created.
    pub(crate) fn of(root: &BackupsRoot) -> Self {
        Self {
            blobs: root.blobs(),
            open: None,
        }
    }

    /// The store of `root`, ready for writing: creates the root (when missing, by its path) and
    /// opens it, then opens `blobs/` from its handle, never through a link, and creates it when
    /// missing (mode `0700` on Unix, the private DACL on Windows). Then [`ensure_private`].
    /// Blocking.
    ///
    /// # Errors
    ///
    /// `backups.unsafe_path` when `blobs/` is a link or no folder, or another account owns it;
    /// `backups.write_failed` when a folder cannot be created or opened, or its permissions
    /// cannot be set.
    pub(crate) fn prepare(root: &BackupsRoot) -> CoreResult<Self> {
        let write_failed = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "cannot create the blob store");
            CoreError::from(BackupFailure::WriteFailed)
        };
        if !root.path.exists() {
            create_private_folder(&root.path, true).map_err(|error| write_failed(&error))?;
        }
        let root_folder = match Folder::open_path_following(&root.path) {
            Ok(folder) => folder,
            Err(OpenError::WrongKind) => return Err(BackupFailure::UnsafePath.into()),
            Err(OpenError::Link) => return Err(write_failed(&"the root is a link")),
            Err(OpenError::Io(error)) => return Err(write_failed(&error)),
        };
        let blobs = root_folder
            .create_store_folder(OsStr::new(BLOBS_DIR))
            .map_err(|error| match error {
                OpenError::Link | OpenError::WrongKind => {
                    CoreError::from(BackupFailure::UnsafePath)
                }
                OpenError::Io(error) => write_failed(&error),
            })?;
        ensure_private(&blobs)?;
        Ok(Self {
            blobs: root.blobs(),
            open: Some(Arc::new(OpenStore {
                root: root_folder,
                blobs,
            })),
        })
    }

    /// The open folders, after [`prepare`](Self::prepare).
    pub(crate) fn open_folders(&self) -> Option<&OpenStore> {
        self.open.as_deref()
    }

    /// The open folders, taken out of the store.
    pub(crate) fn into_open(self) -> Option<Arc<OpenStore>> {
        self.open
    }

    /// The path of the blob `sha256`.
    pub(crate) fn path_of(&self, sha256: &str) -> PathBuf {
        self.blobs.join(&sha256[..2]).join(sha256)
    }

    /// Writes the bytes of `source` as the blob `expected`, through a [`PartialBlob`]. See the
    /// module documentation. The store must come from [`prepare`](Self::prepare). Blocking.
    pub(crate) fn write(
        &self,
        expected: &str,
        mut source: impl Read,
        stop: &AtomicBool,
    ) -> Result<Written, CopyError> {
        let mut blob = self.begin(expected).map_err(CopyError::Write)?;
        let mut buffer = vec![0_u8; BUFFER_BYTES];
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(CopyError::Stopped);
            }
            let read = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(CopyError::Read(error)),
            };
            blob.append(&buffer[..read]).map_err(CopyError::Write)?;
        }
        blob.finish().map_err(CopyError::Write)
    }

    /// Starts the blob `expected`: a new `<aa>/<sha256>.<random>.tmp` file, created from the
    /// folder's handle (see the module documentation). The bytes come through
    /// [`PartialBlob::append`]. The store must come from [`prepare`](Self::prepare). Blocking.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a name that is no hash; any error of the opens and the create.
    pub(crate) fn begin(&self, expected: &str) -> io::Result<PartialBlob> {
        let open = self
            .open
            .as_deref()
            .ok_or_else(|| io::Error::other("the blob store is not prepared"))?;
        if !is_sha256(expected) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let shard = open
            .blobs
            .create_private_folder(shard_of(expected))
            .map_err(|_| io::Error::other("the blob folder cannot be created"))?;
        let tmp = OsString::from(format!("{expected}.{}.tmp", uuid::Uuid::new_v4().simple()));
        let file = shard.create_new_private_file(&tmp)?;
        Ok(PartialBlob {
            shard,
            tmp,
            file: Some(file),
            hasher: Sha256::new(),
            len: 0,
            expected: expected.to_owned(),
        })
    }

    /// Removes the blob `sha256` through the folder handles, when it is a regular file: for a
    /// cloud restore that failed after it stored a blob that no row references yet. A missing
    /// blob is no error. The store must come from [`prepare`](Self::prepare). Blocking.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a name that is no hash; any error of the opens and the delete.
    pub(crate) fn remove(&self, sha256: &str) -> io::Result<()> {
        let open = self
            .open
            .as_deref()
            .ok_or_else(|| io::Error::other("the blob store is not prepared"))?;
        if !is_sha256(sha256) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let shard = match open.blobs.open_folder(shard_of(sha256)) {
            Ok(shard) => shard,
            Err(OpenError::Io(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(OpenError::Io(error)) => return Err(error),
            Err(OpenError::Link | OpenError::WrongKind) => {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
        };
        match shard.remove_file(OsStr::new(sha256)) {
            Ok(()) => {
                shard.sync();
                Ok(())
            }
            Err(OpenError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(OpenError::Io(error)) => Err(error),
            Err(OpenError::Link | OpenError::WrongKind) => {
                Err(io::Error::from(io::ErrorKind::InvalidData))
            }
        }
    }

    /// Opens the blob `sha256` for reading, not through a link. Blocking.
    pub(crate) fn open(&self, sha256: &str) -> io::Result<BlobReader> {
        if !is_sha256(sha256) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let file = crate::legacy::files::open_no_follow(&self.path_of(sha256))?;
        if !crate::legacy::files::is_plain_file(&file.metadata()?) {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(BlobReader {
            file,
            hasher: Sha256::new(),
            expected: sha256.to_owned(),
            size: 0,
        })
    }
}

/// A blob that is being written: its `.tmp` file in `<aa>/`, and the hash of the bytes so far
/// ([`BlobStore::begin`]). [`finish`](Self::finish) stores it under its name when the bytes hash
/// to it. Dropped before that, the `.tmp` file is removed. Blocking, like the store.
#[derive(Debug)]
pub(crate) struct PartialBlob {
    shard: Folder,
    tmp: OsString,
    /// `None` once [`finish`](Self::finish) closed it.
    file: Option<File>,
    hasher: Sha256,
    len: u64,
    expected: String,
}

impl PartialBlob {
    /// The bytes written so far: the length of the `.tmp` file.
    pub(crate) const fn len(&self) -> u64 {
        self.len
    }

    /// Writes `bytes` at the end, and hashes them.
    ///
    /// # Errors
    ///
    /// Any error of the write.
    pub(crate) fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut file = self
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("the blob is finished"))?;
        file.write_all(bytes)?;
        self.hasher.update(bytes);
        self.len += bytes.len() as u64;
        Ok(())
    }

    /// Empties the `.tmp` file and the hash, to write the blob again from its first byte.
    ///
    /// # Errors
    ///
    /// Any error of the truncation.
    pub(crate) fn restart(&mut self) -> io::Result<()> {
        let mut file = self
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("the blob is finished"))?;
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        self.hasher = Sha256::new();
        self.len = 0;
        Ok(())
    }

    /// The end: when the bytes hash to the expected name, the file is `fsync`ed and renamed to
    /// it ([`Written::Stored`]); otherwise it is removed ([`Written::Mismatch`]).
    ///
    /// # Errors
    ///
    /// Any error of the `fsync` or the rename; the `.tmp` file is then removed.
    pub(crate) fn finish(mut self) -> io::Result<Written> {
        let hasher = std::mem::replace(&mut self.hasher, Sha256::new());
        let actual = hex(&hasher.finalize());
        let size = self.len;
        if actual != self.expected {
            // `Drop` removes the file.
            return Ok(Written::Mismatch { actual, size });
        }
        let file = self
            .file
            .take()
            .ok_or_else(|| io::Error::other("the blob is finished"))?;
        file.sync_all()?;
        drop(file);
        self.shard.rename(&self.tmp, OsStr::new(&self.expected))?;
        self.shard.sync();
        // Renamed: nothing for `Drop` to remove.
        self.tmp.clear();
        Ok(Written::Stored { size })
    }
}

impl Drop for PartialBlob {
    fn drop(&mut self) {
        // Closed first: Windows removes no open file.
        drop(self.file.take());
        if !self.tmp.is_empty() {
            let _ = self.shard.remove_file(&self.tmp);
        }
    }
}

/// A blob opened for reading. It hashes what is read; [`finish`](Self::finish) checks the hash.
#[derive(Debug)]
pub(crate) struct BlobReader {
    file: File,
    hasher: Sha256,
    expected: String,
    size: u64,
}

impl Read for BlobReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(buf)?;
        self.hasher.update(&buf[..read]);
        self.size += read as u64;
        Ok(read)
    }
}

impl BlobReader {
    /// After the last read: the size, or `backups.blob_corrupt` when the bytes read do not hash
    /// to the blob's name. Read to the end first.
    ///
    /// # Errors
    ///
    /// `backups.blob_corrupt`.
    pub(crate) fn finish(self) -> CoreResult<u64> {
        if hex(&self.hasher.finalize()) == self.expected {
            Ok(self.size)
        } else {
            Err(BackupFailure::BlobCorrupt.into())
        }
    }
}

/// Creates the folder `path` (and with `all` its parents) with mode `0700` on Unix.
fn create_private_folder(path: &Path, all: bool) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(all);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    set_private_folder_mode(path)
}

#[cfg(unix)]
fn set_private_folder_mode(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // The umask may have taken bits away: set the mode itself.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
const fn set_private_folder_mode(_: &Path) -> io::Result<()> {
    Ok(())
}
