# 0068: The upload worker and cloud restore: one blob at a time with the offset in the outbox row, pauses on the account for permission and quota, and downloads hashed under the root lock

**Status:** Accepted (2026-12-20)

## Context

[sync.md § Snapshots] and [§ Failure matrix] describe the desktop's upload and cloud restore against the S1 routes
([ADR 0060] to [ADR 0063]). [ADR 0067] decides when a snapshot goes into the outbox and where the user starts a cloud
restore. The details below were left to D1: the order of the worker's steps, where the upload state lives, how much one
run uploads, what a pause is, how a download fits the local blob store and its lock, and how much the desktop trusts a
server manifest.

All items were decided by the lead engineer during the D1 planning, with the reason.

## Decision

### The upload step

- **A step after the sessions.** A run of the sync worker ([ADR 0047]) goes: game mapping, tombstones, session upserts,
  then snapshot uploads, oldest snapshot first. Reason: sessions are small and should never wait behind a large save.
- **Rows that wait.** A `snapshot.upload` row waits, due and without an attempt, while the global switch or the game's
  toggle is off, while the server has no save storage, while uploads are paused (below), and while the game is not
  mapped or is deleted, as a session does. A row whose local snapshot is gone (retention, a delete) is dropped.
- **One snapshot, then one blob at a time.** For each snapshot: check the manifest locally with `check_manifest`
  (a failure is a rejection without a request, as for sessions); `blobs:check` in calls of at most 1 000 hashes; each
  missing blob through the tus routes; then the commit, with the local snapshot's ID as `client_snapshot_id`. On `201`
  or `200` the worker sets `cloud_synced_at` and deletes the row. Reason: one open upload per desktop keeps far below the
  8 that the server allows, and a sequential upload is easy to resume.
- **The upload state lives in the outbox row.** The row's `payload` holds, per blob hash, the `upload_id`, the offset
  that the server last confirmed and `expires_at`. It is written after each chunk the server accepted. After a restart
  the worker asks `HEAD` for the real offset; an upload that is gone or past `expires_at` starts again with a create,
  which answers the open upload of the same hash and size when the server still has it. Reason: the row is the one
  place that lives exactly as long as the work, and Forget server removes it with the account.
- **Chunks.** At most the server's `chunk_size` (4 MiB), read from the local blob through the blob store's handles.
  A chunk that times out (30 s, the server's request limit) halves the chunk size for the rest of the run, down to
  256 KiB. Reason: the server accepts any length, and a slow line must still finish a chunk within 30 s ([ADR 0060]).
- **A time budget.** The upload step starts no new blob after 10 minutes in one run; the row stays due and the next run
  goes on. Reason: Sync now and new sessions must not wait for hours behind a first upload.
- **No root lock while uploading.** The worker reads blobs without the backups root lock, which would block snapshots
  for the length of an upload. A blob that GC or a root move takes away in the meantime fails the read; the row is
  retried, and dropped when its snapshot is gone. The server checks every hash, so a torn read cannot store wrong data.

### The failure matrix, as built

| Answer | The worker |
|--------|------------|
| `429`, `503` (also `uploads.busy`, `snapshots.busy`, `storage.disk_full`) | Stops the run and waits at least `Retry-After` (disk full: 600 s), as [ADR 0047] does for `429` and `503` |
| `403 devices.upload_not_allowed`, `403 storage.quota_exceeded` | Sets the account's `uploads_paused` to the reason; keeps the rows; the other steps go on. The UI shows a notice |
| `409 uploads.offset_mismatch` | Goes on from the offset in `details` (or `Upload-Offset`) |
| `409 uploads.not_open` | Forgets the upload and creates a new one for the blob |
| `409 uploads.too_many_open` | Fails the row with the usual backoff. This desktop has one open upload at most, so the others are old or another device's, and they expire within 24 h |
| `422 uploads.hash_mismatch` | Hashes the local blob again. A damaged blob rejects the row (`sync_rejection`, code `uploads.hash_mismatch`); an intact one gets one new upload in this run, then the usual backoff |
| `422 uploads.blob_too_large`, `422 snapshots.invalid_manifest` | Rejects the row (`sync_rejection`, with `details.reason` in the message), never retried; the UI shows the rejection |
| `422 snapshots.missing_blobs` | Uploads the missing hashes and commits again, once per run; then the usual backoff |
| `404` on the commit, `games.not_mapped` | Clears the mapping and enqueues `game.resolve`; the row waits |

- **The pause** is stored on the account (`uploads_paused`, `uploads_paused_at`, [ADR 0067]), so it survives a restart
  and the UI can show it. It ends when an upload succeeds. While paused, the worker tries one snapshot again when an
  hour has passed since `uploads_paused_at`, at **Sync now**, and at the first run after the core starts. Reason: an
  admin can raise the quota or give back the permission at any time, and the desktop cannot see it otherwise.
- Rows that wait behind a switch or a pause do not count in `pending`. `cloud-sync-changed` also carries
  `save_storage`, `cloud_backups`, `uploads_paused` and whether the modal of [ADR 0067] waits.

### Cloud restore

- **List.** The game's Cloud section pages `GET /api/v1/user-games/{id}/snapshots` (50 a page, `next_before`). The game
  must be mapped (`cloud.not_mapped` otherwise).
- **The manifest is untrusted.** The desktop reads `GET /api/v1/snapshots/{id}` and checks: the snapshot belongs to the
  mapped user game; `check_manifest` passes, with `now` set to the later of the local clock and the snapshot's
  `created_at` (the server bounded `created_at` with its own clock, and the desktop's clock may lag); every path also
  passes the local restore checks before anything is written. A failure is `cloud.bad_response`, and nothing is
  written.
- **Downloads under the root lock.** The restore takes the backups root lock, downloads each blob that the local store
  lacks (`GET /api/v1/blobs/{id}`), inserts the `cloud_restore` snapshot with its blobs and files, and releases the
  lock; then it runs the normal restore of [ADR 0028], which takes the lock again. Reason: GC deletes blob files that
  have no row, so a downloaded blob must get its row before GC can run; once the snapshot exists, its blobs are
  referenced.
- **A downloaded blob is hashed before it is stored.** It is written to a `.tmp` file in its `<aa>/` folder through the
  folder handles, hashed while it is written, and renamed to its hash only when the SHA-256 and the size match the
  manifest. More bytes than the manifest's size stop the download at once. A mismatch is `cloud.bad_response`, and the
  file is deleted. Reason: the local store takes a file name as the hash of its content ([sync.md § Snapshots]).
- **Resume within one restore.** A dropped download is resumed with one `Range: bytes=<n>-` from the length of the
  `.tmp` file, up to three times; the hash state continues from the bytes already written. `416` restarts that blob
  without `Range`. `429` waits `Retry-After` (at most 60 s) and tries again, up to three times. A restore that still
  fails deletes its `.tmp` files and stores nothing. Reason: a restore is something the user waits for, so it retries a
  little and then reports, instead of keeping partial files between runs.
- `403 devices.download_not_allowed` is `cloud.download_not_allowed`; the Cloud section shows a notice and hides
  **Restore**.
- Progress goes out as `backup-progress` with the operation `cloud_download`.

## Consequences

- A first upload of a large save goes on over many runs and restarts without sending a byte twice beyond one chunk.
- A permission or quota problem stops only the uploads, and they start again by themselves within an hour of a fix.
- A server, a proxy or a disk cannot put a wrong file under a hash in the local store, and a manifest that the local
  rules refuse writes nothing.
- A cloud restore holds the root lock while it downloads, so local snapshots of other games wait for it, as they wait
  for a local restore.

[ADR 0028]: 0028-save-snapshots-and-restore.md
[ADR 0047]: 0047-session-sync-outbox-worker-batch-api-tombstones.md
[ADR 0060]: 0060-save-storage-routes-limits-timeouts-and-error-codes.md
[ADR 0063]: 0063-downloads-the-streamed-zip-range-and-headers.md
[ADR 0067]: 0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
[sync.md § Snapshots]: ../architecture/sync.md#snapshots
[§ Failure matrix]: ../architecture/sync.md#failure-matrix
