# 0066: The S1 security review: a linear manifest check with commit slots, snapshot entries counted against the quota, no file deleted after an ambiguous commit, uncancellable chunk writes, and look-alike traversal refused

**Status:** Accepted (2026-12-19). Amended by [ADR 0079](0079-s2-security-review-and-implementation-details.md).

## Context

A security review of the whole S1 diff (uploads, the blob store, snapshots, retention, the trash, GC, downloads, admin
save access, the route groups, the web pages, and the shared rules in `protocol`) found no way to read, change or
reference another user's blobs, snapshots or uploads, to get past the device permissions, the CSRF route groups or the
admin unlock, or to make a download render in the web UI's origin. The locking of commit, GC and purge held as
[ADR 0062] describes it. It found these gaps:

- **H1, a memory bomb in the manifest check.** `check_manifest` stored an owned copy of every folder prefix of every
  path. A 1 024-byte path of single-letter folders has about 510 prefixes, so one 16 MiB commit of about 14 400 such
  files made the server allocate about 4 GB and spend about 13 s of CPU on an async worker (measured with a harness:
  4 000 files, 1.17 GB peak, 3.7 s). A few parallel commits from one device could get the process killed.
- **M1, snapshot metadata outside the quota.** The quota counted blob bytes only. Each commit could add 100 000 entry
  rows that all name one empty blob. With the default policies every snapshot stays, so a user with an ordinary quota
  could grow the database at the speed of their upload, and fill the disk that Postgres shares with the data volume in
  the example compose file.
- **L1, an ambiguous commit failure deleted a committed file.** When `COMMIT` returned an error, completion deleted the
  promoted blob file, and the upload create deleted its temp file. A commit error can be ambiguous: the connection can
  drop after the commit was applied. The result was a `blobs` row with no file (downloads fail, the save is silently
  not backed up), or an open upload with no temp file that holds its quota for 24 h.
- **L2, a cancelled chunk write outlived its row lock.** The disk write of a chunk ran on the blocking pool. When the
  request was dropped (the 30 s limit, or a disconnect), the transaction rolled back and released the row lock, but the
  write still ran. A stale write could then cut off a later chunk with its `set_len`. The database and the hash state
  held the later chunk, so completion promoted a short file that never downloads.
- **Hardening:**
  - The free-space check ignored the open reservations of all users, so parallel uploads could still fill the volume.
  - Blob downloads had no per-user concurrency limit; a client that reads one chunk every 29 s holds a file and a task
    as long as it likes.
  - The trash list was unbounded.
  - Paths could hold look-alike characters (fullwidth solidus, fraction slash, fullwidth full stop, fullwidth colon).
    An extractor on Windows that converts names to the ANSI code page with best-fit mapping ("WorstFit") can turn them
    into `/`, `\`, `.` and `:`, so an archive of crafted paths could escape its folder for an admin who extracts it.
    Two names that differ only in NFC and NFD passed as two files and collide on a normalizing file system.
  - The data folders that existed before the start kept their old mode.
  - `GET /api/v1/admin/snapshots/{id}/archive` writes an audit row, and a `GET` is not CSRF-checked.

Items marked (lead) were decided by the lead engineer after the review, with the reason.

## Decision

### H1: a linear manifest check, off the async workers, behind commit slots

- `check_manifest` in `protocol` keeps one folded key per file and checks conflicts with borrowed slices, so memory is
  proportional to the total path bytes. A regression test runs the review's worst case. `gtt-common` `v0.2.1` carries
  the fix, so D1 gets it too.
- The server runs the check on the blocking pool.
- (lead) **Commit slots.** Each replica runs at most 8 commits at once, and each user at most 2; a commit that finds no
  slot within 5 s gets `503 snapshots.busy` with `Retry-After: 1`. Reason: a commit body is up to 16 MiB, and the
  general limiter allows a burst of 120 requests, so the number of parsed manifests in memory needs its own bound, as
  the chunk slots bound the upload bodies ([ADR 0061]).

### M1: snapshot entries count against the quota

(lead) Each entry of a live or trashed snapshot counts 256 bytes against the quota, from `save_snapshots.file_count`,
so no column is needed. Used storage is the blob bytes plus 256 bytes per entry. The commit checks the quota under the
user lock and refuses a commit that would go over it with `403 storage.quota_exceeded`. The user's and the admin's
storage views show the same number. Reason: the database stores each entry, and a quota that does not count them does
not bound what one user can store. 256 bytes is about the real cost of a row with a short path and its index entries; a
game with 100 000 files and 30 daily snapshots costs about 730 MiB, which is honest. A rate limit alone would slow the
growth but not bound it.

### L1: no file is deleted after an ambiguous commit

After a failed `COMMIT`, completion keeps the promoted file, and the create keeps its temp file. The orphan sweep
removes a file with no row after 24 h ([ADR 0062]). A `PATCH` at offset 0 recreates a missing temp file. Reason: a file
without a row costs space for a day; a row without a file loses a save.

### L2: the locked part of a chunk write cannot be cancelled

The section that locks the upload row, writes the chunk, updates the hash state and commits runs in its own spawned
task, and the request only waits for it. A dropped request no longer releases the lock in the middle of a write.
Before it promotes a temp file, completion checks that the file's length is the declared size; a mismatch fails the
upload.

### Hardening

- **Free space.** A create is refused (`503 storage.disk_full`) when the free space minus the bytes still to come for
  every open upload, of every user, minus this upload, is below `GTT_MIN_FREE_BYTES`.
- **Blob download slots.** (lead) At most 8 blob downloads per user at once, per replica; a ninth gets
  `429 rate_limited` with `Retry-After: 5`. Reason: the stall timeout bounds one slow download, not how many.
- **The trash list is paged** like the snapshot list (`before`, `limit` 1 to 200, `next_before`).
- **Look-alike traversal.** A path segment is refused (`path_invalid`) when its best-fit form, with the look-alike
  separators, dots and colons mapped to ASCII, holds a `.` or `..` component, a `:`, or starts with a separator. Names
  that merely use a fullwidth solidus (common in Japanese) stay valid. Conflicts compare NFC-normalized, lower-cased
  keys.
- **Folder modes.** At start, the server sets mode `0700` on `blobs/` and `tmp/uploads/` also when they exist.
- (lead) **The admin archive stays a `GET`.** A forged audit row needs a cross-site navigation by an admin during a
  live unlock, to a snapshot ID (a random UUIDv7) the attacker knows. Reason: the download must be a plain link for the
  browser to stream it ([ADR 0065]); the forged row would only record a download that the admin's browser really made.

### Details settled during the implementation

(lead) These refine [ADR 0060] to [ADR 0065] where the code had to choose. Reason: each is the stricter or the more
predictable choice, and none changes a decision.

- `uploads.not_open` also names `completed`, for a `PATCH` of a finished upload. A size-0 create with a hash other than
  the empty file's is `422 uploads.hash_mismatch`, so no hash can be stored as an empty blob. Completion skips the
  quota check when the user already has the blob, because it adds nothing. A temp file of the wrong length at
  completion fails the upload with `422 uploads.hash_mismatch`. Finished upload rows are deleted 7 days after creation;
  admin unlocks a day after they expire.
- On the admin routes, an unknown or deleted game or snapshot is `404`; one that exists in a game the admin has not
  unlocked is `403 admin.unlock_required`. It reveals only that the ID exists, to someone who can list the games
  anyway. The admin games list also gives `total_bytes` (the distinct blobs of the game, trash included),
  `latest_snapshot_at` and the caller's `unlock_expires_at`.
- Used storage in every view is blob bytes plus 256 bytes per entry (above), not blob bytes alone as [ADR 0064] says.
- The path rules also refuse `CONIN$`, `CONOUT$`, the superscript digits on `COM` and `LPT`, and a lone `.` segment:
  Windows reads them as devices or as the folder itself. A `path_conflict` is also a file that is a folder of another
  path. Conflict keys are folded NFD, lower-cased, then NFC.
- A blob file that is missing or has the wrong length, shorter or longer, fails a blob download with `500` before the
  head, and breaks an archive stream. A blob that only trashed snapshots reference still downloads for its owner;
  ownership is the rule. The manifest and archive of a trashed snapshot are `404` on the user routes.

## Consequences

- One commit costs memory in proportion to its body, and a replica holds at most 8 parsed manifests.
- A user's storage use now includes their snapshot metadata, so the numbers on the storage pages are a little higher
  than the blob bytes. Existing installs have no S1 data yet, so nothing changes for them at the upgrade.
- A crash or a dropped connection at the wrong moment leaves at most a file that the sweep removes a day later.
- A crafted archive cannot escape its folder through best-fit mapping, and honest names with fullwidth characters
  still sync.

[ADR 0060]: 0060-save-storage-routes-limits-timeouts-and-error-codes.md
[ADR 0061]: 0061-uploads-the-blob-store-and-quotas.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0064]: 0064-admin-storage-quotas-and-save-access.md
[ADR 0065]: 0065-the-s1-web-ui-saves-trash-retention-and-admin-storage.md
