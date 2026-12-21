# 0083: Profile pictures: migration 0005, the conversion with its limits, the SVG rasterizer, the files and rows, the history, serving, the purge and the sweep

**Status:** Accepted (2026-12-21). Amended by [ADR 0088](0088-s3-security-review-and-implementation-details.md).

## Context

[ADR 0081] decided what a profile picture is: JPEG, PNG, WebP or SVG in, square lossy WebP files out at fixed sizes,
in their own folder of the data volume, with a history of 5, a pick, a removal that syncs, and avatars for every
logged-in user. [ADR 0082] decided the routes. This ADR records how the server builds it. All items were decided by
the lead engineer during the S3 planning, with their reasons.

## Decision

### Migration `0005`

- (lead) One migration for S3, `0005_pictures_sgdb_admin.sql`, with every schema change of S3 ([ADR 0084] and
  [ADR 0086] add theirs). Reason: one migration per milestone ([ADR 0036]).
- A table `profile_pictures (id, user_id, source_type, created_at)`: `source_type` is `jpeg`, `png`, `webp` or `svg`
  (`CHECK`), for the log and the admin's view only. An index on `(user_id, created_at)` and a unique key
  `(id, user_id)`.
- `users.profile_picture_blob_id` goes, with its foreign key and its partial index. `users.profile_picture_id` comes,
  with (lead) a composite foreign key `(profile_picture_id, id)` to `profile_pictures (id, user_id)`, `NO ACTION`, and
  an index. Reason: the database itself then refuses a current picture of another user. A `CHECK` says that a user
  with a current picture has `profile_picture_updated_at`.
- `upload_sessions.device_id` becomes `NOT NULL`: no web upload uses it any more ([ADR 0081]).

### Reading the input

- The body is read up to 10 MiB. The `Content-Type` (its essence, case ignored) must be `image/jpeg`, `image/png`,
  `image/webp` or `image/svg+xml`; else `415 pictures.unsupported_type`. A raster's magic number must match the
  declared type, else `415` too. AVIF, GIF and every other format are refused ([ADR 0081]).
- **Rasters** (JPEG, PNG, WebP): the dimensions are read from the header first, and a side over 8192 or of 0 is
  `422 pictures.invalid`. Decoding then runs on the blocking pool with `image::Limits` (8192 a side, 320 MiB of
  allocation). The JPEG EXIF orientation is applied first. An animated PNG or WebP gives its first frame. The pixels
  become RGBA with 8 bits a channel; metadata is not kept.
- **SVG**, rasterized with `resvg` and `usvg`:
  - (lead) at most 1 MiB; no `DOCTYPE` (so no entity is declared or expanded); at most 64 levels of nesting and 10 000
    elements, counted on the XML before `usvg` parses it;
  - (lead) no external resources: no resource folder, and an image resolver that resolves nothing, neither a file, a
    URL nor a `data:` URL, so no image inside the SVG is decoded outside our limits;
  - (lead) an empty font database: the server bundles no font, so text in an SVG is not drawn. Reason: a bundled font
    adds megabytes and a font parser for a rare case;
  - `usvg` runs no script and fetches nothing; the size is `usvg`'s intrinsic size, and it must be 1 to 8192 a side
    like a raster;
  - only the crop square is rendered, straight into a 512 by 512 pixmap; the smaller sizes are scaled from it.
- (lead) **Time.** A conversion runs on the blocking pool in one of 2 slots per replica ([ADR 0082]). The request waits
  10 s at most for its result and then gets `422 pictures.invalid`; the thread keeps its slot until it ends, so a slow
  input cannot start more work than the slots allow. Reason: `resvg` cannot be cancelled.

### The crop and the sizes

- The crop `x`, `y`, `size` is in pixels of the image as it is shown: after the EXIF orientation, and for an SVG in its
  intrinsic size. (lead) A square that reaches past the image is moved into it and shrunk to fit, not refused. Reason:
  a browser and `usvg` can disagree by a pixel on the intrinsic size of an SVG, and the user cannot fix that.
- Without a crop the server takes the centred square of the shorter side.
- (lead) The sizes are 512, 256, 128 and 64 pixels. Reason: the web UI's smallest avatar is 32 CSS pixels, 64 device
  pixels on a high-density screen.
- Each size is scaled from the crop with Lanczos3 and encoded by `libwebp` at quality 80, with its alpha channel.

### Files and rows

- `<data>/avatars/<user_id>/<picture_id>/{512,256,128,64}.webp`, folders `0700`, files `0600`. The server creates
  `avatars/` and `tmp/avatars/` at start and checks, as for the blob store, that a rename from `tmp/` into `avatars/`
  works ([ADR 0061]).
- An upload writes the four files into `tmp/avatars/<picture_id>/`, renames the folder into `avatars/<user_id>/`, and
  then, in one transaction: locks the user row (`FOR NO KEY UPDATE`), deletes the oldest picture that is not current
  while the user has 5 or more, inserts the row, and makes it current. The folders of deleted pictures are deleted
  after the commit. A failed transaction deletes the new folder; a crash leaves it for the sweep.
- (lead) `profile_picture_updated_at` is the database's `clock_timestamp()` at the change, in whole milliseconds, and at
  least 1 ms after the value before. Reason: last write wins across devices only if every change gets a later time
  ([ADR 0081]).
- A pick of the current picture, and a removal without a current picture, change nothing and keep the time. Deleting
  the current picture from the history is also a removal.

### Serving

- `GET /api/v1/pictures/{picture_id}/{size}` serves the file when the caller owns the picture, or when the caller has
  a cookie session and the picture is the current picture of a user who is active: not disabled, no pending deletion,
  not a tombstone ([ADR 0056]). Every other case is `404`, so a picture ID tells nothing to a caller that may not see
  it. No privacy setting is checked ([ADR 0081]).
- Headers: `Content-Type: image/webp`, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: sandbox`, and
  (lead) `Cache-Control: private, max-age=31536000, immutable` instead of `no-store`. Reason: the bytes behind a
  picture ID never change, and a list of avatars loads once per browser. A browser that has seen a picture can show it
  from its cache after the owner removes it; the lists stop naming it at once.
- The user's own data (`GET /api/v1/me`, the admin users list) carry the current picture ID too.

### Sync with the desktop (D2)

- The desktop reads `GET /api/v1/me/pictures`, compares `updated_at` with its local time of change, and then downloads
  `GET /api/v1/pictures/{current}/512`, uploads with `POST` (no crop: the centred square), or removes with `DELETE
  /api/v1/me/pictures/current`. The server's time stamps every change; the desktop's clock decides only what it sends.
  The server writes no audit row: the picture is the user's own data.

### Purge and sweep

- The purge deletes `avatars/<user_id>/` in its file step, and in its transaction clears `profile_picture_id` and
  deletes the user's `profile_pictures` rows; `profile_picture_updated_at` is cleared as before ([ADR 0079]). The test
  of the foreign keys that the purge covers lists the new ones.
- Blob GC and the trash purge lose their "not a profile picture" checks.
- (lead) The daily orphan sweep ([ADR 0062]) also deletes picture folders without a row, user folders that are empty,
  and folders under `tmp/avatars/`, each when older than 24 hours. Reason: the same job, lock and age rule as for blobs.

## Consequences

- A picture costs four small files, at most 5 times per user, outside the quota.
- The server needs `image` (JPEG, PNG and WebP decoders only), `resvg` and `libwebp-sys`.
- A picture that a browser cached stays visible in that browser after a removal until the cache drops it.
- The desktop can sync the picture with three calls, all of which exist before D2 starts.

[ADR 0036]: 0036-postgres-schema-migrations-and-test-database.md
[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0061]: 0061-uploads-the-blob-store-and-quotas.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0079]: 0079-s2-security-review-and-implementation-details.md
[ADR 0081]: 0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0082]: 0082-c3-wire-types-their-release-and-the-s3-routes.md
[ADR 0084]: 0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md
[ADR 0086]: 0086-the-audit-log-view-and-its-csv-export.md
