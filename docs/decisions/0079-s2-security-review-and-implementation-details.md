# 0079: The S2 security review: stale presence keeps its privacy, stream slots outside the body, periods for private users at the upgrade, no cancel once the purge is due; and the S2 implementation details

**Status:** Accepted (2026-12-20). Amends [ADR 0063], [ADR 0066], [ADR 0073], [ADR 0075] and [ADR 0077]. Amended by [ADR 0089](0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md): the desktop sends no presence for a private run.

## Context

A security review of the whole S2 and C2 diff (the migration, the rollup, privacy and the periods, presence, the feed
and the relay, profiles, shared stats, rankings, account deletion and the purge, the web UI, and the `protocol` types)
found no way to read another user's private play, private sessions, `all_*` seconds or device identity, and no way past
the route groups, the CSRF check, `stats.view_public` or the admin rules. Races between a privacy change, a session
batch, a presence write and a revoke serialize on the user and device rows as built. It found these gaps:

- **M1, a private live session could become public again.** Presence stayed private only while its row existed. When
  the row went stale (or a remap deleted it), the next heartbeat, with the same `started_at` inside a private span,
  was stored `public` once the private session had ended. A heartbeat could also move `started_at` back into a
  period. The feed then showed "playing since" a time that the user had hidden.
- **L1, a stream slot held by a body that nobody reads.** The slot lived in the response body. A client that never
  reads (an HTTP/2 window of 0, or a TCP window of 0) kept its slot after the producer ended at the 5-minute lifetime.
  64 accounts could hold the 256 slots of a replica for good. The S1 download slots had the same shape.
- **L2, private state from before S2 had no period.** A user whose default was `private`, or whose private session
  ran, at the upgrade, had no period, so a session synced as `public` after the upgrade was stored `public`.
- **L3, a cancel after a failed purge.** The purge deletes the files inside its transaction, before the rows. If a row
  step failed after the files were gone, the user stayed pending, and an admin could cancel the deletion of a user
  whose snapshots name missing blobs.
- **Hardening:** a device could re-announce a live session (a new `started_at`) at the general rate limit, and each
  start goes to every stream of every replica; a resync made every stream of a replica read the feed at once on a
  pool of 10 connections; `devices::succeed` updated sessions out of ID order and could deadlock with a privacy change;
  `src/api/public.rs` was outside the `all_` source test; the unit modes of `PrivateSessionRequest` accepted unknown
  fields; the web UI trusted the shape of what another tab posted on the channel, and kept the feed after a logout.

The project owner asked for the fixes and for the decisions to be recorded. All items here were decided by the lead
engineer, with their reasons.

## Decision

### The fixes

- **M1.** (lead) A presence write also stores `private` when a private-mode period of the user overlaps
  `[started_at, now]`, under the same `FOR SHARE` lock on the user row. The sticky rule stays. Reason: the synced
  session will be private by the same rule ([ADR 0073]), so the live session must be too, whatever happened to its
  row.
- **L1.** (lead) A stream's slot lives in its producer task, and the body ends when the producer ends: at the lifetime,
  at shutdown, or when the client goes. The S1 archive and blob download slots move the same way, into the producer's
  sender ([ADR 0063] and [ADR 0066] had them in the body), so a stalled client frees its slot when the stall timeout ends
  the producer. A dropped body frees its slot at the producer's next step. Reason: the slot must not depend on what the
  socket does.
- **L2.** (lead) Migration `0004` inserts a period from the migration's time for every user who is private then: open
  for a private default or a private session until turned off, else ending at `private_mode_until`. Reason: the rule
  "public only if no period overlaps" needs the period, and there is no public release, so the migration is changed in
  place instead of adding one.
- **L3.** (lead) `cancel-deletion` is refused with `409 users.purge_due` once `deletion_requested_at` is older than
  `GTT_TRASH_RETENTION_DAYS`. Reason: from then on the purge may already have deleted the files; a deletion can be
  cancelled only within the period that the admin was shown. The purge keeps holding the user row and an open
  transaction through the file deletes, which is accepted: it runs once per user, on one replica.
- **Hardening:**
  - Presence writes (`PUT` and `DELETE`) are limited to 30 a minute per device (burst 30), per replica
    ([ADR 0053]); more get `429 rate_limited`. The desktop sends one per running game a minute.
  - After each `LISTEN` the listener reads the feed once and sends that snapshot to every stream of its replica,
    instead of a resync after which each stream read its own; when that read fails, the listener reconnects with its
    backoff. A stream that lags still reads its own. A `start` can therefore repeat an entry of a snapshot, and an
    `end` can name an entry that a client does not have.
  - The presence limit is 30 writes at once, then one every 2 s, per device.
  - Device succession moves sessions in ID order, like every other writer of several sessions.
  - The `all_` source test also reads `src/api/public.rs`, `src/api/presence.rs` and `src/presence.rs`; only the wire
    name `all_time` is allowed there.
  - `PrivateSessionRequest` has the struct variants `Off {}` and `On {}`, so every mode refuses unknown fields. The JSON
    does not change. `gtt-common` `v0.3.1` carries this and the code `users.purge_due`; the server pins it.
  - The web UI checks the shape of every entry from the stream and the channel and drops what does not match, and a
    logout closes the stream and clears the list in every tab.
- **Tests:** a start that the listener delivers after a stream read its snapshot repeats an entry of the snapshot; a
  client applies it as a replacement (by `id`), and the stream tests accept it.

### Implementation details beyond ADR 0071 to ADR 0078

These were decided while building S2 and are recorded here, as [ADR 0069] did for D1.

- **Lock order** of every write path: the user row, then `game_sessions` rows in ID order, then `user_games` rows in
  ID order (the rollup). `sessions:batch` and a presence write take `FOR SHARE` on the user row first; a privacy change
  takes `FOR NO KEY UPDATE`, so the two serialize, and no committed public session overlaps a period. `:map` to a user
  game checks the target again under `FOR NO KEY UPDATE` after it moves the sessions, instead of locking it first.
- **Privacy.** The time of a change is read after the lock (`clock_timestamp()`, whole milliseconds, at least 1 ms after
  the latest period's start). Whenever the private span grows (a new period, or a later or no end), the public sessions
  that overlap the added span become private and the live sessions turn private ([ADR 0073] named only a new period).
  A privacy change writes no audit row.
- **The rollup.** `session_count` counts each session on the UTC day it starts, and seconds are rounded down per day, so
  an all-time total can differ by less than a second a day from one merged over all time. A day that a session overlaps
  by less than a second keeps a row with 0 s. `rebuild-totals` also covers the soft-deleted user games of users who are
  not deleted.
- **Presence.** A malformed `local_game_id` is `404`; a device revoked during a `PUT` is `401`. An `end` is sent only for
  a row that the feed could have shown (public, of an identified game). Remapping a local game ends its old live
  session. A game identified while live appears at the next snapshot. The limit of 16 live sessions is checked under a
  shared lock, so starts that race from two devices can pass it by the number of racing writes. The listener has its own
  one-connection pool (`application_name` `gtt-presence-listener`), reconnects after 1 s, doubling up to 30 s, and sends
  a resync after every `LISTEN`. A stream opened during shutdown answers `200` with an empty body. The stale job's
  advisory key is the jobs' prefix + 6.
- **Public reads.** The code in `src/public/` calls the all-time window "ever", so the `all_` source test stays exact,
  and a second test fails when a file of that folder is missing from its list. A cached week also expires at the UTC
  day change. Eligibility after the cache is one query of the eligible users among the cached IDs, which also gives
  their current names. Ties are ordered by the lower-cased username, then the username, then the ID, and the list stops
  at 100 entries even inside a tie. A merged catalog row is `404` per game. A profile lists its games by all-time total,
  then name, and only games with public time or an offset. The user's own profile with a private default shows the
  public numbers as stored and no live session; a disabled user, a pending deletion or a tombstone is `404` even to
  itself.
- **Deletion.** The purge locks the user row first, then deletes the files, then the rows, in one transaction
  ([ADR 0077] put the files before the transaction); a file error other than "not found" fails that user until the next
  run. It also deletes the rows of other users that name the user's games, devices or blobs (in practice an admin's
  unlock of the user's game), clears `used_by_user_id` of the invites the user redeemed itself (the `SET NULL` rule never
  runs, because the row stays), and also clears `profile_picture_updated_at` and `private_mode_until`. A test compares
  the list of the 36 foreign keys that the purge covers with `pg_constraint`, so a new one fails it. `user.delete_cancel`
  holds `{ deletion_requested_at }`; `user.purge` holds each step's count and `files: { blobs, temps }`. The purge's
  advisory key is the jobs' prefix + 7. The self-delete needs a user without `must_change_password`; an empty password
  is `422 validation.required`.
- **Wire.** Optional answer fields are sent as `null`. `PresenceUpdate::check` accepts exactly 5 minutes ahead and
  exactly 7 days back.
- **Web UI.** Only tabs that show a page that needs the feed take part in the leader election, so no message about
  interest is needed; the leader posts the whole list after each change and answers a new tab's `hello`; when the
  browser gives up on the stream (a `429` or `503`), the leader opens it again after 30 s. The social pages and the link
  to the own public profile need `stats.view_public`. With **Tracked only**, a row shows its tracked time.

## Consequences

- A user who hid a session never sees it in the feed later, whatever the desktop's network does.
- No client can hold a stream or download slot past the producer's end.
- A server upgraded from S1 keeps the privacy of users who were private at the upgrade.
- A deletion can be cancelled only within its period; after it, the purge runs within the hour.
- The desktop (D2) must send presence at most 30 times a minute per device.

[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0063]: 0063-downloads-the-streamed-zip-range-and-headers.md
[ADR 0066]: 0066-s1-security-review-decisions.md
[ADR 0069]: 0069-d1-security-review-and-implementation-details.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0075]: 0075-presence-the-sse-feed-and-the-relay-between-replicas.md
[ADR 0077]: 0077-disabling-and-deleting-users-as-built.md
