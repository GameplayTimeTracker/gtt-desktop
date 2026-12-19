# 0055: The user's own totals read the M8 rollup, which also holds every visibility, kept true by one recompute, a consistency test and a rebuild command

**Status:** Accepted (2026-12-19)

## Context

`GET /api/v1/stats/games` and `GET /api/v1/user-games/{id}` read all of the user's sessions on every request, and merge
their overlaps in memory ([ADR 0048]). A user with years of synced history makes each of these requests heavy. The M6
security review left it, because it reads only the user's own data under the general rate limit ([ADR 0051]).

M8 adds the rollup `user_game_daily_totals` for rankings and public totals: one row for each user game and UTC day,
rewritten from the day's sessions in the same transaction as each session insert or tombstone
([cloud.md § Rankings](../architecture/cloud.md#rankings)). As designed, it holds public play only, so it cannot serve
the user's own totals, which count every visibility.

Open points: whether the rollup also serves the user's own totals, and if not, whether the server caches them.

The project owner asked for an approach that cannot drift from the sessions. Items marked (lead) were decided by the
lead engineer when the decisions were written down, with the reason. The other items were decided by the project
owner.

## Decision

### Two sets of seconds in one row

- Each `user_game_daily_totals` row holds two sets of seconds, each split by source after the overlaps are merged
  (tracked, then manual, then imported, [ADR 0010]):
  - `public_tracked_seconds`, `public_manual_seconds`, `public_imported_seconds`: public sessions only
  - `all_tracked_seconds`, `all_manual_seconds`, `all_imported_seconds`: every visibility
- **One recompute function** fills both sets from one read of the day's sessions. It is the only code that writes the
  table.
- Rankings, public profiles and public totals read only the `public_*` columns. The user's own totals
  (`GET /api/v1/stats/games`, `GET /api/v1/user-games/{id}`) read the `all_*` columns and add the imported offsets.
- `GET /api/v1/stats/daily` keeps reading sessions. It splits days in the browser's time zone ([ADR 0048]), which a
  UTC rollup cannot do, and it covers at most 366 days.
- No per-user cache. Reason: several replicas are supported ([ADR 0053]), and each would hold its own copy, which
  would need clearing on all of them.

### Keeping it true

- **Every write path calls the recompute** for each UTC day that it changes, in its own transaction: a session insert
  and a tombstone, a change of `private_mode_periods` that changes a session's stored visibility, an identify or map
  that changes `user_games.game_id`, the admin catalog merge, and the purge of a deleted user ([ADR 0056]).
- (lead) The recompute first locks the user game row (`SELECT … FOR NO KEY UPDATE` on `user_games`). Reason: two
  writers, or a writer and a rebuild, that read the sessions at the same time could otherwise each write a row that
  misses the other's change.
- **A consistency test** runs every write path above on random sessions (overlaps, midnight crossings, every source
  and visibility), then compares each rollup row with a fresh computation from `game_sessions`. A new write path must
  be added to it.
- **A rebuild command.** `cloud-server rebuild-totals [<email-or-username>]` recomputes every row of every user, or of
  one user, from the sessions, one user game at a time, each in its own transaction with the lock above. It is safe to
  run at any time, also while the server runs, because the rollup holds only derived data. (lead) Like
  `reset-password` ([ADR 0049]), it reads only the database URL, refuses to run unless the database has exactly this
  binary's migrations, and writes no audit row, because it changes no one's data.

## Consequences

- Public pages and the user's own totals cost a sum over at most one row per day, about 3 650 rows for ten years of
  one game, read through an index. The cost does not grow with the number of sessions.
- The per-day merge runs only when a session changes, and only for the days that the session touches.
- Private seconds sit in the same rows as public ones. A public query that reads an `all_*` column would leak private
  play. (lead) A test lists the queries of the ranking and public modules and fails when one of them names an
  `all_*` column.
- Drift can only come from a write path that does not call the recompute. The consistency test catches it in CI, and
  the rebuild command repairs it in production.

[ADR 0010]: 0010-rankings-count-every-source.md
[ADR 0048]: 0048-the-m6-web-ui-games-sessions-stats-devices-consent.md
[ADR 0049]: 0049-recovering-an-admin-from-the-command-line-and-no-published-image-yet.md
[ADR 0051]: 0051-m6-security-review-decisions.md
[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0056]: 0056-disabled-and-deleted-users.md
