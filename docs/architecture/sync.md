# Desktop ↔ cloud sync

## Principles

1. **The desktop is the source of truth** for its own games, sessions and snapshots. The cloud holds a copy, plus the
   user-level data that no single device owns: the canonical game mapping, the profile picture, and privacy settings.
2. **Offline first.** Every change that needs to reach the cloud is written to the local `sync_outbox` table in the
   same transaction as the change itself. A sync worker drains the outbox when the account is reachable. Losing
   network never blocks tracking or backups.
3. **Idempotent and retry-safe.** Every push carries a client-made ID: `local_session_id`, `client_snapshot_id` or
   `local_game_id`. The server stores each one once per `(device_id, client_id)`, so the desktop can retry any request
   blindly. A session is never edited: a retry gets `duplicate` ([ADR 0047]).
4. **No server-to-desktop push in v1.** The desktop polls. It syncs on startup, after outbox writes (debounced
   5 s), and every 10 minutes. Presence is the only near-real-time channel, and it only goes up from the desktop.

## Connecting

The details are in [ADR 0044]. The UI connects to one server in M6; the schema and the outbox stay keyed by
`cloud_account_id`, so a later version can allow more. Only one `cloud_accounts` row may exist: connecting to another
server needs **Forget server** first (`cloud.account_exists`).

1. The user types the server address in Settings → Cloud. The page sends the text once, with the device name, to `cloud_connect_begin(url, device_name)`.
   Rust normalizes it:
   - Trim; at most 2048 characters.
   - If the user typed no scheme, the desktop uses `https://`. It never falls back to `http://` on its own, because an
     attacker on the network could make the HTTPS attempt fail on purpose. Only `http` and `https` are allowed.
   - A URL with user info (`user:pass@host`) is rejected (`cloud.url_invalid`), and so is a query or a fragment.
   - **No base path.** A path other than `/` is refused: the server serves from the root.
   - The host is lower-cased (IDNA), the default port is left out, and the address has no trailing slash.
2. The desktop calls `<url>/api/v1/server-info` (10 s timeout, 64 KiB cap, no redirects). It supports exactly
   `api_version == 1`; lower is "server too old", higher "server too new". Its own version must be at least
   `min_desktop_version`. `setup_required` means that the server has no admin yet. From S1, `save_storage: true` says
   that the server stores saves ([ADR 0059]); a server that does not send the field is read as `false`, and the desktop
   then keeps session sync and hides cloud backups. `api_version` stays `1`.
3. **Native confirmation.** Rust shows a native dialog that names the server's origin. For `http` it carries the
   plain-HTTP warning ([ADR 0003]); confirming it records `plain_http_acknowledged`. Only then does Rust build the
   authorize address from the normalized URL and open it in the browser, from Rust. The page never sends the authorize
   address ([ADR 0044] amends [ADR 0033]).
4. PKCE pairing runs ([cloud.md § Desktop pairing](cloud.md#desktop-pairing-oauth-20-authorization-code-with-pkce)).
5. The desktop stores the `cloud_accounts` row and keeps the refresh token in the OS credential store, under
   `cloud_refresh.<cloud_account_id>` (the Linux fallback file rules of the SGDB key apply). The access token stays in
   memory. No token crosses IPC.
6. The first sync starts: game mapping for every game that is not deleted, then the history backfill
   ([§ Sessions](#sessions)). With save storage, snapshots follow ([§ Snapshots](#snapshots)).

- **Change address** needs an `https` address (`cloud.https_required`). The same address as the stored one does
  nothing: the outcome is `declined`, with no dialog. The server-info check runs first, without a token. A pairing for another remote
  user does not replace the account: the outcome is `other_user`, as in a new connect, and the desktop then asks to
  replace it.
- **The scheme is pinned to the account.** If an account was paired over HTTPS, the desktop refuses to talk to it over
  HTTP later (`cloud.scheme_downgrade`). Moving a server from HTTP to HTTPS, or to another host name, uses **Change
  address**, which is a new pairing with the new `https` address: a native dialog names the old and the new origin,
  the user signs in again in the browser, and the token request sends `previous_device_id`. The stored address
  changes only after the exchange succeeds, and no token is ever sent to the new address before that ([ADR 0044]).
- **Pairing again.** A new pairing after `needs_reauth` uses the stored URL, and skips the dialog only when the scheme
  and origin are unchanged. A new pairing sends `previous_device_id`, so the server moves the old device's mappings,
  sessions and offsets to the new device (device succession, [ADR 0043]). Without it, the next backfill would store
  every session again, because idempotency keys are per device.

**Disconnect** revokes the device on the server (`DELETE /api/v1/devices/me`, best effort), deletes the local token
and sets `status = disconnected`. The mappings and the outbox stay. While disconnected, nothing new is written to the
outbox except tombstones ([§ Sessions](#sessions)). Connecting again to the same server keeps the mappings. If the
new pairing is for a different remote user, the desktop first deletes the old account row, with its mappings and its
outbox, after a native confirmation that names the number of waiting changes.

**Forget server** (only while disconnected or `needs_reauth`) deletes the account row with its mappings and its
outbox, after a native confirmation that names the server and the number of waiting changes. Synced data stays on the server until the user deletes it there.

## Game mapping

The server must know which `user_game` each local game belongs to before it accepts sessions or snapshots for that
game ([ADR 0045]).

```
for the games with a game.resolve entry in the outbox, up to 200 per call:
  POST /api/v1/devices/me/games:resolve
       [{ local_game_id, name, sgdb_id?, imported?: { legacy_key, seconds } }, …]

  server, for each game, in the same order:
    if this device has a mapping for it, and no sgdb_id or the same catalog game:
        → mapped (idempotent)
    if sgdb_id is present:
        find or create the catalog game for (sgdb, sgdb_id)
            (checked through the SGDB proxy when the server has a key;
             an ID that SGDB does not know → rejected games.sgdb_unknown)
        find or create the user_game for (user, that game)
        create or replace the mapping
        → mapped automatically
    else:
        return up to 10 candidates: the user's existing user_games
        (identified and unidentified), ranked by name similarity
        → needs_decision
```

The desktop sends no process names: the server stores none, so it could not compare them. The answer for each game is
`mapped { user_game }`, `needs_decision { candidates }` or `rejected { code }`.

The server does not search SGDB during this call. The desktop asks for SGDB results (`/sgdb/search`) only when the user
opens the Identify game dialog for a game. A first sync with hundreds of unidentified games then takes a few requests,
instead of hundreds of round trips and hundreds of SGDB searches against the shared key.

The user decides in the **Identify game** dialog. It never opens on its own: it opens from the list "Games that need
identifying" in Settings → Cloud, or from the game page ("Cloud: not identified", or **Change…**). The decision goes
to `POST /api/v1/devices/me/games/{local_game_id}:map` with exactly one of `{ user_game_id }`, `{ sgdb_id }` or
`{ unidentified: true }`, plus `name` and `imported?`:

| User choice                             | Effect                                                                                                    |
|-----------------------------------------|-----------------------------------------------------------------------------------------------------------|
| An existing identified `user_game`      | Map to it. The desktop copies `sgdb_id` to the local game, so shared stats start working.                |
| An existing unidentified `user_game`    | Map to it. The game stays unidentified.                                                                   |
| An SGDB search result                   | Create or reuse a catalog game and a `user_game`, then map to it. The local `sgdb_id` is set.             |
| "Keep as unidentified"                  | Create a new `user_game` with `game_id = NULL`. It syncs and backs up, but does not appear in shared stats. |

SGDB search in the dialog goes through the cloud proxy when `server-info.sgdb_proxy` is `true`, else through the
user's own key; without either, a note says that search is off. A local `sgdb_id` that another game already has is
refused with `game.conflict`, and the dialog names that game.

The dialog says plainly, before any pick, that an unidentified or wrongly identified game can attach to the wrong
shared stats or save history. Users can re-identify a game later from either side.

- **Re-identifying.** Replacing a mapping, through `:map` or a resolve with a new `sgdb_id`, moves this device's
  sessions and imported offsets of the old `user_game` to the new one, in one transaction. Other devices keep their
  own mappings.
- **When the desktop resolves** (the outbox entry `game.resolve`): on connect, for every game that is not deleted;
  when a game is created; when the local `sgdb_id` of a mapped game changes (the server then remaps); and when a
  deleted game is restored. Local renames do not reach the server in M6.
- **Soft-deleted games** are not resolved. Their sessions wait in the outbox until the game is restored, or go with a
  purge ([desktop.md § Deleted games](desktop.md#deleted-games)).

**Adding a game while connected.** The add-game flow asks "Restore saves from an existing game?" while the account is
`active`, the server has save storage, cloud backups are on, and at least one of the user's `user_games` has
snapshots on the server. The list shows those `user_games`, identified or not, with the date of their latest snapshot.
Picking one maps the new local game to it (`:map` with `user_game_id`, copying its `sgdb_id` if it has one). The game
page then offers the newest snapshot in its Cloud section once the game has a save path ([ADR 0067]).

**Replacing a mapping asks first.** `cloud_game_map` shows a native dialog before it replaces the mapping of a game
with another `user_game`. The dialog names the local game and the old and the new server game. A first mapping needs
none. A mapping decides which saves a cloud restore writes into the game's folder, so a script in the page must not
change it silently ([ADR 0069]).

## Sessions

The details are in [ADR 0047].

- When a session ends (a normal end, or crash recovery), or the user adds a manual session, its row goes into the
  outbox in the same transaction. Running sessions do not; presence covers them. The payload is read from the
  database at send time, so a session deleted in the meantime is not sent.
- Session rows go into the outbox only while the account is `active` or `needs_reauth` and `session_sync` is `on`.
  Turning `session_sync` off (the backfill choice **None**, or the toggle) deletes the `session.upsert` rows that wait.
  Tombstones stay.
- **Imports.** An import of v2 data or of a data file writes `game.resolve` for each game it creates, and no
  `session.upsert`: **Upload all history** covers the imported sessions. A replace import that drops sessions writes
  their tombstones in the same transaction.
- **Push:** `POST /api/v1/sessions:batch` with up to 500 sessions, only of games that are mapped and not deleted. The
  worker runs the time checks below locally first: a session that fails one is a rejection without a request.
  `{ local_session_id, local_game_id, started_at, ended_at, source, visibility }`. Times are RFC 3339 UTC strings with
  milliseconds (`2026-12-18T10:00:00.000Z`), as in every protocol type. The server resolves `local_game_id` through
  `device_game_mappings`. The body limit of this route is 256 KiB.
- **The answer** has one entry per session:

  | Answer             | Meaning                                  | The desktop                                           |
  |--------------------|------------------------------------------|-------------------------------------------------------|
  | `stored`           | Stored now                               | Deletes the outbox row                                |
  | `duplicate`        | Stored earlier (a retry, or the same imported session from another PC) | Deletes the outbox row  |
  | `rejected { code }` | A server check failed; permanent        | Deletes the row, records it in `sync_rejection`, logs it |
  | `not_mapped`       | The game has no mapping on the server    | Keeps the row, clears the local mapping, resolves the game again |

- A session whose game has no mapping yet, or whose game is deleted, waits in the outbox, due and without an attempt,
  until the game is mapped or restored.
- **Server-side checks.** The server rejects a session when:
  - `ended_at` is not after `started_at` (`sessions.invalid_range`)
  - `ended_at` is more than 5 minutes in the future (`sessions.in_future`)
  - `started_at` is before 2000-01-01 (`sessions.too_old`)
  - the session is longer than 7 days (`sessions.too_long`)
  - `source` or `visibility` has an unknown value (`validation.invalid_body`)

  An imported offset must be between 0 and 360 000 000 seconds (100 000 h; `games.offset_out_of_range`). The batch
  response reports each rejected row as a permanent failure, so the desktop removes it from the outbox and does not
  retry it forever. The checks are the same for every `source`. They catch bugs and corrupt data. They do not try to
  catch users who lie about their playtime ([ADR 0010]).
- **Imported sessions dedupe per user.** A session with `source = 'imported'` has an ID derived from the v2 data
  ([legacy-import.md § Stable IDs](../legacy-import.md#stable-ids)). The server stores it only if this user has no
  imported session with the same `local_session_id` yet, on any device. Re-sending it from a second PC succeeds, but
  stores nothing.
- The server decides each session's effective visibility
  ([cloud.md § Presence](cloud.md#presence-and-public-stats)). A session is `public` only if the desktop sent `public`
  and no private-mode period of the user overlaps the session ([ADR 0073]). The period is the time of the play, not the
  time of the sync, so a session that syncs late is still private if the user was private then. The batch takes
  `FOR SHARE` on the user row before it reads the periods, so it and a change of the privacy settings serialize: no
  committed public session overlaps a period ([ADR 0079]). A session stored before S2 keeps the visibility that it had.
- **Backfill.** On first connect, the desktop asks whether to upload history:
  - **All sessions:** every ended session of the games that are not deleted goes into the outbox, in chunks.
  - **From now on:** nothing now.
  - **None:** `session_sync` becomes `off`, and no session goes into the outbox.

  Settings → Cloud can turn session sync on or off later, and run **Upload all history**.
- **Deletes.** A session deleted locally sends a tombstone. The outbox gets `session.delete`, and a pending
  `session.upsert` of the same session is removed. The tombstone is written whenever an account row exists, in any
  status and with either `session_sync` value: an earlier upsert may have reached the server. The worker sends them
  with `POST /api/v1/sessions:delete`, at most 500 `local_session_id`s per call. The server deletes only the sessions
  of the calling device, ignores unknown IDs, and answers `{ deleted }`. An imported session that another device
  stored first is not deleted. Purging a game sends the tombstones of all its sessions.
- **Legacy offsets.** `game.imported_seconds` and `game.legacy_key` are sent with the game-mapping request (resolve or
  `:map`). The server stores them in `imported_offsets`, keyed by `(user_id, legacy_key)`, only once the game is
  mapped. If the key already exists for this user, the server keeps the first row. The offset belongs to the
  `user_game` that its first device mapped it to, and follows that device's mapping if the game is re-identified
  later. The offset never becomes a session.
- **Totals.** The total for a `user_game` is its sessions, with overlapping time counted once, plus its imported
  offsets ([cloud.md § Rankings](cloud.md#rankings)).

### The sync worker

One task in `desktop-core` drains the outbox. It runs when the core starts, after an outbox write, every 10 minutes,
when a row's backoff or the worker's own backoff ends, and on **Sync now**. The debounce does not reset: the writes
within 5 s of the first one make one run. One run at a time; **Sync now** also runs after a pause and ignores the
worker's backoff.

```mermaid
flowchart TD
  start[Run starts] --> ver{"server-info: versions match?"}
  ver -- no --> pause["Pause, emit cloud-sync-changed, touch no data"]
  ver -- yes --> tok{"Access token missing or expires within 60 s?"}
  tok -- yes --> refresh[Refresh, one at a time]
  tok -- no --> resolve
  refresh -- ok --> resolve["game.resolve rows, 200 per call"]
  refresh -- 401 --> reauth["needs_reauth: delete the token, stop, show Re-pair"]
  resolve --> tomb["Tombstones, 500 per call"]
  tomb --> up["Session upserts, 500 per call, oldest first"]
  up --> snap["Snapshot uploads, oldest snapshot first, one blob at a time (ADR 0068)"]
```

- **A failure either fails the rows of one call, or stops the run.**
  - A call that the server answers with an error (another `4xx`, a `5xx` other than `503`, an answer that does not
    parse) fails only its rows. Each gets an attempt and waits `min(30 s × 2^attempts, 1 h)`, with ±20 % jitter. The
    run goes on with the next step.
  - No answer at all (the network), `429`, `503`, a `401` that remains after one refresh, and any other failure before
    a call stop the run. The worker then waits by the same formula, counted in failed runs, and at least the
    `Retry-After` (at most 1 h). A refresh that the server refuses sets `needs_reauth` and stops the worker for the
    account until a new pairing.
- **`last_synced_at`** is set at the end of a run in which no call failed its rows. A run that stopped, or that had a
  failed call, leaves it as it was.
- **Games that need identifying** are the games that are not deleted, have no mapping and have no `game.resolve` row.
  The worker drops the row of a `needs_decision` answer, so nothing else is stored.
- The worker emits `cloud-sync-changed` with `{ status, pending, last_synced_at, paused_reason?, last_error?,
  save_storage, cloud_backups, uploads_paused?, cloud_backups_prompt }`; `pending` leaves out the snapshot uploads that
  wait behind a switch or a pause ([ADR 0068]). The UI
  shows "N changes waiting" in Settings → Cloud, and a small indicator in the app header while N is above 0.

### Whether the server answers

`cloud_status` has `reachable` and `last_answer_at` for the mark next to "Connected" ([ADR 0097] § 3).

- **Every call counts, and it is recorded in one place.** The HTTP client reports each finished call: sync runs,
  uploads, restores, presence, pictures, the SGDB proxy, the token refresh and `server-info`. A download counts at its
  head and at its end. A call that its caller drops before it ends says nothing.
- **An answer is an answer in the API's own form**: a success with a body that the API sends, or an error with the API's
  error body (a `401` too). No connection, a timeout, a TLS error, a redirect and any other body (a proxy's error page,
  the sign-in page of a public network) are no answer. A `HEAD` error has no body, so it counts neither way.
- **The newest check decides.** Calls overlap, so a failure counts only when the server gave no answer since the failed
  call began.
- **Only calls to the account's address count**, and only those that began after its pairing. The check of a new server
  says nothing about the account's. A new, replaced or moved account starts at `null`, and so does each start of the
  app.
- `last_answer_at` is exact while the app runs. The column on `cloud_accounts` is written at most once a minute, so
  after a restart the time can be a minute too old.
- A change of `reachable` emits `cloud-sync-changed`. An answer that changes nothing emits nothing.
- **The check for the page.** `cloud_check_connection` reads `server-info` once when the newest check is older than
  30 s. A failed check counts as a check too. Calls at the same time share one request. Only an `active` account is
  checked: the desktop does not contact the server of an account that the user disconnected.

## Snapshots

The server side of this section is S1 ([ADR 0059] to [ADR 0066]; routes in
[cloud.md § API routes (M7)](cloud.md#api-routes-m7)). The desktop side is D1: [ADR 0067] (the switches and the shared
rules), [ADR 0068] (the upload worker and cloud restore) and [ADR 0069] (the security review). The upload step runs
after the session steps, oldest snapshot first, one blob at a time, with the upload state in the outbox row. A run
starts no new blob after 10 minutes, and the worker reads the switches again before each row and each blob.

1. The outbox entry `snapshot.upload(snapshot_id)` is created when a local snapshot is created, if the account's global
   **Cloud backups** switch (`cloud_backups`) and the game's toggle (`game_backup_config.cloud_sync`) are both on, the
   account is `active` or `needs_reauth`, and the server has save storage. The switch turns on when the desktop first
   sees save storage, and a modal says so and asks once whether to upload the newest existing snapshot of each game;
   nothing older uploads ([ADR 0067]). A `cloud_restore` snapshot never uploads. The worker's details are in
   [ADR 0068].
2. The worker sends `POST /api/v1/blobs:check` with `{ hashes }`, at most 1 000 per call. The server answers
   `{ missing }`: each hash that the user has no blob for, once. For each blob that exists, the server also restarts its
   24-hour grace period, so garbage collection cannot delete it before the commit
   ([cloud.md § Versioning and deletion](cloud.md#versioning-and-deletion)).
3. The worker uploads each missing blob with the resumable protocol ([tus](https://tus.io) core; the server sends
   `Tus-Resumable: 1.0.0`), and stores the upload offset locally, so a restart resumes the upload:
   - `POST /api/v1/uploads` with `{ sha256, size }` answers `200 { status: "exists", blob_id }` when the server has the
     blob already (nothing to send), or `201 { status: "created", upload_id, offset, chunk_size, expires_at }`. A
     repeated create of an open upload answers `201` again with its current `offset`, so a worker that lost its local
     state resumes instead of starting a second upload. An empty file is `exists` at once.
   - `PATCH /api/v1/uploads/{id}` sends one chunk of at most `chunk_size` (4 MiB) with `Upload-Offset` and
     `Content-Type: application/offset+octet-stream`, and gets `204` with the new `Upload-Offset`. A slow line uses
     smaller chunks: any length from 0 to `chunk_size` is accepted, and each request has 30 s.
   - `HEAD /api/v1/uploads/{id}` returns `Upload-Offset` and `Upload-Length`, to resume after a dropped connection.
   - The chunk that reaches the blob's size completes the upload, so the worker needs no separate complete call; it
     can still call `POST /api/v1/uploads/{id}/complete` when the last answer was lost (`200 { blob_id }`, repeatable).
   - An upload expires 24 hours after it was created. A user has at most 8 open uploads.
4. The worker commits the snapshot with `POST /api/v1/user-games/{id}/snapshots`:
   `{ client_snapshot_id, created_at, trigger, files }`. The server answers `201` and the snapshot, or `200` and the
   stored snapshot for a retry with the same `client_snapshot_id`, so the worker can retry the commit blindly. The
   server checks every path and the manifest with the same shared rules as the desktop's restore
   ([cloud.md § Snapshots](cloud.md#snapshots)); a manifest it refuses is `422 snapshots.invalid_manifest` and is
   never retried. A hash without a blob is `422 snapshots.missing_blobs`, with the missing hashes.
5. The worker marks the local snapshot `cloud_synced_at`.

**Quota.** The quota counts the blob bytes of the user, the declared size of every open upload, and 256 bytes for
each file of each snapshot, live or in the trash ([cloud.md § Quotas](cloud.md#quotas)). A commit with many small files
can therefore be refused (`403 storage.quota_exceeded`) while the blobs fit. `GET /api/v1/me/storage` returns
`{ used_bytes, reserved_bytes, quota_bytes }` for the notice.

**Restore from cloud.** The desktop lists the server snapshots for the mapped `user_game`
(`GET /api/v1/user-games/{id}/snapshots?before=&limit=`, newest first, 50 a page, `next_before` for the next
page), reads the manifest of the chosen one (`GET /api/v1/snapshots/{id}`, each file with its `blob_id`),
downloads the missing blobs into the local blob store under the backups root lock (`GET /api/v1/blobs/{id}`, with a
single `Range` to resume a dropped connection, up to 3 times; `416` starts the blob again, `429` waits at most 60 s),
creates a local `cloud_restore` snapshot from the server manifest, and then runs the normal local restore. These
routes need `can_download` ([cloud.md § Per-device permissions](cloud.md#per-device-permissions)); without it the
desktop answers `cloud.download_not_allowed`. A cloud restore is therefore also a local snapshot, and gets the same
safety checks and `pre_restore` backup. A restore that fails stores nothing. The native dialog names the server
snapshot's time, its device and the game's name on the server ([ADR 0069]). The `cloud_restore` snapshot never
uploads, and runs no retention until the restore ends. Each blob has a deadline of 60 s plus its size at 64 KiB/s;
one restore waits at most 3 minutes in total for `429` answers.

The desktop does not trust the server more than a local file:

- It hashes each blob while it downloads, and stores the blob only if the SHA-256 matches. The local blob store
  treats a file name as the hash of its content. A blob stored under the wrong name would silently corrupt every
  snapshot that shares it, local ones included.
- It validates every path in the server manifest with the same rules as a local restore, before it writes anything.
  It also checks that the manifest is the snapshot it asked for, of the mapped user game, and that its counts, sums
  and blob IDs agree. A manifest or a blob that fails a check is `cloud.bad_response`.

**Deletes do not sync in either direction.** Local retention and cloud retention run independently. A snapshot that
expires locally may still exist in the cloud, and the other way round. This is deliberate: one side stays a backup of
the other.

## Profile and settings

- **Profile picture** (built in S3 on the server and in D2 on the desktop, [ADR 0083], [ADR 0089],
  [ADR 0090]): last write wins, by `profile_picture_updated_at`, which the server sets at every change, an upload, a
  pick or a removal ([cloud.md § Profile pictures](cloud.md#profile-pictures)). The desktop syncs only when
  `server-info.pictures` is `true`.
  - **A change on the desktop** (a new picture with its crop step, a pick from the history, or a removal) goes to the
    server at once: `POST /api/v1/me/pictures?x=&y=&size=` with the original file, `PUT /api/v1/me/pictures/current`
    or `DELETE /api/v1/me/pictures/current`. When the server cannot be reached, the desktop applies the change locally
    and writes a `profile.update` outbox row; an upload's original waits in a file of the data folder. A device needs
    `can_upload` to write.
  - **Every sync** first sends a waiting `profile.update` row, then reads `GET /api/v1/me/pictures` and compares the
    server's `updated_at` with `local_users.avatar_updated_at`. The later one wins. If the server's is later, the
    desktop downloads `GET /api/v1/pictures/{current}/512` (or clears its picture when the server has none). If its
    own is later, it uploads its local picture (no crop: it is square already) or removes the server's. After each
    exchange, `avatar_updated_at` is the server's `updated_at`. A local change while offline gets the later of the
    local clock and the last server time plus 1 ms, so a local clock that runs slow does not lose it.
  - A `profile.update` that the server refuses is dropped into `sync_rejection`, and the server's picture wins.
- **Privacy** (default visibility, private session): the server is authoritative. The desktop reads it on every sync
  with `GET /api/v1/me/privacy` and writes it with `PATCH /api/v1/me/privacy` (either cookie or bearer token), and
  stores what it read on the account. The tray's **Private session** toggle sends `{ "mode": "on" }` or
  `{ "mode": "off" }` ([ADR 0089]). If the server cannot be reached, the desktop stores the new state at once and the
  change waits in the outbox (`privacy.update`, one row per account with the newest choice). The row also holds its
  **base**: the server's private session mode (`off`, `on` or `until`) that the desktop last read before the first
  offline toggle; a newer offline toggle keeps it. A run sends a waiting `off` as a compare-and-set: it reads the
  server's settings first, and sends the `PATCH` only when the server's mode is still the base. Otherwise the row is
  dropped (no rejection) and the server's state is stored: the web UI changed it after the desktop last read it, and
  that change is newer. So an offline `off` never ends a private session that the web UI started meanwhile. A waiting
  `on` is always sent, because it can only make the user more private. While the row
  waits in its backoff, no read overwrites the local state. A row that the server refuses with a `4xx` other than
  `401` and `429` goes to `sync_rejection`, and the server's state from the same run's read is stored. The server also
  enforces privacy when data arrives: a stale `public` from the desktop never overrides a private setting on the
  server ([cloud.md § Presence](cloud.md#presence-and-public-stats)). A tracked session takes the privacy state at its
  `started_at` as its visibility, a manual session the state when it is added ([ADR 0090]). Two local rules make this
  safer:
  - **A timed private session** (`until`, from the web UI) counts as private on the desktop until `until` plus
    5 minutes. The two clocks can differ, and private for a little longer is the safe side.
  - **The local private-until boundary**: when the stored state goes from private to public (a read, or the toggle,
    online or offline), the desktop stores that moment on the account (`privacy_private_until`). A session that
    started at or before it is private. The tracker writes a session only `tracking.min_session_s` after its start,
    so without the boundary a game that started in a private session that ended a few seconds later would be written
    `public`.

- **Presence** (built in S2 on the server and in D2 on the desktop): for each running game whose session
  is public, the desktop sends `PUT /api/v1/presence/{local_game_id}` at the start and every 60 s, and `DELETE` at the
  end ([ADR 0072], [ADR 0075]). **A private run sends nothing**: a game whose session starts while the user is private
  sends no `PUT` and no `DELETE` for its whole run, and when the user turns private while a public game runs, the
  desktop sends `DELETE` at once and nothing more for that run ([ADR 0089]). The stored settings can be up to one sync
  interval old, so **before the first `PUT` of a run** the desktop reads `GET /api/v1/me/privacy` (under the same lock
  as the toggle and the sync step; while a `privacy.update` row waits, the stored local state is the newest and decides).
  It stores the answer and decides on it. Settings that were never read count as "no presence". If the read fails, no
  `PUT` goes; the next heartbeat reads again. Right before each `PUT` the desktop checks the stored state again, and a
  lagged event stream ends in the same check. The server answers with the stored visibility; an answer of `private`
  counts as turning private. The server limits a device to 30 presence calls at once and then one every 2 s
  ([ADR 0079]); the desktop keeps the same limit itself, and one call a minute per running game is far below it. The
  desktop sends nothing when `server-info.social` is `false`, and no `PUT` while session sync is off: the user chose not
  to share play (an open question for the owner; the safe choice for now). One task of the desktop sends it, from the
  core's start to its shutdown; it never waits in the outbox and never blocks the tracker or a sync run. Each session
  records whether a `PUT` was attempted for it and no last `DELETE` went yet (`game_session.presence_sent`). At its
  start the task sends a `DELETE` for each session that crash recovery closed or discarded with `presence_sent = 1`,
  and at shutdown the `DELETE`s of its running public games, with 2 s for all of them ([ADR 0090] § Presence).
- Themes do not sync yet: D5 and S6 build that ([ADR 0096](../decisions/0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md)).
  Other desktop settings do not sync in v1.

## Failure matrix

The server side of every row below is built (S1 to S3). The desktop behaves as the rows say: D1 for the sync rows
([ADR 0068] § The failure matrix, as built, and [ADR 0069] give the details), and D2 for the privacy, picture and
presence rows ([ADR 0090], [ADR 0091]).

| Situation                                 | Behavior                                                                      |
|-------------------------------------------|-------------------------------------------------------------------------------|
| Server unreachable                        | The outbox grows. The UI shows "N changes waiting". Tracking is unaffected.   |
| Access token expired (`401 auth.token_expired`) | Refresh, then retry once.                                               |
| Refresh response lost                     | Retry with the same refresh token within 2 minutes. The server returns the same new pair. The new refresh token is stored before the new access token is used. |
| Refresh token rejected (revoked, or replayed after the grace window) | Mark the account `needs_reauth`, delete the stored token, stop the worker, and show a banner with **Re-pair**. |
| Any other `401 auth.unauthenticated`      | Refresh once. A revoked device's refresh gets `401`, so the account goes to `needs_reauth` as above. |
| `429` or `503` on an upload or a commit, also `uploads.busy`, `snapshots.busy` and `503 storage.disk_full` | Stop the run. Wait at least as long as `Retry-After` says (at most 1 hour; disk full: 10 minutes), then the next run resumes from the saved offset. |
| `429` on a blob download                  | Wait `Retry-After` (5 s without one, at most 60 s) and try again, up to 3 times and 3 minutes in total for one restore. A `503` fails the restore at once. |
| A row rejected by the server checks       | Drop it from the outbox, log it, and record it in `sync_rejection` (the newest 200 per account), which the sync details show. Never retry it. |
| Server too old or too new (`api_version`), or desktop too old | Pause the worker and show a version message. No data is touched. Checked again on **Sync now** and at the next start. |
| `403 devices.upload_not_allowed` (the device lost `can_upload`) | Set `uploads_paused`, keep the outbox rows, show a notice. The other steps go on. The worker tries one snapshot again after an hour, at **Sync now** and at the first run after a start. An upload that succeeds ends the pause. |
| `403 storage.quota_exceeded`              | The same pause. The notice says that the quota is used up (blobs, uploads in progress and snapshot entries); the user frees space in the web UI or asks an admin. |
| `403 devices.download_not_allowed` (the device lost `can_download`) | `cloud.download_not_allowed`. The Cloud section shows a notice and hides **Restore**. |
| `409 uploads.offset_mismatch`             | Resume from the offset in `details` or `Upload-Offset`. A blob that keeps getting mismatches fails the row (a bound per blob and run, [ADR 0069]). |
| `409 uploads.not_open` (the upload `expired` or `failed`) | Forget the upload and create a new one for the blob.                |
| `409 uploads.too_many_open`               | Fail the row with the usual backoff. This desktop keeps one open upload at most, so the others are old or from another device, and they expire within 24 hours. |
| `422 uploads.hash_mismatch`               | Hash the local blob again. A damaged blob rejects the row. An intact one gets one new upload in this run, then the usual backoff. |
| `422 uploads.blob_too_large`              | Reject the row (`sync_rejection`) and show it in the sync details. Never retried. |
| `422 snapshots.invalid_manifest`          | Reject the row, with `details.reason` in the message. Never retried. The one exception is `created_at_in_future` (a clock that runs fast): that is a row failure with backoff, and the upload's local check uses the later of the local clock and the snapshot's time ([ADR 0069]). |
| `422 snapshots.missing_blobs`             | Upload the missing hashes and commit again, once per run. Then the usual backoff. |
| `416 request.range_not_satisfiable` on a blob download | Start that blob again without `Range`.                           |
| A download that drops                     | Resume with one `Range` request, up to 3 times. A blob must arrive within 60 s plus its size at 64 KiB/s, else the restore fails with `cloud.unreachable` and stores nothing. |
| A blob or manifest that fails a check     | `cloud.bad_response`. The restore stores nothing and deletes its temporary files. |
| Mapping deleted on the server (`not_mapped`, `games.not_mapped`, or `404` on the commit) | Clear the local mapping and run game mapping again. The rows wait in the outbox. |
| `403`, `415` or `422` on a `profile.update` | Drop the row into `sync_rejection`, delete its pending file and set `avatar_updated_at` to `NULL`, so the server's picture wins in the same run. |
| `privacy.update` refused with a `4xx` other than `401`, `429` | Drop it into `sync_rejection`; the run then reads the server's settings. |
| The private session toggle with no answer, `429` or a `5xx` | Store the requested state at once and write the `privacy.update` row (its payload replaced by a newer toggle). Any other error answer is shown, and nothing is stored. |
| `409 games.not_mapped` on a presence `PUT` | Resolve the game again, as in the row above, then send the next heartbeat. |
| `429` on a presence call | Wait `Retry-After`. The next heartbeat sends the state again, so nothing waits in the outbox. |

[ADR 0003]: ../decisions/0003-plain-http-allowed.md
[ADR 0010]: ../decisions/0010-rankings-count-every-source.md
[ADR 0033]: ../decisions/0033-external-links-through-fixed-link-ids.md
[ADR 0043]: ../decisions/0043-desktop-pairing-oauth-devices-token-rotation-revocation.md
[ADR 0044]: ../decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
[ADR 0045]: ../decisions/0045-game-identity-and-mapping.md
[ADR 0047]: ../decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
[ADR 0059]: ../decisions/0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md
[ADR 0066]: ../decisions/0066-s1-security-review-decisions.md
[ADR 0067]: ../decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
[ADR 0068]: ../decisions/0068-the-upload-worker-and-cloud-restore.md
[ADR 0069]: ../decisions/0069-d1-security-review-and-implementation-details.md
[ADR 0072]: ../decisions/0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0073]: ../decisions/0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0075]: ../decisions/0075-presence-the-sse-feed-and-the-relay-between-replicas.md
[ADR 0079]: ../decisions/0079-s2-security-review-and-implementation-details.md
[ADR 0083]: ../decisions/0083-profile-pictures-files-conversion-history-and-sync.md
[ADR 0089]: ../decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
[ADR 0090]: ../decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
[ADR 0091]: ../decisions/0091-d2-security-review-and-implementation-details.md
[ADR 0097]: ../decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
