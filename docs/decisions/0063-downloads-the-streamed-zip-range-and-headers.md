# 0063: Downloads: a zip streamed with `async_zip`, single ranges for blobs, a stall timeout, and headers that never render a save

**Status:** Accepted (2026-12-19)

## Context

[cloud.md § Downloads] describes two routes: a snapshot as a zip built on the fly without a temp file, and a single
blob for the desktop's restore. Both must never render a save inline: a save file can hold HTML or SVG, it is served
from the web UI's origin, and the admin path would turn that into stored XSS against admins. The zip uses the stored
method, and a user runs at most 2 archive downloads at once.

Open points: the zip library and where it runs, files over 4 GiB, resuming a blob download, how a download fits the
request timeouts of [ADR 0042], and how the download headers get past the CSP that every response carries.

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner or come from the docs.

## Decision

### The archive

- `async_zip` writes the zip with the stored method on the tokio side, into a bounded channel that is the response
  body. No temp file, no blocking thread per download.
- (lead) Zip64 records are written when an entry or the archive passes the 4 GiB or 65 535-entry limits. Reason: a
  blob can be 4 GiB and a snapshot can list 100 000 files.
- Entry names are the snapshot paths, which passed the path rules at commit; entry times are the files' `mtime`.
- At most 2 archive downloads per user at once, per replica ([ADR 0053]); a third gets `429 rate_limited` with
  `Retry-After: 5`. An admin's archive downloads count for the admin.
- A blob file that is missing or shorter than its row says ends the stream with an error and a log line. The client
  sees a broken download, never a zip with a wrong file in it.

### Single blobs

- `GET /api/v1/blobs/{id}` sends the file with `Content-Length`, `Accept-Ranges: bytes` and an `ETag` that is the
  quoted SHA-256.
- (lead) One `Range: bytes=a-b` (or `a-`, or `-n`) answers `206` with `Content-Range`. A range outside the file is
  `416 request.range_not_satisfiable` with `Content-Range: bytes */<size>`. Several ranges are answered as no range
  (`200` and the whole file). Reason: the desktop resumes a large restore download with one range, and multipart
  answers add parsing on both sides for no use.

### Timeouts

The 30 s request limit covers everything up to the response head. The body then streams through a bounded channel;
when one send waits 30 s because the client takes nothing, the producer stops and the response ends
([ADR 0060]).

### Headers

Both routes, and the admin archive, send:

- `Content-Type: application/octet-stream`, or `application/zip` for an archive
- `Content-Disposition: attachment; filename="…"; filename*=UTF-8''…`. (lead) The plain `filename` is ASCII letters,
  digits, `-`, `_` and `.` only, every other character becoming `_`, at most 100 characters; `filename*` carries the
  real name, percent-encoded. A blob is named after its SHA-256; an archive after the game's display name and the
  snapshot's time, `<game>-<YYYYMMDD-HHMMSS>.zip`.
- `X-Content-Type-Options: nosniff`
- `Content-Security-Policy: sandbox`. (lead) The security header layer keeps a CSP that a handler set, instead of
  replacing it with the site's policy. Reason: the site's CSP allows scripts from the origin; `sandbox` gives the
  response a unique origin with no scripts, so even a browser that ignores `attachment` cannot run the file with the
  user's cookie.
- `Cache-Control: no-store`, as on every `/api/` answer.

## Consequences

- A download of any size uses a few buffers of memory and no disk beyond the blob files.
- The desktop can resume a blob download after a dropped connection; an archive starts over.
- Saves never run in the web UI's origin, also for an admin who downloads another user's saves.

[ADR 0042]: 0042-m5-security-review-decisions.md
[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0060]: 0060-save-storage-routes-limits-timeouts-and-error-codes.md
[cloud.md § Downloads]: ../architecture/cloud.md#downloads
