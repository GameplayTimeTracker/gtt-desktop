# GTT Cloud

GTT Cloud is a self-hosted server shipped as one Docker image. It contains:

- the `cloud-server` binary (axum)
- the built `cloud-web` SPA, embedded with `rust-embed`

It needs a Postgres database and a writable data volume.

## Status

M5 built the server itself: the HTTP surface, the security headers and limits, accounts, web sessions, roles and
permissions, the audit log, the account and admin pages of the web UI, the image and the example compose file.

M6 built desktop pairing, per-device permissions (stored and shown; M7 enforces them), game identity,
session sync, the search and game lookup of the SGDB proxy, and the games, sessions, stats and devices pages of the web
UI ([ADR 0043] to [ADR 0049]).

M7 built save storage ([ADR 0059] to [ADR 0066]): the blob store on the data volume, resumable uploads, snapshots
with idempotent commits, retention, the trash, blob GC and the background jobs, downloads (a streamed zip, and single
blobs with `Range`), per-user quotas that count the snapshot entries too, the admin storage overview and quotas, admin
access to saves behind a confirmation string, the enforcement of `can_upload` and `can_download`, `save_storage` in
`server-info`, the migration `0003`, and the saves, trash and admin storage pages of the web UI. The server side is
complete. The desktop side (D1) is built too: the desktop uploads snapshots and restores them from the cloud
([ADR 0067] to [ADR 0069], [sync.md § Snapshots](sync.md#snapshots)).

S2 built the social core, the first half of M8 ([ADR 0071] to [ADR 0079]): presence and the "now playing" feed over
Server-Sent Events, with the relay between replicas; privacy settings, the private session and the private-mode
periods; public profiles, the shared stats of a game and the rankings, with the rollup `user_game_daily_totals` behind
them and behind the user's own totals; disabling and deleting users, with the purge into a tombstone; the migration
`0004`; `social` in `server-info`; `cloud-server rebuild-totals`; and the privacy, now playing, profile, rankings and
delete-account pages of the web UI. A security review of the whole milestone closed its gaps ([ADR 0079]): a live
session stays private after its row goes stale, a stream slot lives in the task that writes the stream, users who are
private at the upgrade get a period, and a deletion cannot be cancelled once the purge is due. The desktop side is built in D2, below.

S3 built the second half of M8 ([ADR 0081] to [ADR 0088]): profile pictures (a crop at upload, a history of 5, WebP
files in four sizes on the data volume), the asset and image routes of the SGDB proxy with the image cache and the admin
status, the admin catalog merge with the fold of a user's two user games, the audit log view with its CSV export, the
migration `0005`, `pictures` in `server-info`, `gtt-common` `v0.4.0` (C3), and the picture, avatar, SGDB image, SGDB
status, catalog and audit pages of the web UI. A security review of the whole milestone closed its gaps ([ADR 0088]): a
picture conversion runs in a worker process with a CPU limit, a memory limit and a kill after 10 s; the SVG copies are
counted; a raster is copied less; an SGDB image hit is streamed; a fold ends the admin unlocks of both user games; an
`/api/` answer is `no-store` unless the handler marked it cacheable; each upstream SGDB call costs one unit of the
user's limit; and the CSP allows `blob:` images for the crop step.

D2 built the desktop side of M8 ([ADR 0089] to [ADR 0091]): presence for a public run (a private run sends nothing),
the privacy state with the tray's **Private session** toggle and its offline outbox row, the profile picture with a
crop step and its two-way sync, and SGDB icons and heroes through the proxy. The desktop pins `gtt-common` `v0.4.0` and
stores `social` and `pictures` from `server-info`. The sections below say what each route's desktop client does.

This document still names the milestones M7 and M8, the names from before the split ([ADR 0058]):

| Milestone | Server roadmap | Status | Sections                                                                        |
|-----------|----------------|--------|---------------------------------------------------------------------------------|
| M7        | S1             | Built  | Save storage: uploads, snapshots, versioning, the trash, retention, downloads, quotas, admin access to saves; enforcing the per-device permissions; the saves pages and the admin storage pages of the web UI |
| M8        | S2             | Built ([ADR 0071] to [ADR 0079]) | Presence and public stats, privacy and the private session, rankings, the rollup, disabled and deleted users; the social pages of the web UI |
| M8        | S3             | Built ([ADR 0081] to [ADR 0088]) | Profile pictures, the asset and image routes of the SGDB proxy, the catalog merge, the audit log view ([ADR 0070]); the pictures, SGDB status, catalog and audit pages of the web UI |
| M8        | D2 (desktop)   | Built ([ADR 0089] to [ADR 0091]) | The desktop side of presence, privacy and the private session, profile pictures and the SGDB images; no section of its own: it is described with each |

## HTTP surface

| Prefix          | Purpose                                        | Auth                                  |
|-----------------|------------------------------------------------|---------------------------------------|
| `/api/v1/...`   | JSON API for the web UI and desktop clients    | Web: session cookie. Desktop: bearer access token (M6) |
| `/oauth/...`    | Desktop pairing (M6): `GET /oauth/authorize` serves the SPA's consent page; `POST /oauth/token` exchanges a code or a refresh token | `/oauth/token`: the code or refresh token in the body; never cookies |
| `/healthz`      | `200` when the database answers `SELECT 1` within 2 s, else `503` ([ADR 0040]) | None          |
| `/*`            | SPA assets. Unknown paths return `index.html`. | None                                  |

`GET /oauth/authorize` is the SPA, like any unknown `GET`. `POST /oauth/token` takes JSON, answers in the error shape
with `Cache-Control: no-store`, and has no CSRF check, because it is not under `/api/` and never reads cookies
([ADR 0043]). Any other method on an `/oauth/` path gets `405`. Under `/api/`, a path
that no route matches gets `404 not_found` in the error shape, for every method. Under `/assets/`, a file that does
not exist gets a plain `404`, never `index.html`. Files under `/assets/` have hashed names, so they are cached for a
year (`immutable`); the other files of the web UI are sent with `Cache-Control: no-cache`.

`GET /api/v1/server-info` is public ([ADR 0039]). Its type lives in the `protocol` crate:

| Field                 | Value                                                                                  |
|-----------------------|----------------------------------------------------------------------------------------|
| `version`             | the server version                                                                     |
| `min_desktop_version` | the lowest supported desktop version (`"3.0.0"`)                                       |
| `registration_mode`   | `closed`, `invite` or `open`                                                           |
| `tls`                 | whether this request came in over TLS, as seen behind the trusted proxies              |
| `sgdb_proxy`          | whether the SGDB proxy is enabled: `true` when `GTT_SGDB_API_KEY` is set ([ADR 0046])  |
| `setup_required`      | `true` while no user exists, so the web UI can send a visitor to the setup page        |
| `api_version`         | the version of the sync API: `1` from M6. A client reads a missing field as `0` (an M5 server) |
| `save_storage`        | `true` on a server with save storage (always, from M7). A client reads a missing field as `false` (an M5 or M6 server), keeps session sync and hides cloud backups ([ADR 0059]) |
| `social`              | `true` on a server with presence and the privacy routes (always, from S2). A client reads a missing field as `false` (an S1 or older server), hides the tray's private session and sends no presence ([ADR 0072]) |
| `pictures`            | `true` on a server with the profile picture routes (always, from S3). A client reads a missing field as `false` (an S2 or older server) and skips the picture sync ([ADR 0082]) |

The desktop calls it first, before it pairs. It supports exactly `api_version == 1` ([ADR 0044]). `api_version` stays
`1`: the save routes are an addition, and `save_storage` is how a desktop learns that they exist. `social` does the
same for presence and privacy. `pictures` does the same for the picture routes ([ADR 0082]).

### API routes (M5)

A body is JSON. A request with a method other than `GET` passes the CSRF check first
([§ Web sessions](#web-sessions)).

| Route                                          | Needs                               | Answer                                            |
|------------------------------------------------|-------------------------------------|---------------------------------------------------|
| `GET /api/v1/server-info`                      | nothing                             | The table above                                   |
| `POST /api/v1/setup`                           | a setup token                       | `201`, the admin, and a session cookie            |
| `POST /api/v1/auth/login`                      | email and password                  | `200`, the user, and a session cookie             |
| `POST /api/v1/auth/register`                   | nothing, or an invite token         | `201`, the user, and a session cookie             |
| `POST /api/v1/auth/logout`                     | a session                           | `204`; the session ends and the cookie is cleared |
| `GET /api/v1/me`                               | a session                           | The user object                                   |
| `PATCH /api/v1/me`                             | a session                           | The user with the new display name                |
| `POST /api/v1/me/password`                     | a session                           | `204`; revokes the user's other sessions (from M6, all devices too) |
| `GET /api/v1/me/sessions`                      | a session                           | The user's web sessions that still work           |
| `DELETE /api/v1/me/sessions/{id}`              | a session                           | `204`; another user's session ID is `404`         |
| `GET /api/v1/admin/users`                      | `users.manage`                      | All users, with their roles                       |
| `POST /api/v1/admin/users`                     | `users.manage`                      | `201`, the new user                               |
| `PATCH /api/v1/admin/users/{id}`               | `users.manage`                      | The user, after a change of `display_name` or `is_active` |
| `PUT /api/v1/admin/users/{id}/roles`           | `users.manage`                      | The user, with the new set of roles               |
| `POST /api/v1/admin/users/{id}/password-reset` | `users.manage`                      | `204`; sets a temporary password                  |
| `GET /api/v1/admin/roles`                      | `users.manage`                      | The roles                                         |
| `GET /api/v1/admin/invites`                    | `users.manage`                      | The invites, without tokens                       |
| `POST /api/v1/admin/invites`                   | `users.manage`                      | `201`, the invite, with its token and `/invite?token=…` path once |
| `DELETE /api/v1/admin/invites/{id}`            | `users.manage`                      | `204`; only an unused invite                      |
| `GET /api/v1/admin/settings/registration`      | `server.settings`                   | The registration mode                             |
| `PUT /api/v1/admin/settings/registration`      | `server.settings`                   | The registration mode, changed                    |

A session is the cookie of [§ Web sessions](#web-sessions). While `must_change_password` is set, only `GET /api/v1/me`,
`POST /api/v1/me/password` and `POST /api/v1/auth/logout` work ([§ Users](#users)). The login response and
`GET /api/v1/me` return `{ id, email, username, display_name, roles, permissions, must_change_password, created_at }`.
From M6, `GET /api/v1/me` also accepts a bearer token; every other M5 route stays cookie-only ([ADR 0043]).

### API routes (M6)

"A session" is the cookie; "a device" is a bearer access token ([§ Desktop pairing](#desktop-pairing-oauth-20-authorization-code-with-pkce));
"either" accepts both. A bearer request without a cookie skips the CSRF check, but only on the routes that accept a
bearer token ("a device" or "either"); everywhere else the check applies ([ADR 0043]). A user with `must_change_password`
gets `403 auth.password_change_required` on every route below except `/oauth/token`, which reads no session.

| Route                                                 | Needs             | Answer                                                         |
|-------------------------------------------------------|-------------------|----------------------------------------------------------------|
| `POST /oauth/token`                                   | a code and verifier, or a refresh token | `200` and the token response ([ADR 0043]); not under `/api/`, no CSRF check |
| `POST /api/v1/oauth/authorize`                        | a session         | `200 { redirect_to }`, the loopback address with the code or `error=access_denied` |
| `GET /api/v1/devices`                                 | a session         | The user's devices, revoked ones too                           |
| `PATCH /api/v1/devices/{id}`                          | a session         | The device after a change of `name`, `can_upload` or `can_download`; a revoked device is `409 devices.revoked` |
| `DELETE /api/v1/devices/{id}`                         | a session         | `204`; revokes the device and its session                      |
| `GET /api/v1/devices/me`                              | a device          | The calling device, with its permissions                      |
| `DELETE /api/v1/devices/me`                           | a device          | `204`; the desktop's Disconnect                                |
| `POST /api/v1/devices/me/games:resolve`               | a device          | One `mapped`, `needs_decision` or `rejected` per game, at most 200; body up to 256 KiB ([ADR 0045]) |
| `POST /api/v1/devices/me/games/{local_game_id}:map`   | a device          | The mapping, created or replaced. Errors are request errors: `404` for another user's or a deleted user game or a bad ID, `422` for `games.sgdb_unknown`, `games.offset_out_of_range` or a bad name |
| `GET /api/v1/user-games`                              | either            | The user's user games that are not deleted                     |
| `GET /api/v1/user-games/{id}`                         | a session         | The user game, with its totals ([ADR 0048])                    |
| `POST /api/v1/sessions:batch`                         | a device          | One `stored`, `duplicate`, `rejected` or `not_mapped` per session, at most 500; body up to 256 KiB ([ADR 0047]) |
| `POST /api/v1/sessions:delete`                        | a device          | `{ deleted }`; only this device's sessions, at most 500 IDs    |
| `GET /api/v1/sessions?user_game_id=&before=&limit=`   | a session         | Sessions, newest first, `limit` 1 to 200 (default 50); `next_before` is an opaque cursor, absent on the last page |
| `GET /api/v1/stats/daily?from=&to=&tz=&unit=&week_start=` | a session     | `DailyStats`: the range in buckets of a `day`, `week` or `month`, split per game ([ADR 0098]) |
| `GET /api/v1/stats/games?tz=`                         | a session         | Totals per game. `tz` is checked but changes nothing: all-time totals have no day boundary |
| `GET /api/v1/sgdb/search?term=`                       | either            | A list of `SgdbGame`; `404 sgdb.disabled` without a server key ([ADR 0046]) |
| `GET /api/v1/sgdb/games/{sgdb_id}`                    | either            | One `SgdbGame`; an ID that is not valid or that SGDB does not know is `404 not_found` |

There are two route groups in the code. The routes where no method takes a bearer token get the full CSRF check
(`Origin` and `X-GTT-CSRF`). The routes where every method takes a bearer token (`devices/me`, `games:resolve`,
`:map`, `user-games`, `sessions:batch`, `sessions:delete`, the SGDB routes) skip it for a request with a bearer header
and no cookie. `GET /api/v1/me` takes either, but it is in the first group: `PATCH` takes only the cookie. A route
with a cookie-only method never skips the check, so a made-up bearer header changes nothing on login, register or
setup. Every body is up to 64 KiB, except the two batch routes. Another user's ID is `404` on every route. Times are
RFC 3339 UTC strings with milliseconds.

In `GET /api/v1/stats/daily` ([ADR 0098]), every parameter is required, and any other parameter is refused.

- **The query:** `from` and `to` are local days (`YYYY-MM-DD`), both included, in the IANA zone `tz`. `unit` is `day`,
  `week` or `month`. `week_start` is `monday`, `sunday` or `saturday`; it only matters for `week`.
- **Errors:** each one is `422 validation.failed`, with the field in `details`:

  | Field        | Code                           | When                                                               |
  |--------------|--------------------------------|--------------------------------------------------------------------|
  | `from`       | `validation.out_of_range`      | `from` is after `to`                                               |
  | `to`         | `validation.out_of_range`      | The range has more than 7 320 days                                 |
  | `unit`       | `validation.out_of_range`      | The unit cuts the range into more than 400 buckets                 |
  | `from`, `to` | `validation.invalid_body`      | Not a date in the form `YYYY-MM-DD`                                |
  | `tz`         | `validation.time_zone_unknown` | The zone is not in the server's time zone database                 |
  | `query`      | `validation.invalid_body`      | A parameter is missing or unknown, or `unit` or `week_start` has another value |

- **The answer:** `games` holds the 10 games with the most time in the range, the longest first, each with its seconds
  in the whole range. `other_games` is the number of the other games with time in the range. `buckets` covers the range
  in order, also where nothing was played; the first and the last bucket can be shorter than the unit. Each bucket has
  its first and last day (`from`, `to`), `values` (the seconds of each game in `games`, in the same order) and `other`
  (the seconds of all other games together). Overlapping sessions of one game count once. Imported offsets and deleted
  user games never count.
- **Rounding:** the server adds up milliseconds and rounds each number down to whole seconds once. The `values` of a
  game can therefore add up to a little less than its seconds in `games`.
- **Load:** the time of a request grows with the user's sessions in the range. Each user has 2 slots, and each replica
  has 4, but never more than half of its connection pool ([ADR 0102]). A request that finds no slot within
  5 s gets `429 rate_limited` with `Retry-After: 1`. A statement that runs for 15 s is stopped, and the answer is
  `408 request.timeout`.

The wire types are in `protocol::stats`, released as `gtt-common` `v0.5.0` (C4).

### API routes (M7)

These routes are built ([ADR 0060], [ADR 0066]). The terms are those of [API routes (M6)](#api-routes-m6). For a
device, "upload" means that the route also needs `can_upload`, and "download" that it needs `can_download`. A device
without it gets `403` with `devices.upload_not_allowed` or `devices.download_not_allowed`. A session needs no device
permission. Another user's ID, a deleted user game and a malformed ID are `404 not_found` everywhere. A user with
`must_change_password` gets `403 auth.password_change_required`.

| Route                                                  | Needs                    | Group   | Body    | Answer |
|--------------------------------------------------------|--------------------------|---------|---------|--------|
| `POST /api/v1/uploads`                                 | a device, upload         | bearer  | 64 KiB  | Body `{ sha256, size }`. `200 { status: "exists", blob_id }`, or `201 { status: "created", upload_id, offset, chunk_size, expires_at }`. A repeated create of an open upload answers `201` again with its current `offset` |
| `PATCH /api/v1/uploads/{id}`                           | a device, upload         | bearer  | 4 MiB   | `204` with `Upload-Offset` (the new offset). The chunk that reaches the declared size completes the upload |
| `HEAD /api/v1/uploads/{id}`                            | a device, upload         | bearer  | none    | `200` with `Upload-Offset`, `Upload-Length` and `Cache-Control: no-store`. A `failed` or `expired` upload is `409`, without a body |
| `POST /api/v1/uploads/{id}/complete`                   | a device, upload         | bearer  | 64 KiB  | `200 { blob_id }`; idempotent. The body is ignored. An upload that has not reached its size is `409 uploads.offset_mismatch` |
| `POST /api/v1/blobs:check`                             | a device, upload         | bearer  | 256 KiB | Body `{ hashes }`, at most 1 000 (more is `422`, `hashes: validation.out_of_range`). `200 { missing }`: each hash that the user has no blob for, once, in request order |
| `POST /api/v1/user-games/{id}/snapshots`               | a device, upload         | bearer  | 16 MiB  | `201` and the `Snapshot`, or `200` and the stored one for a retry |
| `GET /api/v1/user-games/{id}/snapshots?before=&limit=` | either, download         | bearer  | none    | `{ snapshots, next_before }`: the live snapshots, newest first by the client's time; `limit` 1 to 200 (default 50); `next_before` is an opaque cursor, `null` on the last page |
| `GET /api/v1/snapshots/{id}`                           | either, download         | session | none    | `{ snapshot, files }`: each file has `path`, `sha256`, `size`, `mtime` and `blob_id`, ordered by path (byte order). A snapshot in the trash is `404` |
| `DELETE /api/v1/snapshots/{id}`                        | a session                | session | 64 KiB  | `204`; moves it to the trash. A snapshot in the trash already: `204`, and its `deleted_at` stays |
| `POST /api/v1/snapshots/{id}:undelete`                 | a session                | session | 64 KiB  | `200` and the `Snapshot`, now with `kept`; a live one is `409 snapshots.not_in_trash` |
| `POST /api/v1/snapshots/{id}:purge`                    | a session                | session | 64 KiB  | `204`; deletes a snapshot in the trash for good; a live one is `409 snapshots.not_in_trash` |
| `GET /api/v1/snapshots/trash?before=&limit=`           | a session                | session | none    | `{ snapshots, next_before }`, the latest deletion first, paged like the snapshot list. Each item is `{ snapshot, game_display_name, purge_at }`; `purge_at` is `deleted_at` plus `GTT_TRASH_RETENTION_DAYS`. `next_before` is absent on the last page |
| `GET /api/v1/snapshots/{id}/archive`                   | either, download         | bearer  | none    | The zip ([§ Downloads](#downloads)). A snapshot in the trash is `404` |
| `GET /api/v1/blobs/{id}`                               | either, download         | bearer  | none    | One file of the user's, whole or one `Range` ([§ Downloads](#downloads)) |
| `GET /api/v1/user-games/{id}/retention`                | a session                | session | none    | `{ auto, manual }`; each is `{ keep_last, keep_days, rule }` |
| `PUT /api/v1/user-games/{id}/retention`                | a session                | session | 64 KiB  | Body `{ auto, manual, dry_run? }`. `{ retention, trashed }`: the saved policies and the number of snapshots that retention moved to the trash. With `dry_run` nothing is saved and `trashed` is the number it would move. A value out of range is `422`, with the field path (`auto.keep_last`, …) and `validation.out_of_range` |
| `GET /api/v1/me/storage`                               | either                   | bearer  | none    | `{ used_bytes, reserved_bytes, quota_bytes }`; `quota_bytes` is `null` for unlimited. A device needs no permission flag |
| `GET /api/v1/admin/storage`                            | `storage.view`           | session | none    | `{ users, total_used_bytes, total_reserved_bytes, volume_free_bytes, volume_total_bytes }`. `users` is largest use first, then by username; each row has `user_id`, `username`, `display_name`, `is_active`, `quota_bytes`, `used_bytes`, `reserved_bytes`, `snapshot_count` and `trashed_snapshot_count` |
| `PUT /api/v1/admin/users/{id}/quota`                   | `users.manage`           | session | 64 KiB  | Body `{ quota_bytes }`; the field is required: 0 to 2^53 - 1, or `null` for unlimited. Answers the user's storage row (as in `users` above). Another value is `422`, `quota_bytes: validation.out_of_range`; an unknown user is `404` |
| `GET /api/v1/admin/users/{id}/user-games`              | `files.read_any`         | session | none    | `{ user_id, username, user_games }`; each game has `id`, `display_name`, `snapshot_count`, `trashed_snapshot_count`, `total_bytes`, `latest_snapshot_at` and `unlock_expires_at` (the calling admin's live unlock, else `null`). No unlock needed |
| `POST /api/v1/admin/user-games/{id}/unlock`            | `files.read_any`         | session | 64 KiB  | Body `{ confirmation }`. `201 { expires_at }` for the right string; `422 admin.confirmation_mismatch` for another. At most 10 attempts a minute per admin, `429 rate_limited` after that |
| `GET /api/v1/admin/user-games/{id}/snapshots?before=&limit=` | `files.read_any`, unlock | session | none | The game's snapshots, the trash included (each has `deleted_at`), newest first, paged like the user's list |
| `GET /api/v1/admin/snapshots/{id}`                     | `files.read_any`, unlock | session | none    | The manifest, also of a snapshot in the trash |
| `GET /api/v1/admin/snapshots/{id}/archive`             | `files.read_any`, unlock | session | none    | The zip, also of a snapshot in the trash, after the audit row `save.download` is committed |

The route groups follow the rule of [ADR 0051]: a route goes to the bearer group (no CSRF check for a bearer request
without a cookie) only when every method on its path takes a bearer token. These routes join the groups as follows:

- The `uploads` routes, `blobs:check`, `blobs/{id}`, the snapshot commit and list, the archive and `me/storage` are
  in the bearer group.
- `GET /api/v1/snapshots/{id}` takes either, but its path also has the cookie-only `DELETE` and `POST`, so it is in the
  session group. A `GET` is never CSRF-checked, so a bearer `GET` there works anyway.
- `:undelete` and `:purge` use the `{target}` form of `:map`: the handler takes the suffix off, and any other suffix is
  `404`. `trash` is a static segment and wins over `{target}`.
- The retention routes, the trash list and every admin route take only the cookie and keep the full check. The admin
  archive is a `GET`, so it has no CSRF check; the audit row of a download that an admin did not mean to start could be
  forged only by a cross-site navigation during a live unlock, to a snapshot ID that the attacker knows ([ADR 0066]).
- Uploads, `blobs:check` and the commit take only a device. The web UI uploads nothing in S1.

Limits that one user can reach, all counted per replica in memory ([ADR 0053]). A request that finds no slot waits
5 s for the upload, commit and stats slots, and none for the download slots:

| Slots                       | Per replica | Per user | When none is free |
|-----------------------------|-------------|----------|-------------------|
| Upload chunks (`PATCH`)     | 32          | 4        | `503 uploads.busy`, `Retry-After: 1` |
| Snapshot commits            | 8           | 2        | `503 snapshots.busy`, `Retry-After: 1` |
| Stats over a range          | 4, at most half of the connection pool | 2 | `429 rate_limited`, `Retry-After: 1` |
| Archive downloads           | no limit    | 2        | `429 rate_limited`, `Retry-After: 5` |
| Blob downloads              | no limit    | 8        | `429 rate_limited`, `Retry-After: 5` |
| Admin unlock attempts       | no limit    | 10 a minute per admin | `429 rate_limited` |

A slot is taken before the body is read, so a refused request costs nothing. The commit slots bound the number of
parsed manifests in memory (a body is up to 16 MiB). The download slots live in the task that writes the response body
(the producer), not in the body, and are free when
it ends, fails, or stops after the 30 s stall limit ([ADR 0079]). An admin's archive downloads count for the admin.
Besides, the general rate limiter covers
every route ([§ Security headers and request limits](#security-headers-and-request-limits)).

Body limits are in [§ Security headers and request limits](#security-headers-and-request-limits).

### API routes (M8, S2)

These routes are built ([ADR 0072], [ADR 0079]). The terms are those of [API routes (M6)](#api-routes-m6). "Public"
means the permission `stats.view_public`, which the `user` and `admin` roles hold. Every body is up to 64 KiB. A user
with `must_change_password` gets `403 auth.password_change_required` on all of them.

| Route                                           | Needs                | Group   | Answer |
|-------------------------------------------------|----------------------|---------|--------|
| `GET /api/v1/me/privacy`                        | either               | bearer  | `PrivacySettings { default_visibility, private_session, effective_visibility }` |
| `PATCH /api/v1/me/privacy`                      | either               | bearer  | Body `PrivacyUpdate { default_visibility?, private_session? }`; the `PrivacySettings` after the change. A missing field stays as it is |
| `PUT /api/v1/presence/{local_game_id}`          | a device             | bearer  | Body `{ started_at, visibility }`. The start and every heartbeat. `200 PresenceAck { visibility }`, the stored, effective value |
| `DELETE /api/v1/presence/{local_game_id}`       | a device             | bearer  | `204`, also when nothing is live or the game is not mapped |
| `GET /api/v1/presence`                          | a session, public    | session | `PresenceFeed { entries }`: the public live sessions, newest start first |
| `GET /api/v1/presence/stream`                   | a session, public    | session | `text/event-stream` ([§ Presence and public stats](#presence-and-public-stats)) |
| `GET /api/v1/users/{id}`                        | a session, public    | session | `PublicProfile` |
| `GET /api/v1/games/{game_id}/stats`             | a session, public    | session | `GameStats`: anonymous totals of a verified catalog game |
| `GET /api/v1/rankings?window=&game_id=&by=`     | a session, public    | session | `Ranking` |
| `POST /api/v1/me/delete`                        | a session            | session | Body `{ current_password }`. `204`, and the cookie is cleared |
| `DELETE /api/v1/admin/users/{id}`               | `users.manage`       | session | The `AdminUser`, with `deletion_requested_at` and `purge_after` |
| `POST /api/v1/admin/users/{id}/cancel-deletion` | `users.manage`       | session | The `AdminUser`, enabled again |

- The privacy routes are in the bearer group, because the desktop reads the settings on every sync and writes the
  private session from the tray. A stolen device token can make the user more or less private. It can already send
  sessions and presence, and it cannot read anything that the user hides. A cookie `PATCH` still gets the full CSRF
  check. A user who vanished during the call (a purge) gets `401` on both methods.
- The feed, the stream, profiles, shared stats and rankings take only the cookie. The desktop has no social view, and a stolen device token should not read other users' data.
- `/api/v1/presence/stream` is a static segment, so it wins over the device's `{local_game_id}` path.
- The presence `PUT` resolves `local_game_id` through `device_game_mappings`, like `:map`. A `local_game_id` that is not
  a UUID is `404 not_found` on both methods. A `DELETE` needs no body. A device that is revoked while its `PUT` runs
  gets `401`.
- `PrivateSession` in an answer is `{ "mode": "off" }`, `{ "mode": "on" }` or `{ "mode": "until", "until": t }`. A
  request sets `{ "mode": "off" }`, `{ "mode": "on" }` or `{ "mode": "for", "hours": n }`, with `n` from 1 to 168. Every
  mode of the request refuses unknown fields ([ADR 0079]). Optional fields of an answer are sent as `null`, not left
  out (`Ranking.game`, `from_day`, `to_day` and `me`).
- The self-delete (`POST /api/v1/me/delete`) is a cookie route. A bearer call gets `403 csrf.rejected`, because the
  route is in the session group. An empty password is `422 current_password: validation.required`, and a user with
  `must_change_password` changes the password first.
- The wire types are in `protocol` (`privacy`, `presence` and `public`), released as `gtt-common` `v0.3.0`; `v0.3.1`
  holds the fixes of the security review ([ADR 0079]). The account deletion types are local to the
  server. The `AdminUser` has the two new fields `deletion_requested_at` and `purge_after`.
- Limits and error codes are in [§ Presence and public stats](#presence-and-public-stats) and [§ Errors](#errors).

### API routes (M8, S3)

These routes are built in S3 ([ADR 0082], [ADR 0088]). The terms are those of [API routes (M6)](#api-routes-m6).
A user with `must_change_password` gets `403 auth.password_change_required` on all of them.

| Route | Needs | Group | Answer |
|-------|-------|-------|--------|
| `GET /api/v1/me/pictures` | either | bearer | `ProfilePictures`: the current picture's ID and `updated_at`, and the history, newest first |
| `POST /api/v1/me/pictures?x=&y=&size=` | either; a device needs `can_upload` | bearer | The image as the raw body (up to 10 MiB), with its `Content-Type`. `201 ProfilePictures`; the new picture is current |
| `PUT /api/v1/me/pictures/current` | either; a device needs `can_upload` | bearer | Body `PictureSelect { picture_id }`: a picture of the history becomes current. `ProfilePictures` |
| `DELETE /api/v1/me/pictures/current` | either; a device needs `can_upload` | bearer | The removal: no current picture. `ProfilePictures` |
| `DELETE /api/v1/me/pictures/{id}` | either; a device needs `can_upload` | bearer | Deletes a picture of the history; the current one is removed too. `ProfilePictures` |
| `GET /api/v1/pictures/{picture_id}/{size}` | either; a bearer token reads only its own user's pictures | bearer | `image/webp` |
| `GET /api/v1/sgdb/games/{sgdb_id}/assets?kind=icon\|hero` | either | bearer | `SgdbAssets` |
| `GET /api/v1/sgdb/games/{sgdb_id}/assets/{asset_id}/image` | either | bearer | The image as fetched |
| `GET /api/v1/sgdb/games/{sgdb_id}/image?kind=icon\|hero` | either | bearer | The best image of the kind, as fetched |
| `GET /api/v1/admin/sgdb` | `server.settings` | session | `SgdbStatus` (local to the server) |
| `GET /api/v1/admin/games?q=&merged=&unverified=&after=&limit=` | `catalog.merge` | session | `CatalogPage` |
| `GET /api/v1/admin/games/{id}/merge-preview?into=` | `catalog.merge` | session | `CatalogMergePreview` |
| `POST /api/v1/admin/games/{id}/merge` | `catalog.merge` | session | Body `CatalogMergeRequest { into_game_id }`. `CatalogMergeResult` |
| `GET /api/v1/admin/audit?user=&from=&to=&action=&target_type=&before=&limit=` | `audit.read` | session | `AuditPage` |
| `GET /api/v1/admin/audit/export?user=&from=&to=&action=&target_type=` | `audit.read` | session | `text/csv`, as an attachment |

- The upload is one request with the raw image as its body: not resumable, not multipart. The crop is the query `x`,
  `y`, `size` (all three or none).
- A picture URL names the picture, not the user. The bytes
  behind a picture ID never change, so a browser can cache the answer. `PublicUser` gets `avatar` (the ID of the
  current picture, or `null`) and `PublicGame` gets `sgdb_id`, so a list needs no request per row to learn whether a
  picture exists.
- The picture routes are in the bearer group, because the desktop syncs the picture both ways. A device needs
  `can_upload` to change the picture. Reading needs nothing.
- The best-image route picks with `sgdb::select::best_icon` or `best_hero` over the listed assets, and takes no URL.
  `grid` is not a kind. An ICO icon is left out of every list. A missing `kind` is `422 validation.required`.
- The admin SGDB status, the catalog merge and the audit view take only the cookie, like every admin route.
- Body limits: the picture upload 10 MiB (an SVG over 1 MiB is refused after the read with `pictures.invalid`); the
  other new routes keep 64 KiB.
- Limits: picture writes (upload, pick, removal and delete) 30 an hour per user, burst 10, per replica. Every write
  counts, whatever its outcome. Conversions run at most 2 at once per replica. Each upstream SGDB call (a list or a
  download) costs one unit of the user's SGDB limit; a cache hit costs nothing. The audit export holds at most 100 000
  rows, and one export runs at once per admin per replica.
- The wire types are in `protocol` (`pictures`, `sgdb`, `catalog` and `audit`), released as `gtt-common` `v0.4.0`
  (C3, [ADR 0082]). The server pins a later tag. `SgdbStatus`, `SgdbCacheRows` and the like are local to the server.
- The error codes are in [§ Errors](#errors). A crop with only some of `x`, `y` and `size`, or a `size` of 0, is `422`
  with `crop: validation.invalid_body`. A crop that reaches past the image is moved and shrunk into it, not refused.
  An unknown or malformed picture, asset, catalog game or size is `404 not_found`. An audit filter that does not parse
  is `422` with the field's name, or `query` for an unknown key.
- A picture upload checks, in this order: the credential, the rate limit, the crop query, the `Content-Type`, the body,
  the magic number and the sides, a conversion slot, the conversion, the files, the transaction.

### Errors

An error has the shape `{ code, message, details? }`. The UI branches on `code` and never on `message`. A cause that is
a bug or a failed database call is logged and not sent: the client gets `internal` with the text "internal server
error".

| Code                            | Status | When                                                                          |
|---------------------------------|--------|-------------------------------------------------------------------------------|
| `not_found`                     | 404    | No route or resource matches, or an ID that is not yours                      |
| `auth.unauthenticated`          | 401    | No valid session or bearer token                                              |
| `auth.token_expired`            | 401    | The bearer access token has expired; the desktop refreshes and retries        |
| `auth.invalid_credentials`      | 401    | Wrong email or password, an unknown email or a disabled account               |
| `auth.password_change_required` | 403    | The user must change the password first                                       |
| `auth.forbidden`                | 403    | Logged in, but without the permission                                         |
| `auth.busy`                     | 429    | Every password hashing slot is in use; `Retry-After: 1`                       |
| `rate_limited`                  | 429    | A rate limit, a user's third archive download or ninth blob download, a user's fifth SSE stream on a replica, a device's presence writes over 30 at once and then one every 2 s, an admin's unlock attempts over 10 a minute, a picture write over the limit, a second audit export at once, a stats request that finds no slot (4, and 2 for one user) within 5 s, or an SGDB call that the user's limit refuses half way through a request; `Retry-After` in seconds |
| `csrf.rejected`                 | 403    | The CSRF check failed                                                         |
| `request.too_large`             | 413    | The body is over the limit                                                    |
| `request.timeout`               | 408    | The body stalled for 10 s, the request took over 30 s, or the statement of the stats over a range took over 15 s |
| `validation.failed`             | 422    | A field is not valid; `details` maps each field to a code                     |
| `setup.invalid_token`           | 403    | The setup token is unknown or expired (a used token is gone)                  |
| `setup.already_done`            | 409    | A user exists already                                                         |
| `invite.invalid`                | 403    | The invite is unknown, used, expired or its creator may not invite            |
| `registration.closed`           | 403    | Registration is `closed`                                                      |
| `users.email_taken`             | 409    | The email is in use                                                           |
| `users.username_taken`          | 409    | The username is in use                                                        |
| `users.last_admin`              | 409    | The change would leave the server without an active admin                     |
| `users.cannot_disable_self`     | 409    | An admin tried to disable, or delete from the admin pages, their own account  |
| `users.deletion_pending`        | 409    | An enable of a user whose deletion is pending; cancel the deletion instead    |
| `users.deletion_not_pending`    | 409    | `cancel-deletion` of a user without a pending deletion                        |
| `users.purge_due`               | 409    | `cancel-deletion` of a user whose deletion is older than `GTT_TRASH_RETENTION_DAYS`: the purge may have deleted the files already ([ADR 0079]) |
| `oauth.invalid_grant`           | 400, 401 | `/oauth/token`: a code that is unknown, used, expired or fails PKCE (400); a refresh token that does not work (401) |
| `oauth.invalid_client`          | 401    | `/oauth/token`: a `client_id` other than `gtt-desktop`                        |
| `oauth.unsupported_grant_type`  | 400    | `/oauth/token`: a `grant_type` other than `authorization_code` or `refresh_token` |
| `devices.revoked`               | 409    | A change to a revoked device                                                  |
| `devices.upload_not_allowed`    | 403    | A device without `can_upload` on an upload, `blobs:check` or commit route     |
| `devices.download_not_allowed`  | 403    | A device without `can_download` on a snapshot list, manifest, archive or blob route |
| `games.not_mapped`              | 409    | The presence `PUT` of a game that the device has no mapping for, or whose user game is deleted. A session of an unmapped game is still the batch item `not_mapped`. The desktop treats this code as "the mapping is gone" and resolves the game again |
| `games.sgdb_unknown`            | 422    | `:map`: SGDB does not know the ID, or it is out of range. A batch item code in `games:resolve` |
| `games.offset_out_of_range`     | 422    | `:map`: an imported offset outside 0 to 360 000 000 s. A batch item code in `games:resolve` |
| `presence.too_many`             | 409    | A new live session of a user who has 16 already                               |
| `presence.busy`                 | 503    | This replica holds 256 SSE streams; `Retry-After: 30`                         |
| `pictures.unsupported_type`     | 415    | A `Content-Type` that is not `image/jpeg`, `image/png`, `image/webp` or `image/svg+xml`, or bytes that are not the declared format (an AVIF or GIF, say) |
| `pictures.invalid`              | 422    | The image does not decode, a side is over 8192 pixels or is 0, the SVG breaks a limit or declares a DOCTYPE, or the worker process was killed, failed or took over 10 s |
| `pictures.busy`                 | 503    | No conversion slot within 10 s; `Retry-After: 5`                              |
| `catalog.same_game`             | 409    | A merge of a game into itself                                                 |
| `catalog.already_merged`        | 409    | The game or the target was merged already                                     |
| `sgdb.disabled`                 | 404    | The SGDB proxy is off (no `GTT_SGDB_API_KEY`)                                 |
| `sgdb.busy`                     | 503    | The global upstream limit would make the request wait over 5 s; `Retry-After` |
| `sgdb.upstream_failed`          | 502    | SGDB did not answer, or answered with an error                                |
| `uploads.offset_mismatch`       | 409    | `Upload-Offset` is not the current offset, or `/complete` of an upload that has not reached its size. `details: { offset }`, and the `Upload-Offset` header |
| `uploads.size_exceeded`         | 413    | The chunk would go past the declared size                                     |
| `uploads.hash_mismatch`         | 422    | The bytes do not hash to the declared SHA-256, or the temp file of a complete upload does not have the declared length. The upload is `failed`. Also a create of size 0 with a hash other than that of no bytes |
| `uploads.not_open`              | 409    | The upload is `failed` or `expired`, or a `PATCH` of a `completed` one; `details: { status }` |
| `uploads.too_many_open`         | 409    | The user has 8 open uploads                                                   |
| `uploads.blob_too_large`        | 422    | The declared size is over `GTT_MAX_BLOB_BYTES`                                |
| `uploads.busy`                  | 503    | No chunk slot of this replica (32, and 4 for one user) within 5 s; `Retry-After: 1` |
| `uploads.content_type`          | 415    | A `PATCH` without `Content-Type: application/offset+octet-stream`             |
| `uploads.tus_version`           | 412    | A `Tus-Resumable` header other than `1.0.0`                                   |
| `storage.quota_exceeded`        | 403    | An upload create or completion, or a snapshot commit, would go over the user's quota. `details: { quota_bytes, used_bytes, reserved_bytes }` |
| `storage.disk_full`             | 503    | The free space of the data volume, less the bytes still to come of every open upload and this one, is below `GTT_MIN_FREE_BYTES`; `Retry-After: 600` |
| `snapshots.missing_blobs`       | 422    | The commit names hashes that the user has no blob for; `details: { missing }`, every missing hash once |
| `snapshots.invalid_manifest`    | 422    | `details: { reason, index? }`; `reason` is `too_many_files`, `path_invalid`, `path_conflict` (two paths are equal, or equal after Unicode and case folding, or one is a folder of the other), `size_mismatch` (a size other than the blob's), `created_at_in_future` or `created_at_too_old`. `index` is the first bad file; it is absent for `too_many_files` and the `created_at` reasons |
| `snapshots.not_in_trash`        | 409    | `:undelete` or `:purge` of a live snapshot                                    |
| `snapshots.busy`                | 503    | No commit slot of this replica (8, and 2 for one user) within 5 s; `Retry-After: 1` |
| `admin.unlock_required`         | 403    | An admin save route without a live unlock of that user game                   |
| `admin.confirmation_mismatch`   | 422    | The confirmation string is not `<username>/<game display name>`               |
| `request.range_not_satisfiable` | 416    | A `Range` that does not fit the file; `Content-Range: bytes */<size>`         |
| `internal`                      | 500    | A bug or a failed database call                                               |

The codes in `details` are `validation.required`, `validation.email_invalid`, `validation.username_too_short`,
`validation.username_too_long`, `validation.username_invalid`, `validation.display_name_too_long`,
`validation.display_name_invalid`, `validation.password_too_short`, `validation.password_too_long`,
`validation.current_password_wrong`, `validation.password_unchanged`, `validation.invalid_body` (the body is not JSON
of the expected shape), `validation.role_unknown`, `validation.out_of_range` (an invite lifetime) and, from M6,
`validation.time_zone_unknown` (a `tz` that is not an IANA zone). M7 adds `validation.sha256_invalid` (a hash that is not
64 lower-case hex digits; the field is `sha256`, `hashes` or `files`). Out-of-range sizes, limits and retention values
use `validation.out_of_range` (`quota_bytes`, `limit`, `hashes`, `auto.keep_last`, …). A missing `Upload-Offset` header is
`upload_offset: validation.required`, and one that is not a decimal number is `upload_offset: validation.invalid_body`;
a `before` cursor or a query that does not parse is `validation.invalid_body` on `before` or `query`.
S2 adds: a `started_at` of a presence more than 5 minutes in the future or more than 7 days old (the bounds are
included) is `started_at: validation.out_of_range`, and `hours` outside 1 to 168 is
`private_session.hours: validation.out_of_range`. A `window` or `by` that is not one of its values, a missing `window`,
a `game_id` that is not a UUID (an empty `game_id=` too) or an unknown query parameter is `validation.invalid_body` on
`query`. An empty `current_password` of the self-delete is `validation.required`. The web UI gets
all of them as generated types
([frontend.md](frontend.md#tokens-requests-and-types)).

Batch answers carry codes per item, not as the request's error: `games.sgdb_unknown` and `games.offset_out_of_range`
in `games:resolve` (`:map` answers them as `422` request errors, see the table), and `sessions.invalid_range`, `sessions.in_future`, `sessions.too_old`, `sessions.too_long` and `validation.invalid_body`
in `sessions:batch`. A session whose game has no mapping answers `not_mapped` ([sync.md § Sessions](sync.md#sessions)).

### Configuration

The server reads its settings from environment variables. Invalid settings stop the server with a clear error, never
a panic, and the error never contains a secret. An empty value counts as unset. In M5 two secrets also have a `_FILE`
form, which names a file that holds the value: `GTT_DATABASE_URL` and `GTT_BOOTSTRAP_ADMIN_PASSWORD`. A secret given
both plainly and as `_FILE` is a startup error. A `_FILE` value loses one trailing newline (`\n` or `\r\n`), and an
empty file is an error. M6 adds a third: `GTT_SGDB_API_KEY`.

| Variable                                  | Default               | Meaning                                                        |
|-------------------------------------------|-----------------------|----------------------------------------------------------------|
| `GTT_BIND`                                | `0.0.0.0:8080`        | Address and port to listen on                                  |
| `GTT_DATABASE_URL` or `_FILE`             | required              | Postgres connection URL                                        |
| `GTT_PUBLIC_URL`                          | unset                 | Public address: CSRF origin ([ADR 0038]), the setup link. Required to reach the server by a host name ([ADR 0042]) |
| `GTT_TRUSTED_PROXIES`                     | empty                 | Proxy IPs or CIDRs, comma-separated ([ADR 0039])               |
| `GTT_DB_MAX_CONNECTIONS`                  | `10`                  | Size of the connection pool ([ADR 0036])                       |
| `GTT_MAX_CONNECTIONS`                     | `1024`                | HTTP connections open at once ([ADR 0042])                     |
| `GTT_HASH_CONCURRENCY`                    | available parallelism | Argon2id hashes that may run at once ([ADR 0037])              |
| `GTT_BOOTSTRAP_ADMIN_EMAIL`               | unset                 | Env bootstrap of the first admin ([ADR 0037])                  |
| `GTT_BOOTSTRAP_ADMIN_USERNAME`            | `admin`               | Username of the env bootstrap admin                            |
| `GTT_BOOTSTRAP_ADMIN_PASSWORD` or `_FILE` | unset                 | Password of the env bootstrap admin                            |
| `GTT_DATA_DIR`                            | required to serve     | The data volume: an absolute path to a folder that exists. The image sets `/data`. The server creates `blobs/`, `tmp/uploads/`, `avatars/`, `tmp/avatars/`, `sgdb-images/` and `tmp/sgdb/` in it and stops at start when it cannot write there ([§ Blob storage](#blob-storage), [ADR 0061], [ADR 0083], [ADR 0084]). `healthcheck` and `reset-password` do not need it |
| `GTT_SGDB_API_KEY` or `_FILE`             | unset                 | Turns on the SGDB proxy ([ADR 0046]). 1 to 128 ASCII letters and digits |
| `GTT_DEFAULT_QUOTA_BYTES`                 | 10 GiB                | The storage quota of a new user, however the user is created. 0 to 2^53 - 1 bytes; 0 means no storage, not unlimited ([ADR 0061], [ADR 0064]) |
| `GTT_MAX_BLOB_BYTES`                      | 4 GiB                 | The largest single blob. 1 MiB to 2^53 - 1 bytes ([ADR 0061])  |
| `GTT_MIN_FREE_BYTES`                      | 2 GiB                 | New uploads are refused when the data volume would be left with less free. 0 to 2^53 - 1 bytes ([ADR 0061]) |
| `GTT_TRASH_RETENTION_DAYS`                | `30`                  | Days a snapshot stays in the trash before the purge job deletes it. 1 to 3 650 ([ADR 0062]). The same value also delays the purge of a deleted user, and ends the period in which an admin can cancel a deletion ([ADR 0077], [ADR 0079]) |
| `GTT_SGDB_CACHE_MAX_BYTES`                | 2 GiB                 | The size cap of the SGDB image cache on the data volume. Whole bytes, at least 16 MiB, at most 2^53 - 1 ([§ SteamGridDB proxy](#steamgriddb-proxy), [ADR 0084]) |
| `RUST_LOG`                                | `info`                | Log filter (`tracing`). The log is JSON lines on stdout        |

M7 added the five storage settings above (`GTT_DATA_DIR` and the four below it). Byte sizes are whole numbers of
bytes, at most 2^53 - 1, so the web UI's `number` holds them exactly ([ADR 0059]). S2 adds no setting. S3, the second
half of M8, adds one: `GTT_SGDB_CACHE_MAX_BYTES`.

### Security headers and request limits

Every response carries:

- `Content-Security-Policy: default-src 'self'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none';
  frame-ancestors 'none'; form-action 'self'`. The SPA has no inline scripts, and SGDB images come through the proxy,
  so `'self'` is enough. `blob:` is there for the crop step of the picture upload, which shows the chosen file from an
  object URL; an object URL in an `<img>` runs no script ([ADR 0088]). `frame-ancestors 'none'` stops clickjacking of the OAuth approval page. The header layer keeps
  a CSP that a handler already set, instead of replacing it: the two download routes and the admin archive send
  `Content-Security-Policy: sandbox` ([§ Downloads](#downloads)).
- `X-Content-Type-Options: nosniff`.
- `Referrer-Policy: no-referrer`. The setup and invite pages carry a token in the URL, and the token must not leak to
  other sites through the `Referer` header.
- `Strict-Transport-Security: max-age=31536000` when the request came over TLS.
- `Cache-Control: no-store` on every `/api/` response and every error. The header layer keeps a handler's
  `Cache-Control` only on a `2xx` answer that carries a server-internal marker. Only the picture route
  (`private, max-age=31536000, immutable`, [ADR 0083]) and the SGDB image routes (`private, max-age=86400`,
  [ADR 0084]) set it, so a new handler cannot make an answer cacheable by mistake ([ADR 0088]).

No route sends CORS headers, so other origins never get credentialed access to the API.

Limits ([ADR 0039]):

- Every route has an explicit body size limit. A body over it gets `413 request.too_large`.
  - JSON: 64 KiB. In M5 this limit covers every route, as a router layer (`RequestBodyLimitLayer`) plus
    `DefaultBodyLimit`.
  - `sessions:batch` and `games:resolve`: 256 KiB (M6, [ADR 0047])
  - snapshot manifests (the commit): 16 MiB ([ADR 0060])
  - upload chunks: `chunk_size`, 4 MiB
  - `blobs:check`: 256 KiB
  - picture upload (`POST /api/v1/me/pictures`): 10 MiB; an SVG over 1 MiB is refused after the read with
    `pictures.invalid` ([ADR 0082])
  - Since M7 the limit is matched by path pattern, not only by exact path: `PATCH /api/v1/uploads/{id}` gets the chunk
    size, `POST /api/v1/user-games/{id}/snapshots` 16 MiB, `POST /api/v1/blobs:check` 256 KiB, and every other path
    keeps 64 KiB. Each of these routes also sets its own `DefaultBodyLimit`, because the router-wide layer refuses a
    large `Content-Length` before any handler runs ([ADR 0060]).
  - The upload chunk is read with its own reader, not `ApiJson`: a body over the chunk size is `413 request.too_large`
    and a stalled body is `408 request.timeout`. The tus routes also answer with `Tus-Resumable: 1.0.0` when the
    outer layers refuse the request (`408`, `413`, `429`).
- A general rate limiter covers every route: per client IP 600 requests a minute (burst 300), plus per session token
  300 a minute (burst 120) when a session cookie is sent. The token limit keys the cookie value the request
  presents, valid or not; an IPv6 client is keyed by its /64, as in the login limits. A bearer request is keyed by the
  SHA-256 of its session ID, with the same numbers ([ADR 0043]). Login, setup and invite redemption have stricter limits
  ([§ Users](#users)), and so do `/oauth/token` (30 per IP in 5 minutes), `POST /api/v1/oauth/authorize` (10 a minute
  per user), the SGDB proxy (30 a minute per user, burst 10; the catalog's SGDB lookups of new IDs count against it
  too), new catalog rows (200 an hour per user, burst 400, [§ Game identity](#game-identity)) and the presence writes
  (`PUT` and `DELETE`, together: 30 at once, then one every 2 s, per device, [ADR 0079]). S3 adds picture writes
  (30 an hour per user, burst 10), SGDB asset lists and images (each upstream call counts once; a cache hit counts
  nothing) and the audit export (one at once per admin, [ADR 0082], [ADR 0088]). A refused request gets
  `429 rate_limited` with `Retry-After`. A device that sends one presence call a minute per running game stays far
  below the presence limit.
- The limiter keeps its state in memory (`governor`), so **the limits apply per replica**. N replicas allow up to N
  times each limit, and a restart clears the counters. Several replicas are supported, and no limit moves to Postgres
  ([ADR 0053]).

Timeouts and the connection cap ([ADR 0042]). The server runs its own accept loop on hyper-util, with HTTP/1.1 and
cleartext HTTP/2 on one port:

| Limit                      | Value                         | What happens                                                    |
|----------------------------|-------------------------------|-----------------------------------------------------------------|
| Request head (HTTP/1)      | 10 s                          | The connection is closed. Also the first bytes that tell HTTP/1 from HTTP/2 |
| Idle keep-alive (HTTP/1)   | 10 s after the last response  | The connection is closed. hyper restarts the head timer after each response |
| HTTP/2 keep-alive          | a ping every 20 s, 10 s to answer | A peer that does not answer is dropped. HTTP/2 has no idle timeout |
| Request body               | 10 s between two parts        | `408 request.timeout`                                           |
| Whole request              | 30 s                          | `408 request.timeout`, with the security headers. It ends when the handler returns the response head; a streamed download body is not covered |
| Download stall             | 30 s                          | The server takes nothing from the client for 30 s: the producer stops and the response ends. Applies to the archive and blob bodies ([§ Downloads](#downloads)) |
| Open connections           | `GTT_MAX_CONNECTIONS` (1024)  | The server stops accepting until one closes; new ones wait in the kernel's backlog |
| Shutdown (SIGTERM, Ctrl-C) | 10 s                          | The server stops accepting and lets open requests finish, then closes what is left |

Uploads keep the limits above. The `chunk_size` is 4 MiB, and a client sends at most that much per `PATCH`. At about
1.1 Mbit/s or faster a chunk arrives within the 30 s limit. On a slower line the client sends smaller chunks, which the
server accepts (any length from 0 to `chunk_size`). Downloads differ: a 4 GiB blob cannot download in 30 s, so the 30 s
limit covers only the work up to the response head (the ownership and permission checks, the manifest query). The
body then streams through a bounded channel for as long as the client keeps taking it. A client that takes nothing for
30 s loses the response, and the server holds no file open and no task for it ([ADR 0060]).

The middleware order, from the outside in: request log (method and path only), request context (client IP and TLS
status, then the security headers on the way out), request timeout, general rate limiter, body timeout, body limit,
CSRF check (API routes only), handler. The context comes first because every later step needs it, and so that the
headers also cover the `408`, `413` and `429` answers that no handler writes. The rate limiter comes before the body
limit, so a flood is refused before any body is read.

## Transport security

The server accepts plain HTTP ([ADR 0003]), because many homelab setups have no TLS on the LAN. When a request is not
over TLS:

- The web UI shows a persistent banner saying that passwords and tokens are sent unencrypted.
- The desktop shows the same warning in its native confirmation before pairing, and the user must confirm it once per
  server ([ADR 0044]).
- The session cookie is `gtt_session`, without `Secure`. Over TLS it is `__Host-gtt_session`, always with `Secure`
  ([ADR 0038]).

The documentation recommends a reverse proxy with TLS (Caddy, Traefik, nginx). The server trusts `X-Forwarded-For`
and `X-Forwarded-Proto` only from the IPs and CIDRs in `GTT_TRUSTED_PROXIES`, and from nowhere by default
([ADR 0039]). The request came over TLS when the rightmost `X-Forwarded-Proto` value is `https`.

- `GTT_TRUSTED_PROXIES` should name the proxy's exact address, not a whole Docker range. With a broad range, these
  peers can forge the headers:
  - any container on the host
  - a client that reaches a published port through Docker's userland proxy, because it appears with the gateway
    address

  With forged headers, a client can spoof its IP to get around rate limits, and fake the TLS status.
- The client IP is the rightmost `X-Forwarded-For` entry that is not a trusted proxy. The leftmost entry is set by the
  client and is used only when every entry is a trusted proxy. An entry that does not parse stops the walk, and the
  last trusted hop is used. IPv4-mapped IPv6 peers count as IPv4.
  - All `X-Forwarded-For` headers are joined in order and split at commas; each entry is trimmed.
  - An entry parses when it is an IP address, optionally with a port: `192.0.2.1`, `192.0.2.1:5000`, `2001:db8::1`,
    `[2001:db8::1]`, `[2001:db8::1]:5000`. The port is dropped. Anything else does not parse: an empty entry, a host
    name, `unknown`, an RFC 7239 obfuscated identifier.
  - The TLS test uses the rightmost value over all `X-Forwarded-Proto` headers, case-insensitive.
- The standard `Forwarded` header (RFC 7239) and `X-Forwarded-Host` are never read, not even from a trusted proxy.
- If requests arrive with `Forwarded` or `X-Forwarded-*` headers from an untrusted peer, the headers are ignored and
  the server logs a warning once per process. It usually means `GTT_TRUSTED_PROXIES` is missing, so every client
  shares the proxy's IP and the per-IP rate limits lock out everyone at once.

"Reliable over HTTP" also means the protocol tolerates flaky links:

- Every mutating sync call is idempotent (see [sync.md](sync.md)).
- Uploads can resume.
- The desktop retries with exponential backoff and jitter.

## Accounts and authentication

### Users

The details and their reasons are in [ADR 0037] (accounts) and [ADR 0038] (sessions).

- **Login is by email.** Emails are trimmed, normalized to Unicode NFC, stored lower-cased and unique ([ADR 0042]).
  NFC first, so a composed `é` and an `e` with a combining accent are one email. The username is a display handle, not a
  login name.
- **Passwords** are hashed with Argon2id, m = 19 MiB, t = 2, p = 1 (OWASP). The parameters are stored in the PHC
  string, so they can be raised later; a login with older parameters stores a new hash. A password has at least 12
  characters and at most 1024 bytes, with no composition rules.
- **Bootstrap.** On a start with no users and no env bootstrap, the server makes a one-time setup token and logs the
  path `/setup?token=…` (with `GTT_PUBLIC_URL` in front when it is set). Opening it creates the first admin.
  - The token is single-use and expires after 1 hour. Only its SHA-256 is stored, in `server_settings`
    (`setup_token.<hex>`), so it works on every replica. A restart with still no users prints a new one, and each
    replica prints its own. Creating the admin deletes every other token.
  - `POST /api/v1/setup` takes a transaction-level advisory lock, checks that `users` is still empty
    (`409 setup.already_done`) and consumes the token with one conditional `DELETE … RETURNING`
    (`403 setup.invalid_token`), all in one transaction. Two concurrent setup requests then cannot both create an
    admin. On success the admin is logged in.
  - The SPA removes the token from the address bar at once (`history.replaceState`) and sends it in a POST body. The
    server never logs query strings, so the token does not end up in access logs. A test covers `/setup` and
    `/invite`.
  - For automated deployments, `GTT_BOOTSTRAP_ADMIN_EMAIL` and `GTT_BOOTSTRAP_ADMIN_PASSWORD` (or `_FILE`), with the
    optional `GTT_BOOTSTRAP_ADMIN_USERNAME` (default `admin`), can be set instead. The server reads them only while no
    user exists, under the same lock, after the migrations. It then prints no setup token. It logs a warning if they
    are still set after that.
- **Registration modes**, set by admins (`server.settings`): `closed` (admins create users), `invite` (single-use
  invite links) and `open`. The default is `closed`. `POST /api/v1/auth/register` answers `403 registration.closed`
  in `closed` mode, needs an invite token in `invite` mode, and in `open` mode still consumes a token that is given.
  A new user gets the role `user`, or the invite's role.
  - In `invite` mode a missing or empty `invite_token` is a validation error (`invite_token: validation.required`).
  - A token that does not work gets `403 invite.invalid` before the password is hashed. The transaction consumes the
    invite first, then inserts the user, then records the user on the invite (`used_by_user_id` needs the user row
    first). So without a usable invite, the answer never shows whether an email is taken, and a registration that
    fails (a taken email or username) leaves the invite unused.
  - On success the user is logged in, and the audit log gets `user.register` (`via`: `invite` with the invite's ID,
    or `open`).
- **Invites.** An admin creates an invite with a role (`user` or `admin`) and a lifetime of 1 hour to 30 days
  (default 7 days). The 256-bit token is shown once, as the path `/invite?token=<token>`; only its SHA-256 is stored.
  An unknown, used or expired token gets the same `403 invite.invalid`, and so does the invite of a creator who is
  disabled or no longer holds `users.manage` ([ADR 0042]); the invite stays unused and works again if the creator gets
  the permission back. Admins list invites (without tokens, with the
  status `active`, `used` or `expired`) and revoke unused ones, expired or not; a used or unknown invite is `404`.
- **Login rate limits** ([ADR 0039]) apply per IP (20 in 5 minutes) and per `(email, IP)` pair, with exponential
  backoff after 5 failures (2^(n−5) s, at most 15 minutes).
  - A plain per-account lock would let anyone lock the admin out by failing logins on purpose. Instead, after 10
    failures in 15 minutes the per-email counter delays each attempt by `min(n − 9, 5)` seconds, and never blocks
    login outright. It is keyed by the lower-cased email string, so unknown emails behave the same.
  - Setup and invite redemption allow 10 requests per IP in 15 minutes. Setup and registration share this budget.
  - The rate limit is checked before any password hashing starts.
  - `POST /api/v1/me/password` counts as a login attempt of the session user's email from the client IP
    ([ADR 0042]): the same limits run before `current_password` is verified, and a wrong one counts as a failure. A
    stolen session cookie cannot guess the password faster than the login form.
  - The per-IP limits are GCRA limiters (`governor`): login allows 20 at once, then one more every 15 seconds;
    setup and registration allow 10 at once, then one more every 90 seconds. An IPv6 client is keyed by its /64, so
    a host cannot step around a limit by changing its address inside its block.
  - An `(email, IP)` counter is forgotten 30 minutes after its last failure, longer than the longest backoff.
  - The failure counters key an email by its SHA-256, so each key has a fixed size. Each counter map holds at most
    65,536 keys; a new key in a full map first drops the oldest tenth. A flood of random emails cannot grow the
    memory without bound.
- **Hashing cost.** One Argon2id hash uses 19 MiB of memory, so a login flood could exhaust the server's RAM.
  Hashing runs on the blocking thread pool behind a semaphore with `GTT_HASH_CONCURRENCY` permits (default: the
  available parallelism). When every permit is taken, the server answers `429 auth.busy` with `Retry-After: 1` at
  once instead of queueing the request.
- **No account enumeration.** Every failed login gets the same `401 auth.invalid_credentials` and takes the same
  time. For an unknown email, the server still verifies the password against a dummy hash made at start, so the
  response time does not show which emails exist. A disabled user's real hash is verified, then the same error is
  returned. Registration does answer `409 users.email_taken` and `409 users.username_taken`; it is `closed` by default
  and rate-limited.
- **Session revocation.**
  - Changing a password revokes all of the user's other sessions and all devices, and keeps the current session. A
    stolen password could have paired a device ([ADR 0043]).
  - An admin password reset, the `reset-password` command and disabling a user (`is_active = false`) revoke all
    sessions and devices.
  - The auth extractor also checks `is_active` on every request, so a disabled user is locked out at once, even if a
    revocation was missed.
- **Usernames** are compared case-insensitively and after Unicode NFKC normalization (unique index on
  `lower(normalize(username, NFKC))`). `Admin` and `admin` cannot both exist on the public feed. A username has 3 to
  32 characters after NFKC: the ASCII letters and digits, `_`, `-` and `.`, with no punctuation at the start or the
  end ([ADR 0042]). ASCII only, so a name in another script cannot look like an existing one (Cyrillic `а` and Latin
  `a`). A full-width `ａｄｍｉｎ` is still accepted: NFKC makes it `admin`.
- **Display names** have at most 64 characters, with no control characters (Cc) and no format characters (Cf: bidi
  controls such as U+202E, zero-width spaces), except U+200D, the zero-width joiner of emoji sequences ([ADR 0042]).
- **Admins** create users with a password they choose; such a user gets `must_change_password`. The last active
  admin cannot be disabled or lose the `admin` role (`409 users.last_admin`), and an admin cannot disable themselves
  (`409 users.cannot_disable_self`).
  - Every change that can disable an admin or take the `admin` role first takes a transaction-level advisory lock,
    then counts the other active admins. Two admins who disable or demote each other at once run one after the
    other, and the second gets `409 users.last_admin`. A disabled admin does not count.
  - The user row is locked with `FOR NO KEY UPDATE`, not `FOR UPDATE`: the audit entry's foreign key check on the
    actor does not then wait for it, so two admins who change each other cannot deadlock.
  - `PUT /api/v1/admin/users/{id}/roles` replaces the whole set of roles; an unknown name is
    `422` (`roles: validation.role_unknown`). An empty set is allowed.
- **Password reset.** The server sends no email and has no SMTP settings. An admin resets a password by hand from the
  admin pages:
  1. The admin sets a temporary password. The server sets `users.must_change_password` and revokes all of the user's
     sessions and devices.
  2. The admin passes the temporary password to the user outside the app.
  3. At the next login, the user must choose a new password before doing anything else. The server enforces this,
     not only the UI. While `must_change_password` is set, every API call returns
     `403 auth.password_change_required`, except `POST /api/v1/me/password` (which needs the temporary password as
     `current_password`), `POST /api/v1/auth/logout` and `GET /api/v1/me`. A new password that equals the current one
     gets `422` (`new_password: validation.password_unchanged`), with or without the flag ([ADR 0042]). The UI reads `GET /me` after a reload to
     know that it must show the change form.
- **Recovering an admin.** When no admin can log in, the operator runs
  `docker compose exec gtt /cloud-server reset-password <email-or-username>` ([ADR 0049]). It works for any user:
  it prints a random temporary password of 20 characters once to stdout (never to the log), sets
  `must_change_password`, revokes all of the user's sessions and devices, and writes `user.password_reset` to the audit
  log with no actor and the details `{ "via": "cli", "revoked_sessions": n, "revoked_devices": n }`. A disabled user
  stays disabled. It reads only the database URL, as the server does, and refuses to run unless the database has
  exactly this binary's migrations (pending, failed, changed or newer ones: "start the server once first" or "use the
  same version"); it never migrates. An unknown name exits with 1.
- **Disabled users** ([ADR 0056], [ADR 0077]). A user with `is_active = false` is left out of everything other
  users see: the presence feed, public profiles (`404`), rankings and the anonymous per-game totals. Their data stays,
  and enabling them brings it all back. Disabling also deletes their live sessions and sends the `end` events.
- **Deleting a user** ([ADR 0056], [ADR 0077], [ADR 0079]).
  - An admin deletes a user (`DELETE /api/v1/admin/users/{id}`), or a user deletes their own account
    (`POST /api/v1/me/delete` with `current_password`). Both run one function, under the advisory lock and the row
    lock of a disable. The last active admin cannot be deleted (`409 users.last_admin`), and an admin who deletes their
    own account through the admin route gets `409 users.cannot_disable_self`.
  - The self-delete is a cookie route. An empty password is `422 validation.required`, and a user with
    `must_change_password` changes the password first (`403 auth.password_change_required`).
  - The self-delete counts as a login attempt of the user's email from the client IP, like a password change: the
    limits run before the password is checked, and a wrong password is `401 auth.invalid_credentials` and counts as a
    failure. On success the cookie is cleared and the answer is `204`.
  - The request disables the user, sets `deletion_requested_at`, revokes all sessions and devices, and deletes the
    live sessions. A repeated delete of a user whose deletion is pending answers `200` with the user and writes no
    audit row.
  - An admin can cancel it within `GTT_TRASH_RETENTION_DAYS` (default 30) with
    `POST /api/v1/admin/users/{id}/cancel-deletion`, which also enables the user. A user without a pending deletion
    gets `409 users.deletion_not_pending`. Once the deletion is older than that period, the cancel is
    `409 users.purge_due`, because the purge may have deleted the files already. The sessions and devices stay revoked:
    the user logs in and pairs again. A `PATCH` that enables a user with a pending deletion gets
    `409 users.deletion_pending`.
  - A job purges the users whose deletion is older than that period. It runs every hour, the first run 10 minutes
    after the start, on one replica at a time, and handles one user at a time, each in its own transaction. The order
    for one user ([ADR 0079]):
    1. It locks the user row (`FOR UPDATE`) and checks again that the deletion is still pending and old enough. A
       cancel that got the row first wins. A cancel that comes later waits, and then finds a tombstone (`404`).
    2. It deletes the blob files of the user and the temp files of the user's uploads. A file that is gone already is
       not an error. Any other file error ends the purge of this user, and the next run tries again.
    3. It deletes the rows, children first, and sets `deleted_at`. All three steps are one transaction, so a cancel
       can never keep a user whose files are gone. [ADR 0077] put the files before the transaction; the lock comes
       first now.
  - The purge deletes every row that belongs to the user (sessions, user games, devices, snapshots, blobs, rollup rows,
    and the rest). It also deletes the rows of other users that name the user's games, devices or blobs: in practice
    an admin's unlock of the user's game. It clears `invites.used_by_user_id` of the invites that the user redeemed,
    because the `SET NULL` rule never runs (the row stays). A test compares the list of the 36 foreign keys that the
    purge covers with `pg_constraint`, so a new foreign key fails it until the purge handles it.
  - **The tombstone.** The `users` row stays: the email, username, password hash, display name, profile picture
    (`profile_picture_id` and the `profile_pictures` rows go, and the picture folder is deleted),
    `profile_picture_updated_at` and `private_mode_until` are cleared, so the audit log keeps its actors and its
    trigger. The email and the
    username are free again. Shared catalog rows stay. The purge holds the user row and one open transaction through
    the file deletes. That is accepted: it runs once per user, on one replica, and only a cancel waits for it.
  - A tombstone is in no list and answers `404` on every route, the admin routes included, and a pending or disabled
    user answers `404` on the public routes even to themselves. `reset-password` treats a tombstone as an unknown
    name. The admin users list shows a pending deletion with its `deletion_requested_at` and `purge_after`.
  - The audit log has `user.delete_request` (actor: the admin or the user; details `{ via, purge_after }`, with `via`
    `admin` or `self`), `user.delete_cancel` (actor: the admin; details `{ deletion_requested_at }`) and `user.purge`
    (no actor; the number of rows of each step, and `files: { blobs, temps }`).

### Web sessions

- Login creates an `auth_sessions` row with `session_type = 'web'`. The token is `<session_id>.<secret>`
  ([§ Token format](../data/cloud-schema.md#token-format)); the database stores only the SHA-256 of the secret.
- **The cookie** is `__Host-gtt_session` (with `Secure`) when the request came over TLS, and `gtt_session` (without
  `Secure`) over plain HTTP. Both have `HttpOnly; SameSite=Lax; Path=/; Max-Age=<remaining>`. The server reads only
  the name that matches the request's TLS status. Logout and revocation clear the cookie.
- **CSRF.** Every mutating request under `/api/` must carry `X-GTT-CSRF: 1`, and its `Origin` must equal the
  server's own origin; otherwise `403 csrf.rejected`. With `SameSite=Lax`, this blocks cross-site form posts.
  - **The server's origin** is the origin of `GTT_PUBLIC_URL` when it is set. Otherwise it is
    `<scheme>://<Host header>`, with the scheme from the request's TLS status, but only when the host is an IP address
    (v4 or v6) or `localhost` ([ADR 0042]). For any other host the check fails: a host name could be an attacker's
    name that resolves to the server (DNS rebinding). So **a server reached by a host name needs `GTT_PUBLIC_URL`**.
    `X-Forwarded-Host` is never read. The server warns at start when `GTT_PUBLIC_URL` is not set.
  - A request with no `Origin` header is rejected, with or without a cookie.
  - The check runs on the API routes that exist. A request to an unknown `/api/` path gets `404 not_found` without
    it, as it changes nothing. A mutating method that a known path does not have gets the check too, so it answers
    `403 csrf.rejected` instead of `405` when it fails the check ([ADR 0042]).
  - Login, setup, register and the OAuth approval follow the same rule. Without it, login CSRF could sign the victim
    into the attacker's account. The SPA sends the approval as a `fetch` POST that carries the header, never as a
    plain HTML form.
  - **Bearer requests.** A request with an `Authorization: Bearer` header and no `Cookie` header skips the check: a
    browser cannot send such a request across sites with the user's credentials. With both headers, the check applies
    ([ADR 0043]).
- **Expiry.** Sessions expire after a sliding window of 30 days. Users can revoke their sessions from the profile
  page.
- **Write throttling.** The server updates `last_used_at`, `last_ip` and the sliding expiry at most once every
  5 minutes per session, with a conditional `UPDATE`. When it writes, it sends the cookie again with the new
  `Max-Age`. Otherwise every read request would also cause a database write.

### Desktop pairing: OAuth 2.0 authorization code with PKCE

The desktop is a public OAuth client (`client_id = gtt-desktop`). Redirects use the loopback interface, as RFC 8252
specifies. The details are in [ADR 0043] (server) and [ADR 0044] (desktop):

```mermaid
sequenceDiagram
    autonumber
    participant D as Desktop
    participant B as Browser
    participant C as Cloud
    D->>C: GET /api/v1/server-info
    C-->>D: versions, api_version, registration, TLS status
    Note over D: native dialog names the origin;<br/>generate code_verifier and state,<br/>listen on 127.0.0.1 (random port)
    D->>B: open /oauth/authorize (see parameters below), from Rust
    B->>C: GET /oauth/authorize
    C-->>B: the SPA's consent page (after a login, if needed)
    B->>C: POST /api/v1/oauth/authorize (fetch, cookie, CSRF header): approve "Connect device_name?"
    C-->>B: 200 { redirect_to } with code and state
    B->>D: location.assign(redirect_to): GET http://127.0.0.1:PORT/cb
    Note over D: check state
    D->>C: POST /oauth/token (code, code_verifier, redirect_uri, previous_device_id?)
    C-->>D: access_token (15 min), refresh_token, device_id, user
```

Parameters of the `/oauth/authorize` request (step 4):

| Parameter               | Value                                                     |
|-------------------------|-----------------------------------------------------------|
| `response_type`         | `code`                                                    |
| `client_id`             | `gtt-desktop`                                             |
| `redirect_uri`          | `http://127.0.0.1:<port>/cb`                              |
| `code_challenge`        | S256 hash of `code_verifier`: 43 base64url characters     |
| `code_challenge_method` | `S256`, required                                          |
| `state`                 | random value, checked on redirect (step 9); 16 to 128 base64url characters |
| `device_name`           | the PC's host name, editable before approval; 1 to 64 characters, the display-name rules |

- **The consent page** is a page of the SPA. It reads the query, shows "Connect <device name>?" with the name
  editable and the redirect host shown as "this computer", and sends **Approve** or **Deny** with `fetch` to
  `POST /api/v1/oauth/authorize`. The server checks every field and builds `redirect_to` itself, with correct
  encoding; the page only calls `location.assign(redirect_to)`. An invalid `client_id` or `redirect_uri` gets `422`,
  and the page shows an error and never redirects (RFC 6749 §4.1.2.1).
  - A visitor who is not logged in: the page stores the query in `sessionStorage` (`gtt.oauth.pending`), sends the
    visitor to `/login`, and returns to `/oauth/authorize` with it after the login. There is no `next=` parameter, so
    no open redirect. A user with `must_change_password` changes the password first. The stored query expires after
    10 minutes, the desktop listener's lifetime, and a logout drops it.
- **The token exchange** consumes the code with one conditional `UPDATE`, checks `redirect_uri` and the PKCE verifier
  in constant time, and in one transaction creates a `devices` row and an `auth_sessions` row with
  `session_type = 'device'`. It writes `device.pair` to the audit log.
- **Device succession.** A desktop that pairs again sends `previous_device_id`. When that device belongs to the same
  user, the exchange revokes it and moves its `device_game_mappings`, `game_sessions.device_id` and
  `imported_offsets.device_id` to the new device. Another user's device or an unknown ID is ignored. Idempotency keys
  are per device, so without this a new pairing would store every session again.
- **Tokens** are opaque random values. The server stores them hashed, so revoking a device or session takes effect at
  once, without JWT blocklists. An access token lasts 15 minutes. **A device session lasts 90 days, sliding**: every
  refresh sets `expires_at = now() + 90 days`.
- **Bearer auth** checks the session, the access token's hash and expiry, the device and the user in one query. An
  expired access token gets `401 auth.token_expired`, so the desktop refreshes; any other failure is
  `401 auth.unauthenticated`. `devices.last_seen` is written at most every 5 minutes.
- **Which routes take a bearer token.** Device routes take only a bearer token. `GET /api/v1/me`,
  `GET /api/v1/user-games` and the SGDB routes take either. The admin, profile, password and web session routes stay
  cookie-only, so a stolen desktop token cannot act as the user there. A user with `must_change_password` is refused
  on bearer routes too.
- **Refresh tokens rotate** on every use. The rotation is a compare-and-swap on `refresh_token_hash`, so two
  concurrent refreshes cannot both rotate. The one that loses reads the session again and gets the same new pair from
  the retry grace, so both callers end up with the same pair.
  - **Retry grace.** The protocol must work over flaky links, so a lost refresh response must not end the session.
    For 2 minutes after a rotation, the server keeps the new token pair in `oauth_refresh_grace` in Postgres, one row
    per session, encrypted with ChaCha20-Poly1305 under a key that HKDF-SHA256 derives from the old refresh secret.
    The server never stores the old secret, so only the client that holds it can make the server decrypt the row; a
    database dump cannot. If that previous token comes back during the 2 minutes, the server returns the same pair
    again. The grace works across replicas and restarts. A row that is missing or does not decrypt gets `401`, and
    nothing is revoked.
  - **Theft detection.** If the previous token (`previous_refresh_token_hash`) arrives after the grace window, it was
    replayed, and the server revokes the whole session and its device (`device.token_replay`).
  - **No revocation on wrong secrets.** A secret that matches neither the current nor the previous hash is rejected
    with `401`, and nothing is revoked. Otherwise, anyone who learns a session ID could log that user out. The
    "where am I logged in" page and the revoke endpoints show session IDs.
  - A cleanup task deletes expired grace rows, and codes that expired more than a day ago, every 10 minutes.
- **Storage.** The desktop keeps the refresh token in the OS credential store, and the access token in memory only.
- **Multiple sessions.** A user can have any number of devices and sessions. The desktop UI connects to one server in
  M6; the schema (`cloud_accounts`) allows more later, with one account per server.
- **Redirect validation.** The authorization endpoint accepts only `http://127.0.0.1:<port>/cb` and
  `http://[::1]:<port>/cb`, with no query, fragment or user info. Any port is allowed, as RFC 8252 §7.3 requires.
- **Single-use secrets.** Authorization codes, invites and the setup token are each consumed with one conditional
  statement: `UPDATE … WHERE used_at IS NULL … RETURNING` for codes and invites, `DELETE … WHERE … RETURNING` for the
  setup token ([ADR 0037]). Two concurrent requests then cannot both use the same one. A code lasts 60 s.
  If an authorization code is presented a second time, the server also revokes the session and the device that the
  first exchange created (RFC 6749 §4.1.2), and writes `device.code_reuse`.
- **Loopback listener.** The desktop:
  - binds `127.0.0.1` only, on a random port
  - reads at most 8 KiB of request head, with a 5 s timeout per connection
  - accepts exactly one `GET /cb` whose `state` matches, compared in constant time; other requests get a static `404`
    and do not stop it
  - closes the listener after that request, or after 10 minutes
  - answers with a static page that never echoes the query parameters
- **Rate limits.** `/oauth/token`: 30 per client IP in 5 minutes. `POST /api/v1/oauth/authorize`: 10 a minute per
  user.
- **Revocation.** The user revokes a device from the devices page (`DELETE /api/v1/devices/{id}`), and the desktop's
  Disconnect revokes its own (`DELETE /api/v1/devices/me`). A device has exactly one session; revoking either revokes
  both. A password change, a password reset and disabling the user revoke all of the user's devices.

### Roles and permissions

- **Seeded roles:**
  - `admin`: user management, server settings (and the SGDB status), the storage overview, the audit log view and the
    game catalog (the merge).
  - `user`: everything about their own data.
- Permissions are strings. The first migration seeds all of them: `users.manage`, `server.settings`, `audit.read`,
  `catalog.merge`, `stats.view_public`, `files.read_any` and `storage.view`. `admin` has all of them, `user` has
  `stats.view_public` ([ADR 0036]). Roles map to permissions through `role_permissions`.
- Handlers declare what they need through an extractor whose parameter is a marker type, for example
  `RequirePermission<UsersManage>`. The marker implements `Permission` with `const NAME: &'static str`, because const
  `&str` generics are not stable Rust ([ADR 0038]). Not logged in: `401 auth.unauthenticated`; without the permission:
  `403 auth.forbidden`.
- **Cookie or bearer.** Admin, profile, password and web session routes take only the session cookie. Device routes
  take only a bearer token, and a few read routes take either
  ([§ Desktop pairing](#desktop-pairing-oauth-20-authorization-code-with-pkce)). The picture routes and the SGDB asset
  and image routes (S3) take either. No bearer route needs a permission. The SGDB status, the catalog merge and the
  audit view and its export (`server.settings`, `catalog.merge`, `audit.read`) take only the cookie.
- **Ownership is not a permission.** Every query for user-owned data is scoped by the authenticated `user_id` inside
  the repository function. Handlers cannot call an unscoped variant, and none exists.
  - The ID-guessing case gets an integration test for every endpoint: user B requests user A's file ID and must get
    `404`, not `403`, so the response does not reveal that the file exists.
  - **Admin access to other users' saves** goes through separate, admin-only endpoints that are explicitly unscoped
    and require the `files.read_any` permission. The admin first types a confirmation string, like GitHub's
    repository-delete dialog: `<username>/<game display name>`. The unlock is valid for that `user_game` only, for
    15 minutes, and is stored in `admin_save_unlocks`, so it stays valid when more than one replica runs. While it
    lasts, the admin can browse that game's snapshots and download them. Every unlock and every download is written to
    `audit_log`. Admins can always see storage usage per user without unlocking. Details ([ADR 0064]):
    - The unlock is for one admin and one user game. Another admin needs their own. A new unlock while one is live adds
      a row with a new expiry.
    - The string must equal `<username>/<display name>` exactly: no trimming and no case folding. A wrong string is
      `422 admin.confirmation_mismatch` and writes no audit row. The right one answers `201 { expires_at }`.
    - At most 10 unlock attempts a minute per admin, right or wrong, counted in memory per replica ([ADR 0053]); more
      get `429 rate_limited`.
    - `GET /api/v1/admin/users/{id}/user-games` lists a user's games (not the deleted ones) with their display names,
      snapshot counts (live and in the trash), `total_bytes`, the time of the newest live snapshot and the calling
      admin's live unlock, without an unlock. The admin needs the name to type the string, and the name and the size say
      nothing about what the saves hold. `total_bytes` counts each distinct blob that the game's snapshots reference
      once, the trash included: what the game's saves hold on the disk.
    - Every admin save route checks `files.read_any` on each request, so an admin who loses the permission loses the
      access at once, with or without a live unlock.
    - With a live unlock, the admin can list every snapshot of that game (the trash included), read a manifest and
      download an archive. Without one: `403 admin.unlock_required`. The snapshot routes name only the snapshot, so its
      own game decides: a snapshot of a game that the admin did not unlock is `403`, never readable. An unknown or
      deleted game, or a snapshot of one, is `404` with or without an unlock: only something that exists gets the
      `403`. A disabled user's saves can be opened like any other.
    - The admin routes download only archives, not single blobs, so each download is one audit entry that names the
      snapshot. The entry is committed before the response starts, so a download that the client breaks off is still in
      the log. The routes are read-only: an admin cannot delete, undelete or purge another user's snapshots.
  - The user is not notified of an unlock, and cannot read the audit entries about their own data. The audit log is
    for admins only.
- **Audit log.** Every admin write adds one `audit_log` row: the actor, the action, the target, details without
  secrets, and the IP. M5 writes `user.create`, `user.update` (the changed fields), `user.disable`, `user.enable`,
  `role.set`, `user.password_reset`, `invite.create`, `invite.revoke`, `settings.registration_mode`,
  `user.bootstrap` and `user.register` (a self-registration; its actor is the new user). M6 adds `device.pair` (actor:
  the user), `device.revoke`, `device.update` (a rename or a permission change), `device.token_replay` and
  `device.code_reuse`, and the `reset-password` command writes `user.password_reset` with no actor
  ([ADR 0043], [ADR 0049]). M7 adds `user.quota` (target: the user; `{ old, new }` in bytes, `null` for unlimited),
  `save.unlock` (target: the user game; `{ user_id, expires_at }`) and `save.download` (target: the user game;
  `{ user_id, snapshot_id }`), each with the admin as actor and the client IP ([ADR 0064]). A wrong confirmation string
  writes no row. S2 adds `user.delete_request` (actor: the admin or the user; `{ via, purge_after }`),
  `user.delete_cancel` (actor: the admin; `{ deletion_requested_at }`) and `user.purge` (no actor; the count of each
  step and `files: { blobs, temps }`), none of which holds the email or the username ([ADR 0056], [ADR 0077],
  [ADR 0079]). A change of the privacy settings writes no row: it is the user's own data. S3 adds
  `catalog.merge` (actor: the admin; target: the source game; details `{ into_game_id, user_games_moved,
  user_games_folded, external_ids_moved }`, [ADR 0085]). A picture change and an export of the log write no row.
  An audit row whose actor is a deleted user shows "deleted user" and the ID. Game mapping and session sync write no audit rows: they are the user's own data. A request that changes
  nothing (the same value again) writes no row. A `PATCH` that disables or enables a user and also changes the
  display name writes one row, `user.disable` or `user.enable`, with every changed field. The table is append-only: a trigger refuses every `UPDATE`, `DELETE` and `TRUNCATE`
  ([ADR 0036]).
  - **The view** (S3, [ADR 0086], [ADR 0088]). `GET /api/v1/admin/audit` lists the entries newest first, in pages, with
    filters on the user (actor or target, by ID or username), a date interval, the action and the target type. The
    details come as a list of keys and values. An actor or target that is a purged user shows as "deleted user" and its
    ID; an entry without an actor shows "system". `GET /api/v1/admin/audit/export` gives the filtered list as CSV (at
    most 100 000 rows; every cell quoted, and a cell that starts with `=`, `+`, `-`, `@`, a tab, a carriage return or a
    line feed gets a leading `'`, so a spreadsheet app runs no cell). The export reads its first page before it sends
    the response head, so a database error is a `500` and not a cut file, and then reads pages of 500 rows. A query
    that does not parse is `422`; the export takes no `before` or `limit`.
  - **Which permission guards what** (S3). `server.settings` guards the SGDB status, `catalog.merge` the
    catalog pages and the merge, and `audit.read` the audit view and its export. All three are seeded since M5.

### Per-device permissions

Each `devices` row has `can_upload` and `can_download` (both default `true`) and `revoked_at`. A user can rename a
device, make it upload-only or revoke it from the web UI (`PATCH` and `DELETE /api/v1/devices/{id}`). Revoking a
device also revokes its session, and a revoked device cannot be changed (`409 devices.revoked`). M6 stores and shows
the two permissions; M7 enforces them on uploads and downloads ([ADR 0043], [ADR 0060]):

| Permission     | Routes that need it |
|----------------|---------------------|
| `can_upload`   | `POST /api/v1/uploads`, `PATCH` and `HEAD /api/v1/uploads/{id}`, `POST /api/v1/uploads/{id}/complete`, `POST /api/v1/blobs:check`, `POST /api/v1/user-games/{id}/snapshots` |
| `can_download` | `GET /api/v1/user-games/{id}/snapshots`, `GET /api/v1/snapshots/{id}`, `GET /api/v1/snapshots/{id}/archive`, `GET /api/v1/blobs/{id}` |

A device without the permission gets `403` with `devices.upload_not_allowed` or `devices.download_not_allowed`. A
session needs no device permission. Snapshot reads need `can_download`, so an upload-only device cannot read the saves
that other devices stored. The user game list, `me/storage` and `devices/me` work for every device. The list shows
`snapshot_count` (the live snapshots) and `latest_snapshot_at`, which say that saves exist and not what they hold.

## Save storage

Save backups are content-addressed snapshots, matching the desktop ([ADR 0006]). Schema:
[cloud-schema.md](../data/cloud-schema.md). The server side is built (M7, S1): [ADR 0059] to [ADR 0066] decide it, and
the routes are in [§ API routes (M7)](#api-routes-m7). The desktop side (D1) is built ([ADR 0067] to [ADR 0069]): the sections below
are the calls that the desktop makes. The web UI reads, deletes and downloads snapshots, but uploads nothing.

```mermaid
sequenceDiagram
    participant D as Desktop
    participant S as Server
    D->>S: POST /blobs:check { hashes }
    S-->>D: { missing }
    loop each missing file
        D->>S: POST /uploads { sha256, size }
        S-->>D: 201 { upload_id, offset, chunk_size }
        loop each chunk
            D->>S: PATCH /uploads/{id} (Upload-Offset)
            S-->>D: 204 (Upload-Offset)
        end
    end
    D->>S: POST /user-games/{id}/snapshots { files }
    S-->>D: 201 { snapshot }
```

### Blob storage

- **The data volume.** `GTT_DATA_DIR` is required to serve (the image sets `/data`). It must be an absolute path to a
  folder that exists; the server does not create it. At start the server creates `blobs/` and `tmp/uploads/` under it
  (mode `0700`, and it sets that mode also when the folders exist), deletes the probe files that an earlier crash left,
  writes a probe file in `tmp/uploads/`, renames it into `blobs/` and deletes it. A failure stops the server with a
  clear error. The rename from the temp folder to the blob folder must be atomic, so both must be on one filesystem,
  and a wrong mount should fail at start, not at the first upload ([ADR 0061], [ADR 0066]).
- **All replicas mount the same data volume.** It must be a filesystem with an atomic `rename` and coherent writes
  between the replicas (a local volume on one host). An upload's chunks can reach different replicas, and a blob stored
  by one is downloaded through another. NFS and similar filesystems are not supported.
- Blobs live at `<data>/blobs/<k0k1>/<storage_key>`, where `<k0k1>` is the first two hex digits of `storage_key`.
  `storage_key` is a random UUID made by the server, never a path the user supplied and never the hash itself. Temp
  files are `<data>/tmp/uploads/<upload_id>`. Files are created with mode `0600`.
- **No deduplication across users.** It would let one user check whether another user stores a given file. Each user
  gets deduplication within their own blobs, through the unique key `(user_id, sha256)`.
- A `BlobStore` trait hides the filesystem: create a temp file, write at an offset, read a range, promote a temp file
  to a blob, delete a blob, list files for the orphan sweep, and report the free and total bytes of the volume. An
  S3-compatible backend can implement it later without changing the API.
- **The rest of the data volume** (S3). Next to `blobs/` and `tmp/uploads/`, the volume holds `avatars/` (profile
  pictures), `tmp/avatars/` (pictures in conversion), `sgdb-images/` (the SGDB image cache) and `tmp/sgdb/` (images in
  download). The server creates them at start (mode `0700`) and checks with a probe file that a rename from `tmp/` into
  `avatars/` and into `sgdb-images/` works. Pictures are not blobs: they are not in the
  blob store and not in the user's quota ([§ Profile pictures](#profile-pictures), [ADR 0083]).

### Upload protocol (resumable, atomic)

The headers follow the [tus](https://tus.io) core protocol, so a tus client library works without changes. The
server sends `Tus-Resumable: 1.0.0` on the upload routes. A request may leave the header out; another value gets
`412 uploads.tus_version`, before anything else is checked.

1. **`POST /api/v1/uploads`** with `{ sha256, size }`. A hash that is not 64 lower-case hex digits is `422`
   (`sha256: validation.sha256_invalid`).
   - A `size` over `GTT_MAX_BLOB_BYTES` is `422 uploads.blob_too_large`.
   - If the user already has a blob with this hash, the server answers `{ status: "exists", blob_id }` and no bytes
     move. If the blob's `unreferenced_since` is set, it becomes now, so GC cannot delete a blob that the client was
     just told it need not upload ([§ Versioning and deletion](#versioning-and-deletion)).
   - A `size` of 0 stores the empty blob at once and answers `exists`. There is nothing to send. The hash must be that
     of no bytes (`e3b0c442…b855`); any other hash with size 0 is `422 uploads.hash_mismatch`, or a later upload of the
     real file would be answered with the empty blob.
   - Otherwise, in one transaction that first locks the user's row (`SELECT … FROM users … FOR UPDATE`):
     - If the user has an open upload with the same hash and size, the server answers it again: `201` with its current
       offset. A desktop that lost its local upload state resumes instead of reserving the quota twice.
     - It checks the open upload count (at most 8, else `409 uploads.too_many_open`), the quota
       ([§ Quotas](#quotas)) and the free space (below), then inserts the `upload_sessions` row and creates the temp
       file. It answers `201 { status: "created", upload_id, offset: 0, chunk_size, expires_at }`.
   - **Free space.** The server counts the bytes still to come of every open upload of every user. When the free space
     of the data volume, less those bytes and less this upload, is below `GTT_MIN_FREE_BYTES`, the answer is
     `503 storage.disk_full` with `Retry-After: 600`. Parallel uploads therefore cannot fill the volume together.
2. **`PATCH /api/v1/uploads/{id}`** with headers `Upload-Offset: <n>` and `Content-Type: application/offset+octet-stream`
   (another type is `415 uploads.content_type`), and one chunk of at most `chunk_size` (4 MiB) as the body. Any length
   from 0 to `chunk_size` is accepted.
   - **The server reads the chunk first.** It takes a chunk slot, then reads the body into memory before it touches the
     database. Each replica has 32 chunk slots, and each user can hold at most 4 of them at once. A request that finds
     no slot within 5 s gets `503 uploads.busy` with `Retry-After: 1`. The row lock is then held only for the disk
     write, not while a slow client sends, and the slots cap the chunk memory at 128 MiB per replica.
   - In one transaction, the server locks the upload row (`SELECT … FOR UPDATE`). An upload that is not open is
     `409 uploads.not_open` (`details.status` is `failed`, `expired`, or `completed` for a `PATCH` of a finished
     upload). A `<n>` other than the current offset is `409 uploads.offset_mismatch`, with the real offset in `details`
     and in the `Upload-Offset` header. A chunk that would go past `expected_size` is `413 uploads.size_exceeded`. The
     lock makes two concurrent `PATCH` requests for one upload unable to interleave their bytes.
   - It writes the chunk at `received_size` and cuts the file to the new length, on the blocking pool. A crash between
     the write and the commit leaves extra bytes that the next write overwrites. A `PATCH` at offset 0 makes a missing
     temp file; at a later offset a missing file is a `500`.
   - **The locked part cannot be cancelled.** The part that holds the row lock (the checks, the write, the hash state
     and the commit) runs in its own spawned task, and the request only waits for it. A dropped request (the 30 s
     limit, a disconnect) therefore cannot release the lock in the middle of a write, so a stale write can never cut
     off a later chunk ([ADR 0066]).
   - **The hash state lives in the row.** The server loads the SHA-256 state from `upload_sessions.hash_state`, feeds it
     the chunk, and stores it back (the serialized state of `sha2`) with the new `received_size`, in the same
     transaction. Any replica can take the next chunk, a restart loses nothing, and completion never re-reads the file.
   - **The chunk that reaches the declared size completes the upload** in the same request. The answer is still `204`
     with `Upload-Offset`; on a hash mismatch it is `422 uploads.hash_mismatch`. Tus core has no completion step, so a
     tus client works unchanged, and a small file takes two requests instead of three.
3. **`HEAD /api/v1/uploads/{id}`** returns `Upload-Offset`, `Upload-Length` and `Cache-Control: no-store`. The client
   calls it to resume after a dropped connection. A `completed` upload answers with the offset equal to the length; a
   `failed` or `expired` one is `409`, as every `HEAD` answer without a body.
4. **`POST /api/v1/uploads/{id}/complete`**, for an upload whose last answer was lost. It is idempotent: a completed
   upload answers `{ blob_id }` again. An upload that has not received every byte is `409 uploads.offset_mismatch`.

An open upload past its `expires_at` counts as expired at once, before the job marks it: it does not count against the
limit of 8 or the quota, a repeated create does not answer it, and a `PATCH` or `/complete` marks it `expired`, deletes
its temp file and answers `409 uploads.not_open`.

Completion, at the last chunk or at step 4:

- The server finalizes the stored hash state and checks the SHA-256. On a mismatch it marks the upload `failed` and
  deletes the temp file. Hashing of a chunk runs on the blocking thread pool.
- **The length check.** Before it promotes the temp file, it checks that the file has exactly the declared length. A
  missing file or another length marks the upload `failed` and answers `422 uploads.hash_mismatch`: the bytes on disk
  are not the bytes that were hashed, and the client uploads the file again ([ADR 0066]).
- The quota check runs again, because an admin may have lowered the quota. Over it, the upload fails with
  `403 storage.quota_exceeded`. A completion that adds nothing, because the user stored the same hash meanwhile, skips
  the check.
- It runs `fsync` on the temp file, inserts the `blobs` row (`unreferenced_since = now`), renames the file to its blob
  path (same filesystem, so the rename is atomic), runs `fsync` on the folders, and commits. If the user stored the same
  hash meanwhile (another upload won), the temp file is deleted and the upload points at the existing blob.
- **No file is deleted after a failed commit.** A commit error can be ambiguous: the commit may have been applied before
  the connection dropped. A file without a row costs space for a day, until the orphan sweep removes it; a row without
  a file loses a save. So a failed commit keeps the promoted blob file, and a failed commit of a create keeps its temp
  file ([ADR 0066]).

Rules:

- A partial upload is never readable. Temp files are not reachable through any download endpoint.
- An upload expires 24 h after it was created, whatever its progress. Every 10 minutes a job marks the open uploads
  past `expires_at` as `expired` and deletes their temp files. Their reservations stop counting at once, because only
  `open` uploads count. The rows of finished uploads (`completed`, `failed`, `expired`) are deleted 7 days after their
  creation, so a desktop whose answer was lost can still ask `/complete` for that long.

### Quotas

Without limits, one account could fill the data volume ([ADR 0061], [ADR 0064], [ADR 0066]).

- Admins set per-user storage quotas on the admin pages. New users get the server-wide default
  `GTT_DEFAULT_QUOTA_BYTES` (default 10 GiB), whichever way they are created: setup, the env bootstrap, registration or
  an admin. Only an admin sets "unlimited" (`NULL`).
- **Used storage** is the size of all the user's blobs (also those that wait for GC) plus 256 bytes for each entry of
  each snapshot of the user, live or in the trash (`save_snapshots.file_count`, so no column is needed). The entries
  count because the database stores each one: a quota that ignored them would not bound what one user can store. A game
  with 100 000 files and 30 daily snapshots costs about 730 MiB of quota in entries, which is about the real cost of the
  rows and their indexes. **Reserved storage** is the declared size of the user's open uploads that have not expired.
  `GET /api/v1/me/storage` and the admin overview show the same numbers that the checks use.
- **The user lock.** Three places check the quota, each under the lock of the user's row, so parallel requests cannot
  each pass and together go over (`403 storage.quota_exceeded`, with `details: { quota_bytes, used_bytes, reserved_bytes }`):
  - the upload create: used + reserved + the new size must not exceed the quota
  - the upload completion (above)
  - the snapshot commit: used + reserved + 256 × the number of files of the new snapshot. A retry of a stored commit is
    answered before this check, because its entries are counted already.
- A lowered quota deletes nothing. It refuses new uploads and commits until the user is under it.
- **Existing users.** Before M7 users are created without a quota, so every existing user had `NULL`, which meant
  nothing because no one could set a quota. The migration `0003` sets every `NULL` quota to 10 GiB, the default of
  `GTT_DEFAULT_QUOTA_BYTES`. A migration cannot read the setting, so an operator with another default changes the
  quotas on the admin pages.
- A user can have at most 8 open uploads (`409 uploads.too_many_open`). One blob can be at most `GTT_MAX_BLOB_BYTES`
  (default 4 GiB).
- The server refuses new uploads when the data volume would be left with less than `GTT_MIN_FREE_BYTES` free (default
  2 GiB): `503 storage.disk_full` with `Retry-After: 600`.

### Snapshots

The desktop commits a snapshot only after all its blobs exist:

**`POST /api/v1/user-games/{id}/snapshots`**

```json
{ "client_snapshot_id": "…", "created_at": "…", "trigger": "auto",
  "files": [{ "path": "slot1.sav", "sha256": "…", "size": 1234, "mtime": "…" }] }
```

`trigger` is `auto`, `manual`, `pre_restore` or `cloud_restore`.

- **Commit slots.** The request takes a commit slot first. Each replica runs at most 8 commits at once, and each user
  at most 2. A commit that finds no slot within 5 s gets `503 snapshots.busy` with `Retry-After: 1`: a desktop waits
  and retries the same commit. Only then does the server read and parse the body (up to 16 MiB), so a replica holds at
  most 8 parsed manifests in memory ([ADR 0066]).
- **Idempotency.** `(device_id, client_snapshot_id)` is unique per device. A retry answers `200` with the stored
  snapshot as it is, also when it is in the trash. A new snapshot is `201`. A retry still needs a live user game of the
  caller in the path and a manifest that passes the checks below; it does not check the blobs again.
- **Checks, before any write.** The server runs the shared functions of `protocol` ([ADR 0059]), on the blocking pool.
  Any failure is `422 snapshots.invalid_manifest` with the reason and the index of the first bad file.
  - A manifest lists at most 100 000 files.
  - `created_at` is not before 2000-01-01 and at most 5 minutes ahead.
  - Every path is valid, and no two paths conflict (the rules below).
  - A snapshot with no files is valid: an empty save folder is a state the desktop can restore.
  - A hash that is not 64 lower-case hex digits is `422 validation.failed` with `files: validation.sha256_invalid`.
  - **The check is linear.** It keeps one folded key per file and compares borrowed slices, so its memory is
    proportional to the total path bytes. A naive version that copied every folder prefix of every path used about 4 GB
    for one 16 MiB commit ([ADR 0066]).
- **Quota.** Under the user's row lock, the commit checks the quota, counting 256 bytes for each file
  ([§ Quotas](#quotas)).
- **Blobs.** In the same transaction, the server locks the user's blobs that the manifest names (`FOR UPDATE`, in ID
  order, so two commits cannot deadlock), sets their `unreferenced_since` to `NULL`, and inserts the snapshot and its
  entries. The locked rows are the truth: a hash with no locked row is missing, and the answer is
  `422 snapshots.missing_blobs` with every missing hash once, in the order of the manifest. Hashes are looked up only
  among the caller's own blobs. A size that differs from the blob's is `snapshots.invalid_manifest` with
  `size_mismatch` and the index of the first such file. The lock order is the user's row, then the blob rows; blob GC
  skips locked blobs and never locks a user, so the order never inverts.
- After the commit, retention runs for that game in its own transaction. Its failure is logged and does not fail the
  commit.
- **Size limits.** `POST /api/v1/blobs:check` accepts at most 1 000 hashes per call and answers the missing ones. For
  each existing blob whose `unreferenced_since` is set, it sets that column to now (the grace period of
  [§ Versioning and deletion](#versioning-and-deletion)).
- **Path validation.** The rules are pure functions in the `protocol` crate (`validate_snapshot_path` and
  `check_manifest`), so the server refuses what the desktop refuses. A snapshot must restore on Windows, so the rules
  are Windows' on every platform. A valid path:
  - is not empty and is at most 1024 bytes long
  - is relative (does not start with `/`) and uses only `/` as the separator
  - contains no control character (Unicode `Cc`: `U+0000` to `U+001F` and `U+007F` to `U+009F`), no `\` and no `:` (on
    Windows, `:` opens an alternate data stream)
  - contains none of `< > " | ? *`, which Windows cannot store in a name (from `gtt-common` `v0.2.2`, [ADR 0067])
  - has no empty segment (`a//b`, `a/`)
  - has no `.` or `..` segment
  - has no segment that ends in a dot or a space
  - has no segment that is a Windows device name: `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0` to `COM9`
    and `LPT0` to `LPT9` (`COM0` and `LPT0` from `v0.2.2`), also with the superscript digits `¹`, `²` and `³` in place of 1 to 3. A segment is a device
    name when the part before its first dot, without trailing spaces, is one, in any ASCII case: `con`, `Aux.txt`,
    `COM1 .log`, `lpt¹.x`
  - has no segment that holds a look-alike traversal. Some Windows extractors convert names to the ANSI code page with
    "best-fit" mapping, which turns look-alikes into ASCII: `／` (U+FF0F), `⁄` (U+2044) and `∕` (U+2215) into `/`; `＼`
    (U+FF3C), `∖` (U+2216), `⧵` (U+29F5) and `﹨` (U+FE68) into `\`; `．` (U+FF0E) and `․` (U+2024) into `.`; `：`
    (U+FF1A) and `꞉` (U+A789) into `:`. The rule maps each segment, splits the result on `/` and `\`, and refuses the
    segment when a component is `.` or `..`, when the result holds a `:`, or when it starts with a separator. `．．`,
    `a／..／b` and `ａ：b` are refused; names that merely use a full-width slash, as Japanese names often do
    (`セーブ／1.sav`), pass ([ADR 0066])

  The desktop's walk and restore call the same functions and no rules of their own, so the desktop and the server
  refuse exactly the same paths ([ADR 0067], [desktop.md § Restore](desktop.md#restore)).
- **Path conflicts.** Within one snapshot, two paths conflict when they are equal after folding, or when one, folded, is
  a folder of the other (`save` and `Save/slot1`): no filesystem holds a file and a folder of one name, and Windows
  ignores case while macOS ignores Unicode normalization. Folding is canonical decomposition (NFD), then Unicode
  lower-casing, then composition (NFC), so `é` (U+00E9) and `e` + U+0301 are one name. The answer is `path_conflict`,
  with the index of the later of the two files.
- **Reads.** `GET /api/v1/user-games/{id}/snapshots` lists the live snapshots, newest first (by the client's time,
  ties by ID), in pages. `GET /api/v1/snapshots/{id}` returns the manifest, read in one `REPEATABLE READ` transaction,
  so a purge between the two queries cannot answer a snapshot without its files. The user game list gains
  `snapshot_count` and `latest_snapshot_at`, for the desktop's "Restore saves from an existing game?" step
  ([sync.md § Game mapping](sync.md#game-mapping)).

### Versioning and deletion

- Every snapshot is a version. Restoring an older snapshot never deletes newer ones.
- **The trash.** `DELETE /api/v1/snapshots/{id}` and retention set `deleted_at`. A snapshot in the trash is in no list
  but the trash, is not downloadable by the user (its manifest and archive are `404`), and still references its blobs,
  so it still counts against the quota. The trash list shows each snapshot with its game's display name and the time of
  its purge, in pages, the latest deletion first. A snapshot of a deleted user game is left out, as every route answers
  it `404`.
  - **Undelete** (`:undelete`) clears `deleted_at` and sets `save_snapshots.kept = true`. Retention never expires a
    kept snapshot; the user can still delete it. Without `kept`, the next retention run would put the snapshot straight
    back into the trash.
  - **Purge** (`:purge`) deletes a snapshot in the trash for good, so the user can free quota at once.
  - **The purge job** deletes the snapshots whose `deleted_at` is older than `GTT_TRASH_RETENTION_DAYS` (default 30).
  - Purging a snapshot deletes it with its entries (`ON DELETE CASCADE` on `save_snapshot_entries.snapshot_id`), and
    sets `unreferenced_since = now()` on each of its blobs that no other entry references. A delete, an undelete, a purge and the purge job on one snapshot take turns: each locks the snapshot row
    first.
- **Blob GC.** Blobs that no live or trashed snapshot references are deleted after a grace period ([ADR 0062]).
  Pictures are not blobs (S3), so GC has no picture check ([ADR 0081]).
  - **Grace period.** `blobs.unreferenced_since` is set when a blob is stored and when it loses its last reference.
    GC deletes only blobs whose `unreferenced_since` is more than 24 hours old. A client may be between upload and
    commit, and the grace period stops GC from deleting that blob under it.
  - **Telling a client that a blob exists refreshes the period.** `POST /uploads` with an `exists` answer and
    `blobs:check` set `unreferenced_since = now()` on each existing blob whose `unreferenced_since` is set. A blob that
    has been unreferenced for 23 hours would otherwise be deleted an hour after the client was told it need not upload
    it, and the commit would fail with `missing_blobs`.
  - **Locking.** GC selects candidates (`unreferenced_since < now() - 24 h`, partial index) with
    `FOR UPDATE SKIP LOCKED`, in batches of 100, then in the same transaction checks again that no entry references
    each one, and deletes the rows that pass, with the rows of the completed
    uploads that point at them. A blob that turned out to be referenced gets `unreferenced_since = NULL`. The file is
    deleted after the commit; a file that cannot be deleted is logged and left to the orphan sweep. A commit that locks
    a blob first makes GC skip it; GC that deletes a blob first makes the commit find no row and answer
    `missing_blobs`. A commit and GC therefore never both win. The foreign key from `save_snapshot_entries` to `blobs`
    is a last guard. A test runs a commit and GC at the same time on the same blob, in both orders.
  - The purge marks a blob that it finds unreferenced without locking against commits, so a commit that finishes at
    that moment can leave a referenced blob marked. This is harmless: GC checks the references again after it locks
    the row, and clears the mark.
  - **Cost.** GC reads only rows with `unreferenced_since` set (partial index). It does not scan every blob.
  - **Orphan sweep.** Once a day, files under `blobs/` that have no row, and files under `tmp/uploads/` that have no
    open upload, are deleted when they are older than 24 hours. A crash between a rename and a commit, a failed commit
    (above), or a crash between a row delete and a file delete, leaves such files. The age rule keeps the sweep away
    from a completion that is running.
- **Retention.** The server applies the same two policies as the desktop
  ([desktop.md § Retention](desktop.md#retention)): newest N and/or newer than X days, one policy for auto snapshots
  (`auto`) and one for manual snapshots (`manual`, `pre_restore` and `cloud_restore`). With one limit the rule has no
  effect; with neither, the policy expires nothing. The newest live snapshot of a game is never expired, and neither
  is a kept one (which still takes its place in the count of the newest N). The decision is a pure function in
  `protocol`, on `client_created_at` and the server's clock.
  - **Retention moves what it expires to the trash**, as a user delete does. It never deletes a snapshot for good.
  - **Where the policy comes from.** `games:resolve` and `:map` take an optional `retention` (both policies). The
    server uses it only when that call creates the user game. After that, the two sides are configured separately.
    A game mapped before M7 has the column defaults of `user_games`: auto keeps snapshots newer than 30 days, manual
    keeps everything.
  - **The web UI edits both policies** per game (`PUT /api/v1/user-games/{id}/retention`), with the desktop's ranges
    (newest N: 1 to 1 000; newer than X days: 1 to 3 650; `and` or `or`). With `dry_run: true` the server answers how
    many snapshots the new policies would move to the trash, and saves nothing. A save runs retention for the game at
    once, in the same transaction as the save.
  - **Runs:** after each commit (for that game), after a policy change, and in a daily job for every game that has live
    snapshots. Each run locks the `user_games` row, so two runs for one game take turns.
- **Jobs.** Every replica starts every job. Each run first takes a Postgres advisory lock for its job
  (`pg_try_advisory_lock`, one key per job) and skips the run when another replica holds it, so one replica runs a job
  at a time. The jobs are safe to run twice, but two replicas that sweep the same files only waste work. A failed run
  is logged and tried again at the next tick. The list is in [§ Deployment](#deployment).

### Downloads

- `GET /api/v1/snapshots/{id}/archive` streams the snapshot as a zip that is built on the fly ([ADR 0063]). It
  answers the live snapshot of one of the caller's games; a snapshot in the trash is `404`.
  - **The server writes the zip itself**, with the `stored` method, into a bounded channel that is the response body
    (`downloads/archive.rs`). There is no temp file and no blocking thread per download. [ADR 0063] named `async_zip`
    first; its amendment says why that library does not work. In its Zip64 mode it writes data descriptors with 4-byte
    sizes where the zip format asks for 8 bytes, and Info-ZIP's `unzip` 6.0 then refuses the archive as a possible zip
    bomb; its classic mode cannot write 65 535 entries or 4 GiB; and it cannot add the extended timestamp field.
  - Each entry is a local header, the bytes and a data descriptor with the CRC-32, so each file is read once.
  - An entry gets Zip64 fields only when its size or the offset of its header reaches `0xFFFFFFFF`; then its
    descriptor has 8-byte sizes. Every other entry has none, so all readers agree on each descriptor's length. The
    Zip64 end records are written from 65 535 entries, or when the central directory passes the 4 GiB limits.
  - Entry names are the snapshot paths (UTF-8, flag bit 11). The entry time is the file's `mtime`: the DOS time in UTC
    plus the extended timestamp field. Entries are regular files with mode `0644`.
  - A blob file that is missing, or whose length is not the row's, ends the stream with an error and a log line, and
    the connection is cut. The client sees a broken download, never a short zip or one with a wrong file in it.
  - **Archive cost.** The zip is not compressed. Save files are often compressed already, and compressing them again
    would make every download CPU-bound. A user can run at most 2 archive downloads at once, counted per replica
    ([ADR 0053]). A third gets `429 rate_limited` with `Retry-After: 5`. An admin's archive downloads count for the
    admin.
- `GET /api/v1/blobs/{id}` returns a single file of the caller's, for the desktop's restore. Ownership is the only rule:
  a blob that only trashed snapshots reference still downloads, because a restore from the trash needs it. It sends
  `Content-Length`, `Accept-Ranges: bytes` and an `ETag` that is the quoted SHA-256. One `Range: bytes=a-b` (or `a-`, or
  `-n`) answers `206` with `Content-Range`; an end past the file is cut to the file. A range that starts at or past the
  end, a suffix of 0 bytes, and any range of an empty file are `416 request.range_not_satisfiable` with
  `Content-Range: bytes */<size>`. Several ranges, another unit and a range that does not parse are answered as no
  range (`200` and the whole file). The desktop resumes a large restore download with one range; an archive download
  starts over. A user can run at most 8 blob downloads at once, counted per replica; a ninth gets `429 rate_limited`
  with `Retry-After: 5` ([ADR 0066]).
- Both endpoints check ownership and, for device tokens, `can_download`. The admin archive route needs the unlock
  ([§ Roles and permissions](#roles-and-permissions)).
- **Timeouts.** The 30 s request limit covers the work up to the response head (the database reads, and for a blob the
  opening of its file). The body then streams in chunks of up to 64 KiB through a channel of 4 chunks, and a client that
  takes nothing for 30 s loses it: the producer stops, and the server holds no file open and no task for it
  ([§ Security headers and request limits](#security-headers-and-request-limits)).
- **No inline rendering.** A save file can contain anything, including HTML or SVG, and it is served from the same
  origin as the web UI. Rendered inline, it would run as a script with the viewer's session cookie. The admin download
  path would turn this into stored XSS against admins. Both endpoints and the admin archive therefore send:
  - `Content-Type: application/octet-stream` (the archive uses `application/zip`)
  - `Content-Disposition: attachment; filename="…"; filename*=UTF-8''…`. The plain `filename` has only ASCII letters,
    digits, `-`, `_` and `.`; every other character becomes `_`, a leading `.` too, and it is at most 100 characters.
    `filename*` carries the real name, percent-encoded. A blob is named after its SHA-256. An archive is named
    `<game>-<YYYYMMDD-HHMMSS>.zip`, after the game's display name and the snapshot's time (the desktop's time, in UTC).
  - `X-Content-Type-Options: nosniff`
  - `Content-Security-Policy: sandbox`. The security header layer keeps this policy instead of replacing it with the
    site's. The site's policy allows scripts from the origin; `sandbox` gives the response a unique origin with no
    scripts, so even a browser that ignores `attachment` cannot run the file with the user's cookie.
  - `Cache-Control: no-store`, as on every `/api/` answer.

## Game identity

The SteamGridDB game ID is the identity anchor ([ADR 0005]).

- `games` is the canonical catalog: one row per real game. `game_external_ids` maps `(provider, external_id)` to it,
  and `provider = 'sgdb'` is the authoritative mapping.
- `user_games` is one user's view of a game, with that user's own display name. `user_games.game_id` is `NULL` while
  the game is not identified.
- `device_game_mappings` maps `(device_id, local_game_id)` to `user_games.id`.
- **Shared stats** ("others played this for X hours in the last 7 days") count only `user_games` that have a `game_id` and
  whose catalog row is verified. Unidentified games sync and back up normally, but they stay invisible to other users.
  The feed and public profiles also show identified games that are not verified, under the player's own display name
  ([ADR 0071]).
- **Creating catalog entries.** When a desktop sends an SGDB ID that the catalog does not have yet, the server creates
  the `games` row from SGDB metadata (name, release year).
  - With an SGDB key, the server looks the ID up first, and creates nothing if SGDB does not know it. A client then
    cannot fill the shared catalog with made-up IDs.
  - Without a key, the server cannot check the ID. It creates the row from the name the desktop sent, and leaves
    `games.verified_at` empty. Shared stats and rankings count only verified games.
  - With a key, a background job runs every hour and checks up to 50 unverified rows per run through the proxy cache.
    A row that SGDB knows is verified and takes SGDB's name and release year; each user's display name stays. A row
    that SGDB does not know stays unverified and is logged; admins merge such rows into the right one (S3, below;
    [ADR 0045], [ADR 0085]).
  - Each SGDB lookup of a new ID counts against the user's SGDB proxy limit; when it is spent, the row is made
    unverified, as without a key. Each user may add at most 200 new catalog rows an hour (burst 400); past that,
    `games:resolve` stops at the item and answers `429 rate_limited` with `Retry-After`, and `:map` answers the same.
    The items done before it stay done.
- **Admin merge** (S3, [ADR 0081], [ADR 0085], [ADR 0088]). An admin with `catalog.merge` merges a source game into a
  target game, for example a duplicate SGDB entry, or an unverified row into the right one. The target keeps its own
  name, release year and `verified_at`. A game into itself (`catalog.same_game`), or a game that is merged already
  (`catalog.already_merged`), is refused. The merge runs in one transaction, with the rows locked in the order of
  [ADR 0079]. A preview shows what the merge would do.
  - **The locks.** The two games are locked `FOR NO KEY UPDATE`, not `FOR UPDATE`: `FOR UPDATE` would also block the
    foreign-key checks of an insert that names the game, such as a rollup row of a session batch, and that batch can
    hold the user row that the merge waits for. `games:resolve` and `:map` take the game `FOR SHARE` first. When it
    turns out to be merged, they start again on the target. A snapshot commit and an admin unlock of a folded user
    game wait for the merge and then answer `404`.
  - **The redirect.** The source gets `merged_into_game_id = target`, and every row merged into the source is pointed at
    the target too, so a redirect is one step at most. `games:resolve` and `:map` follow it, and public reads treat a
    merged row as `404`. The source's external IDs move to the target. The verifier skips a game that another game is
    merged into, so a target keeps its own name.
  - **User games that only move.** A user game of the source, when the user has none of the target (or only a deleted
    one), gets the target's `game_id`.
  - **The fold.** When one user has a live user game of each game, the two become one. **The user game of the target
    survives**, whichever is older, with its display name and retention policies. The sessions, imported offsets, device
    mappings and snapshots (live, kept and in the trash) of the source's user game move to it, and so does a live
    session. When one device has a live session of both, the one with the later start stays (the target's, when both
    started at the same time), and a moved live session gets a `start` event, so a feed shows it under the target. The
    source's user game row is then deleted. **The admin unlocks of both user games are deleted**, so an admin unlocks
    the surviving game again, with the confirmation, to see what the fold moved into it. The fold cannot be undone.
    Retention may later move snapshots to the trash, where the user can restore them.
  - **The rollup.** Every user game whose `game_id` changed, and every surviving user game of a fold, is recomputed for
    every day, so overlapping time counts once ([§ Rankings](#rankings)).
  - **The audit entry** `catalog.merge`, with counts only: the users of a fold are not listed.
  - **The catalog list** (`GET /api/v1/admin/games`). `q` is trimmed and at most 200 characters, the cursor is opaque,
    and the folds of a preview are listed by username.
  - Example: Alice's laptop maps Hades to game A (40 h, 12 snapshots), her PC maps to the duplicate B (10 h, 3
    snapshots). After the merge of B into A she has one "Hades" of about 50 h with 15 snapshots, and both computers map
    to it.

- **The API.** `games:resolve` and `:map` (bearer) map a device's local games, and `GET /api/v1/user-games` lists the
  user's user games ([§ API routes (M6)](#api-routes-m6)). Replacing a mapping moves that device's sessions and
  imported offsets to the new user game.

The mapping flow during sync is in [sync.md § Game mapping](sync.md#game-mapping).

## Presence and public stats

- **Live session.** When a game starts, the desktop sends `PUT /api/v1/presence/{local_game_id}` with
  `{ started_at, visibility }` ([ADR 0072], [ADR 0075]). While the session runs, it sends the same call every 60 s: the
  start and the heartbeat are one idempotent call. When the session ends, it sends
  `DELETE /api/v1/presence/{local_game_id}`. A desktop sends presence only for a public run: a game whose session
  starts while the user is private sends no call at all, and a run whose user turns private gets one `DELETE` and
  nothing more ([ADR 0089]).
  - The server resolves the game through the device's mapping. A game without a mapping, or whose user game is
    deleted, is `409 games.not_mapped`. A device may have several games live. A user may have at most 16 live sessions;
    a 17th is `409 presence.too_many`. The limit is soft: the check runs under a shared lock on the user row, so starts
    that race from two devices can pass it by the number of racing writes.
  - A live session is a row in `live_sessions` with its own `id`. A heartbeat keeps the `id`. A `started_at` more than
    5 minutes in the future or more than 7 days old is `422`.
  - **Rate limit.** `PUT` and `DELETE` count against one limit per device and per replica: 30 at once, then one every
    2 s ([ADR 0053], [ADR 0079]). More get `429 rate_limited` with `Retry-After`. The desktop sends one call per running
    game a minute, and keeps the same limit itself.
  - **The desktop's presence** ([ADR 0090], [ADR 0091], [sync.md § Profile and settings](sync.md#profile-and-settings)).
    One task sends a `PUT` at the start of a public run and every 60 s, and a `DELETE` at its end. A run that starts
    while the user is private sends nothing, and turning private ends a public run's entry at once. Before its first
    `PUT` the desktop reads the privacy settings from the server. It sends nothing when `social` is `false`, or while
    session sync is **None**.
  - **Stale.** A job every 60 s, on one replica at a time, deletes the live sessions without a heartbeat for 180 s and
    sends an `end` event for each public one. The next heartbeat starts the session again with a new `id`.
  - Disabling or deleting a user, and revoking a device, delete the live sessions of that user or device and send the
    `end` events. Mapping a local game to another user game ends its old live session.
  - **Locks.** The `PUT` takes the user row `FOR SHARE`, then the device row `FOR SHARE` (so a revoke either commits
    first and deletes the row, or waits and then sees the device revoked), then the live session row, then writes and
    calls `pg_notify`, all in one transaction.
- **Visibility.**
  - Each user has a default visibility (`public` or `private`).
  - **Private session** mode, like Spotify's, overrides the default until the user turns it off. It can also expire
    after N hours (1 to 168). The user can toggle it in the web UI or in the desktop tray menu, and both stay in sync
    through the user's settings on the server (`GET` and `PATCH /api/v1/me/privacy`). The tray has one checkable
    **Private session** item: checking it sends `{ "mode": "on" }`, unchecking it `{ "mode": "off" }`, and a timed
    private session from the web UI shows as checked ([ADR 0089]).
  - **Private sessions are completely excluded** from everything other users see: live activity, profiles, public
    totals, shared stats and rankings. Only the user who played sees them, in their own stats.
  - **The server decides the effective visibility** ([ADR 0073]). The desktop may be offline, or up to 10 minutes
    behind on privacy settings. A stale `public` from the desktop must not leak a session that the user just made
    private on the web.
    - The user is private at a time when `default_visibility` is `private`, or `private_mode_until` is later than
      that time.
    - **Private-mode periods.** `private_mode_periods` records every span in which the user is private, whatever the
      reason: a private session, or a private default visibility. One function, under `FOR NO KEY UPDATE` on the user
      row, writes the table on every change of the settings. It reads the time after it holds the lock
      (`clock_timestamp()`, whole milliseconds, at least 1 ms after the start of the user's latest period), because
      the time that a transaction started can be earlier than a change that committed while it waited. A timed private
      session needs no job: its period already ends at `private_mode_until`.
    - For a synced `game_session`, the server stores `public` only if the desktop sent `public` and no period of the
      user overlaps the session. This looks at the time of the play, not the time of the sync. `sessions:batch` takes
      `FOR SHARE` on the user row first, so it and a privacy change serialize: no committed public session overlaps a
      period ([ADR 0079]).
    - Whenever the private span grows (a new period, or a period that gets a later end or none), the server also
      stores as `private` every public session of the user that overlaps the added span, recomputes the rollup of their
      days, and turns the live sessions private. Ending or shortening a period changes no stored session.
    - For presence, the stored visibility is `private` when the desktop sent `private`, when the user is private now,
      when a period of the user overlaps `[started_at, now]`, or when the row is already `private`. Once private, a
      live session stays private until it ends or goes stale. A desktop never sends `private`: it sends nothing for a
      private run ([ADR 0089]). The rule still holds for any client that does. The period rule also covers a row that went stale or was
      deleted by a remap: its next heartbeat cannot make a hidden session public again ([ADR 0079]). When the user
      becomes private, every live session of the user turns private in the same transaction, and the feed gets an `end`
      event for each public one.
    - A server upgraded from S1 keeps the privacy that users had: the migration `0004` gives each user who is private
      then a period from the upgrade ([ADR 0079]).
    - The public reads join `users` and keep only eligible users: active, not deleted, with no pending deletion and
      with `default_visibility = 'public'`. The feed also leaves out a user who is private now. A user with a private
      default appears nowhere: no feed, no profile (`404` for others), no ranking, no shared stats. A user in a
      private session with a public default keeps their profile and rankings, built from the play that was public.
- **Naming games.** The feed and public profiles show every identified game (`user_games.game_id` set), by the rule
  of [ADR 0071]: a verified game under the catalog name, an unverified one under the player's own display name for
  that user game. Every game on a server without an SGDB key is unverified, so it shows under the player's own name.
  An unidentified game is never shown to other users. Rankings and shared stats count only verified games.
- **Feed.** The web UI shows "now playing" for public live sessions, and a per-user public profile with their
  identified games and totals. It gets updates through Server-Sent Events (`GET /api/v1/presence/stream`). SSE works
  through simple proxies and over plain HTTP, and needs no WebSocket upgrade. `GET /api/v1/presence` answers the
  same list once.
  - **Events** ([ADR 0075]). The stream sends `retry: 5000`, then `event: snapshot` with the feed (one read of the
    database), then `start` and `end` events. A `start` carries the whole public entry
    (`LivePresence { id, user, game, started_at }`), and an `end` carries the `id` and the `user_id`. Only public
    entries of identified games become `start` events, and an `end` goes out only for an entry that the feed could have
    shown: when it ends, goes stale, turns private or its user stops being eligible. The device is never named. A
    game that is identified while it is live appears at the next snapshot.
  - **Fan-out.** A presence write calls `pg_notify` on the channel `gtt_presence` inside its own transaction, so the
    event goes out only if the write commits. Each replica has one listener on its own connection, outside the pool (a
    pool of one connection, `application_name` `gtt-presence-listener`), and publishes into its in-process
    `tokio::sync::broadcast` channel only what that listener receives, the replica that wrote included. One path
    serves one replica and many. An SSE connection never polls the database and never holds a pool connection while it
    waits.
  - Private sessions never enter the channel.
  - **The shared snapshot.** The listener connects with a backoff (1 s, doubling, at most 30 s). After each successful
    `LISTEN` it reads the feed once and sends that snapshot to every stream of its replica, because events may have
    been lost while it was away. When that read fails, the listener drops the connection and tries again with the
    backoff, and the streams keep what they have. A stream that lags behind the channel (capacity 1 024) reads and
    sends a snapshot of its own.
  - **A `start` can repeat an entry of the snapshot.** A write that committed before a stream subscribed can reach the
    listener after the snapshot was read. A client replaces an entry by its `id`. An `end` can name an entry that the
    client does not have; the client ignores it ([ADR 0079]).
  - **Lifetime.** A stream ends after 5 minutes, and the browser reconnects after the `retry` delay and gets a new
    snapshot. The stream checks the session and the permission only when it starts, so a revoked session or a disabled
    user keeps at most 5 minutes of the feed. Every stream ends when the server starts its graceful shutdown. A stream
    that opens during the shutdown gets `200` with an empty body.
  - **Limits and slots, per replica** ([ADR 0053]): at most 4 streams per user (`429 rate_limited`, `Retry-After: 5`)
    and at most 256 in all (`503 presence.busy`, `Retry-After: 30`). A slot is taken first, before the broadcast
    channel is subscribed and the snapshot is read, so no event falls between them. The slot lives in the task that
    produces the body (the producer), not in the body. It is free when the producer ends: at the lifetime, at the
    shutdown, or when the client goes. A client that never reads its body therefore cannot hold a slot past the
    lifetime, and a dropped body frees its slot at the producer's next step ([ADR 0079]). The archive and blob download
    slots work the same way. The request timeout covers the work up to the response head, not the body.
  - The stream sends a comment line every 25 s, so proxies do not close an idle connection, and the header
    `X-Accel-Buffering: no`, so nginx does not buffer it.
  - **Browser connection limit.** Over plain HTTP, browsers use HTTP/1.1, which allows only 6 connections per
    origin. With one stream per tab, a few open tabs would use them all up, and every other request from the UI would
    hang. The web UI therefore opens one stream per browser ([ADR 0078], [ADR 0079]). One tab is the leader, chosen
    among the tabs that show a page that needs the feed (a tab with no such page takes no part, so no message about
    interest is needed). Where Web Locks exist (a secure context: HTTPS or `localhost`), the leader holds the lock
    `gtt-presence-stream`. Otherwise it holds a lease in `localStorage`, written every 5 s, and another tab takes over
    when the lease is older than 15 s. The leader posts the whole list through `BroadcastChannel` after every change,
    and answers the `hello` of a new tab with it. When the browser gives up on the stream (`429` or `503`), the leader
    opens it again after 30 s. A logout closes the stream and clears the list in every tab. A tab checks the shape of
    every entry from the stream and from the channel and drops what does not match.
- **Social scope: global.** Any logged-in user on a server can see every other user's public data. GTT Cloud is
  meant for home servers, where the users usually know each other. There are no friends or follows.

### Rankings

Rankings compare users on one server:

- **Per game:** hours played in the last 7 days and all time, for each verified catalog game.
- **Overall:** total hours in the last 7 days and all time, over all games.

The weekly window is the last 7 UTC days: today and the 6 days before it ([ADR 0071]). The web UI calls it
**Last 7 days** ([ADR 0080]); the API calls it `week`.

The routes are `GET /api/v1/rankings?window=week|all_time&game_id=&by=total|tracked`,
`GET /api/v1/games/{game_id}/stats` (the number of players and their summed seconds by source, for a verified game,
with no names) and `GET /api/v1/users/{id}` (the public profile) ([ADR 0072], [ADR 0076]). `window` is required and
`by` is `total` when missing. A `game_id` that is not a verified catalog game, or a catalog row that was merged into
another, is `404`; on the stats route too.

What counts ([ADR 0010]):

- Every source counts: tracked, manual and imported. The server does not try to tell real playtime from made-up
  playtime. It makes sure honest data is not counted twice, and shows where the time came from.
  - Weekly rankings count everything with a date: tracked sessions, manual sessions and the imported v2 last session.
  - All-time rankings also count the imported offsets (`imported_offsets`), but only when the user's default
    visibility is `public`. Offsets have no date, so they never count in weekly rankings.
- Overlapping time counts once. Within one user game, the server merges overlapping sessions from all devices and
  all sources. The overlap goes to one source, in this order: tracked, manual, imported. Different games running at
  the same time still each count.
- The same v2 data imported on two PCs counts once
  ([sync.md § Sessions](sync.md#sessions)).
- Only public sessions count, and private sessions never do.
- Unidentified games count only in the overall rankings, never in a per-game one.
- Only catalog games with `verified_at` set count in per-game rankings.

How rankings show it:

- Each entry shows one total, and a breakdown on hover, for example "212 h: 169 h tracked, 3 h manual, 40 h
  imported".
- The leaderboard and the game pages have a "tracked only" toggle, which ranks by tracked time alone.

Who appears:

- Every user whose default visibility is `public` appears in rankings automatically. There is no separate opt-out.
  A user who does not want to appear sets their default visibility to `private`, and then appears in no ranking.
- A disabled or deleted user appears in no ranking and in no public total ([ADR 0056]).
- A user appears in a ranking only with at least 1 minute of the ranked value in that ranking's window, for that game
  in a per-game ranking (so with `by=tracked`, tracked time only). This keeps out launches that crashed at once and
  matchers that fired by mistake. The same floor decides who counts as a player in the shared stats of a game.

How rankings are computed:

- Rankings read from the rollup table `user_game_daily_totals` ([ADR 0055]). It holds, per user game and UTC day, two
  sets of seconds for each source, after overlaps are merged: `public_*` (public sessions only) and `all_*` (every
  visibility). Rankings, profiles and public totals read only `public_*`, and a test fails when one of their queries
  names an `all_*` column. The user's own all-time totals (`GET /api/v1/stats/games`, `GET /api/v1/user-games/{id}`)
  read `all_*` and add the imported offsets. `GET /api/v1/stats/daily` keeps reading sessions, because it splits days in
  the browser's time zone.
- One recompute function writes the table. Every write path calls it, in its own transaction, for each UTC day that it
  changes: a session insert or tombstone, a private-mode period that changes a session's visibility, an identify or
  map, the catalog merge and the purge of a deleted user. It does not just add one session's length, because overlaps
  must be merged. It locks the user game row (`FOR NO KEY UPDATE`), reads the sessions of that user game that overlap
  the day, merges their intervals and rewrites the day's row, both sets at once. Sessions are at most 7 days long, so
  `started_at > day_start − 7 days` bounds the scan on the `(user_game_id, started_at)` index. A day that a session
  overlaps by less than a second keeps a row with 0 s.
- **Counting rules of the rollup** ([ADR 0079]). `all_session_count` counts each session on the UTC day it starts, and
  seconds are rounded down per day, so an all-time total can differ by less than a second a day from one merged over all
  time. A profile, a ranking or the shared stats never read `all_session_count`.
- **Lock order.** Every write path takes its locks in one order: the user row, then `game_sessions` rows in ID order,
  then `user_games` rows in ID order (the rollup), then `live_sessions` rows in ID order. `sessions:batch` and a
  presence
  write take `FOR SHARE` on the user row first; a privacy change takes `FOR NO KEY UPDATE`. `:map` to a user game checks
  the target again under `FOR NO KEY UPDATE` after it moved the sessions, instead of locking it first. Device
  succession moves sessions in ID order too ([ADR 0079]).
- **Drift.** A consistency test runs every write path on random sessions and compares each row with a fresh
  computation. `cloud-server rebuild-totals [<email-or-username>]` recomputes every row, or one user's, from the
  sessions; it is safe while the server runs ([§ Deployment](#deployment)).
- A weekly ranking sums the last 7 UTC days, at most 7 rows per user game. An all-time ranking sums the rollup plus
  the offsets. Neither ranking scans every `game_sessions` row, so the cost does not grow with years of history.
- **The cache** ([ADR 0076], [ADR 0079]). One cache per replica, in memory, keyed by `(window, game)`, for 5 minutes.
  A week entry also expires when the UTC day changes, because its window moved. It holds the sums per user with their
  sources, before eligibility. When an entry has expired, the first request computes it and the others wait for that
  result (one computation per key at a time). A failed computation is not cached. Entries are never evicted: a replica
  holds 2 for the overall ranking and 2 for each verified game that someone has looked at.
  - Eligibility is read fresh on every request (one query of the eligible users among the cached IDs, which also gives
    their current names) and applied after the cache. The floor of 1 minute and the ranks are computed after that. A
    user who turns private, or is disabled, disappears at once.
  - A ranking answers the first 100 entries and, when the caller is eligible and ranked below them, the caller's own
    entry as `me` (else `me` is `null`). Ties share a rank (1, 1, 3). Within a tie the order is the lower-cased
    username, then the username, then the ID. The list stops at exactly 100, even inside a tie.
  - The shared stats of a game read the ranking cache of both windows, so they are as old as it. Profiles are not
    cached.
  - **Profiles.** An eligible user has a profile. Any other user, a disabled one, one with a pending deletion, a
    tombstone or one with a private default, is `404`. The one exception is the caller's own profile while the caller
    is active and has a private default: it shows the public numbers as stored, with `visible_to_others: false` and no
    `now_playing`. A profile lists the identified games that have public time or an offset, the most played (all time,
    every source) first, then by name, then by catalog ID. Its totals also count the unidentified games.
  - The public queries live in their own modules (rankings, shared stats, profiles, the feed, and the API handlers of
    the public routes and of presence). A unit test reads their source text and fails when `all_` appears in it, so a
    query built at run time cannot step around it. Only the wire name `all_time` is allowed, and a second test fails
    when a file of the folder is missing from its list.

## Profile pictures

S3 built profile pictures: [ADR 0081] decides what they are, [ADR 0082] the routes, [ADR 0083] how the server builds
them and [ADR 0088] how the conversion is made safe. A user without a picture shows the initials in the web UI.

- **A picture is not a blob.** It is not in the blob store and not in the user's quota. Each picture is a row in
  `profile_pictures`, and `users.profile_picture_id` points to the current one, with `profile_picture_updated_at`
  ([cloud-schema.md](../data/cloud-schema.md)).
- **Inputs.** JPEG, PNG, WebP and SVG, up to 10 MiB (an SVG up to 1 MiB). The `Content-Type` must be `image/jpeg`,
  `image/png`, `image/webp` or `image/svg+xml`, and the bytes of a raster must match it. AVIF, GIF and every other
  format are refused (`415 pictures.unsupported_type`).
- **Conversion.** The server converts every input and keeps no original. The upload may carry a square crop (`x`,
  `y`, `size`, in pixels of the image as shown, after the EXIF rotation; the server maps it through the orientation of
  every format that has one). A crop that reaches past the image is moved and shrunk into it. Without a crop (the
  desktop's sync of its own picture, which is square already, or an SVG that the browser reports no size for), the
  server takes the centred square. A picture set on the desktop carries the crop of its crop step ([ADR 0089]). It scales the
  square to 512 pixels with Lanczos3, and the 256, 128 and 64 pixel sizes from the 512 one, on premultiplied alpha, so a
  transparent edge gets no dark fringe. It encodes each size as lossy WebP with `libwebp` (quality 80, with alpha).
  Quality may be a little lower than the input: a picture is never shown large. Metadata is not kept.
  - **A worker process** ([ADR 0088]). Every conversion, raster or SVG, runs in a child process: the server binary
    starts itself with the hidden command `convert-picture` ([§ Deployment](#deployment)). Neither the decoders nor
    `resvg` can be cancelled, and only a process can be killed and limited in memory. The child sets `RLIMIT_CPU` to
    10 s (hard limit 11 s), `RLIMIT_AS` to 1 GiB, `RLIMIT_NOFILE` to 8, and `RLIMIT_CORE` and `RLIMIT_FSIZE` to 0. It
    reads one request on stdin and writes the four WebP files on stdout. The protocol is binary, versioned by the
    magic string `GTTPIC1`, and every length is checked: the input at most 10 MiB, each file at most 2 MiB. The parent
    starts the child with an empty environment and `/` as its folder, kills it after 10 s of wall-clock time, and
    frees the conversion slot only when the child has ended, also when the request went away. A child that is killed,
    exits with an error or answers what does not parse gives `422 pictures.invalid`.
  - **Slots.** At most 2 conversions run at once per replica. A request that finds no slot within 10 s gets
    `503 pictures.busy`. So an upload holds a slot, and a core, for about 11 s at most, and uses at most 1 GiB.
  - **Decompression bombs.** A small file can declare gigabytes of pixels. A small parser of our own reads the sides of
    a PNG, JPEG or WebP before any decoder runs, and the server refuses anything above 8192×8192, or of 0. The worker
    then decodes with `image::Limits` set (8192 a side, 320 MiB of allocation). An animated PNG or WebP gives its
    first frame. The crop is a view of the decoded image, scaled straight to 512 pixels in the decoded pixel type;
    the orientation and the RGBA conversion run on the 512 pixel image, so the large image is never copied, rotated or converted whole. An
    8192×8192 baseline JPEG peaks at 266 MiB. The largest 16-bit PNGs are over the allocation limit and are refused.
  - **SVG is untrusted.** The server rasterizes it (`resvg`, built without text, so there is no font database) with no
    script, no external resource (not a file, a URL or a `data:` URL) and no fonts. It refuses a DOCTYPE and more than
    64 levels of nesting. It counts elements three times and refuses more than 10 000 each time: the XML as written;
    the XML with every `<use>` replaced by its target (a `<use>` inside what it refers to is refused too, because
    `usvg` took seconds only to parse such an input); and the nodes of the `usvg` tree, with the copies of `<use>`, clip
    paths, masks, patterns and filter primitives. Only the crop square is rendered, straight into a 512 by 512 pixmap.
    An SVG under every limit may still use most of its 10 s of CPU; that is accepted.
- **Files and rows.** The files are `<data>/avatars/<user_id>/<picture_id>/{512,256,128,64}.webp`, with folders `0700`
  and files `0600`. An upload writes the four files into `tmp/avatars/<picture_id>/`, renames the folder into place and
  then, in one transaction, deletes the oldest picture that is not current while the user has 5 or more, inserts the
  row and makes it current. A crash leaves a folder for the sweep. A picture row whose file is missing is served as
  `404`. `profile_picture_updated_at` is the database's
  clock at the change and always later than the value before, so last write wins across devices.
- **History.** The server keeps at most 5 pictures of a user, the current one included. The user can pick a previous
  picture to make it current again, and delete any picture of the history.
- **Removal.** The user can remove the current picture. The user then has none, and the web UI shows the initials. The removal is a
  change with its own `profile_picture_updated_at`, so it syncs like an upload. The removed picture stays in the history
  until it is pushed out or deleted.
- **Serving.** `GET /api/v1/pictures/{picture_id}/{size}` (sizes 64, 128, 256, 512) serves the file to its owner, and
  to every logged-in user (a cookie session) while it is the current picture of an active user: not disabled, no
  pending deletion, not a tombstone. No privacy setting is checked: every logged-in user sees every user's current
  avatar. The history is the owner's only. Every other case is `404`. The headers are `Content-Type: image/webp`,
  `X-Content-Type-Options: nosniff`, `Content-Security-Policy: sandbox` and
  `Cache-Control: private, max-age=31536000, immutable`: the bytes behind a picture ID never change. A browser can
  show a removed picture from its cache until the cache drops it; lists stop naming it at once.
- **Sync with the desktop** (built in S3 on the server and in D2 on the desktop; the desktop checks
  `server-info.pictures`, [ADR 0089], [ADR 0090], [ADR 0091]). The desktop has a picture section with **Change…** (a native file
  picker and a crop step, as in the web UI), **Remove** and the history. A change goes to the server at once, through
  the `profile.update` outbox when the server cannot be reached. On every sync the desktop reads
  `GET /api/v1/me/pictures` and compares `updated_at` with its own time of change, `local_users.avatar_updated_at`.
  The later one wins: it downloads `GET /api/v1/pictures/{current}/512`, or uploads with `POST`, or removes with
  `DELETE /api/v1/me/pictures/current` ([sync.md § Profile and settings](sync.md#profile-and-settings)). The desktop
  stores its local picture in `local_users.avatar_path`. A picture may be an SVG: the desktop rasterizes it with `resvg` to show the crop step, and uploads the original, which the server converts again. A picture change writes no audit row.
- **Purge and sweep.** The purge of a deleted user deletes `avatars/<user_id>/`, clears `profile_picture_id` and
  `profile_picture_updated_at` and deletes the user's `profile_pictures` rows. The daily orphan sweep also deletes
  picture folders without a row, empty user folders and folders under `tmp/avatars/`, each when older than 24 hours
  ([§ Versioning and deletion](#versioning-and-deletion)).

## SteamGridDB proxy

When an admin sets `GTT_SGDB_API_KEY` (1 to 128 ASCII letters and digits, or `GTT_SGDB_API_KEY_FILE`), the server
proxies a small subset of the SGDB API to authenticated users, by cookie or bearer token, and `server-info.sgdb_proxy`
is `true`. Without a key every proxy route answers `404 sgdb.disabled`.

| Route                                                         | Milestone |
|---------------------------------------------------------------|-----------|
| `GET /api/v1/sgdb/search?term=`                               | M6        |
| `GET /api/v1/sgdb/games/{sgdb_id}`                            | M6        |
| `GET /api/v1/sgdb/games/{sgdb_id}/assets?kind=icon\|hero`      | S3        |
| `GET /api/v1/sgdb/games/{sgdb_id}/assets/{asset_id}/image`    | S3        |
| `GET /api/v1/sgdb/games/{sgdb_id}/image?kind=icon\|hero`       | S3        |
| `GET /api/v1/admin/sgdb` (`server.settings`, cookie)          | S3        |

M6 builds search and game lookup, with the Postgres cache, single-flight and the limits below ([ADR 0046]). The catalog
uses the lookup to check an SGDB ID ([§ Game identity](#game-identity)). S3 added the asset and image routes, the image
cache on disk and the admin's status view ([ADR 0084], [ADR 0088]). Both M6 routes answer
`SgdbGame { id, name, release_year?, verified }` (a list for search). The kind is `icon` or `hero`: there is no `grid`.
The asset list answers `SgdbAssets { assets }` with the ID, kind, size and MIME type of each asset, and never its
URL. Only PNG, JPEG and WebP assets are listed; an ICO icon is left out. The best-image route picks the best icon or
hero of the cached list (`sgdb::select::best_icon` and `best_hero`) and serves it like the image route.

The image endpoint takes an asset ID, never a URL. The server finds the image URL in its own cached response for
that game's assets, and fetches only that URL. A client therefore cannot point the server at internal addresses
(SSRF). An endpoint that takes a URL and checks it against a host allowlist would have to get URL parsing, redirects
and DNS rebinding right every time. An asset ID that is in no cached list of that game is `404`.

Rules:

- **Cache.** Responses are cached in Postgres, and images on disk, with a TTL (default 7 days). One SGDB request then
  serves every user.
  - The keys are `search:<term>` (trimmed, NFKC, lower-cased), `game:<id>` and, from S3, `assets:<sgdb_id>:<kind>`.
    "SGDB does not know this ID" is cached for 1 day. Upstream errors are not cached.
  - When several requests miss the cache for the same key at once, they share one upstream request (single-flight).
  - A daily job deletes expired rows (index on `sgdb_cache.fetched_at`).
  - **The image cache** (S3). The table `sgdb_images` has one row per asset ID (game, kind, format, size,
    `storage_key`, `fetched_at`, `last_used_at`). The file is `<data>/sgdb-images/<k0k1>/<storage_key>`, a random UUID
    as in the blob store, written to `tmp/sgdb/` first, synced and renamed, and shared by every replica. A row older
    than the 7-day TTL is a miss. A hit sets `last_used_at` when it is more than an hour old. A row whose file is
    missing or has the wrong length is deleted and fetched again. A miss goes through single-flight per asset ID and
    the global upstream limit. The `sgdb` crate checks the host allowlist, the `Content-Type`, the magic number and the
    10 MiB cap. A replica that loses an insert race serves the bytes it fetched and deletes its own file.
  - **Size cap and eviction.** `GTT_SGDB_CACHE_MAX_BYTES` (whole bytes, at least 16 MiB, default 2 GiB). After an
    insert puts the total over the cap, the server deletes the least recently used rows until the total is at most
    90 % of the cap, under a transaction-level advisory lock on the key `PREFIX + 8`, so that two replicas do not evict
    at once; an eviction waits for the lock. It deletes the files after the commit. An hourly job does the same. It is
    a plain interval task and not a `run_once` job, because a session lock on the same key would make the eviction
    wait for its own job. The orphan sweep deletes files without a row, and temp files, in `sgdb-images/` and
    `tmp/sgdb/` ([§ Deployment](#deployment)).
  - **Serving.** The bytes are served as fetched, with no re-encoding: only PNG, JPEG or WebP, with the exact
    `Content-Type` that the `sgdb` crate found in the bytes, `X-Content-Type-Options: nosniff`,
    `Content-Security-Policy: sandbox` and `Cache-Control: private, max-age=86400` (marked cacheable, see [§ Security headers](#security-headers-and-request-limits)). A hit is streamed from its file, after its length is checked
    against the row, with the 30 s stall rule of the downloads ([ADR 0063]), so an image costs no memory per request
    beyond the stream's buffers ([ADR 0088]).
- **Upstream requests** go through the `sgdb` crate's `SgdbClient`, as on the desktop. They use HTTPS only and follow
  no redirects. They time out after 10 s, and stop reading after 10 MiB.
- **Rate limit.** Requests are rate-limited per user: 30 a minute, burst 10 (`429 rate_limited`). The proxy never
  serves unauthenticated requests, so the server cannot become an open proxy for the admin's key. The catalog's
  lookups of new SGDB IDs count against the same limit; when it is spent, the catalog row is made unverified instead
  of a lookup ([ADR 0045], [ADR 0046]).
  - From S3, an asset list or an image counts against the user's limit only when it goes upstream (a miss). A cache hit
    costs nothing. Each upstream call, a list or a download, costs one unit: an image request that needs two lists and
    the download costs three. A refusal half way is `429 rate_limited`, and the lists fetched before it stay cached.
    Search and game lookup keep counting every request.
  - A global upstream limit (default 2 requests per second) keeps the admin's key under SGDB's own limits, whatever
    the number of users. A request that would wait more than 5 s gets `503 sgdb.busy` with `Retry-After`. A failed
    upstream request is `502 sgdb.upstream_failed`.
  - Search terms have 1 to 100 characters after trim.
- **Admin status** (S3). `GET /api/v1/admin/sgdb` (`server.settings`) shows whether a key is set; the
  `sgdb_cache` rows by kind (search, game, assets, not found); the image cache's files, bytes, cap and oldest
  `last_used_at`; this replica's counters since its start (upstream requests, failures, refusals for the upstream
  limit, the time of the last failure); and the numbers of verified and unverified catalog games. The counters are per
  replica. SGDB's own `429` and a downloaded ICO count as upstream failures.
- **Fallback order on the desktop:** the connected cloud proxy first, then the user's own key, then no SGDB.
  The desktop reads the asset list of a kind, picks the best asset with `sgdb::select`, and downloads it through
  the image route ([ADR 0090]). An icon through the proxy is PNG, JPEG or WebP.

## Web UI

The web UI is a Vue SPA with the same tooling and `@gtt/ui` package as the desktop.

- **User pages:**
  - dashboard
  - games and stats (M6)
  - sessions (M6)
  - saves: browse snapshots, download as zip, delete, trash, retention (M7, built, [ADR 0065])
  - devices: rename, permissions, revoke (M6)
  - profile and avatar (the picture section: S3, built)
  - privacy: default visibility, private session (S2, built)
  - public feed, user profiles and rankings (S2, built)
- **Account pages (M5):** setup, login, register (open mode and invite), the forced password change, and the profile
  (display name, password change, active web sessions with revoke) ([ADR 0041]).
- **M6 pages** ([ADR 0048]): games (`/games`, `/games/:id`), sessions (`/sessions`), stats (`/stats`) and devices
  (`/devices`), plus the consent page of desktop pairing (`/oauth/authorize`). Games, sessions and stats are read-only;
  only the devices page writes (rename, the upload and download toggles, revoke with a confirmation). Stats are totals
  per day, week or month that the server computes in the browser's IANA time zone (`tz`), with the DST rules of
  [ADR 0022], from `game_sessions` ([ADR 0098]); since S2 the all-time totals read the rollup ([ADR 0055]). The user's own
  totals count every visibility, with overlaps merged across devices and sources ([§ Rankings](#rankings)), plus the
  imported offsets in the all-time total. The server uses `jiff` with its bundled time zone database, because the image
  has no `/usr/share/zoneinfo`. `/` goes to `/games`.
- **M7 pages** ([ADR 0065], [ADR 0066]), built in S1. The pages read and write with the cookie only:
  - **Saves** (`/saves`), a new entry in the navigation: the user's storage use against the quota
    (`GET /api/v1/me/storage`; a bar, the reserved bytes of uploads in progress, and a note that the trash counts too)
    and the games that have snapshots, newest first, each with its snapshot count and the time of its newest snapshot.
    There is no size per game: the user game type has none, and the page adds no request for it ([ADR 0065] planned
    one). A link goes to the trash.
  - **A game's saves** (`/saves/:userGameId`): the snapshots, newest first, in pages ("Load more"), with time, trigger,
    device (or "Deleted device"), file count, size and a "Kept" mark. Each row opens its file list (the manifest) and
    has **Download zip** and **Delete** (moves to the trash, after a confirmation that says so). The game page
    (`/games/:id`) links here ("Saves of this game"). An unknown game, or another user's, shows the not-found page.
  - **Retention**, a section of the game's saves page: "Keep the newest [N] snapshots [and | or] snapshots newer than
    [X] days", once for automatic and once for manual snapshots; an empty box is no limit. **Save** first asks the
    server with `dry_run`; when snapshots would move to the trash, a confirmation names the number. After a save that
    moved some, the snapshot list loads again.
  - **Trash** (`/saves/trash`): the snapshots in the trash, in pages (the same `before` and `limit` paging as the
    snapshot list), with their game, the snapshot's time, size, the time it was deleted and the time it will be purged,
    and **Restore** (brings it back as a kept snapshot) and **Delete permanently** (with a confirmation that says it
    cannot be undone).
  - **Downloads** are a plain link to the archive route. The browser saves the stream with its own progress and the
    page never holds the zip in memory. The cookie is sent because the link is on the same origin. A download that
    fails half way is the browser's to retry.
  - **Admin storage** (`/admin/storage`, `storage.view`): the free space of the data volume, the total used and
    reserved bytes, and every user with usage, reserved bytes, quota (or "Unlimited") and snapshot counts (live and in
    the trash), largest first. A user who may also read saves (`files.read_any`) gets a **Saves** link on each row to
    the user's saves page, because an admin without `users.manage` cannot reach the user list that has the other link.
  - **Admin user page** (`/admin/users`): each row shows the usage and has a quota field in GiB with an **Unlimited**
    box (shown for an admin with `storage.view`), and a **Saves** link (for `files.read_any`).
  - **Admin save access** (`/admin/users/:id/saves`, `files.read_any`): the user's games with their snapshot counts,
    size and newest snapshot, without an unlock. **Open saves…** opens a dialog that explains the audit entry and asks
    for `<username>/<game display name>`; the button stays disabled until the text matches exactly. After the unlock,
    the page lists the game's snapshots (the trash included, marked), in pages, their file lists and **Download zip**,
    with the time left on the unlock. When it runs out, or the server says it has ended, the page goes back to the
    dialog.
- **Admin pages:** users (create, disable, roles, password reset), invites and registration mode come with M5. Storage
  usage per user, quotas and save access with the confirmation string come with M7. The audit log view, SGDB proxy
  status and catalog merge come with S3 (built, below). Deleting a user with its cancel ([ADR 0056]) is built in S2.
- **M8 pages, S2** ([ADR 0078], [ADR 0079]), built. The pages **Now playing**, **User profile** and **Rankings** need
  `stats.view_public`: the navigation hides their links without it, and the router sends a user without it to the
  profile page. The same goes for the shared stats and the ranking on the game page and for the link to the own public
  profile. The **Privacy** page needs no such permission.
  - **Privacy** (`/privacy`, in the navigation): the default visibility (it saves at once), and the private session
    with its state
    ("Off", "On until you turn it off", "On until 18:30") and the buttons **For 1 hour**, **For 4 hours**,
    **Until I turn it off** and **Turn off**.
  - **Now playing** (`/feed`, in the navigation): the public live sessions, newest start first, with the player (a
    link to the profile), the game and the time played so far, updated live from the one stream of the browser
    ([§ Presence and public stats](#presence-and-public-stats)). Until the first list comes, the page shows one read of
    `GET /api/v1/presence`.
  - **User profile** (`/users/:id`): the name, the time on the server, now playing, the totals of the week and of all
    time with the breakdown, and the games. An unknown or hidden user shows the not-found page. The own profile, when
    others cannot see it, says so and links to the privacy page.
  - **Rankings** (`/rankings`, in the navigation): overall, with **Last 7 days** ([ADR 0080]) and **All time**, and
    a **Tracked only** toggle (a row then shows its tracked time). The breakdown by source is in the row's tooltip and
    in text for screen readers. The caller's own entry is marked, and shown below the list when it is not in the first
    100.
  - **Game page** (`/games/:id`): for an identified game with a verified catalog row, the shared stats ("N players,
    X h in the last 7 days") and the game's ranking with the same toggles.
  - **Delete account**: the profile page has it, behind the current password. It says that the account is disabled at
    once and removed after 30 days, and that an admin can stop it until then. After it, the page goes to the login
    page. The profile page also links to the user's public profile.
  - **Admin users page**: **Delete** opens a dialog that asks for the username; the button stays disabled until the
    name matches. A user whose deletion is pending shows "Deletion pending, purged on …" and **Cancel deletion**.
    **Enable** is not offered for that user.
  - **Avatars**: S3 replaced the circle with initials by `UserAvatar` (below).
- **M8 pages, S3** ([ADR 0087], [ADR 0088]), built.
  - **Profile picture.** The profile page has a **Picture** section, shown only when `server-info.pictures` is `true`:
    the current picture (or the initials), **Upload a picture…**, **Remove picture**, and the history of up to 5
    pictures, each with **Use this picture** and **Delete**. **Upload** opens a file picker for `.jpg`, `.jpeg`,
    `.png`, `.webp` and `.svg`. The page refuses a file over 10 MiB or of another type before it sends anything, then
    shows a **crop step**: the image with a square frame that the user moves and resizes (mouse, touch, and the arrow
    keys, with **Shift** for the size; the frame is at least 32 pixels), and a round preview. **Save** sends the file
    with the square in the image's own pixels. The upload's `Content-Type` comes from the file's extension. When the
    browser reports no size for an SVG, the page sends no crop, and the server takes the centred square. The browser
    shows the image from an object URL (`blob:`) in an `<img>`, never as inline markup, so an SVG runs no script in the
    page; the CSP allows `blob:` images for this ([§ Security headers](#security-headers-and-request-limits)).
    **Delete** asks for a confirmation; deleting the current picture says that the user then has no picture.
  - **Avatars.** One component, `UserAvatar`, shows the picture of the size that fits (64, 128 or 256) from
    `GET /api/v1/pictures/{id}/{size}`, with `loading="lazy"`, and the initials of the display name (or the username)
    when the user has no picture or the image fails. The image has an empty `alt`, because the name is always next to
    it. It shows in the header, the feed, profiles, rankings and the admin users list.
  - **SGDB images.** When `server-info.sgdb_proxy` is `true`, a game with an SGDB ID shows its icon
    (`GET /api/v1/sgdb/games/{sgdb_id}/image?kind=icon`) in the games list, the feed, profiles and the game page, and
    the game page shows its hero as a banner. Without the proxy, or when an icon fails, an empty box of the same size
    stays, so the layout does not move. A missing hero shows nothing, not an empty box: a gap at the top of the game
    page helps nobody.
  - **Admin SGDB** (`/admin/sgdb`, `server.settings`): the status of [§ SteamGridDB proxy](#steamgriddb-proxy), a note
    that the counters are this replica's, and **Refresh**.
  - **Admin catalog** (`/admin/catalog`, `catalog.merge`): the catalog list with a search box and **Unverified only**,
    each row with its SGDB IDs, verified mark and number of players, in pages. **Merge into…** picks the target from the
    same search. The page then reads the preview and shows a confirmation that names both games, the number of user
    games that move, and each user whose two games are folded, with the name that stays. It says that the merge cannot
    be undone and that retention may then move snapshots to the trash. **Merge** is the only button that writes.
  - **Admin audit log** (`/admin/audit`, `audit.read`): filters (user, from and to dates in the browser's time zone,
    action, target type) that **Apply filters** applies. The page keeps them in the URL's query with
    `history.replaceState`, because the router of `@gtt/ui` has no query support. The entries come newest first with
    **Load more**, the details as a list of keys and values, "deleted user" and the ID for a purged user, "system" for
    an entry without an actor, and **Export CSV**, a plain link to the export with the same filters.
  - The admin navigation shows each page only with its permission, and the router sends a user without it to the
    profile page.

## Deployment

The server lives in its own repository, `gtt-server`, with its own version line from `1.0.0` ([ADR 0054], [ADR 0057]).
The project publishes no image yet: you build it yourself from `docker/Dockerfile` in that repository ([ADR 0040]).
Before the first public cloud release, a `v1.*` tag there will publish `ghcr.io/gameplaytimetracker/gtt-cloud` for `amd64` and `arm64`, tagged `1.2.0`, `1.2`, `1` and `latest`, with
a keyless cosign signature, a build-provenance attestation and an SBOM ([ADR 0054]). The file below is
`docker/compose.example.yml` without its comments. The real file has them, and its header lists the set-up steps (the
secret files, the Caddyfile, the first admin). The [operator guide](../guides/cloud-operator.md) walks through them, and
covers TLS and proxies, plain HTTP on a LAN, backups, upgrades and troubleshooting.

```yaml
name: gtt-cloud

services:
  proxy:
    image: caddy:2.11.9 # terminates TLS; docker/Caddyfile.example: reverse_proxy gtt:8080
    restart: unless-stopped
    ports:
      - '80:80'
      - '443:443'
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy-data:/data
      - caddy-config:/config
    networks:
      edge:
        ipv4_address: 172.30.0.10
    depends_on:
      gtt:
        condition: service_healthy

  gtt:
    # No published image yet: Compose builds it from the gtt-server checkout.
    build:
      context: ..
      dockerfile: docker/Dockerfile
    image: gtt-cloud:local
    restart: unless-stopped
    environment:
      GTT_DATABASE_URL_FILE: /run/secrets/gtt_database_url
      GTT_PUBLIC_URL: https://gtt.example.com
      GTT_TRUSTED_PROXIES: 172.30.0.10/32 # the proxy only, never a whole Docker range
      # The image sets GTT_BIND (0.0.0.0:8080) and GTT_DATA_DIR (/data).
    secrets:
      - gtt_database_url
    volumes:
      - gtt-data:/data
    networks:
      - edge
      - backend
    depends_on:
      db:
        condition: service_healthy
    # No published port: only the proxy reaches it.

  db:
    image: postgres:17.12-bookworm
    restart: unless-stopped
    environment:
      POSTGRES_USER: postgres # the superuser, for the operator only
      POSTGRES_PASSWORD_FILE: /run/secrets/postgres_password
    secrets:
      - postgres_password
      - gtt_db_password
    volumes:
      - gtt-db:/var/lib/postgresql/data
      # docker/postgres-init/10-gtt-role.sh: creates the role and the database `gtt` on the first start.
      - ./postgres-init:/docker-entrypoint-initdb.d:ro
    networks:
      - backend
    healthcheck:
      test: ['CMD-SHELL', 'pg_isready -h 127.0.0.1 -U gtt -d gtt']
      interval: 5s
      timeout: 5s
      retries: 10
      start_period: 10s

secrets:
  postgres_password:
    file: ./secrets/postgres_password
  gtt_db_password:
    file: ./secrets/gtt_db_password
  gtt_database_url:
    file: ./secrets/gtt_database_url

networks:
  edge:
    ipam:
      config:
        - subnet: 172.30.0.0/24
  backend:
    internal: true # the database has no route outside

volumes:
  gtt-data:
  gtt-db:
  caddy-data:
  caddy-config:
```

- **Secrets.** Three secret settings have a `_FILE` form: `GTT_DATABASE_URL`, `GTT_BOOTSTRAP_ADMIN_PASSWORD` and,
  from M6, `GTT_SGDB_API_KEY` ([ADR 0046]). The documentation uses
  the `_FILE` form. Plain environment variables show up in `docker inspect` and in process listings. The example
  contains no default passwords, because people copy examples as they are. The compose file mounts each secret file
  from `docker/secrets/` by bind mount, so the file keeps the owner and mode that it has on the host. The server runs
  as user 65532, not as the operator, so the files must be readable by every user (`chmod 644`) while the folder stays
  private (`chmod 700`). Three files ([ADR 0042]):
  - `postgres_password`: the database superuser `postgres`, for the operator only.
  - `gtt_db_password`: the role `gtt` that the server connects as. `docker/postgres-init/10-gtt-role.sh` creates it on
    the first start, `LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS`, with the database `gtt`
    that it owns.
  - `gtt_database_url`: `postgres://gtt:<gtt_db_password>@db:5432/gtt`.

  Use hex passwords (`openssl rand -hex 32`): they need no escaping in the URL. The server logs a warning at start
  when its role is a superuser.
- **Without a proxy** (plain HTTP on a LAN), publish `8080:8080` on `gtt` and leave `GTT_TRUSTED_PROXIES` unset.
- **Image.** A multi-stage build: the web UI with node and pnpm, then `cloud-server` in release mode, then the runtime
  image `gcr.io/distroless/cc-debian12:nonroot`. All three base images are pinned by digest. It runs as the nonroot
  user (uid 65532), owns `/data`, and exposes `8080`. The binary belongs to root, so the server cannot replace itself.
  The image has no shell and no `curl`. `.dockerignore` is an allow list, and it takes `.env*`, `*.local`, `*.pem` and
  `*.key` files out again, also inside the folders that it puts back in ([ADR 0042]). The Dockerfile has no `VOLUME`
  line, because `VOLUME` makes Docker create an anonymous volume at every `docker run` without `-v`. The server writes
  blobs and temp files to `/data` (`GTT_DATA_DIR`), and it refuses to start when it cannot
  ([§ Blob storage](#blob-storage)). A volume on `/data` is therefore required, or the saves are lost with the
  container; use a named volume. A named volume that is first mounted on `/data` takes the owner of the image's
  directory, so the server can write to it. A bind mount must be owned by uid 65532 and exist. All replicas mount the
  same volume ([ADR 0061]). CI builds the image, starts it against Postgres, and pushes nothing.
- **Healthcheck.** `HEALTHCHECK CMD ["/cloud-server", "healthcheck"]`, every 30 s, with a timeout of 5 s, a start
  period of 20 s and 3 retries. The subcommand reads `GTT_BIND` only (not the database URL), connects to the loopback
  address of its family (`127.0.0.1` for `0.0.0.0`, `[::1]` for `[::]`) or to a specific bind address, sends
  `GET /healthz` and exits with 0 on a `200` status line, otherwise with 1 and one line on stderr. The whole check has
  a 3 s limit. Without arguments (or with `serve`) the binary serves. The binary also has a hidden command,
  `convert-picture`, which the server runs itself as the worker process of a picture conversion
  ([§ Profile pictures](#profile-pictures), [ADR 0088]); an operator never runs it. `reset-password <email-or-username>` sets a
  temporary password ([§ Users](#users), [ADR 0049]). `rebuild-totals [<email-or-username>]` recomputes the
  rollup ([§ Rankings](#rankings), [ADR 0055]). An unknown subcommand prints the usage and exits with 2.
- **Startup.** On startup, the server runs the embedded migrations, then the bootstrap, under one Postgres advisory
  lock, so several replicas can start at the same time safely ([ADR 0036]). While the database refuses connections
  (for example, it is still starting), the server tries again every second for 30 s, then stops. A wrong password or a
  missing database stops it at once.
- **Background jobs.** The server starts them after startup and stops them at shutdown. A failed run is logged and
  tried again at the next tick.
  - Every minute: the rate limiter drops state that no longer counts.
  - Every 10 minutes (the first run at once): delete expired refresh grace rows, and authorization codes that expired
    more than a day ago.
  - Every day: delete expired `sgdb_cache` rows.
  - Every hour, only with an SGDB key: verify up to 50 unverified catalog games ([§ Game identity](#game-identity)).
  - M7 jobs ([ADR 0062]). Every replica starts each of them, and each run takes a Postgres advisory lock for its job
    first (`pg_try_advisory_lock`) and skips the run when another replica holds it, so one replica runs a job at a
    time. The jobs are safe to run twice:

    | Job                          | When                                     | What it does |
    |------------------------------|------------------------------------------|--------------|
    | Upload expiry                | every 10 minutes, the first at once      | Marks open uploads past `expires_at` as `expired` and deletes their temp files; deletes the rows of finished uploads 7 days after their creation |
    | Expired admin unlocks        | every 10 minutes, the first at once      | Deletes the unlocks that expired more than a day ago |
    | Trash purge, then blob GC    | every hour, the first at once            | Purges the snapshots in the trash for longer than `GTT_TRASH_RETENTION_DAYS`; then deletes the blobs that have been unreferenced for over 24 hours. GC does not run after a failed purge |
    | Retention for every game     | daily, the first about 10 minutes after the start | Moves the snapshots that the policies expire to the trash, for every game with live snapshots |
    | Orphan sweep                 | daily, the first about 20 minutes after the start | Deletes blob files without a row and temp files without an open upload, when older than 24 hours |

  - S2 jobs, started on every replica and guarded by an advisory lock in the same way:

    | Job             | When                                     | Lock key     | What it does |
    |-----------------|------------------------------------------|--------------|--------------|
    | Presence stale  | every 60 s, the first at once            | `PREFIX + 6` | Deletes the live sessions without a heartbeat for 180 s and sends their `end` events ([ADR 0075]) |
    | User purge      | every hour, the first 10 minutes after the start | `PREFIX + 7` | Purges the users whose deletion is older than `GTT_TRASH_RETENTION_DAYS` ([§ Users](#users), [ADR 0077], [ADR 0079]) |

    The keys are the `bigint` of the M7 jobs: the high 32 bits spell `GTT` and a zero byte, and the low 32 bits number
    the job (1 to 5 for the M7 jobs). A number is never reused.

  - S3 jobs ([ADR 0083], [ADR 0084], [ADR 0088]):

    | Job                | When                | Lock key     | What it does |
    |--------------------|---------------------|--------------|--------------|
    | SGDB image eviction | every hour, the first about 5 minutes after the start | `PREFIX + 8` | Deletes the least recently used cached SGDB images until the total is at most 90 % of `GTT_SGDB_CACHE_MAX_BYTES`. The key is a transaction-level lock that every eviction takes, also the one after an insert, so this job is a plain interval task and not a `run_once` job |

    The orphan sweep (above) also deletes picture folders without a row, empty user folders under `avatars/`, folders
    under `tmp/avatars/`, and files without a row under `sgdb-images/` and temp files under `tmp/sgdb/`, each when older
    than 24 hours.

  - **`cloud-server rebuild-totals [<email-or-username>]`** recomputes the rollup from the sessions, for every user
    that is not deleted, or for the one user named. It covers the soft-deleted user games of those users too. It reads
    only the database URL, like `reset-password`, refuses to run unless the database has exactly this binary's
    migrations, writes no audit row, and is safe while the server runs. It prints one line on stdout, for example
    `Rebuilt the daily totals of 12 user game(s): 340 row(s) written, 2 row(s) deleted.` It exits with 0 on success.
    It exits with 1, with a line on stderr, for an unknown user, a database whose migrations do not match, or a
    database it cannot reach. An unknown form (more than one name, an empty name) prints the usage and exits with 2.
    The migration `0004` leaves the rollup empty, so **run the command once after upgrading from S1** on a server that
    already has sessions. Until then the user's own totals, which read the rollup, are too low ([ADR 0074]).
- **Database connection.** The server connects to Postgres without TLS: the build has no TLS feature for `sqlx`. Keep
  the database on a private network, as the example does (`internal: true`).
- **Operator backups.** Operators must back up two things together: Postgres (`pg_dump`) and the `/data` volume. The
  [operator guide](../guides/cloud-operator.md#backups) says how, and how to restore. Take the `pg_dump` first, then
  copy `/data`. Blobs are immutable and GC waits 24 hours, so a copy of `/data` made within 24 hours after the dump
  holds every blob that a snapshot in the dump references. A database restored without its `/data`
  has snapshots with no files: their downloads fail. `tmp/` need not be backed up: it holds only uploads and conversions in progress, which
  expire anyway. From S3 `/data` also holds `avatars/`, which operators must back up with Postgres, and `sgdb-images/`, a
  cache that need not be backed up: the server fetches an image again after a miss. A database restored without
  `avatars/` has pictures with no files: they answer `404` until the user uploads again.
- **Test database.** `docker/compose.test.yml` runs the pinned Postgres 17 on `127.0.0.1:55432` for the DB tests
  only ([cloud-schema.md § Migrations and tests](../data/cloud-schema.md#migrations-and-tests)).

[ADR 0003]: ../decisions/0003-plain-http-allowed.md
[ADR 0005]: ../decisions/0005-sgdb-game-identity.md
[ADR 0006]: ../decisions/0006-content-addressed-backups.md
[ADR 0010]: ../decisions/0010-rankings-count-every-source.md
[ADR 0022]: ../decisions/0022-time-zones-and-dst-for-stats.md
[ADR 0036]: ../decisions/0036-postgres-schema-migrations-and-test-database.md
[ADR 0037]: ../decisions/0037-accounts-passwords-bootstrap-registration-invites.md
[ADR 0038]: ../decisions/0038-web-sessions-csrf-and-permission-checks.md
[ADR 0039]: ../decisions/0039-http-hardening-headers-limits-proxies-rate-limits.md
[ADR 0040]: ../decisions/0040-docker-image-and-example-compose.md
[ADR 0041]: ../decisions/0041-the-m5-web-ui.md
[ADR 0042]: ../decisions/0042-m5-security-review-decisions.md
[ADR 0043]: ../decisions/0043-desktop-pairing-oauth-devices-token-rotation-revocation.md
[ADR 0044]: ../decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
[ADR 0045]: ../decisions/0045-game-identity-and-mapping.md
[ADR 0046]: ../decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
[ADR 0047]: ../decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
[ADR 0048]: ../decisions/0048-the-m6-web-ui-games-sessions-stats-devices-consent.md
[ADR 0049]: ../decisions/0049-recovering-an-admin-from-the-command-line-and-no-published-image-yet.md
[ADR 0051]: ../decisions/0051-m6-security-review-decisions.md
[ADR 0053]: ../decisions/0053-several-replicas-with-limits-per-replica.md
[ADR 0054]: ../decisions/0054-three-repositories-and-a-published-server-image.md
[ADR 0055]: ../decisions/0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md
[ADR 0056]: ../decisions/0056-disabled-and-deleted-users.md
[ADR 0057]: ../decisions/0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md
[ADR 0058]: ../decisions/0058-each-repository-has-its-own-roadmap.md
[ADR 0059]: ../decisions/0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md
[ADR 0060]: ../decisions/0060-save-storage-routes-limits-timeouts-and-error-codes.md
[ADR 0061]: ../decisions/0061-uploads-the-blob-store-and-quotas.md
[ADR 0062]: ../decisions/0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0063]: ../decisions/0063-downloads-the-streamed-zip-range-and-headers.md
[ADR 0064]: ../decisions/0064-admin-storage-quotas-and-save-access.md
[ADR 0065]: ../decisions/0065-the-s1-web-ui-saves-trash-retention-and-admin-storage.md
[ADR 0066]: ../decisions/0066-s1-security-review-decisions.md
[ADR 0067]: ../decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
[ADR 0068]: ../decisions/0068-the-upload-worker-and-cloud-restore.md
[ADR 0069]: ../decisions/0069-d1-security-review-and-implementation-details.md
[ADR 0070]: ../decisions/0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
[ADR 0071]: ../decisions/0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md
[ADR 0072]: ../decisions/0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0073]: ../decisions/0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0074]: ../decisions/0074-migration-0004-and-the-rollup.md
[ADR 0075]: ../decisions/0075-presence-the-sse-feed-and-the-relay-between-replicas.md
[ADR 0076]: ../decisions/0076-public-profiles-shared-game-stats-and-rankings.md
[ADR 0077]: ../decisions/0077-disabling-and-deleting-users-as-built.md
[ADR 0078]: ../decisions/0078-the-s2-web-ui.md
[ADR 0079]: ../decisions/0079-s2-security-review-and-implementation-details.md
[ADR 0080]: ../decisions/0080-the-rolling-window-is-called-last-7-days.md
[ADR 0081]: ../decisions/0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0082]: ../decisions/0082-c3-wire-types-their-release-and-the-s3-routes.md
[ADR 0083]: ../decisions/0083-profile-pictures-files-conversion-history-and-sync.md
[ADR 0084]: ../decisions/0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md
[ADR 0085]: ../decisions/0085-the-catalog-merge-and-the-fold.md
[ADR 0086]: ../decisions/0086-the-audit-log-view-and-its-csv-export.md
[ADR 0087]: ../decisions/0087-the-s3-web-ui.md
[ADR 0088]: ../decisions/0088-s3-security-review-and-implementation-details.md
[ADR 0089]: ../decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
[ADR 0090]: ../decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
[ADR 0091]: ../decisions/0091-d2-security-review-and-implementation-details.md
[ADR 0098]: ../decisions/0098-stats-over-long-ranges-buckets-and-the-split-per-game.md
[ADR 0102]: ../decisions/0102-d4-security-review-and-implementation-details.md
