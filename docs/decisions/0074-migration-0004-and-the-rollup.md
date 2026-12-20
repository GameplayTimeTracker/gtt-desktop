# 0074: Migration 0004 and the rollup: one recompute per user game and UTC day, a session count and last end for the user's own totals, and a rebuild that fills it

**Status:** Accepted (2026-12-20)

## Context

[ADR 0055] decided the rollup `user_game_daily_totals`: two sets of seconds per user game and UTC day (`public_*` and
`all_*`), one recompute function that every write path calls, a consistency test and `cloud-server rebuild-totals`.
[ADR 0056] decided the deletion columns of `users`. The M8 tables were planned for one migration
([cloud-schema.md](../data/cloud-schema.md)).

Open points: what the user's own totals read for `session_count` and `last_played`, which `Totals` also carries; which
write paths exist in the code; the lock order when one request changes several user games; what fills the rollup on a
server that already has sessions; and the indexes that the public reads need.

All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### Migration 0004

`0004_social.sql` adds, as [cloud-schema.md](../data/cloud-schema.md) shows:

- `users.deletion_requested_at` and `users.deleted_at`; `email`, `username` and `password_hash` become nullable, with a
  `CHECK` that the three are `NULL` exactly when `deleted_at` is set ([ADR 0056]). A `CHECK` on `default_visibility`
  (`public` or `private`).
- `private_mode_periods` (primary key `(user_id, started_at)`, `CHECK (ended_at > started_at)`).
- `live_sessions`, with (lead) an `id uuid` that is unique, made when the row is inserted and kept by every heartbeat.
  Reason: the feed needs a key for each entry that does not name the device ([ADR 0075]). A `CHECK` on `visibility`;
  indexes on `user_id` and `last_heartbeat_at`.
- `user_game_daily_totals`, with (lead) two more columns, `all_session_count` (the sessions that start on that day,
  every visibility) and `all_last_ended_at` (the latest `ended_at` of those sessions). Reason: `Totals` has
  `session_count` and `last_played`, and counting the sessions would scan them all again. Both are `all_*`, because
  the count of private sessions is private too. `CHECK`s that every seconds column is from 0 to 86 400 and that each
  set's sum is at most 86 400. (lead) A third index on `(day)`, for the weekly overall ranking, besides `(game_id, day)`
  and `(user_id, day)`.
- Every new foreign key is `NO ACTION`: the purge deletes the rows itself ([ADR 0077]).

### The recompute

- One function, `rollup::recompute(tx, user_game_id, days)`, is the only code that writes the table. It locks the user
  game row (`FOR NO KEY UPDATE`), reads the sessions of that user game that can overlap the days
  (`started_at > first_day − 7 days`, on the `(user_game_id, started_at)` index), and for each day clips them to
  `[day, day + 1)`, merges them with the overlap rule of [ADR 0010] once over every session and once over the public
  ones, and rewrites the row. A day with no session left loses its row. Seconds are each source's milliseconds, rounded
  down.
- `game_id` is copied from `user_games` at each recompute.
- (lead) **Lock order.** A request that recomputes several user games locks them in the order of their IDs. Reason:
  two batches of one user that touch the same two user games would otherwise deadlock.
- **Write paths**, each in its own transaction, for each UTC day that it changes:
  - a session insert (`sessions:batch`), for the days of each stored session
  - a tombstone (`sessions:delete`), for the days of each deleted session
  - a mapping that moves sessions from one user game to another (`:map`, and `games:resolve` when it replaces a
    mapping), for the days of the moved sessions, in both user games
  - a change of `user_games.game_id`, for every day of that user game
  - a new private-mode period that stores sessions as `private` ([ADR 0073])
  - the purge of a deleted user, which deletes the rows ([ADR 0077])
  - the admin catalog merge, which S3 builds, must rewrite `game_id`, and joins this list then
- Device succession moves `game_sessions.device_id` only, and does not change the rollup.

### The user's own totals

- `GET /api/v1/stats/games` and `GET /api/v1/user-games/{id}` read `all_*` from the rollup and add the imported offsets.
  `session_count` is the sum of `all_session_count` and `last_played` the latest `all_last_ended_at`. The seconds of
  each source are the sum of the days, so a total can differ from one merged over all time by less than a second for
  each day. `GET /api/v1/stats/daily` keeps reading sessions ([ADR 0055]).

### Filling and repairing it

- `cloud-server rebuild-totals [<email-or-username>]` recomputes, one user game at a time, every day from the first
  session's start to the last session's end, and deletes the rows of the days outside them. It works as [ADR 0055]
  says: the database URL only, the exact migrations check, no audit row, safe while the server runs. It prints the
  numbers of user games and rows, and exits with 1 for an unknown name.
- (lead) **The migration leaves the rollup empty.** A server that already holds sessions from M6 or S1 runs
  `rebuild-totals` once after the upgrade. Reason: there is no public release yet, and no compatibility code is written
  for earlier builds; the command is the tool for the case.
- **The consistency test** runs every write path above on random sessions (overlaps, midnight crossings, every source
  and visibility, several devices), then compares every rollup row with a fresh computation from `game_sessions`, and
  checks that no extra row exists. A new write path must be added to it.

## Consequences

- The user's own totals and every public read cost a sum over at most one row per day of history.
- A day's row also tells how many sessions started that day; only the user's own totals read it.
- A test server that ran S1 shows empty totals until `rebuild-totals` runs.
- The S3 catalog merge has one function to call.

[ADR 0010]: 0010-rankings-count-every-source.md
[ADR 0055]: 0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md
[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0075]: 0075-presence-the-sse-feed-and-the-relay-between-replicas.md
[ADR 0077]: 0077-disabling-and-deleting-users-as-built.md
