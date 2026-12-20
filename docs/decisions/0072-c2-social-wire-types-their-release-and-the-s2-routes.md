# 0072: The C2 social wire types in `gtt-common` v0.3, a `social` flag in server-info, and the S2 routes, groups, limits and error codes

**Status:** Accepted (2026-12-20)

## Context

S2 (the social core on the server) and D2 (presence and the private session on the desktop) speak one API. Its types
belong in `protocol`, which both pin by tag ([ADR 0054]); C2 in the `gtt-common` roadmap is that work
([ADR 0070]). `protocol` is at `v0.2.2`. C1 was released as `v0.2.0` with fixes as `v0.2.x` ([ADR 0059]).

cloud.md named the presence route (`POST /api/v1/presence` with a `device_game_ref`) and the stream
(`GET /api/v1/presence/stream`), and the deletion routes ([ADR 0056]). It did not name the privacy, profile,
shared stats and ranking routes, their shapes, their groups or their error codes.

Neither the server nor the desktop has a public release, so no compatibility code is written for earlier builds.
All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### Release

- (lead) C2 is tagged `v0.3.0` once its types are written, and each later fix that S2 needs is a `v0.3.x` tag. The
  server pins the tag, as with C1. Reason: the same process as [ADR 0059], which worked.
- (lead) `ServerInfo` gets `social: bool`, `#[serde(default)]`. An S2 server sends `true`; an older server does not
  send it and reads as `false`. `API_VERSION` stays `1`. Reason: as with `save_storage`, a D2 desktop must learn
  whether presence and the privacy routes exist without a version bump; it hides the tray's private session and sends
  no presence when the flag is `false`.

### What C2 holds

Three new modules, re-exported from the root:

- `protocol::privacy`: `PrivacySettings`, the request `PrivacyUpdate`, `PrivateSession` and the limits.
- `protocol::presence`: the presence request, the feed entry, the SSE event names and payloads, and the timing
  constants.
- `protocol::public`: the public user and game references, the public profile, the shared game stats and rankings.

Account deletion uses server-local types, like the other account and admin types of M5 (`cloud-server`'s
`api/types.rs`): no desktop calls it. Its error codes go into `protocol::codes` with the other `users.*` codes.

### Routes

"Either" takes the cookie or a bearer token; "a device" takes only a bearer token; "a session" only the cookie
([cloud.md § API routes (M6)](../architecture/cloud.md#api-routes-m6)). "Public" means `stats.view_public`, which the
`user` and `admin` roles hold. Every body is up to 64 KiB.

| Route | Needs | Group | Answer |
|-------|-------|-------|--------|
| `GET /api/v1/me/privacy` | either | bearer | `PrivacySettings` |
| `PATCH /api/v1/me/privacy` | either | bearer | Body `PrivacyUpdate { default_visibility?, private_session? }`; `PrivacySettings` after the change |
| `PUT /api/v1/presence/{local_game_id}` | a device | bearer | Body `{ started_at, visibility }`. The start and every heartbeat. `200 PresenceAck { visibility }`, the stored, effective value |
| `DELETE /api/v1/presence/{local_game_id}` | a device | bearer | `204`, also when nothing is live |
| `GET /api/v1/presence` | a session, public | session | `PresenceFeed { entries }`: the public live sessions, newest start first |
| `GET /api/v1/presence/stream` | a session, public | session | `text/event-stream` ([ADR 0075]) |
| `GET /api/v1/users/{id}` | a session, public | session | `PublicProfile` ([ADR 0076]) |
| `GET /api/v1/games/{game_id}/stats` | a session, public | session | `GameStats`: anonymous totals of a verified catalog game ([ADR 0076]) |
| `GET /api/v1/rankings?window=&game_id=&by=` | a session, public | session | `Ranking` ([ADR 0076]) |
| `POST /api/v1/me/delete` | a session | session | Body `{ current_password }`. `204`, and the cookie is cleared ([ADR 0077]) |
| `DELETE /api/v1/admin/users/{id}` | `users.manage` | session | The `AdminUser`, with `deletion_requested_at` and `purge_after` |
| `POST /api/v1/admin/users/{id}/cancel-deletion` | `users.manage` | session | The `AdminUser`, enabled again |

- (lead) **Presence is `PUT` on the local game's path**, not `POST /api/v1/presence` with a `device_game_ref`.
  Reason: a heartbeat repeats the start, so one idempotent `PUT` per running game is both; the path names the game as
  the desktop knows it (`local_game_id`, resolved through `device_game_mappings` like `:map`), and a `DELETE` needs no
  body.
- (lead) **Privacy takes either a cookie or a bearer token**, and its path is in the bearer group. Reason: the desktop
  reads the settings on every sync and writes the private session from the tray
  ([sync.md § Profile and settings](../architecture/sync.md#profile-and-settings)). A stolen device token can then make
  the user more or less private; it can already send sessions and presence, and it cannot read anything that the user
  hides.
- (lead) **The feed, profiles, shared stats and rankings take only the cookie.** Reason: the desktop has no social
  view in D2, and a stolen device token should not read other users' data.
- `PrivateSession` is `{ "mode": "off" }`, `{ "mode": "on" }` (until turned off) or `{ "mode": "until", "until": t }`
  in an answer. A request sets `{ "mode": "off" }`, `{ "mode": "on" }` or `{ "mode": "for", "hours": n }` with `n`
  from 1 to 168 ([ADR 0073]). (lead) Reason: a duration instead of an end time keeps a wrong client clock out of it.
- `PresenceAck` carries the stored visibility, so a desktop can show that the server keeps the session private.

### Error codes

- `games.not_mapped` is sent for the first time: `409` on `PUT /api/v1/presence/{local_game_id}` when the device has
  no mapping for that game, or the user game is deleted. The desktop already reads it as "the mapping is gone" and
  resolves the game again ([cloud.md § Errors](../architecture/cloud.md#errors)).
- `presence.busy`, `503` with `Retry-After: 30`: the replica holds its most SSE streams ([ADR 0075]).
- `presence.too_many`, `409`: a new live session of a user who has 16 already ([ADR 0075]).
- `users.deletion_pending`, `409`: a `PATCH` that enables a user whose deletion is pending ([ADR 0056]).
- `users.deletion_not_pending`, `409`: `cancel-deletion` of a user without a pending deletion.
- A user's fifth SSE stream on one replica is `429 rate_limited` with `Retry-After: 5`.
- `started_at` of a presence more than 5 minutes in the future, or more than 7 days old, is `422` with
  `started_at: validation.out_of_range`; `hours` outside 1 to 168 is `private_session.hours: validation.out_of_range`;
  a `window` or `by` that is not one of its values, or a `game_id` that is not a UUID, is `validation.invalid_body` on
  `query`.

### Sizes

Seconds stay `u32`, as in the M6 stats types ([ADR 0048]). (lead) The longest sum, a user's all-time total over every
game, is bounded by the offsets (at most 360 000 000 s each) and the sessions; a ranking total saturates at
`u32::MAX` (about 136 years) instead of wrapping. Reason: the web UI's bindings refuse 64-bit integers, and no real
total comes near the bound.

## Consequences

- The server and the desktop can build against `v0.3.0` at once. A fix is one small tag away, and old tags stay usable,
  because each one only adds.
- A D2 desktop can tell an S2 server from an S1 server without a version bump.
- The desktop needs no new permission flag: presence and privacy work for every paired device, like the session
  batch.
- The deletion routes stay out of `protocol`, so the desktop does not compile types that it never uses.

[ADR 0048]: 0048-the-m6-web-ui-games-sessions-stats-devices-consent.md
[ADR 0054]: 0054-three-repositories-and-a-published-server-image.md
[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0059]: 0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0075]: 0075-presence-the-sse-feed-and-the-relay-between-replicas.md
[ADR 0076]: 0076-public-profiles-shared-game-stats-and-rankings.md
[ADR 0077]: 0077-disabling-and-deleting-users-as-built.md
