# 0062: Snapshots, retention, the trash and blob GC: shared path rules, retention into the trash, kept snapshots, a refreshed grace period, and jobs that every replica runs

**Status:** Accepted (2026-12-19)

## Context

[cloud.md § Snapshots] and [§ Versioning and deletion] describe the commit, its idempotency and path rules, soft
deletes into a trash that a job purges, blob GC with a 24-hour grace period and a lock that keeps a commit and GC from
both winning, and retention with the desktop's two policies.

Open points: where retention puts what it expires, what the policy of a game mapped before S1 is, whether the user can
edit it, whether the trash can restore, what keeps an undeleted snapshot from expiring again, how a blob that a client
was just told exists survives GC, and how the jobs behave with several replicas.

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner or come from the docs.

## Decision

### The commit

`POST /api/v1/user-games/{id}/snapshots` with `{ client_snapshot_id, created_at, trigger, files }`:

- **Idempotency.** `(device_id, client_snapshot_id)` is unique. A retry answers `200` with the stored snapshot, also
  when it is in the trash; a new one is `201`.
- **Checks, before any write**, with the shared functions of `protocol` ([ADR 0059]): at most 100 000 files; every path
  valid; no two paths equal or equal after case folding; `created_at` not before 2000-01-01 and at most 5 minutes
  ahead. Any failure is `422 snapshots.invalid_manifest` with the reason and the index of the first bad file. A
  snapshot with no files is valid: an empty save folder is a state the desktop can restore.
- **Blobs.** In one transaction: lock the user's blobs that the manifest names (`FOR UPDATE`, in ID order, so two
  commits cannot deadlock), set their `unreferenced_since` to `NULL`, and insert the snapshot and its entries. The
  locked rows are the truth: a hash that has no locked row is missing (`422 snapshots.missing_blobs`, every missing hash
  once). A size that differs from the blob's is `snapshots.invalid_manifest` with `size_mismatch`.
- After the commit, retention runs for that game in its own transaction. Its failure is logged and does not fail the
  commit.

### Retention

- The server applies the desktop's two policies ([desktop.md § Retention]): auto snapshots by the auto policy;
  `manual`, `pre_restore` and `cloud_restore` by the manual policy. The newest live snapshot of a game is never
  expired. The decision is the shared pure function in `protocol` ([ADR 0059]), on `client_created_at` and the
  server's clock.
- **Retention moves what it expires to the trash**, as a user delete does. It never deletes a snapshot for good.
- **A game mapped before S1** has the column defaults of `user_games`: auto keeps snapshots newer than 30 days, manual
  keeps everything.
- **A desktop's policy** comes with `games:resolve` or `:map` (the optional `retention`, [ADR 0059]). The server uses
  it only when that call creates the user game. After that the two sides are configured separately, as
  [cloud.md § Versioning and deletion] says.
- **The web UI edits both policies** per game (`PUT /api/v1/user-games/{id}/retention`), with the desktop's ranges
  (newest N: 1 to 1 000; newer than X days: 1 to 3 650; `and` or `or`). With `dry_run: true`, the server answers how
  many snapshots the new policies would move to the trash, and saves nothing; the page asks for confirmation when that
  number is above 0. A save runs retention for the game at once.
- **Runs:** after each commit (for that game), after a policy change, and in a daily job.

### The trash

- `DELETE /api/v1/snapshots/{id}` and retention set `deleted_at`. A snapshot in the trash is in no list but the trash,
  is not downloadable by the user, and still references its blobs, so it still counts against the quota.
- **Undelete** (`:undelete`) clears `deleted_at` and sets (lead) `save_snapshots.kept = true`. Retention never expires
  a kept snapshot; the user can still delete it. Reason: without it, the next retention run would put the snapshot
  straight back into the trash.
- **Purge** (`:purge`) deletes a snapshot in the trash for good, so the user can free quota at once.
- **The purge job** deletes the snapshots whose `deleted_at` is older than `GTT_TRASH_RETENTION_DAYS` (default 30).
- Purging a snapshot deletes it with its entries (`ON DELETE CASCADE` on `save_snapshot_entries.snapshot_id`), and
  sets `unreferenced_since = now()` on each of its blobs that no other entry references and that is not a profile
  picture.

### Blob GC

- **Grace period.** GC deletes only blobs whose `unreferenced_since` is more than 24 hours old. `unreferenced_since` is
  set when a blob is stored and when it loses its last reference.
- (lead) **Telling a client that a blob exists refreshes it.** `POST /uploads` with an `exists` answer and
  `blobs:check` set `unreferenced_since = now()` on each existing blob whose `unreferenced_since` is set. Reason: a blob
  that has been unreferenced for 23 hours would otherwise be deleted an hour after the client was told it need not
  upload it, and the commit would fail with `missing_blobs`.
- **Locking.** GC selects candidates (`unreferenced_since < now() - 24 h`, partial index) with
  `FOR UPDATE SKIP LOCKED`, then, in the same transaction, checks again that no entry references each one and that it
  is not a profile picture, and deletes the rows that pass. A blob that turned out to be referenced gets
  `unreferenced_since = NULL`. The file is deleted after the commit. A commit that locks a blob first makes GC skip it;
  GC that deletes a blob first makes the commit find no row and answer `missing_blobs`. The foreign key from
  `save_snapshot_entries` to `blobs` is a last guard.
- (lead) **The purge can mark a blob that a commit just referenced.** The purge's update checks for other entries with
  its own snapshot, so a commit that commits in between is not seen, and the blob gets `unreferenced_since` although it
  is referenced. This is harmless: GC checks the references again after it locks the row, and then clears the mark.
  Reason: making the purge lock against commits would add a lock order to every commit for a case that GC already
  handles.
- **Orphan sweep.** Once a day, files under `blobs/` that have no row and files under `tmp/uploads/` that have no open
  upload are deleted when they are older than 24 hours. Reason: a crash between a rename and a commit, or between a
  row delete and a file delete, leaves such files; the age rule keeps the sweep away from a completion that is running.
- **A test runs a commit and GC at the same time** on the same blob, in both orders, and checks that either the
  snapshot exists with its blob, or the commit got `missing_blobs` and the blob is gone.

### Jobs

Every replica starts every job; (lead) each run takes a Postgres advisory lock for its job first (`pg_try_advisory_lock`
on a key per job), and skips the run when another replica holds it. Reason: the jobs are safe to run twice, but two
replicas that sweep the same files at once only waste work and log confusing errors.

| Job                          | When                                   |
|------------------------------|----------------------------------------|
| Upload expiry                | every 10 minutes, the first at once    |
| Expired admin unlocks        | every 10 minutes, with the upload expiry |
| Trash purge, then blob GC    | every hour                              |
| Retention for every game     | daily, about 10 minutes after the start |
| Orphan sweep                 | daily, about 20 minutes after the start |

A failed run is logged and tried again at the next tick, as the M6 jobs are.

### Schema additions

The tables of [cloud-schema.md] as planned, plus (lead) `save_snapshots.kept boolean not null default false`, the
`CHECK` constraints that repeat the rules (the trigger values, a path of 1 to 1 024 bytes, sizes not below 0), the
`CASCADE` above, and indexes for every foreign key that a delete or a job uses.

## Consequences

- No snapshot leaves the server by retention without spending 30 days in the trash, where the user can bring it back.
  The price is quota: a strict policy frees space only after the purge, or at once with **Delete permanently**.
- The desktop and the server apply one retention function, so the same policy keeps the same snapshots on both sides.
- A commit and GC never both win, and a client that was just told a blob exists has at least 24 hours to commit.
- With several replicas, each job runs on one of them at a time.

[ADR 0059]: 0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md
[cloud.md § Snapshots]: ../architecture/cloud.md#snapshots
[§ Versioning and deletion]: ../architecture/cloud.md#versioning-and-deletion
[cloud.md § Versioning and deletion]: ../architecture/cloud.md#versioning-and-deletion
[desktop.md § Retention]: ../architecture/desktop.md#retention
[cloud-schema.md]: ../data/cloud-schema.md
