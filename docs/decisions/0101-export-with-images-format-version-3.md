# 0101: Export with images: format version 3, a zip with the JSON and an images folder, and exports that never overwrite

**Status:** Accepted (2026-12-22). Amends [ADR 0024] and [ADR 0031] (the format, the file name and the versions).
Amended by [ADR 0102] (compressed images, the size of an image, the review and the native-dialog slot).

## Context

An export can include the game images, the user picks the place of each export, and an existing file is never overwritten
([ADR 0096] § 2). An import of a zip is an import of an untrusted archive: a name can point outside a folder, a small
file can unpack to a huge one, and one name can appear twice.

All items here were decided by the lead engineer, with their reasons, unless they are named as the owner's.

## Decision

### 1. The files

- Without images the export is one JSON file, `gtt-export-<date>-<time>.json`. With images it is
  `gtt-export-<date>-<time>.zip`. The date and the time are local, `2026-12-22` and `143005`.
- The zip holds `gtt-export.json` and `images/<game id>/icon.png` and `images/<game id>/hero.png`, and nothing else. The
  images are the ones that the games show now, as the core stored them, also those of soft-deleted games. They are not
  compressed again; the JSON is.
- **The user picks the place in the native save dialog, each time.** If the chosen file exists, the core writes next to
  it with a number, `… (2).json`, also when the system's dialog asked "Replace?". The page learns the name of the
  written file, not its folder. Reason: the owner's rule has no exception, and a wrong click must not cost an old
  export.
- **How a file is never overwritten.** The core writes a temporary file in the chosen folder (mode `0600` on Unix).
  Then it gives the file its name with an operation that fails when the name is taken, so a file that appears in
  between is safe too: `renameat2` with `RENAME_NOREPLACE` on Linux, `MoveFileExW` without its replace flag on
  Windows. A file system that cannot do that gets a hard link, and one without hard links (FAT, some network shares) a
  new file with `O_EXCL` and a copy.
- **The name.** A name with the ending of the other kind gets the right one (`data.json` becomes `data.zip`). A name
  with any other ending gets the right one added. The number is always added, also after another number: `Games (2024)`
  becomes `Games (2024) (2)`, because the number can be a year. A name that would be too long is cut before the number.
- **An image that cannot be read** is left out: its field in the JSON is `null`, and the answer counts it. The JSON is
  written after the images, because only then the core knows which ones are in the file. No database transaction is
  open while the images are copied.
- **An export that an import would refuse for its size is not written** (`transfer.export_too_large`): more than 32 MiB
  of JSON, 4 GiB in all, or more entries than the reader takes. Reason: the user must learn it on the day of the export.
- "Include images" is a switch next to **Export…**, off each time the page opens (off by default is the owner's
  decision).

### 2. Format version 3

- Version 3 is version 2 plus:
  - `icon` and `hero` in each game: `null`, or an object that says if the user picked the image and which SGDB asset it
    is. In a zip, the image file must be there exactly when the field is not `null`. In a JSON file both are always
    `null`.
  - `palettes`: the user's own chart palettes ([ADR 0099]), with the fields of the table: `id`, `name`, `colors`,
    `created_at` and `updated_at`. The palette in use is not exported, as the theme in use is not. An import treats them
    as it treats the themes: by ID, a taken name gets a number, the ID of a built-in palette is skipped, and a replace
    deletes the user's own first. A file has at most 200, the most that a user can have.
- A file can hold 500 themes, not 200 as in [ADR 0024]. Reason: a user can have 500, and an export must import again.
- **The reader accepts version 3 only.** Reason: no build that wrote version 1 or 2 was released, and the project writes
  no code for formats that nobody has. The message names both versions.

### 3. Reading a zip

The kind of the file comes from its first bytes, not from its name. A zip is refused as a whole, with
`transfer.invalid_file` (or `transfer.too_large` for its size and the size of its JSON), when one of these rules fails:

- The file is a plain regular file of at most 4 GiB, opened as [ADR 0024] says.
- It has at most 10 001 entries: the JSON, and two images for each of 5 000 games. The number is checked before the
  list of entries is kept.
- **Every name is one of the two exact forms** in § 1, with the ID in its canonical form. So no name is ever used as a
  path, and `..`, a drive, a backslash, a folder entry and a link have no way in. A name that appears twice is refused,
  and so is an entry whose attributes say that it is a link or a folder.
- The images are "stored" and the JSON is "stored" or "deflate", with no encryption and no split archive. The export
  never compresses an image, and a PNG of one color gets a hundred times smaller again, so compressed images would let a
  small file hold thousands of huge ones. The JSON has at most 32 MiB, as today, and an image at most 20 MiB. All
  entries together unpack to at most 4 GiB. The bytes that come out are counted, and the sizes in the zip are not
  trusted.
- **The zip holds the entries, their list and the end record, and not one byte more.** The entries lie one after the
  other from the first byte, without a gap or an overlap, so no data is used twice. Each local header says the same as
  the list. There is no data descriptor, extra field, comment or Zip64 record.
- Every image belongs to a game of the JSON, and the image fields of the games and the images name each other exactly.

All of this is checked before the review and before anything is written: the core reads every entry once and keeps only
the JSON. An image goes through the asset pipeline when its turn comes: decoded as a PNG and encoded again. It may be no
larger than an image that GTT stores: 512 pixels on each side for an icon, 3840 for a hero. The header decides that,
before any pixel gets memory. An image that is larger or does not decode is skipped and listed; it does not refuse the
file. Reason: one damaged picture must not cost the user the import.

The core reads the zip through one open file handle, from the check to the last image, and unpacks nothing to disk. The
JSON stays in memory from the check on. The file can still change on the disk during the review, so the header, the size
and the checksum of an image are checked again when it is read. An image that fails is skipped and listed.

**The reader and the writer are the core's own code** (`transfer/archive.rs`), with `flate2` for deflate and the
checksum. Reason: a general library must read every zip that is out there. The `zip` crate (9.7.3) looks for the end
record behind a comment, accepts data before the zip, keeps only the last of two entries with one name, and does not
compare the local headers with the list. Each of these must refuse the file here, and a caller of the library cannot see
most of them. What GTT writes needs only a small part of the format. `flate2` was in the tree already, for PNG.

### 4. What an import does with the images

- **Merge** (the owner's decision): an image goes to a new game, and to an existing game that has none of that kind.
  An image that is there stays, picked or not. An image whose file is gone counts as none.
- **Replace**: every game gets the images of the file.
- The images are written after the database transaction, game by game, under each game's lock, as the pipeline writes
  every image. A game that got no image from the file gets the automatic choice, as today. A picked image stays picked.
- The import review says how many images the file has. For a replace it also says that all icons and hero images are
  deleted, and that the database backup does not contain them. The summary counts the images that were written, kept and
  skipped, and lists the skipped ones with their reason. So the import answers after the last image, which can take
  minutes for a large library. The games are in the library from the commit on.
- The import runs in its own task from the approval on. It goes on when the page that asked for it is gone. The
  native-dialog slot is free from the approval on, so the user can work while the images are written. One import or
  export runs at a time, and an update waits for it.
- **When GTT stops between the commit and the last image**, the data is complete, no image is half written, and the
  games whose turn had not come show the image they had or the default one. The core keeps no list of what is missing.
  Reason: importing the same file again with *merge* fills exactly these gaps.

## Consequences

- An export with images can be large: about 2 to 6 MB for a game with a hero.
- An export from an older development build cannot be imported.
- The zip reader is new code that reads untrusted data. It takes only what GTT writes, and its tests go through every
  rule with hand-made files.
- A zip that the user unpacked and packed again with another program is usually refused: most programs add folder
  entries or extra fields.

[ADR 0024]: 0024-export-format-and-import-safety-in-m3.md
[ADR 0031]: 0031-export-format-version-2-and-the-import-review.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0099]: 0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md
[ADR 0102]: 0102-d4-security-review-and-implementation-details.md
