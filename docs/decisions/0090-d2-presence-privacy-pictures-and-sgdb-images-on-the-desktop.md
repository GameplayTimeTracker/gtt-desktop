# 0090: D2 on the desktop: the pin to `gtt-common` v0.4.0, migration 0011, presence, the privacy state and the tray, the picture sync and its image pipeline, and SGDB images through the proxy

**Status:** Accepted (2026-12-21). Amended by [ADR 0091](0091-d2-security-review-and-implementation-details.md).
Amended by [ADR 0100](0100-sgdb-previews-the-image-cache-and-picked-images.md).

## Context

[ADR 0089] holds the owner's decisions for D2. The routes that D2 calls exist on the server ([ADR 0072], [ADR 0082]).
This ADR records how the desktop builds its side. Every item is a decision of the lead engineer, with its reason.

## Decision

### The pin and the server's flags

- (lead) **The desktop pins `gtt-common` `v0.4.0`** for `protocol` and `sgdb` ([ADR 0054]). From `v0.2.2` to `v0.4.0`
  the crates only gained types and codes, so the pin needs no change of the desktop's code. Reason: the presence,
  privacy, picture and SGDB asset types are in `v0.3.x` and `v0.4.0`, and one tag holds them all.
- (lead) **The account stores `server-info.social` and `server-info.pictures`**, as it stores `save_storage`
  ([ADR 0067]): every sync run and every pairing writes the values it read. Reason: the tray, the session start and the
  picture section must know them while the server cannot be reached, and after a restart.

### Migration 0011

- (lead) `cloud_accounts` gets `social` and `pictures` (booleans, default `0`), the last privacy settings that the
  desktop read or wrote (`privacy_default` `public | private`, `privacy_session` `off | on | until`,
  `privacy_session_until`, `privacy_read_at`; all `NULL` until the first read), and `picture_id` (the server's picture
  that the local file shows, `BLOB(16)` or `NULL`). `local_users.avatar_path` and `avatar_updated_at` exist already
  (migration 0001). The CHECKs repeat the values. Reason: one row per account holds what the account's server said, as
  for `save_storage`; nothing older needs converting, because no build was released ([ADR 0089] § Context).

### Privacy and the session's visibility

- (lead) **The privacy state** is the account's stored settings. The desktop is private at a time `t` when
  `privacy_default = 'private'`, or `privacy_session = 'on'`, or `privacy_session = 'until'` and
  `privacy_session_until > t`. Without an account, without `social`, or before the first read, it is public. Reason:
  this is the server's rule ([ADR 0073]) over the last known settings.
- (lead) **Every sync run with `social`** first sends a waiting `privacy.update` row (`PATCH /api/v1/me/privacy` with
  its payload), then reads `GET /api/v1/me/privacy`, and stores the answer. A run that sent a `PATCH` stores the
  `PATCH`'s answer and skips the `GET`. Reason: the waiting change is the user's newest one; reading first would
  overwrite it with the server's older state.
- (lead) **The toggle** (the tray, and the same switch in Settings → Cloud) calls `PATCH` at once with
  `{ "private_session": { "mode": "on" } }` or `{ "mode": "off" }`. The answer is stored. When the server cannot be
  reached (no answer, `429`, `503` or another `5xx`), the desktop stores the requested state locally at once and writes
  a `privacy.update` row: `entity_id` is the account's ID, so there is one row per account, and its payload is the
  `PrivacyUpdate` JSON, replaced by the newest toggle. Any other error answer is shown, and nothing is stored. Reason:
  the toggle must work offline (sync.md), and the newest choice is the one to send.
- (lead) **The server's answer overrides the local state**, except while a `privacy.update` row waits. Reason: the
  server is authoritative, and the waiting row is newer than any read.
- (lead) A `privacy.update` row that the server refuses with `4xx` (other than `401`, `429`) is dropped into
  `sync_rejection`, and the next read restores the server's state. Reason: as every other kind.
- (lead) **A tracked session takes its visibility at its start**: the session is written with the privacy state at its
  `started_at` ([ADR 0089] § 4). A manual session takes the state at the time it is added. Reason: a manual session
  has no start on this desktop's timeline that a privacy setting covered; the stricter value of now is the safe one,
  and the server's periods apply anyway.
- (lead) A change of the state emits `privacy-changed`. The tray rebuilds its menu on it.

### Presence

- (lead) **A presence task** (`cloud/presence.rs`) runs from the core's start to its shutdown. It follows the event
  bus (`session-started`, `session-ended`, `privacy-changed`) and keeps, per running game, the session, its start,
  whether a `PUT` was sent, and whether the run is **silenced** (no more calls). Reason: the tracker must never wait
  for the network; presence is a side effect of its events, as the auto snapshot is ([ADR 0028]).
- (lead) **A run sends presence** only when, at `session-started`, the account is `active`, `social` is `true`, the
  session's stored visibility is `public`, and the privacy state is public now. Otherwise the run is silenced from the
  start and sends nothing, ever ([ADR 0089] § 4). The `PUT` carries `{ started_at, visibility: "public" }`, at
  `session-started` and then every 60 s (`PRESENCE_HEARTBEAT_SECONDS`). `session-ended` sends one `DELETE` if a `PUT`
  was sent for the run. Reason: presence begins when the session is written (at `tracking.min_session_s`,
  [ADR 0013]); a shorter run is no session.
- (lead) **Turning private**: when the privacy state becomes private (a toggle, a read, or a `PresenceAck` with
  `private`), every run that sent a `PUT` gets one `DELETE` at once and is silenced; a run that sent nothing is
  silenced without a call. Reason: [ADR 0089] § 4; an ack with `private` means that the server already knows the user
  is private, and its own read follows at the next sync.
- (lead) **An unmapped game** sends nothing; its next heartbeat tries again. `409 games.not_mapped` clears the
  game's mapping and queues `game.resolve`, as the session upsert does; the run stays and tries at its next heartbeat.
  `422` (a `started_at` outside the server's window) silences the run. `404`, `403` and other `4xx` stop that run's
  calls. Reason: sync.md § Failure matrix.
- (lead) **Limits.** The task keeps its own token bucket per device: 30 calls at once, then one every 2 s, below the
  server's limit ([ADR 0079]). `429` stops every presence call until `Retry-After` (5 s without one, at most 1 hour);
  a heartbeat that falls in the wait is skipped, and the next one sends the state again. No answer at all skips the
  call. Nothing goes to the outbox. Reason: sync.md § Failure matrix; a heartbeat repeats the full state.
- (lead) **Restarts.** Crash recovery reports the game and the visibility of each session it closed or discarded. At
  its start, the presence task sends one `DELETE` for each such public session, when the account is `active` and
  `social`. At shutdown, the task sends the `DELETE`s of its runs that sent a `PUT`, with 2 s for all of them. Reason:
  a live session otherwise shows for up to 3 minutes after the app stopped; a private session never had a `PUT`.
- (lead) Every presence call goes through `Cloud::api` (one refresh on `401`) with the client's 10 s limit. A call
  never blocks the tracker or a sync run.

### The tray

- (lead) The checkable **Private session** item sits above **Quit**, while the account is `active` and `social` is
  `true` ([ADR 0089] § 3). A click calls the core's toggle with the opposite of the check mark; the menu is rebuilt from
  the stored state afterwards, so a failed call shows the old state again. Reason: the check mark always shows what the
  desktop stores, which is the server's state or the newest waiting change.

### Pictures

- (lead) **The picture section is in Settings → Cloud**, below the account, while the account is `active` and
  `pictures` is `true`. Reason: the picture is the cloud profile's ([ADR 0089] § 2); without a server there is nothing to
  sync it with, and the account card is where the user sees that profile.
- (lead) **The local picture** is `images/profile/avatar.<hash8>.png`, a PNG of at most 512×512 that the core encoded
  from pixels it decoded, under the images folder that the asset protocol serves. `local_users.avatar_path` holds the
  relative path, and the core uses only a value of exactly this shape, like a game image ([desktop.md § Assets]).
  Reason: the same writing rules (temporary file, `fsync`, rename, then the database, then the old file) and the same
  protocol scope.
- (lead) **The image pipeline** (`cloud/pictures/`), on the blocking pool: the file is read through the native
  picker's path ([ADR 0014]), at most 10 MiB, an SVG at most 1 MiB. The format comes from the bytes: PNG, JPEG or WebP by
  its magic number, SVG by an XML root element `svg` (after an optional BOM, XML declaration and comments); anything
  else is `pictures.unsupported_type`. A raster's sides are read before it is decoded, and anything over 8192 a side,
  or 0, is refused. It is decoded with `image::Limits` (8192 a side, 256 MiB) and turned by its EXIF orientation. An SVG
  passes the checks of [ADR 0089] § 1 and is rendered with `resvg` into a pixmap of at most 8192 a side. The preview is
  a PNG of at most 1024 pixels on the longer side, sent to the webview as a `data:image/png;base64,` URL (the CSP
  already allows `data:` images), with the image's own width and height. The crop square is in those pixels and is
  clamped into the image as the web UI does. Reason: [ADR 0089] § 1; the same limits as the asset pipeline and the
  server, and no file path or markup reaches the webview.
- (lead) **The picked file stays in the core**: `pictures_choose` returns a token, and the core keeps the bytes of the
  one latest pick in memory for 10 minutes. `pictures_upload(token, crop)` uses them. Reason: the webview names nothing
  on disk.
- (lead) **A change tries the server first.** Upload, pick and removal call the route at once. On success the desktop
  stores the answer: its local picture (rendered locally from the crop for an upload, the history's 512 download for a
  pick), `picture_id`, and `avatar_updated_at = updated_at` of the answer. When the server cannot be reached, the
  desktop applies the change locally, sets `avatar_updated_at` to the later of now and the last server `updated_at`
  plus 1 ms, and writes a `profile.update` row (`entity_id` the local user's ID, one row; its payload says `upload`,
  `pick` with the picture ID, or `remove`). An upload's original bytes wait in `<data>/cloud/pending-picture` (`0600`
  on Unix), with the content type and the crop in the payload. Any other error answer is shown, and nothing changes.
  Reason: [ADR 0089] § 2; the server converts the original, so the web UI's picture is the same; the "plus 1 ms" keeps a
  local clock that runs slow from losing a change made after the last sync.
- (lead) **The picture step of a sync run** (with `pictures`): it sends a waiting `profile.update` row first, then
  reads `GET /api/v1/me/pictures` and compares. The server wins when its `updated_at` is later than
  `avatar_updated_at`, or when the desktop has none: it downloads `GET /api/v1/pictures/{current}/512` (when
  `picture_id` differs) or clears the local picture. The desktop wins when its time is later and no row waits: it
  uploads its local PNG with no crop, or removes the server's picture. Equal times change nothing. Reason:
  [ADR 0089] § 2; the "desktop wins without a row" case is a change whose row was refused, or a picture from before a
  new pairing.
- (lead) A `profile.update` that the server refuses (`403 devices.upload_not_allowed`, `415`, `422`) is dropped into
  `sync_rejection`, its pending file is deleted, and `avatar_updated_at` is set to `NULL`, so the server's picture wins
  at the same run. Reason: a change that can never be sent must not be retried forever, and the server's state is the
  one the other devices show.
- (lead) **A download from the server is untrusted**: at most 2 MiB, `Content-Type: image/webp` and the WebP magic
  number, sides of at most 1024, decoded with the limits above and re-encoded as the local PNG. Reason: desktop.md § Assets.
- (lead) **The history** (`pictures_history`) reads `GET /api/v1/me/pictures` and downloads the 512 size of each
  picture (at most 5), under the same rules. It returns a 128-pixel PNG preview of each and keeps the 512 ones in
  memory until the next history read, so that a pick can apply locally while offline. It needs the server.
- (lead) **Forget server** deletes the local picture and clears `avatar_path` and `avatar_updated_at`. Reason: the
  picture is the profile of that server's user; a later pairing with another user must not upload it.
- (lead) A picture change emits `profile-changed`.

### SGDB images through the proxy

- (lead) `CloudSgdb::assets` lists `GET /api/v1/sgdb/games/{id}/assets?kind=` (at most 500 assets, answer at most
  1 MiB). Each asset keeps only a PNG, JPEG or WebP MIME type and its own kind, its ID at most `MAX_SGDB_ID`, and gets
  no URL and a score of 0. `download` calls `…/assets/{asset_id}/image`, with the 20 MiB cap and 60 s limit of an SGDB
  download, and checks the `Content-Type` and the magic number. The desktop picks the best asset with
  `sgdb::select`, as it does with the user's key. The best-image route is not used. Reason: one path for both sources,
  and the trait already has these two calls.
- (lead) A game's SGDB images use the proxy when `server-info.sgdb_proxy` is `true`, then the user's key, then none
  ([cloud.md § SteamGridDB proxy]). The automatic choice after a game is added and the game page's SGDB refresh count
  the proxy as a source, as a stored key is. Reason: the fallback order of [ADR 0046].

### Tests

- (lead) The fake server answers the presence, privacy, picture and SGDB asset routes, and counts every call. A test
  of each rule above runs against it, and the local end-to-end test against the real server covers presence for a
  public run, no call for a private one, the tray toggle's round trip and a picture changed on the desktop and read
  through the server's routes.

## Consequences

- One migration (0011) and one pin. The desktop gains `resvg` (no text), and EXIF orientation of the `image` crate.
- The tray, the session start and the picture section work from the stored state while the server cannot be reached.
- A presence call never waits in the outbox and never blocks tracking; a lost call costs at most one heartbeat.
- A picture can be lost to a wrong clock only when two devices change it between two syncs and one clock is off by more
  than the time between the changes.

[ADR 0013]: 0013-sessions-written-at-minimum-length.md
[ADR 0014]: 0014-file-paths-from-native-pickers.md
[ADR 0028]: 0028-save-snapshots-and-restore.md
[ADR 0046]: 0046-sgdb-proxy-search-and-game-lookup-in-m6.md
[ADR 0054]: 0054-three-repositories-and-a-published-server-image.md
[ADR 0067]: 0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
[ADR 0072]: 0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0079]: 0079-s2-security-review-and-implementation-details.md
[ADR 0082]: 0082-c3-wire-types-their-release-and-the-s3-routes.md
[ADR 0089]: 0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
[desktop.md § Assets]: ../architecture/desktop.md#assets-icons-and-hero-images
[cloud.md § SteamGridDB proxy]: ../architecture/cloud.md#steamgriddb-proxy
