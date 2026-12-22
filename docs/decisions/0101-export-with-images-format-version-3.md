# 0101: Export with images: format version 3, a zip with the JSON and an images folder, and exports that never overwrite

**Status:** Accepted (2026-12-22). Amends [ADR 0024] and [ADR 0031] (the format, the file name and the versions).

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
  images are the ones that the games show now, as the core stored them. They are not compressed again.
- **The user picks the place in the native save dialog, each time.** If the chosen file exists, the core writes next to
  it with a number, `… (2).json`, also when the system's dialog asked "Replace?". The file is created in a way that
  fails when the name is taken, so a file that appears in between is safe too. The page learns the name of the written
  file, not its folder. Reason: the owner's rule has no exception, and a wrong click must not cost an old export.
- "Include images" is a switch next to **Export…**, off each time the page opens (off by default is the owner's
  decision).

### 2. Format version 3

- Version 3 is version 2 plus:
  - `icon` and `hero` in each game: `null`, or an object that says if the user picked the image and which SGDB asset it
    is. In a zip, the image file must be there exactly when the field is not `null`. In a JSON file both are always
    `null`.
  - `palettes`: the user's own chart palettes ([ADR 0099]), with the fields of the table. The palette in use is not
    exported, as the theme in use is not.
- **The reader accepts version 3 only.** Reason: no build that wrote version 1 or 2 was released, and the project writes
  no code for formats that nobody has. The message names both versions.

### 3. Reading a zip

The kind of the file comes from its first bytes, not from its name. A zip is refused as a whole with
`transfer.invalid_file` when one of these rules fails:

- The file is a plain regular file of at most 4 GiB, opened as [ADR 0024] says.
- It has at most 10 001 entries: the JSON, and two images for each of 5 000 games. The number is checked before the
  list of entries is kept.
- **Every name is one of the two exact forms** in § 1, with the ID in its canonical form. So no name is ever used as a
  path, and `..`, a drive, a backslash, a folder entry and a link have no way in. A name that appears twice is refused.
- Only "stored" and "deflate" are allowed, with no encryption and no split archive. The JSON has at most 32 MiB, as
  today, and an image at most 20 MiB. The bytes that come out are counted, and the sizes in the zip are not trusted.
- Every image belongs to a game of the JSON.

An image goes through the asset pipeline: decoded with its limits and encoded again. An image that does not decode is
skipped and listed; it does not refuse the file. Reason: one damaged picture must not cost the user the import.

The core reads the zip through one open file handle, from the check to the last image, and unpacks nothing to disk.

### 4. What an import does with the images

- **Merge** (the owner's decision): an image goes to a new game, and to an existing game that has none of that kind.
  An image that is there stays, picked or not.
- **Replace**: every game gets the images of the file.
- The images are written after the database transaction, game by game, under each game's lock, as the pipeline writes
  every image. A game that got no image from the file gets the automatic choice, as today. A picked image stays picked.
- The import review says how many images the file has. The summary counts the images that were written, kept and
  skipped.

## Consequences

- An export with images can be large: about 2 to 6 MB for a game with a hero.
- An export from an older development build cannot be imported.
- The zip reader adds a dependency that reads untrusted data. It is built with "deflate" only.

[ADR 0024]: 0024-export-format-and-import-safety-in-m3.md
[ADR 0031]: 0031-export-format-version-2-and-the-import-review.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0099]: 0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md
