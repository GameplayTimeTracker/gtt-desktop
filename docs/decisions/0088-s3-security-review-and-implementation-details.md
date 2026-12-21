# 0088: The S3 security review: picture conversions in a worker process, SVG copies counted, streamed SGDB hits, a fold ends the unlocks, no-store unless marked; and the S3 implementation details

**Status:** Accepted (2026-12-21). Amends [ADR 0083], [ADR 0084], [ADR 0085], [ADR 0086] and [ADR 0087].

## Context

A security review of the whole S3 and C3 diff (migration `0005`, profile pictures, the SGDB asset and image routes,
the catalog merge, the audit view, the web UI and the `protocol` types) found no way to read another user's picture
history or saves, no way to steer the SGDB proxy to another URL, and no way past the route groups, the CSRF check or the
permissions. The `libwebp` wrapper, the header parsers, the crop arithmetic, the paths on disk, the 10 MiB body limit,
the merge's lock order and its foreign-key coverage, and the audit SQL were found sound. It found these gaps:

- **H1, a small SVG holds a conversion slot for hours.** The 10 000-element check counted the XML before `usvg`
  expands `<use>`, and nothing bounded the cost of filters. A 171-byte SVG with one `feMorphology` of radius 20 took
  9 s; stacked filters or a blur on a large filter region ran for minutes to hours; 4 levels of 20 `<use>` made 160 000
  copies (126 s, 190 MB). `resvg` cannot be cancelled, and the slot lived in the blocking closure, so the 10 s answer
  did not free it. Two uploads blocked every upload of a replica.
- **M1, a raster conversion used about twice its memory budget.** `image::Limits::max_alloc` does not count the JPEG
  decoder's own buffers, and the crop and the RGBA conversion each copied the image. An 8192×8192 JPEG peaked at 660 to
  727 MiB, so two slots could pass 1.4 GiB.
- **L1**, an SGDB image hit was read whole into memory (up to 10 MiB), with no cost and no cap on concurrent answers.
- **L2**, a fold kept the live admin unlocks of the surviving user game, which then also opened the folded snapshots.
- **L3**, the header layer kept any `Cache-Control` that a handler set, so a later JSON handler could make personal data
  cacheable by mistake.
- **L4**, one image request could make 3 upstream calls (two lists and the download) for one unit of the user's SGDB
  limit.
- **A functional break:** the site's CSP allowed no `blob:` images, so the crop step, which shows the chosen file from
  an object URL, failed in every real browser. The tests run in jsdom, which does not enforce a CSP.
- **Hardening:** the verifier could rename a merge target under an SGDB ID that the merge moved to it; a CSV cell that
  starts with a line feed was not defused.

The project owner asked for the fixes and for the decisions to be recorded. All items here were decided by the lead
engineer, with their reasons.

## Decision

### The fixes

- **H1 and M1: a worker process.** (lead) Every picture conversion, raster or SVG, runs in a child process: the server
  binary starts itself with the hidden command `convert-picture`, which `main` handles before any runtime, log, setting
  or environment is read. The child sets its own limits with `setrlimit` (`RLIMIT_CPU` 10 s, hard 11 s; `RLIMIT_AS`
  1 GiB; `RLIMIT_NOFILE` 8; `RLIMIT_CORE` and `RLIMIT_FSIZE` 0), reads one request from stdin, writes the four WebP
  files to stdout and exits. The parent starts it with an empty environment, `/` as its folder and `kill_on_drop`,
  kills it after a 10 s wall-clock deadline, and frees the conversion slot only when the child has ended, also when the
  request went away. A child that is killed, exits with an error or answers what does not parse is
  `422 pictures.invalid`; a refused input keeps its `415` or `422`. Reason: neither `resvg` nor the decoders can be
  cancelled, and only a process can be killed and limited in memory. 1 GiB leaves room for the measured peaks (714 MiB
  for an 8192² CMYK JPEG) and caps two slots at 2 GiB of address space.
  - The protocol is binary and versioned by a magic string (`GTTPIC1`), with every length checked against
    `PICTURE_MAX_BYTES` on the way in and 2 MiB a file, about 8 MiB in all, on the way out.
- **H1, SVG copies.** After `usvg` builds its tree, the server counts its nodes, with the copies of `<use>`, clip
  paths, masks, patterns and filter primitives, and refuses more than 10 000. Before `usvg` parses, it also counts the
  XML with every `<use>` replaced by its target, and refuses more than 10 000 elements or a `<use>` inside what it
  refers to, because `usvg` took 6 s only to parse the 160 000-copy input. An SVG under every limit may still use most
  of its 10 s of CPU; that is accepted.
- **M1, fewer copies.** The crop is a view of the decoded image, scaled straight to 512 pixels in the decoded pixel
  type; the orientation and the RGBA conversion run on the 512-pixel image. An 8192² baseline JPEG now peaks at
  266 MiB. The largest 16-bit PNGs are refused by `max_alloc` (an 8192² RGB16 image needs 384 MiB), which is accepted.
- **L1.** A hit streams its file, after checking its length against the row, through the download stream with the
  30 s stall rule ([ADR 0063]).
- **L2.** A fold deletes the admin unlocks of both user games, so an admin unlocks the surviving game again, with the
  confirmation, to see what the fold moved into it.
- **L3.** The header layer keeps a handler's `Cache-Control` only on a `2xx` answer that carries a server-internal
  marker, which only the picture route and the SGDB image routes set. Every other `/api/` answer, and every error,
  gets `no-store`.
- **L4.** Each upstream call (a list or a download) spends one unit of the user's SGDB limit. A refusal half way is
  `429 rate_limited`, and the lists fetched before it stay cached.
- **The CSP** allows `blob:` images: `img-src 'self' data: blob:`. Reason: an object URL in an `<img>` runs no script,
  and the crop step needs it ([ADR 0087]).
- **Hardening:** the verifier skips a catalog game that another game is merged into, so a merge target keeps its own
  name ([ADR 0085]); a CSV cell that starts with a line feed is defused like one that starts with a carriage return.

### Implementation details beyond ADR 0081 to ADR 0087

These were decided while building S3 and are recorded here, as [ADR 0079] did for S2.

- **The merge's locks.** The two games are locked `FOR NO KEY UPDATE`, not `FOR UPDATE` as [ADR 0085] said: `FOR UPDATE`
  also blocks the foreign-key checks of an insert that names the game, such as a rollup row of a session batch, which
  holds its user row that the merge waits for. `FOR NO KEY UPDATE` still conflicts with the writers' `FOR SHARE`.
  `games:resolve` and `:map` take the game `FOR SHARE` as the first lock of their transaction and then the user row
  `FOR SHARE`; when the game turns out to be merged, they roll back and start again on the target. A snapshot commit
  checks under its user lock that its user game still exists, and an admin unlock reads the user game `FOR KEY SHARE`,
  so a fold makes both wait and answer `404`.
- **The fold's live sessions.** When one device has a live session of both user games and both started at the same
  time, the surviving user game's row stays. A moved live session gets a `start` event, so a feed shows it under the
  target game.
- **The catalog list.** `q` is trimmed and at most 200 characters; the cursor is opaque; folds are listed by username.
- **Pictures.** The 256, 128 and 64 pixel sizes are scaled from the 512-pixel one, on premultiplied alpha. The crop is
  mapped through the EXIF orientation of every format that has one. A small parser of our own reads the sides of PNG,
  JPEG and WebP before any decoder runs. Every write counts against the rate limit, whatever its outcome. A picture row
  whose file is missing is served as `404`. `usvg` is built without text, so there is no font database at all. The
  upload checks, in order: the credential, the rate limit, the crop query, the `Content-Type`, the body, the magic
  number and the sides, a slot, the conversion, the files, the transaction.
- **SGDB images.** The eviction takes a transaction-level advisory lock on the key `PREFIX + 8` and waits for it; the
  hourly job is a plain interval task, because a session lock on the same key would make the eviction wait for its own
  job. A row whose file is missing or has the wrong length is deleted and fetched again. A replica that loses an insert
  race serves the bytes it fetched and deletes its file. Temp files are in `tmp/sgdb/`, which the orphan sweep also
  cleans. A missing `kind` is `422 validation.required`. SGDB's own `429` and a downloaded ICO count as upstream
  failures in the status.
- **The audit view.** A query that does not parse is `422` with the field that failed, or `query` for an unknown key;
  the export takes no `before` or `limit`. An empty `user` is no filter, and a value that parses as a UUID is always an
  ID. An empty object or array at the top of the details gives no pair. A target user whose row is missing shows as
  deleted. The export reads its first page before the response head, so a database error is a `500` and not a cut
  file; it then reads pages of 500 rows, and its slot is taken after the query is checked.
- **The web UI.** The picture section shows only when `server-info.pictures` is `true`. The upload's `Content-Type`
  comes from the file's extension. When the browser reports no size for an SVG, the upload sends no crop and the server
  takes the centred square. The crop frame moves with the arrow keys and grows and shrinks with **Shift**, and is at
  least 32 pixels. A missing hero shows nothing (not an empty box): a gap at the top of the game page helps nobody. The
  audit page keeps its filters in the URL with `history.replaceState`, because the router of `@gtt/ui` has no query
  support, and applies them with **Apply filters**; an entry without an actor shows "system".

## Consequences

- A picture upload can never hold a slot or a core for longer than about 11 s, nor use more than 1 GiB, whatever its
  content. Each conversion costs a process start (a few milliseconds).
- The 8192² JPEG test needs a release build: a debug child cannot convert 64 megapixels within the 10 s of CPU. It is
  ignored in debug builds and passes with `cargo test --release -p cloud-server --test picture_worker`.
- An SGDB image costs no memory per request beyond the stream's buffers.
- A new handler cannot make an `/api/` answer cacheable without the marker.

[ADR 0063]: 0063-downloads-the-streamed-zip-range-and-headers.md
[ADR 0079]: 0079-s2-security-review-and-implementation-details.md
[ADR 0083]: 0083-profile-pictures-files-conversion-history-and-sync.md
[ADR 0084]: 0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md
[ADR 0085]: 0085-the-catalog-merge-and-the-fold.md
[ADR 0086]: 0086-the-audit-log-view-and-its-csv-export.md
[ADR 0087]: 0087-the-s3-web-ui.md
