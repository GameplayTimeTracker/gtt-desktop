# 0061: Uploads, the blob store and quotas: a shared data volume, the hash state in Postgres, chunks buffered before the row lock, and quota reservations under a user lock

**Status:** Accepted (2026-12-19)

## Context

[cloud.md § Upload protocol] describes resumable, atomic uploads that follow tus core: create, append chunks at the
current offset under a row lock, resume with `HEAD`, complete with a hash check and an atomic rename. It keeps the
running SHA-256 in memory, and it counts open uploads against the quota.

Several replicas are supported ([ADR 0053]): every feature that keeps state between requests must keep it in
Postgres. A running hash in one process's memory breaks that rule, and re-hashing a 4 GiB file at completion does not
fit in the 30 s request limit ([ADR 0042]). The row lock, held while a chunk body arrives, would hold a transaction
and a pool connection for up to 30 s per upload.

Open points: where the data lives with several replicas, where the hash state lives, how the row lock and the body
read fit together, how the quota check avoids races, what happens with a repeated create, and what the users that
exist before S1 get as their quota.

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner or come from the docs.

## Decision

### The data volume

- `GTT_DATA_DIR` is required to serve. The image sets `/data`. At start the server creates `blobs/` and
  `tmp/uploads/` under it (mode `0700`), writes a probe file in `tmp/uploads/`, renames it into `blobs/` and deletes
  it. A failure stops the server with a clear error. Reason: the rename from the temp folder to the blob folder must
  be atomic, so both must be on one filesystem, and a wrong mount should fail at start, not at the first upload.
- Blob files are `<data>/blobs/<k0k1>/<storage_key>`, where `storage_key` is a random UUID and `<k0k1>` its first two
  hex digits. Temp files are `<data>/tmp/uploads/<upload_id>`. Files are created with mode `0600`. No path ever comes
  from the client.
- (lead) **All replicas mount the same data volume.** It must be a filesystem with an atomic `rename` and coherent
  writes between the replicas (a local volume on one host). Reason: an upload's chunks can reach different replicas,
  and a blob stored by one is downloaded through another.
- A `BlobStore` trait hides the filesystem: open a temp file, write at an offset, read a range, promote a temp file to
  a blob, delete a blob, list for the orphan sweep. The S3 backend of the backlog would implement it.

### Creating an upload

`POST /api/v1/uploads` with `{ sha256, size }`:

1. `size` over `GTT_MAX_BLOB_BYTES` (default 4 GiB): `422 uploads.blob_too_large`.
2. The user has a blob with this hash: `200 { status: "exists", blob_id }`. If the blob's `unreferenced_since` is set,
   it becomes now ([ADR 0062]).
3. (lead) The user has an open upload with the same hash and size: the server answers it again, `201` with its
   current offset. Reason: a desktop that lost its local upload state resumes instead of reserving the quota twice.
4. (lead) `size` 0: the server stores the empty blob at once and answers `exists`. Reason: there is nothing to send.
5. Otherwise, in one transaction that first locks the user's row (`SELECT … FROM users … FOR UPDATE`): at most 8 open
   uploads (`409 uploads.too_many_open`); the quota check; the free space check; then the `upload_sessions` row and
   the temp file. `201 { status: "created", upload_id, offset: 0, chunk_size, expires_at }`.

- **Quota.** Stored blobs plus the declared sizes of every open upload, plus this one, must not exceed
  `users.storage_quota_bytes`; `NULL` is unlimited. The user lock makes the check and the insert one step, so parallel
  creates cannot each pass and together go over (`403 storage.quota_exceeded`).
- **Free space.** Less than `GTT_MIN_FREE_BYTES` (default 2 GiB) free on the data volume: `503 storage.disk_full`,
  `Retry-After: 600`.
- An upload expires 24 h after it was created, whatever its progress. `chunk_size` is 4 MiB ([ADR 0060]).

### Appending a chunk

`PATCH /api/v1/uploads/{id}` with `Upload-Offset` and `Content-Type: application/offset+octet-stream`:

1. (lead) **Read the chunk first.** The server reads the body into memory (at most `chunk_size`) before it touches the
   database. Each replica has 32 chunk slots, and each user at most 4 of them at once; a request that finds no slot
   within 5 s gets `503 uploads.busy`, `Retry-After: 1`. Reason: the row lock is then held only for the disk write,
   not while a slow client sends; and the slots cap the memory at 128 MiB per replica.
2. In one transaction: lock the upload row (`FOR UPDATE`). Not open: `409 uploads.not_open`. `Upload-Offset` other
   than `received_size`: `409 uploads.offset_mismatch` with the real offset. Past the declared size:
   `413 uploads.size_exceeded`.
3. Write the chunk at `received_size` and cut the file to the new length, on the blocking pool. A crash between the
   write and the commit leaves extra bytes that the next write overwrites.
4. (lead) **The hash state lives in the row.** The server loads the SHA-256 state from `upload_sessions.hash_state`,
   feeds it the chunk, and stores it back (`sha2`'s serialized state) with the new `received_size`, in the same
   transaction. Reason: any replica can take the next chunk, a restart loses nothing, and completion never re-reads
   the file.
5. (lead) **The chunk that reaches the declared size completes the upload** in the same request (below), and the
   answer is still `204` with `Upload-Offset`. On a hash mismatch it is `422 uploads.hash_mismatch`. Reason: tus core
   has no completion step, so a tus client works unchanged; and a small file takes two requests instead of three, which
   matters under the general rate limit.

### Completing

Completion runs at the last chunk, or on `POST /api/v1/uploads/{id}/complete` (for an upload whose last answer was
lost). It is idempotent: a completed upload answers `{ blob_id }` again.

- Size and hash: the stored state, finalized. A mismatch marks the upload `failed` and deletes the temp file.
- The quota check runs again: an admin may have lowered the quota. Over it, the upload fails with
  `403 storage.quota_exceeded`.
- `fsync` the temp file, insert the `blobs` row (`unreferenced_since = now`), rename the file to its blob path,
  `fsync` the folder, and commit. If the user stored the same hash meanwhile (another upload won), the temp file is
  deleted and the upload points at the existing blob.
- A rename that happened before a failed commit leaves a file with no row: the orphan sweep removes it
  ([ADR 0062]).

### Expiry and the tus headers

- Every 10 minutes, a job marks the open uploads past `expires_at` as `expired` and deletes their temp files. Their
  reservations stop counting at once, because only `open` uploads count.
- The server sends `Tus-Resumable: 1.0.0` on the upload routes. A request may leave the header out; with another value
  it gets `412 uploads.tus_version`. `HEAD` answers `Upload-Offset`, `Upload-Length` and `Cache-Control: no-store`.

### Quotas of existing users

(lead) Users are created without a quota before S1, so every existing user has `NULL`, which means unlimited. The S1
migration sets every `NULL` quota to 10 GiB, the default of `GTT_DEFAULT_QUOTA_BYTES`. From S1, every new user gets
`GTT_DEFAULT_QUOTA_BYTES`, and only an admin can set unlimited ([ADR 0064]). Reason: before S1 no one could set a quota,
so no `NULL` was a choice; left alone, every existing account could fill the volume. A migration cannot read the
setting, so an operator with another default changes the quotas on the admin pages.

### Schema additions

The tables of [cloud-schema.md] as planned, plus (lead) `upload_sessions.hash_state bytea not null` (the serialized
SHA-256 state, above) and the `CHECK` constraints that repeat the rules above: the status values, a lower-case hex
`expected_sha256`, `0 <= received_size <= expected_size`.

## Consequences

- Several replicas can serve one upload, and a restart in the middle of an upload loses nothing.
- Completion costs one `fsync` and one rename, never a second read of the file.
- A replica holds at most 128 MiB of chunks in memory. A burst of uploads beyond its slots gets `503` and retries.
- The data volume must be shared and local-like. NFS and similar filesystems are not supported.
- An operator who wanted unlimited storage for the existing accounts sets it once on the admin pages.

[ADR 0042]: 0042-m5-security-review-decisions.md
[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0060]: 0060-save-storage-routes-limits-timeouts-and-error-codes.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0064]: 0064-admin-storage-quotas-and-save-access.md
[cloud.md § Upload protocol]: ../architecture/cloud.md#upload-protocol-resumable-atomic
[cloud-schema.md]: ../data/cloud-schema.md
