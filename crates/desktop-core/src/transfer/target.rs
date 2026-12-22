//! The file that an export writes ([ADR 0101] § 1): a temporary file next to the place that the
//! user chose, then its final name, which is never the name of something that exists.
//!
//! - **The name.** The save dialog may have offered to replace a file, and the user may have typed
//!   any ending. The core gives the name the ending of the content ([`FileName::new`]), and takes
//!   the first of `name.json`, `name (2).json`, `name (3).json` … that is free. The number is
//!   always added, also to a name that ends in one: `Games (2024).json` must not become
//!   `Games (2025).json`.
//! - **Publishing** ([`publish_new`]). Looking first and renaming then would lose a file that
//!   appears in between, so each way below fails by itself when the name is taken, whatever has
//!   it (a file, a folder, a link):
//!   1. a rename that does not replace: `renameat2` with `RENAME_NOREPLACE` on Linux,
//!      `MoveFileExW` without its replace flag on Windows
//!   2. a hard link, then the temporary name goes (an older kernel or another file system)
//!   3. a new file with `O_EXCL`, and a copy into it (FAT, some network and FUSE file systems)
//! - The temporary file is private to the user (`0600` on Unix), and so is the export.
//!
//! All of it blocks.
//!
//! [ADR 0101]: ../../../../docs/decisions/0101-export-with-images-format-version-3.md

use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::db_backup::create_private;
use crate::error::{CoreError, CoreResult};

/// The longest file name, in the units of [`name_length`].
const MAX_NAME_LENGTH: usize = 255;
/// How many names are tried.
const MAX_NUMBER: u32 = 1000;

/// What the export writes, which decides the ending of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    /// One JSON file, without images.
    Json,
    /// A zip with the JSON and the images.
    Zip,
}

impl ExportKind {
    /// The ending of the file, with its dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Json => ".json",
            Self::Zip => ".zip",
        }
    }
}

/// The name that the user chose, split into its stem and the ending that the export has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileName {
    stem: String,
    extension: String,
}

/// `name` without `ending`, whatever its case. `None` when it has another ending, or nothing else.
fn without_ending<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    let split = name.len().checked_sub(ending.len()).filter(|at| *at > 0)?;
    let (stem, found) = name.split_at_checked(split)?;
    found.eq_ignore_ascii_case(ending).then_some(stem)
}

/// The length of a file name as the file system counts it: UTF-16 units on Windows, else bytes.
fn name_length(name: &str) -> usize {
    if cfg!(windows) {
        name.encode_utf16().count()
    } else {
        name.len()
    }
}

impl FileName {
    /// A name that ends as `kind` does keeps its spelling. The ending of the other kind is
    /// replaced (`data.json` for a zip becomes `data.zip`). Anything else is part of the name
    /// (`gtt v1.2` becomes `gtt v1.2.json`).
    pub(super) fn new(chosen: &str, kind: ExportKind) -> Self {
        let own = kind.extension();
        if let Some(stem) = without_ending(chosen, own) {
            return Self {
                stem: stem.to_owned(),
                extension: chosen[stem.len()..].to_owned(),
            };
        }
        let other = match kind {
            ExportKind::Json => ExportKind::Zip,
            ExportKind::Zip => ExportKind::Json,
        };
        Self {
            stem: without_ending(chosen, other.extension())
                .unwrap_or(chosen)
                .to_owned(),
            extension: own.to_owned(),
        }
    }

    /// The name with this number; 1 is the plain name. The stem is cut when the name would be too
    /// long for a file system.
    pub(super) fn numbered(&self, number: u32) -> String {
        let ending = if number <= 1 {
            self.extension.clone()
        } else {
            format!(" ({number}){}", self.extension)
        };
        let mut stem = self.stem.clone();
        while name_length(&stem) + ending.len() > MAX_NAME_LENGTH && stem.pop().is_some() {}
        if stem.len() < self.stem.len() {
            stem.truncate(stem.trim_end().len());
        }
        format!("{stem}{ending}")
    }
}

/// A temporary file of an export. It is removed when the value drops, unless it was published.
#[derive(Debug)]
pub(super) struct TempFile {
    path: PathBuf,
    folder: PathBuf,
    name: FileName,
}

impl TempFile {
    /// Makes an empty temporary file in the folder of `chosen`, the path from the save dialog.
    pub(super) fn create(chosen: &Path, kind: ExportKind) -> CoreResult<(Self, File)> {
        let (Some(folder), Some(name)) = (chosen.parent(), chosen.file_name()) else {
            return Err(CoreError::invalid_field(
                "file",
                "Choose a name for the file",
            ));
        };
        // A name that is not Unicode gets replacement characters: a new name takes no file's place.
        let name = FileName::new(&name.to_string_lossy(), kind);
        let path = folder.join(format!(".gtt-export-{}.tmp", uuid::Uuid::new_v4().simple()));
        let file = create_private(&path)?;
        Ok((
            Self {
                path,
                folder: folder.to_owned(),
                name,
            },
            file,
        ))
    }

    /// Gives the file the first free name, and returns that name. `file` is its open handle, with
    /// everything written: it is flushed to the disk and closed first.
    pub(super) fn publish(self, file: File) -> CoreResult<String> {
        file.sync_all()?;
        // Windows does not rename an open file.
        drop(file);
        for number in 1..=MAX_NUMBER {
            let name = self.name.numbered(number);
            match publish_new(&self.path, &self.folder.join(&name)) {
                Ok(()) => {
                    sync_folder(&self.folder);
                    return Ok(name);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(CoreError::invalid_field(
            "file",
            "Every name like this one is taken. Choose another name",
        ))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Gone already after a rename.
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(kind = ?error.kind(), "cannot remove a temporary export file");
        }
    }
}

/// Gives the file `from` the name `to`, and fails with `AlreadyExists` when anything has it. See
/// the module docs for the three ways. `from` can stay behind: the caller removes it.
fn publish_new(from: &Path, to: &Path) -> io::Result<()> {
    // Why a way does not work here (an old kernel, the file system) has a different error on every
    // system. So any other error leads to the next way, and the last one's error is the answer.
    for way in [rename_new, link_new] {
        match way(from, to) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                tracing::debug!(kind = ?error.kind(), "cannot publish an export this way");
            }
            done => return done,
        }
    }
    copy_new(from, to)
}

#[cfg(target_os = "linux")]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

/// `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING` fails when `to` exists, and without
/// `MOVEFILE_COPY_ALLOWED` it is a rename or nothing.
#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #![allow(unsafe_code)]
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

    let wide = |path: &Path| -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated UTF-16 buffers that live until the call returns.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if moved == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn rename_new(_: &Path, _: &Path) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}

fn link_new(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)
}

/// Copies `from` into a new file. The one way that can leave a part of a file, when GTT dies while
/// it copies; a failure removes it.
fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = File::open(from)?;
    let mut target = create_private(to)?;
    let copied = io::copy(&mut source, &mut target).and_then(|_| target.sync_all());
    drop(target);
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// Makes the new name durable, where the system can. The export is written either way.
fn sync_folder(folder: &Path) {
    #[cfg(unix)]
    if let Err(error) = File::open(folder).and_then(|folder| folder.sync_all()) {
        tracing::debug!(kind = ?error.kind(), "cannot flush the folder of an export");
    }
    #[cfg(not(unix))]
    let _ = folder;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_gets_the_ending_of_the_content_and_a_number() {
        use ExportKind::{Json, Zip};
        for (chosen, kind, plain, second) in [
            ("a.json", Json, "a.json", "a (2).json"),
            ("a.zip", Zip, "a.zip", "a (2).zip"),
            ("a.JSON", Json, "a.JSON", "a (2).JSON"),
            // The other kind's ending is replaced, any other one is part of the name.
            ("a.zip", Json, "a.json", "a (2).json"),
            ("a.Json", Zip, "a.zip", "a (2).zip"),
            ("a", Json, "a.json", "a (2).json"),
            ("a.txt", Json, "a.txt.json", "a.txt (2).json"),
            ("gtt v1.2", Zip, "gtt v1.2.zip", "gtt v1.2 (2).zip"),
            ("a.tar.json", Json, "a.tar.json", "a.tar (2).json"),
            ("a.json.zip", Zip, "a.json.zip", "a.json (2).zip"),
            // A number that is there stays: it can be a year.
            ("a (2).json", Json, "a (2).json", "a (2) (2).json"),
            ("a (2024).json", Json, "a (2024).json", "a (2024) (2).json"),
            ("a.", Json, "a..json", "a. (2).json"),
            // An ending alone is a name.
            (".json", Json, ".json.json", ".json (2).json"),
            ("夜.json", Json, "夜.json", "夜 (2).json"),
            // Shorter than the ending, and no character boundary where the ending would start.
            ("é夜", Json, "é夜.json", "é夜 (2).json"),
        ] {
            let name = FileName::new(chosen, kind);
            assert_eq!(name.numbered(1), plain, "{chosen}");
            assert_eq!(name.numbered(2), second, "{chosen}");
        }
    }

    #[test]
    fn a_long_name_is_cut_so_that_the_number_and_the_ending_fit() {
        for stem in [
            "x".repeat(400),
            "夜".repeat(200),
            format!("{} y", "x".repeat(245)),
        ] {
            let name = FileName::new(&stem, ExportKind::Json);
            for number in [1, 2, 1000] {
                let text = name.numbered(number);
                assert!(name_length(&text) <= MAX_NAME_LENGTH, "{text}");
                assert!(text.ends_with(".json"), "{text}");
                assert!(!text.contains(" ."), "{text}");
                assert_eq!(text.contains(&format!(" ({number}).")), number > 1);
            }
        }
        // A name that just fits is not cut.
        let full = format!("{}.json", "x".repeat(250));
        assert_eq!(FileName::new(&full, ExportKind::Json).numbered(1), full);
    }

    fn write(chosen: &Path, text: &str) -> CoreResult<String> {
        let (temp, file) = TempFile::create(chosen, ExportKind::Json)?;
        std::fs::write(&temp.path, text)?;
        temp.publish(file)
    }

    fn list(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .expect("folder")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_existing_file_stays_and_the_export_gets_a_number() {
        let dir = tempfile::tempdir().expect("dir");
        let chosen = dir.path().join("a.json");
        std::fs::write(&chosen, "old").expect("write");
        assert_eq!(write(&chosen, "one").expect("write"), "a (2).json");
        assert_eq!(write(&chosen, "two").expect("write"), "a (3).json");
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).expect("read");
        assert_eq!(read("a.json"), "old");
        assert_eq!(read("a (2).json"), "one");
        assert_eq!(read("a (3).json"), "two");
        assert_eq!(list(dir.path()).len(), 3, "no temporary file stays");
    }

    #[test]
    fn a_folder_or_a_link_with_the_name_stays_too() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir(dir.path().join("a.json")).expect("mkdir");
        assert_eq!(
            write(&dir.path().join("a.json"), "x").expect("write"),
            "a (2).json"
        );
        #[cfg(unix)]
        {
            // A link to nothing: writing through it would make a file somewhere else.
            let elsewhere = dir.path().join("elsewhere");
            std::os::unix::fs::symlink(&elsewhere, dir.path().join("b.json")).expect("link");
            assert_eq!(
                write(&dir.path().join("b.json"), "x").expect("write"),
                "b (2).json"
            );
            assert!(!elsewhere.exists());
        }
    }

    #[test]
    fn a_name_that_is_taken_while_the_export_is_written_stays() {
        let dir = tempfile::tempdir().expect("dir");
        let chosen = dir.path().join("a.json");
        let (temp, file) = TempFile::create(&chosen, ExportKind::Json).expect("temp");
        // After every check that a slower program would have made.
        std::fs::write(&chosen, "theirs").expect("write");
        assert_eq!(temp.publish(file).expect("publish"), "a (2).json");
        assert_eq!(std::fs::read_to_string(&chosen).expect("read"), "theirs");
    }

    #[test]
    fn exports_at_the_same_time_each_get_a_file() {
        let dir = tempfile::tempdir().expect("dir");
        let chosen = dir.path().join("a.json");
        let mut names: Vec<String> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|n| {
                    let chosen = &chosen;
                    scope.spawn(move || write(chosen, &n.to_string()).expect("write"))
                })
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().expect("thread"))
                .collect()
        });
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 8);
        assert_eq!(list(dir.path()), names);
    }

    #[test]
    fn every_way_of_publishing_refuses_a_taken_name() {
        type Way = fn(&Path, &Path) -> io::Result<()>;
        let ways: [(&str, Way); 4] = [
            ("rename", rename_new),
            ("link", link_new),
            ("copy", copy_new),
            ("all", publish_new),
        ];
        for (way, publish) in ways {
            let dir = tempfile::tempdir().expect("dir");
            let (from, taken, free) = (
                dir.path().join("from"),
                dir.path().join("taken"),
                dir.path().join("free"),
            );
            std::fs::write(&from, "new").expect("write");
            std::fs::write(&taken, "old").expect("write");
            let error = publish(&from, &taken).expect_err("taken");
            if error.kind() == ErrorKind::Unsupported {
                continue;
            }
            assert_eq!(error.kind(), ErrorKind::AlreadyExists, "{way}");
            assert_eq!(std::fs::read_to_string(&taken).expect("read"), "old");
            publish(&from, &free).expect(way);
            assert_eq!(std::fs::read_to_string(&free).expect("read"), "new");
        }
    }

    #[test]
    fn an_export_that_is_not_published_leaves_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        let (temp, file) =
            TempFile::create(&dir.path().join("a.json"), ExportKind::Json).expect("temp");
        assert_eq!(list(dir.path()).len(), 1);
        drop((temp, file));
        assert!(list(dir.path()).is_empty());
        assert!(TempFile::create(&dir.path().join("missing/a.json"), ExportKind::Json).is_err());
        assert!(TempFile::create(Path::new("/"), ExportKind::Json).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_export_is_never_readable_by_other_users() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let mode = |path: &Path| {
            std::fs::metadata(path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777
        };
        let (temp, file) =
            TempFile::create(&dir.path().join("a.json"), ExportKind::Json).expect("temp");
        assert_eq!(mode(&temp.path), 0o600);
        let name = temp.publish(file).expect("publish");
        assert_eq!(mode(&dir.path().join(name)), 0o600);
        let from = dir.path().join("from");
        std::fs::write(&from, "x").expect("write");
        copy_new(&from, &dir.path().join("copy")).expect("copy");
        assert_eq!(mode(&dir.path().join("copy")), 0o600);
    }
}
