# 0060: Save storage routes: who may call each one, the CSRF groups, body limits, the chunk size, timeouts for uploads and downloads, and the error codes

**Status:** Accepted (2026-12-19)

## Context

[cloud.md § Save storage] names the upload steps, the snapshot commit, `blobs:check`, the two downloads and the admin
access, but not the full route table. S1 builds them. The routes must fit the rules that already hold:

- the two CSRF route groups of [ADR 0043] and [ADR 0051]: a route goes to the bearer group only when every method
  takes a bearer token
- an explicit body limit on every route ([ADR 0039])
- the request timeouts of [ADR 0042]: 10 s between two parts of a body, 30 s for a whole request. The 30 s
  `TimeoutLayer` ends when the handler returns the response head, so a streamed answer body is not covered by it.
- the per-device permissions `can_upload` and `can_download`, stored since M6 ([ADR 0043])

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner or come from the docs.

## Decision

### Routes

"A device" is a bearer token, "a session" the cookie, "either" both. For a device, "upload" means that the route also
needs `can_upload`, "download" that it needs `can_download`; a device without it gets `403` with
`devices.upload_not_allowed` or `devices.download_not_allowed`. A session needs no device permission. Another user's
ID, a deleted user game and a malformed ID are `404 not_found` everywhere. A user with `must_change_password` gets
`403 auth.password_change_required`, as on the M6 routes.

| Route                                                | Needs                     | Group   | Body      | Answer |
|------------------------------------------------------|---------------------------|---------|-----------|--------|
| `POST /api/v1/uploads`                               | a device, upload          | bearer  | 64 KiB    | `200 { status: "exists", blob_id }` or `201 { status: "created", upload_id, offset, chunk_size, expires_at }` ([ADR 0061]) |
| `PATCH /api/v1/uploads/{id}`                         | a device, upload          | bearer  | 4 MiB     | `204` with `Upload-Offset`. The chunk that reaches the size completes the upload |
| `HEAD /api/v1/uploads/{id}`                          | a device, upload          | bearer  | none      | `200` with `Upload-Offset` and `Upload-Length` |
| `POST /api/v1/uploads/{id}/complete`                 | a device, upload          | bearer  | 64 KiB    | `200 { blob_id }`; idempotent |
| `POST /api/v1/blobs:check`                           | a device, upload          | bearer  | 256 KiB   | `200 { missing }`, at most 1 000 hashes |
| `POST /api/v1/user-games/{id}/snapshots`             | a device, upload          | bearer  | 16 MiB    | `201` and the snapshot, or `200` and the stored one for a retry |
| `GET /api/v1/user-games/{id}/snapshots?before=&limit=` | either, download        | bearer  | none      | The live snapshots, newest first; `limit` 1 to 200 (default 50), `next_before` as for sessions |
| `GET /api/v1/snapshots/{id}`                         | either, download          | session | none      | The manifest: the snapshot and its files, each with `blob_id` |
| `DELETE /api/v1/snapshots/{id}`                      | a session                 | session | 64 KiB    | `204`; moves it to the trash. A snapshot in the trash already: `204` |
| `POST /api/v1/snapshots/{id}:undelete`               | a session                 | session | 64 KiB    | `200` and the snapshot, now kept ([ADR 0062]); a live one is `409 snapshots.not_in_trash` |
| `POST /api/v1/snapshots/{id}:purge`                  | a session                 | session | 64 KiB    | `204`; deletes a snapshot in the trash for good; a live one is `409 snapshots.not_in_trash` |
| `GET /api/v1/snapshots/trash`                        | a session                 | session | none      | Every snapshot in the user's trash, with its game name and purge time |
| `GET /api/v1/snapshots/{id}/archive`                 | either, download          | bearer  | none      | The zip ([ADR 0063]) |
| `GET /api/v1/blobs/{id}`                             | either, download          | bearer  | none      | One file; a single `Range` ([ADR 0063]) |
| `GET /api/v1/user-games/{id}/retention`              | a session                 | session | none      | Both policies of the game |
| `PUT /api/v1/user-games/{id}/retention`              | a session                 | session | 64 KiB    | The policies, saved; with `dry_run` only the number of snapshots it would move to the trash ([ADR 0062]) |
| `GET /api/v1/me/storage`                             | either                    | bearer  | none      | `{ used_bytes, reserved_bytes, quota_bytes }` |
| `GET /api/v1/admin/storage`                          | `storage.view`            | session | none      | Usage and quota per user, and the free space of the data volume ([ADR 0064]) |
| `PUT /api/v1/admin/users/{id}/quota`                 | `users.manage`            | session | 64 KiB    | The user's quota, changed |
| `GET /api/v1/admin/users/{id}/user-games`            | `files.read_any`          | session | none      | The user's games with their snapshot counts and sizes; no unlock needed |
| `POST /api/v1/admin/user-games/{id}/unlock`          | `files.read_any`          | session | 64 KiB    | `201 { expires_at }` for the right confirmation string |
| `GET /api/v1/admin/user-games/{id}/snapshots`        | `files.read_any`, unlock  | session | none      | Every snapshot of the game, the trash included |
| `GET /api/v1/admin/snapshots/{id}`                   | `files.read_any`, unlock  | session | none      | The manifest |
| `GET /api/v1/admin/snapshots/{id}/archive`           | `files.read_any`, unlock  | session | none      | The zip, with an audit entry |

- (lead) `GET /api/v1/snapshots/{id}` takes either, but its path also has the cookie-only `DELETE` and `POST`, so it
  is in the session group. A `GET` is never CSRF-checked, so a bearer `GET` there works. This follows the rule of
  [ADR 0051]: a path with a cookie-only method never skips the check.
- (lead) `:undelete` and `:purge` use the `{target}` form of `:map`: the handler takes the suffix off. `trash` is a
  static segment and wins over `{target}`.
- (lead) Snapshot reads (the list, the manifest, both downloads) need `can_download`. Reason: an upload-only device
  ([cloud.md § Per-device permissions]) should not read the saves that other devices stored, and the list is the way
  in to them. The user game list keeps working for every device, with its new `snapshot_count` and
  `latest_snapshot_at`: they say that saves exist, not what they hold.
- (lead) Uploads, `blobs:check` and the commit take only a device. The web UI uploads nothing in S1, and a snapshot
  needs a `device_id` for its idempotency key. S2 adds web uploads for profile pictures.
- Every new route has its own rate limit only where named here and in [ADR 0063] and [ADR 0064]; the general limiter
  of [ADR 0039] covers all of them.

### Body limits

- (lead) `hardening::body_limit_for` matches path patterns, not only exact paths: `PATCH /api/v1/uploads/{id}` gets the
  chunk size (4 MiB), `POST /api/v1/user-games/{id}/snapshots` 16 MiB, `POST /api/v1/blobs:check` 256 KiB. Every other
  path keeps 64 KiB. Each of these routes also sets its own `DefaultBodyLimit`. Reason: the router-wide layer refuses a
  large `Content-Length` before any handler runs, so it must know the IDs in the path.
- The upload chunk is read with its own reader, not `ApiJson`: a body over the chunk size is `413 request.too_large`,
  and a stalled body `408 request.timeout`, as for JSON.

### Timeouts

- (lead) **Uploads keep the limits of [ADR 0042].** The server's `chunk_size` is 4 MiB. A client sends at most that
  much per `PATCH`. At about 1.1 Mbit/s or faster, a chunk arrives within the 30 s request limit; on a slower line the
  client sends smaller chunks, which the server accepts (any length from 0 to `chunk_size`). Reason: an upload already
  resumes after any failure, so short requests cost nothing, and the timeouts stay one rule for every route.
- **Downloads get a stall timeout instead of the 30 s limit.** The 30 s limit covers the work up to the response head
  (the ownership and permission checks, the manifest query). The body then streams for as long as the client keeps
  taking it. When the client takes nothing for 30 s, the server ends the response and closes the stream. The archive
  and the blob routes produce their body through a bounded channel, and the producer gives up when one send waits
  30 s. Reason: a 4 GiB blob cannot download in 30 s, and a client that stops reading must not hold a file open and a
  task alive forever.

### Error codes

New codes, all in `protocol::codes`:

| Code                           | Status | When |
|--------------------------------|--------|------|
| `uploads.offset_mismatch`      | 409    | `Upload-Offset` is not the current offset. `details: { offset }`, and the `Upload-Offset` header |
| `uploads.size_exceeded`        | 413    | The chunk would go past the declared size |
| `uploads.hash_mismatch`        | 422    | The bytes do not hash to the declared SHA-256. The upload is `failed` |
| `uploads.not_open`             | 409    | The upload is `failed` or `expired`; `details: { status }` |
| `uploads.too_many_open`        | 409    | The user has 8 open uploads |
| `uploads.blob_too_large`       | 422    | The declared size is over `GTT_MAX_BLOB_BYTES` |
| `uploads.busy`                 | 503    | Every chunk slot of this replica is in use; `Retry-After: 1` ([ADR 0061]) |
| `uploads.content_type`         | 415    | A `PATCH` without `Content-Type: application/offset+octet-stream` |
| `uploads.tus_version`          | 412    | A `Tus-Resumable` header other than `1.0.0` |
| `storage.quota_exceeded`       | 403    | The upload would go over the user's quota. `details: { quota_bytes, used_bytes, reserved_bytes }` |
| `storage.disk_full`            | 503    | The data volume has less than `GTT_MIN_FREE_BYTES` free; `Retry-After: 600` |
| `snapshots.missing_blobs`      | 422    | The commit names hashes that the user has no blob for; `details: { missing }`, every missing hash once |
| `snapshots.invalid_manifest`   | 422    | `details: { reason, index? }`; `reason` is `too_many_files`, `path_invalid`, `path_conflict` (two paths differ only in case, or are equal), `size_mismatch` (a size other than the blob's), `created_at_in_future` or `created_at_too_old` |
| `snapshots.not_in_trash`       | 409    | `:undelete` or `:purge` of a live snapshot |
| `devices.upload_not_allowed`   | 403    | A device without `can_upload` |
| `devices.download_not_allowed` | 403    | A device without `can_download` |
| `admin.unlock_required`        | 403    | An admin save route without a live unlock of that user game |
| `admin.confirmation_mismatch`  | 422    | The confirmation string is not `<username>/<game display name>` |
| `request.range_not_satisfiable`| 416    | A `Range` that does not fit the file; `Content-Range: bytes */<size>` |

New field codes in `validation.failed`: `validation.sha256_invalid` (a hash that is not 64 lower-case hex digits).
Out-of-range sizes, limits and retention values use `validation.out_of_range`; a wrong shape is
`validation.invalid_body`.

## Consequences

- D1 has every route it needs: list a game's snapshots, read a manifest, fetch each blob with resume, upload with
  resume, check hashes and commit. The routes take the device's token and honor its permissions.
- The web UI reads and manages saves with the cookie, and the cookie-only writes keep the full CSRF check.
- A slow line uploads in more, smaller requests, and the general rate limiter can then slow a large first upload
  down. The desktop already waits out `429` with `Retry-After` ([sync.md § The sync worker]).
- A download that the client pauses for more than 30 s fails, and the client starts again (the blob route resumes
  with `Range`; the archive starts over).

[ADR 0039]: 0039-http-hardening-headers-limits-proxies-rate-limits.md
[ADR 0042]: 0042-m5-security-review-decisions.md
[ADR 0043]: 0043-desktop-pairing-oauth-devices-token-rotation-revocation.md
[ADR 0051]: 0051-m6-security-review-decisions.md
[ADR 0061]: 0061-uploads-the-blob-store-and-quotas.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0063]: 0063-downloads-the-streamed-zip-range-and-headers.md
[ADR 0064]: 0064-admin-storage-quotas-and-save-access.md
[cloud.md § Save storage]: ../architecture/cloud.md#save-storage
[cloud.md § Per-device permissions]: ../architecture/cloud.md#per-device-permissions
[sync.md § The sync worker]: ../architecture/sync.md#the-sync-worker
