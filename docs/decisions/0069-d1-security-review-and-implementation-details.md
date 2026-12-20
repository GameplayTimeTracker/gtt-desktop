# 0069: The D1 security review: the source in the cloud restore dialog, a confirmation before a remap, bounded uploads and downloads, gates read again during a run, local clocks that never reject, and NTFS case rules for exact deletes

**Status:** Accepted (2026-12-20)

## Context

A security review of the whole D1 diff covered: the shared rules of `gtt-common` `v0.2.2` in the walk, the restore and
retention; the private DACL on `blobs/`; migration 0010 and the cloud backup switches; the upload worker; cloud
restore; the new IPC commands and the UI. It found no way for a server or a man in the middle to write outside the
save folder, to store a file under a wrong hash, or to make the worker upload anything but the blobs of a queued
snapshot, and no way for the page to write into a save folder past the native dialog. It found these gaps:

- **M1, the cloud restore dialog does not say what it restores, and the page chooses it.** The native dialog showed
  the local `cloud_restore` snapshot ("taken a moment ago"), not the server snapshot's time, device or game. And
  `game_map`, which the page can call, replaced an existing mapping without a dialog. A script could map game X to
  the user's game Y and then restore a snapshot of Y into X's save folder, behind a dialog that could not show it.
- **M2, no bound inside one blob of an upload.** The time budget was checked only before a blob; any forward offset
  reset the mismatch count; a `chunk_size` of 1 was accepted. A server (or a man in the middle on plain HTTP) could keep
  the worker in one blob forever and make it send without limit.
- **L1, retention before the dialog.** The insert of the `cloud_restore` snapshot ran retention, so a declined cloud
  restore could expire the oldest manual or `pre_restore` snapshot.
- **L2, a slow download held the root lock without limit.** Only a 30 s stall limit applied to each piece.
- **L3, a switch turned off did not stop a run that had started.**
- **L4, clocks.** A desktop clock more than 5 minutes fast made every upload a permanent rejection
  (`created_at_in_future`); a clock before 2000 made local snapshots unrestorable (`created_at_too_old`), which the
  shared `check_manifest` now applies to local restores too.
- **L5, exact deletes on Windows** compared names with Rust's lower-casing, where NTFS upper-cases one character at a
  time (`σ` and `ς` are one name on NTFS, two for `to_lowercase`). An exact restore could delete the file it had just
  written. This was so before D1.
- Hardening: server strings in the UI kept bidi controls; plain HTTP now carries save files too.

Items marked (lead) were decided by the lead engineer after the review, with the reason.

## Decision

### M1: the dialog names the source, and a remap asks first

- (lead) The native restore dialog of a cloud restore names the server snapshot's time, the device that made it and the
  game's name on the server, cleaned like every other string in a dialog. Reason: the user must be able to see which
  save replaces the current one; "taken a moment ago" describes the local copy, not the save.
- (lead) `game_map` asks in a native dialog before it **replaces** a mapping with another user game; the dialog names
  the local game and the old and the new server game. Mapping a game that has no mapping (the add-game step, a first
  Identify), or choosing the user game it is mapped to already, needs none; **Keep as unidentified** on a mapped game
  always asks, because the server makes a new user game. A mapping that changed while the dialog was open is
  `declined`. Reason: from D1 a mapping decides which saves a cloud restore may write into a folder and where
  the game's snapshots upload; a script in the page must not change that silently. A first mapping only links a game
  that had no saves on the server.

### M2: one blob is bounded

(lead) The upload checks its time budget before each chunk as well as before each blob (the state is saved after each
chunk, so stopping costs nothing); it counts offset mismatches per blob for the run and does not reset them; it sends
at most 2 × the blob's size + 4 chunks per blob in a run, then fails the row; and a server `chunk_size` below 64 KiB is
`cloud.bad_response` (the tests lower that floor through the worker's timing settings). Reason: each bound turns a server that never lets a blob finish into an ordinary row failure with
backoff, and none limits an honest server.

### L1: no retention at the insert of a cloud restore

(lead) The insert of the `cloud_restore` snapshot runs no retention; the restore's own end does, as for `pre_restore`,
and a declined restore leaves it to the next snapshot or the daily job. Reason: nothing may expire before the user has
answered the dialog.

### L2: downloads have a deadline

(lead) Each blob of a cloud restore must arrive within 60 s + its size at 64 KiB/s, else the restore fails with
`cloud.unreachable` and stores nothing; one restore waits at most 3 minutes in total for `429` answers. Reason: the
restore holds the root lock, which every snapshot, GC and root move waits for; 64 KiB/s is far below any line that can
back up saves.

### L3: the gates are read again

(lead) Before each row and each new blob the worker reads the global switch, `save_storage` and the game's toggle again.
A row whose switch is now off waits, untouched. Reason: turning cloud backups off is a privacy choice, and it must take
effect at the next blob, not after the run.

### L4: a local clock never rejects

(lead) The upload's local check uses the later of the local clock and the snapshot's time, and a server
`created_at_in_future` is a row failure with backoff, not a rejection. A local restore skips both `created_at` checks;
a server manifest keeps them. Reason: a wrong clock is a passing problem, and a snapshot that exists locally is
restorable whatever its time says; only the server's clock judges what the server stores.

### L5: NTFS case rules for exact deletes

(lead) An exact restore compares names with a simple upper-casing of each character (a character whose upper case is
one character becomes it, others stay), as NTFS does; characters outside the Basic Multilingual Plane stay as they are, since NTFS's table covers only that
plane. As a second guard, the exact deletes skip a file whose identity (device and inode, or volume serial and file
ID) is that of a file the restore has just written. Reason: the delete must find the same names that Windows treats as
one, no more and no fewer.

### Hardening

- (lead) Server strings that reach the UI or a dialog (device names, rejection reasons) lose the format and bidi
  controls (Unicode `Cf`) as well as the control characters. Reason: a name must not reorder the text around it.
- (lead) The cloud backups section says, when the server address is `http`, that save files go to the server
  unencrypted. Reason: the plain-HTTP warning of [ADR 0003] was written for session data.

### Accepted without a change

- (lead) **The page can turn cloud backups on**, turn a game's toggle on and answer the existing-snapshots modal, without
  a native dialog. Reason: the data goes only to the paired server and the user's own account, as with session sync in
  M6, and [ADR 0067] makes cloud backups the default.
- (lead) **A local blob with a row and the right size is trusted** by a cloud restore without hashing it; a damaged one
  fails the following local restore with `backups.blob_corrupt`. Reason: the local restore hashes every blob it writes,
  so nothing wrong is written; repairing the store is GC's full scan's job.
- (lead) **The `<aa>/` folders are not checked one by one.** They inherit the private DACL of `blobs/`; a folder that
  another account made before a repair keeps its owner. Reason: making one needs write access to `blobs/`, which only
  the user, `SYSTEM` and Administrators have once it is private.
- (lead) **No free-space check before a download.** A full disk fails the write, and the restore stores nothing.
- (lead) **Migration 0010 runs no `PRAGMA foreign_key_check`.** It copies the rows unchanged, and its test checks the keys.
  It was pushed already; changing it would break the developers' databases.

### Details settled during the implementation

(lead) These refine [ADR 0052], [ADR 0067] and [ADR 0068] where the code had to choose. Reason: each is the stricter or
the more predictable choice, and none changes a decision.

- **The DACL ([ADR 0052]).** The owner of `blobs/` is accepted when it is the token's user **or the token's default
  owner** (`TokenOwner`): an elevated process makes objects owned by the Administrators group, which has full control in
  the private DACL anyway. Every other owner is refused, also another administrator account. The DACL is repaired
  through a second handle opened by path with `WRITE_DAC` and `FILE_FLAG_OPEN_REPARSE_POINT`, used only when its volume
  serial and file ID match the checked handle (`ReOpenFile` cannot add `WRITE_DAC`). `blobs/` is created with
  `CreateDirectoryW` under the root's final path. The `info` line for a volume without permissions is logged once per
  store and process. A `<picked>/blobs/` whose owner cannot be read is refused as `blobs_foreign_owner`. The owner check
  of a move runs before the dialog; the DACL is set after it, under the root lock.
- **The shared rules ([ADR 0067]).** The walk keeps the skip reason `case_clash` for every clash of folded names. An
  exact restore's deletes keep comparing by case only (L5): NTFS keeps names that differ only in Unicode normalization
  apart. Every refusal of a stored snapshot by the shared rules is `backups.unsafe_path`. Retention limits from the
  database are clamped into `u32`.
- **Migration 0010** runs outside the transaction of `sqlx` (`-- no-transaction`), with foreign keys off and its own
  transaction, because `DROP TABLE backup_snapshot` with foreign keys on would cascade to `backup_snapshot_file`. The
  export carries `cloud_sync` without a new format version: no build that writes version 2 was released
  ([ADR 0067], no compatibility code).
- **The switches.** A row waits while the account has no save storage, the switch is off, uploads are paused or the
  game's toggle is off; a pause does not stop new rows from being written. Forget server counts every row. The modal
  waits only for an account that is `active` or `needs_reauth`. Turning the global switch on by hand sets
  `cloud_backups_since` when it was never set. Importing a config stores its `cloud_sync` and queues nothing.
- **The upload worker ([ADR 0068]).** The outbox payload also keeps the server's `chunk_size`. A chunk that times out at
  the smallest size stops the run as `cloud.unreachable`, keeping the open upload. A `HEAD` that shows the whole size
  calls `complete`. A local blob whose length is not the manifest size is rejected as damaged before it is sent
  (`uploads.hash_mismatch`); a blob that cannot be read is a row failure. At most 3 creates per blob and run. A pause
  is not a row error and does not set `last_error`; it ends on any finished blob or commit. `cloud-sync-changed` goes
  out after each commit and each pause change. The `Tus-Resumable` header goes on every upload request.
- **Cloud restore ([ADR 0068]).** Besides the checks of ADR 0068, the manifest must name the snapshot asked for, not
  be in the trash, and have a `file_count` and `total_size` that match its files, one size and one blob ID per hash.
  A failed restore also removes the blobs it renamed into place that have no row. A blob with a row whose file is
  missing or of the wrong size is downloaded again. A `429` without `Retry-After` waits 5 s; a `503` fails at once. A
  `200` answer to a `Range` request starts the blob over. The manifest call has 120 s. New codes: `cloud.not_mapped`,
  `cloud.no_save_storage`, `cloud.download_not_allowed`; a manifest `404` is `backups.snapshot_not_found`. The game is
  not marked as restoring during the download: the local restore that follows refuses a running game, and the
  `cloud_restore` snapshot stays.
- **The UI.** The cloud backup controls show only for an `active` account on a server with save storage. The modal
  answers only through its buttons. The add-game step loads its list after the game is added, without holding the Add
  button.

## Consequences

- A cloud restore shows which save it writes, and a script in the page cannot redirect a game to another game's saves
  without a dialog.
- A hostile server can make an upload or a download fail, but not run forever, and not hold the backups root.
- Turning cloud backups off stops uploads within one blob.
- A desktop with a wrong clock still backs up and restores; the server keeps judging its own clock.
- The DACL works for elevated runs, as the Windows CI runner showed.

[ADR 0003]: 0003-plain-http-allowed.md
[ADR 0052]: 0052-a-private-blob-store-on-windows.md
[ADR 0067]: 0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
[ADR 0068]: 0068-the-upload-worker-and-cloud-restore.md
