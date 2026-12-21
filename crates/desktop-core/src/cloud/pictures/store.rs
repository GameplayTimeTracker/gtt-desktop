//! The files of the profile picture ([ADR 0090] § Pictures).
//!
//! ```text
//! <images root>/profile/avatar.<hash8>.png   the local picture
//! <data folder>/cloud/pending-picture        the original of an upload that waits for the server
//! ```
//!
//! - The local picture follows the game images' rules (desktop.md § Assets): `<hash8>` is the
//!   first 8 hex digits of the SHA-256 of the PNG, the file is written to a temporary file in the
//!   folder, `fsync`ed and renamed, and the old file is removed only after the database points to
//!   the new one ([`prune`]).
//! - `local_users.avatar_path` holds `profile/avatar.<hash8>.png`. The core uses a stored value
//!   only if it has exactly that shape ([`parse_relative`]): no `..`, drive, backslash or other
//!   name ever becomes a path that the core reads, deletes or hands to the webview.
//! - The pending original is written the same way, `0600` on Unix.
//!
//! Every function blocks.
//!
//! [ADR 0090]: ../../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The folder of the picture under the images root.
const DIR: &str = "profile";

/// The prefix of temporary files. The asset protocol does not serve files whose names start with
/// a dot.
const TEMP_PREFIX: &str = ".tmp-";

/// The pending original, under the data folder.
const PENDING: [&str; 2] = ["cloud", "pending-picture"];

/// The largest local picture the core reads back: its own 512-pixel PNG is far below this.
const MAX_LOCAL_BYTES: u64 = 16 * 1024 * 1024;

/// `avatar.<hash8>.png` for these bytes.
fn file_name(png: &[u8]) -> String {
    let digest = Sha256::digest(png);
    let hash: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("avatar.{hash}.png")
}

/// Whether `name` is a file name the store writes: `avatar.<8 lowercase hex>.png`.
fn is_file_name(name: &str) -> bool {
    name.strip_prefix("avatar.")
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|hash| {
            hash.len() == 8 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The file name of a stored relative path, if it is exactly `profile/avatar.<hash8>.png`.
#[must_use]
pub fn parse_relative(relative: &str) -> Option<&str> {
    let name = relative.strip_prefix(DIR)?.strip_prefix('/')?;
    is_file_name(name).then_some(name)
}

/// The absolute path of a stored relative path, if it has the exact shape. Does not touch the
/// file system.
#[must_use]
pub fn resolve(root: &Path, relative: &str) -> Option<PathBuf> {
    parse_relative(relative).map(|name| root.join(DIR).join(name))
}

/// Writes `bytes` to `path` through a temporary file in the same folder, `fsync` and a rename.
/// `private` makes the file `0600` on Unix.
fn write_atomic(dir: &Path, name: &str, bytes: &[u8], private: bool) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!("{TEMP_PREFIX}{}", uuid::Uuid::new_v4().simple()));
    let written = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, dir.join(name))?;
        sync_dir(dir)
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// Writes a PNG as the local picture and returns its relative path.
///
/// # Errors
///
/// An I/O error if the folder or the file cannot be written.
pub fn write(root: &Path, png: &[u8]) -> io::Result<String> {
    let name = file_name(png);
    write_atomic(&root.join(DIR), &name, png, false)?;
    Ok(format!("{DIR}/{name}"))
}

/// Reads the local picture back, at most 16 MiB.
///
/// # Errors
///
/// An I/O error, or `InvalidData` over the cap.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    read_capped(path, MAX_LOCAL_BYTES)
}

fn read_capped(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    read_open_capped(File::open(path)?, cap)
}

fn read_open_capped(file: File, cap: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(bytes)
}

/// Removes every picture file but `keep` (a file name), and every temporary file, from the
/// picture folder. Names the store never writes stay. A symbolic link is removed itself, never its
/// target. Call it after the database points to `keep`.
///
/// # Errors
///
/// An I/O error if the folder cannot be read; a file that cannot be removed is logged.
pub fn prune(root: &Path, keep: Option<&str>) -> io::Result<()> {
    let entries = match fs::read_dir(root.join(DIR)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let remove =
            name.starts_with(TEMP_PREFIX) || (is_file_name(&name) && Some(name.as_str()) != keep);
        if remove
            && entry.file_type().is_ok_and(|t| !t.is_dir())
            && let Err(error) = fs::remove_file(entry.path())
        {
            tracing::warn!(kind = ?error.kind(), "cannot remove an old profile picture");
        }
    }
    Ok(())
}

/// `<data folder>/cloud/pending-picture`.
#[must_use]
pub fn pending_path(data: &Path) -> PathBuf {
    data.join(PENDING[0]).join(PENDING[1])
}

/// Writes the original of an upload that waits, `0600` on Unix.
///
/// # Errors
///
/// An I/O error.
pub fn write_pending(data: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(&data.join(PENDING[0]), PENDING[1], bytes, true)
}

/// Reads the waiting original, at most 10 MiB; `None` when there is none.
///
/// The store writes a regular file. Anything else at the path (a symbolic link, a FIFO, a
/// folder) was not written by it: a symbolic link is removed (never its target) and counts as
/// missing, and the file is opened without following a link (`O_NOFOLLOW` on Unix) and must be a
/// regular file.
///
/// # Errors
///
/// An I/O error, `InvalidData` over the cap or for a path that is not a regular file.
pub fn read_pending(data: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = pending_path(data);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            tracing::warn!("the pending picture is a symbolic link; it is removed");
            remove_pending(data);
            return Ok(None);
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // No link is followed, and a FIFO does not block the open.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the pending picture is not a regular file",
        ));
    }
    read_open_capped(file, protocol::PICTURE_MAX_BYTES).map(Some)
}

/// Removes the waiting original; a missing file is no error. A failure is logged.
pub fn remove_pending(data: &Path) {
    match fs::remove_file(pending_path(data)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(kind = ?error.kind(), "cannot remove the pending picture"),
    }
}

/// `fsync` of a folder, so that a rename in it survives a power loss. Windows has no such call.
#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn only_the_exact_shape_is_a_stored_path() {
        assert_eq!(
            parse_relative("profile/avatar.0123abcd.png"),
            Some("avatar.0123abcd.png")
        );
        for bad in [
            "",
            "profile/avatar.0123abcd.PNG",
            "profile/avatar.0123ABCD.png",
            "profile/avatar.0123abc.png",
            "profile/avatar.0123abcde.png",
            "profile/icon.0123abcd.png",
            "profile/../avatar.0123abcd.png",
            "../profile/avatar.0123abcd.png",
            "profile/sub/avatar.0123abcd.png",
            "profile\\avatar.0123abcd.png",
            "/profile/avatar.0123abcd.png",
            "C:/profile/avatar.0123abcd.png",
            "C:\\images\\profile\\avatar.0123abcd.png",
            "profile//avatar.0123abcd.png",
            "Profile/avatar.0123abcd.png",
            "00000000-0000-0000-0000-000000000000/icon.0123abcd.png",
            "profile/avatar.0123abcd.png/..",
            "profile/avatar.0123abcd.png ",
        ] {
            assert_eq!(parse_relative(bad), None, "{bad}");
            assert_eq!(resolve(Path::new("/images"), bad), None, "{bad}");
        }
        assert_eq!(
            resolve(Path::new("/images"), "profile/avatar.0123abcd.png"),
            Some(PathBuf::from("/images/profile/avatar.0123abcd.png"))
        );
    }

    #[test]
    fn write_prune_and_the_pending_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("images");
        let first = write(&root, b"one").unwrap();
        let second = write(&root, b"two").unwrap();
        assert!(parse_relative(&first).is_some() && parse_relative(&second).is_some());
        std::fs::write(root.join("profile/.tmp-x"), b"").unwrap();
        std::fs::write(root.join("profile/other.txt"), b"").unwrap();
        prune(&root, parse_relative(&second)).unwrap();
        assert!(!resolve(&root, &first).unwrap().exists());
        assert!(resolve(&root, &second).unwrap().exists());
        assert!(!root.join("profile/.tmp-x").exists());
        assert!(root.join("profile/other.txt").exists());

        let data = dir.path().join("data");
        assert_eq!(read_pending(&data).unwrap(), None);
        write_pending(&data, b"original").unwrap();
        assert_eq!(
            read_pending(&data).unwrap().as_deref(),
            Some(&b"original"[..])
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(pending_path(&data))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        remove_pending(&data);
        assert_eq!(read_pending(&data).unwrap(), None);
    }

    /// Makes a FIFO at `path`: opening it for reading blocks until a writer comes.
    #[cfg(unix)]
    #[allow(unsafe_code)]
    pub(crate) fn mkfifo(path: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("no NUL");
        // SAFETY: a valid NUL-terminated path.
        let result = unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
        assert_eq!(result, 0, "mkfifo");
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_at_the_pending_path_is_removed_and_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join(PENDING[0])).unwrap();
        let target = dir.path().join("secret");
        std::fs::write(&target, b"not a picture").unwrap();
        std::os::unix::fs::symlink(&target, pending_path(&data)).unwrap();
        assert_eq!(read_pending(&data).unwrap(), None);
        assert!(
            std::fs::symlink_metadata(pending_path(&data)).is_err(),
            "the link is gone"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"not a picture",
            "the target stays"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_at_the_pending_path_is_refused_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join(PENDING[0])).unwrap();
        mkfifo(&pending_path(&data));
        let error = read_pending(&data).expect_err("a FIFO");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
