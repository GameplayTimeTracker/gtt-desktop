//! The disk cache of downloaded SteamGridDB images ([ADR 0100] § 2).
//!
//! ```text
//! <data>/cache/sgdb/key-icon-<asset ID>
//! <data>/cache/sgdb/p<16 hex digits>-hero-<asset ID>
//! ```
//!
//! - **One source, one name.** `key` is SteamGridDB with the user's own key. `p` and the first 16
//!   hex digits of the SHA-256 of a server's address are that server's proxy. So a picture that a
//!   server sent is never shown for another server or for the key ([`Owner`]).
//! - A file holds the bytes as they came: not decoded, not trusted. A name is made from the
//!   source, the kind and a number, never from text of SteamGridDB, and a name that has not
//!   exactly this form is not a file of the cache: it is never read, counted or deleted.
//! - **No link is followed.** Both folders and the files are opened by handle, one name at a time
//!   ([`Folder`]). A folder or file that is a link counts as missing. A link in the place of a
//!   file is replaced by the next write, its target stays as it is.
//! - A file is written to a temporary name and renamed, so a reader and another writer see a
//!   whole file. There is no `fsync`: a file that a power loss damaged fails the checks of the
//!   reader and is downloaded again.
//! - A file that is too large or has no magic number of an image is deleted here. The caller
//!   deletes one that does not decode ([`DiskCache::remove`]).
//! - When a write takes the total over the cap, the files that were not used for the longest time
//!   are deleted until it is at most 90 % of the cap. The time of the last use is the modification
//!   time, which a read sets.
//! - **The cache is a help, not a need.** A folder that is missing, read-only or full only means
//!   that nothing is kept: every failure is logged at `debug` and no call returns it.
//!
//! Every function blocks. Call it from `spawn_blocking`.
//!
//! [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::decode::Format;
use crate::assets::ImageKind;
use crate::backups::folder::{Folder, Kind, OpenError};
use crate::db;

/// The most bytes that the cache keeps.
pub(super) const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The largest file that is kept or read: the cap of a download.
pub(super) const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// The folders under the data folder.
const FOLDERS: [&str; 2] = ["cache", "sgdb"];

/// The prefix of a file that is being written.
const TEMP_PREFIX: &str = ".tmp-";

/// A temporary file older than this was left by a crash.
const TEMP_MAX_AGE: Duration = Duration::from_secs(3600);

/// The cache. Cheap to clone.
#[derive(Debug, Clone)]
pub(super) struct DiskCache {
    data: Arc<PathBuf>,
    max_bytes: u64,
    /// One clean-up at a time: two at once would each delete enough.
    cleaning: Arc<Mutex<()>>,
}

/// Whose word a cached image is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Owner {
    /// SteamGridDB itself, asked with the user's own key.
    Key,
    /// The proxy of the server at one address: the start of the address's SHA-256.
    Proxy([u8; 8]),
}

impl Owner {
    /// The proxy of the server at `address`, the normalized text of `cloud_accounts.server_url`.
    pub(super) fn proxy(address: &str) -> Self {
        let hash = Sha256::digest(address.as_bytes());
        let mut start = [0; 8];
        start.copy_from_slice(&hash[..8]);
        Self::Proxy(start)
    }
}

fn file_name(owner: Owner, kind: ImageKind, asset_id: u64) -> OsString {
    let kind = kind.as_str();
    match owner {
        Owner::Key => format!("key-{kind}-{asset_id}"),
        Owner::Proxy(hash) => format!("p{:016x}-{kind}-{asset_id}", u64::from_be_bytes(hash)),
    }
    .into()
}

/// Whether `name` is a name that [`file_name`] makes.
fn is_file_name(name: &OsStr) -> bool {
    let Some((owner, image)) = name.to_str().and_then(|name| name.split_once('-')) else {
        return false;
    };
    let known_owner = owner == "key"
        || owner.strip_prefix('p').is_some_and(|hash| {
            hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    known_owner
        && image
            .strip_prefix("icon-")
            .or_else(|| image.strip_prefix("hero-"))
            .is_some_and(|id| id.parse::<u64>().is_ok_and(|n| n.to_string() == id))
}

fn io_error(error: OpenError) -> io::Error {
    match error {
        OpenError::Io(error) => error,
        OpenError::Link => io::Error::other("a link is in its place"),
        OpenError::WrongKind => io::Error::other("something else is in its place"),
    }
}

impl DiskCache {
    /// The cache in the data folder `data`. Touches nothing until the first use.
    pub(super) fn new(data: PathBuf) -> Self {
        Self::with_cap(data, MAX_BYTES)
    }

    pub(super) fn with_cap(data: PathBuf, max_bytes: u64) -> Self {
        Self {
            data: Arc::new(data),
            max_bytes,
            cleaning: Arc::default(),
        }
    }

    /// The cache's folder. `create` makes it (`0700` on Unix) when it is missing.
    fn folder(&self, create: bool) -> Result<Folder, OpenError> {
        // The data folder itself may be a link: that is the user's choice.
        let mut folder = Folder::open_path_following(&self.data)?;
        for name in FOLDERS {
            let name = OsStr::new(name);
            folder = if create {
                folder.create_private_folder(name)?
            } else {
                folder.open_folder(name)?
            };
        }
        Ok(folder)
    }

    /// The bytes of an asset, if the cache has them, and marks the file as used now.
    pub(super) fn read(&self, owner: Owner, kind: ImageKind, asset_id: u64) -> Option<Vec<u8>> {
        let folder = self.folder(false).ok()?;
        let name = file_name(owner, kind, asset_id);
        let mut bytes = Vec::new();
        folder
            .open_file(&name)
            .and_then(|file| {
                file.take(MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(OpenError::Io)
            })
            .ok()?;
        if bytes.len() as u64 > MAX_FILE_BYTES || Format::sniff(&bytes).is_none() {
            tracing::debug!(?name, "a cached image is damaged; it is deleted");
            let _ = folder.remove_file(&name);
            return None;
        }
        if let Err(error) = folder.touch(&name) {
            tracing::debug!(?error, "cannot mark a cached image as used");
        }
        Some(bytes)
    }

    /// Keeps the bytes of an asset, then makes room if the cache is over its cap.
    pub(super) fn write(&self, owner: Owner, kind: ImageKind, asset_id: u64, bytes: &[u8]) {
        if bytes.len() as u64 > MAX_FILE_BYTES.min(self.max_bytes) {
            return;
        }
        if let Err(error) = self.try_write(&file_name(owner, kind, asset_id), bytes) {
            tracing::debug!(%error, "an image was not kept in the cache");
        }
    }

    fn try_write(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
        let folder = self.folder(true).map_err(io_error)?;
        let temp = OsString::from(format!("{TEMP_PREFIX}{}", uuid::Uuid::new_v4().simple()));
        let mut file = folder.create_new_private_file(&temp)?;
        let written = file.write_all(bytes);
        drop(file);
        if let Err(error) = written.and_then(|()| folder.rename(&temp, name)) {
            let _ = folder.remove_file(&temp);
            return Err(error);
        }
        self.make_room(&folder)
    }

    /// Deletes an asset's file, for one that did not decode.
    pub(super) fn remove(&self, owner: Owner, kind: ImageKind, asset_id: u64) {
        if let Ok(folder) = self.folder(false) {
            let _ = folder.remove_file(&file_name(owner, kind, asset_id));
        }
    }

    /// Deletes the least recently used files while the cache is over its cap, down to 90 % of
    /// it, and temporary files that a crash left.
    fn make_room(&self, folder: &Folder) -> io::Result<()> {
        let _one = self.cleaning.lock().unwrap_or_else(PoisonError::into_inner);
        let old_temp = db::now() - i64::try_from(TEMP_MAX_AGE.as_millis()).unwrap_or(i64::MAX);
        let mut files = Vec::new();
        for entry in folder.entries()? {
            if entry.kind != Kind::File {
                continue;
            }
            if is_file_name(&entry.name) {
                files.push(entry);
            } else if entry.mtime < old_temp
                && entry
                    .name
                    .to_str()
                    .is_some_and(|name| name.starts_with(TEMP_PREFIX))
            {
                let _ = folder.remove_file(&entry.name);
            }
        }
        let mut total: u64 = files.iter().map(|file| file.size).sum();
        if total <= self.max_bytes {
            return Ok(());
        }
        let goal = self.max_bytes / 10 * 9;
        files.sort_by(|a, b| (a.mtime, &a.name).cmp(&(b.mtime, &b.name)));
        for file in files {
            if total <= goal {
                break;
            }
            match folder.remove_file(&file.name) {
                Ok(()) => total -= file.size,
                Err(error) => tracing::debug!(?error, "cannot delete a cached image"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::SystemTime;

    use super::*;
    use crate::assets::tests::fixtures::png;

    fn folder(data: &Path) -> PathBuf {
        data.join("cache").join("sgdb")
    }

    fn names(data: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder(data))
            .map(|entries| {
                entries
                    .map(|e| e.expect("entry").file_name().into_string().expect("utf-8"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// An image padded to `size` bytes.
    fn image(size: usize) -> Vec<u8> {
        let mut bytes = png(1, 1);
        bytes.resize(size, 0);
        bytes
    }

    fn age(data: &Path, name: &str, seconds: u64) {
        std::fs::File::options()
            .write(true)
            .open(folder(data).join(name))
            .expect("open")
            .set_modified(SystemTime::now() - Duration::from_secs(seconds))
            .expect("mtime");
    }

    #[test]
    fn an_image_is_kept_by_kind_and_asset() {
        let data = tempfile::tempdir().expect("data");
        let cache = DiskCache::new(data.path().to_path_buf());
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 7), None);
        assert!(names(data.path()).is_empty(), "a read creates no folder");
        cache.write(Owner::Key, ImageKind::Icon, 7, &image(100));
        cache.write(Owner::Key, ImageKind::Hero, 7, &image(200));
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 7), Some(image(100)));
        assert_eq!(cache.read(Owner::Key, ImageKind::Hero, 7), Some(image(200)));
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 8), None);
        assert_eq!(names(data.path()), ["key-hero-7", "key-icon-7"]);
        cache.remove(Owner::Key, ImageKind::Icon, 7);
        assert_eq!(names(data.path()), ["key-hero-7"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| {
                std::fs::metadata(path)
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777
            };
            assert_eq!(mode(&data.path().join("cache")), 0o700);
            assert_eq!(mode(&folder(data.path())), 0o700);
            assert_eq!(mode(&folder(data.path()).join("key-hero-7")), 0o600);
        }
    }

    #[test]
    fn only_exact_names_are_files_of_the_cache() {
        for good in [
            "key-icon-1",
            "key-hero-18446744073709551615",
            "p0123456789abcdef-icon-1",
            "pffffffffffffffff-hero-7",
        ] {
            assert!(is_file_name(OsStr::new(good)), "{good}");
        }
        for bad in [
            // From before the source was part of the name.
            "icon-1",
            "hero-1",
            "key-icon-01",
            "key-icon-+1",
            "key-icon-",
            "key-icon-1.png",
            "key-logo-1",
            "key-icon-18446744073709551616",
            "key-1",
            "Key-icon-1",
            "-icon-1",
            "p-icon-1",
            "p0123456789abcde-icon-1",
            "p0123456789abcdef0-icon-1",
            "p0123456789ABCDEF-icon-1",
            "p0123456789abcdeg-icon-1",
            "p+123456789abcdef-icon-1",
            "0123456789abcdef-icon-1",
            "p0123456789abcdef-key-icon-1",
            ".tmp-1",
        ] {
            assert!(!is_file_name(OsStr::new(bad)), "{bad}");
        }
    }

    #[test]
    fn each_source_has_its_own_files() {
        let (a, b) = (
            Owner::proxy("https://a.example"),
            Owner::proxy("https://b.example"),
        );
        // The first 16 digits of `printf https://a.example | sha256sum`.
        assert_eq!(file_name(a, ImageKind::Icon, 7), "p38612c965a9c4c35-icon-7");
        let data = tempfile::tempdir().expect("data");
        let cache = DiskCache::with_cap(data.path().to_path_buf(), 1000);
        cache.write(a, ImageKind::Icon, 7, &image(100));
        assert_eq!(cache.read(a, ImageKind::Icon, 7), Some(image(100)));
        for other in [b, Owner::proxy("http://a.example"), Owner::Key] {
            assert_eq!(cache.read(other, ImageKind::Icon, 7), None);
            cache.remove(other, ImageKind::Icon, 7);
        }
        cache.write(b, ImageKind::Icon, 7, &image(200));
        cache.write(Owner::Key, ImageKind::Icon, 7, &image(300));
        assert_eq!(cache.read(a, ImageKind::Icon, 7), Some(image(100)));
        assert_eq!(cache.read(b, ImageKind::Icon, 7), Some(image(200)));
        assert_eq!(names(data.path()).len(), 3);
        for name in names(data.path()) {
            assert!(is_file_name(OsStr::new(&name)), "{name}");
        }
        // They share the cap.
        for name in names(data.path()) {
            age(data.path(), &name, 1000);
        }
        cache.write(b, ImageKind::Hero, 8, &image(900));
        assert_eq!(names(data.path()).len(), 1);
    }

    #[test]
    fn the_least_recently_used_files_go_until_90_percent() {
        let data = tempfile::tempdir().expect("data");
        let cache = DiskCache::with_cap(data.path().to_path_buf(), 1000);
        for id in 1..=5 {
            cache.write(Owner::Key, ImageKind::Icon, id, &image(200));
        }
        assert_eq!(names(data.path()).len(), 5, "exactly the cap stays");
        for id in 1..=5 {
            age(data.path(), &format!("key-icon-{id}"), 1000 - id);
        }
        std::fs::write(folder(data.path()).join("notes.txt"), vec![0; 5000]).expect("write");
        std::fs::write(folder(data.path()).join(".tmp-old"), "x").expect("write");
        age(data.path(), ".tmp-old", 7200);
        std::fs::write(folder(data.path()).join(".tmp-new"), "x").expect("write");
        // The oldest file is used again, so the next two go: 1200 bytes, and at most 900 stay.
        assert!(cache.read(Owner::Key, ImageKind::Icon, 1).is_some());
        cache.write(Owner::Key, ImageKind::Hero, 9, &image(200));
        assert_eq!(
            names(data.path()),
            [
                ".tmp-new",
                "key-hero-9",
                "key-icon-1",
                "key-icon-4",
                "key-icon-5",
                "notes.txt"
            ]
        );
    }

    #[test]
    fn damaged_and_oversized_files_are_deleted() {
        let data = tempfile::tempdir().expect("data");
        let cache = DiskCache::new(data.path().to_path_buf());
        cache.write(Owner::Key, ImageKind::Icon, 1, &image(100));
        std::fs::write(folder(data.path()).join("key-icon-1"), "<html>").expect("write");
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 1), None);
        std::fs::write(folder(data.path()).join("key-icon-2"), "").expect("write");
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 2), None);
        let big = usize::try_from(MAX_FILE_BYTES).expect("size") + 1;
        std::fs::write(folder(data.path()).join("key-icon-3"), image(big)).expect("write");
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 3), None);
        assert!(names(data.path()).is_empty(), "{:?}", names(data.path()));
        // One that is too large is not kept at all.
        cache.write(Owner::Key, ImageKind::Icon, 4, &image(big));
        assert!(names(data.path()).is_empty());
    }

    #[test]
    fn writers_at_once_leave_whole_files_under_the_cap() {
        let data = tempfile::tempdir().expect("data");
        let cache = DiskCache::with_cap(data.path().to_path_buf(), 5000);
        std::thread::scope(|scope| {
            for thread in 0..8_u64 {
                let cache = cache.clone();
                scope.spawn(move || {
                    for id in 0..20 {
                        // The same asset from every thread, and one of its own.
                        cache.write(Owner::Key, ImageKind::Icon, id, &image(300));
                        cache.write(Owner::Key, ImageKind::Hero, thread * 100 + id, &image(300));
                        if let Some(bytes) = cache.read(Owner::Key, ImageKind::Icon, id) {
                            assert_eq!(bytes, image(300));
                        }
                    }
                });
            }
        });
        let names = names(data.path());
        assert!(names.len() * 300 <= 5000, "{}", names.len());
        assert!(names.iter().all(|name| !name.starts_with('.')), "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().expect("outside");
        let secret = outside.path().join("private.png");
        std::fs::write(&secret, image(100)).expect("write");

        // A link in the place of a file.
        let data = tempfile::tempdir().expect("data");
        let cache = DiskCache::new(data.path().to_path_buf());
        cache.write(Owner::Key, ImageKind::Icon, 1, &image(50));
        symlink(&secret, folder(data.path()).join("key-icon-2")).expect("link");
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 2), None);
        cache.write(Owner::Key, ImageKind::Icon, 2, &image(60));
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 2), Some(image(60)));
        assert_eq!(std::fs::read(&secret).expect("read"), image(100));
        // A FIFO does not hang the reader.
        let fifo = folder(data.path()).join("key-icon-3");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .is_ok_and(|status| status.success())
        );
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 3), None);

        // A link in the place of a folder.
        for name in ["cache", "cache/sgdb"] {
            let data = tempfile::tempdir().expect("data");
            let path = data.path().join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("parents");
            symlink(outside.path(), &path).expect("link");
            let cache = DiskCache::new(data.path().to_path_buf());
            cache.write(Owner::Key, ImageKind::Icon, 1, &image(50));
            assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 1), None);
        }
        let left: Vec<_> = std::fs::read_dir(outside.path()).expect("read").collect();
        assert_eq!(left.len(), 1, "nothing was written through the link");
    }

    #[test]
    fn a_folder_that_cannot_be_used_only_means_no_cache() {
        let data = tempfile::tempdir().expect("data");
        let missing = DiskCache::new(data.path().join("missing"));
        missing.write(Owner::Key, ImageKind::Icon, 1, &image(50));
        assert_eq!(missing.read(Owner::Key, ImageKind::Icon, 1), None);
        missing.remove(Owner::Key, ImageKind::Icon, 1);
        // A file in the place of the folder.
        std::fs::write(data.path().join("cache"), "x").expect("write");
        let cache = DiskCache::new(data.path().to_path_buf());
        cache.write(Owner::Key, ImageKind::Icon, 1, &image(50));
        assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 1), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let data = tempfile::tempdir().expect("data");
            let cache = DiskCache::new(data.path().to_path_buf());
            cache.write(Owner::Key, ImageKind::Icon, 1, &image(50));
            let set = |mode| {
                std::fs::set_permissions(
                    folder(data.path()),
                    std::fs::Permissions::from_mode(mode),
                )
                .expect("chmod");
            };
            set(0o500);
            cache.write(Owner::Key, ImageKind::Icon, 2, &image(50));
            assert_eq!(cache.read(Owner::Key, ImageKind::Icon, 1), Some(image(50)));
            set(0o700);
        }
    }
}
