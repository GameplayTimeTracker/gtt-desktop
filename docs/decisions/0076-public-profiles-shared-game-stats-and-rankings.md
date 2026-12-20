# 0076: Public profiles, shared game stats and rankings: eligibility read fresh on every request, a per-replica cache of the sums with single-flight, the top 100 and the caller, and a source test that keeps `all_*` out

**Status:** Accepted (2026-12-20)

## Context

[cloud.md § Rankings](../architecture/cloud.md#rankings) and [ADR 0010] decided what rankings count: every source, the
overlaps merged, offsets in all-time rankings only, public play only, verified games only per game, a floor of
1 minute, and a 5-minute cache in which one request recomputes and the others wait. [ADR 0055] put the public reads on
the `public_*` columns of the rollup, with a test that fails when one of them names an `all_*` column. [ADR 0056] hid
disabled and deleted users, and accepted that a cached ranking shows a disabled user for up to 5 minutes. [ADR 0071]
named unverified games after the player's own name and made "this week" the last 7 UTC days.

Open points: the shapes of the profile, the shared stats and the ranking; how many entries a ranking returns; ties;
what the cache holds, and whether privacy changes wait for it; and how the `all_*` test finds the public queries.

All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### Who counts

- **Eligible users** are active, not deleted, without a pending deletion, and with `default_visibility = 'public'`
  ([ADR 0073]). Every public read keeps only them.
- Only `public_*` seconds count; user games that are deleted do not count.

### The cache

- (lead) The cache holds the sums per user (all-time, the week, each with its sources), per window and per game, for
  every user with public time, before eligibility. **Eligibility is read fresh on every request** (one query of the
  user IDs that are not eligible) and applied after the cache; the 1-minute floor and the ranks are computed after
  that. Reason: a user who turns private, or is disabled, disappears at once instead of after up to 5 minutes, at the
  cost of one small query.
- One cache per replica, in memory ([ADR 0053]), keyed by `(window, game)`, 5 minutes from the computation. When an
  entry has expired, the first request computes it and the others wait for that result (single-flight, one
  computation per key at a time). A failed computation is not cached.

### Rankings

- `GET /api/v1/rankings?window=week|all_time&game_id=&by=total|tracked` ([ADR 0072]). Without `game_id` the ranking is
  overall, over every game, the unidentified ones too. With it, the game must be a verified catalog game; any other ID
  is `404`.
- **Week**: the rows of today (UTC) and the 6 days before it ([ADR 0071]); no offsets. **All time**: every row, plus the
  imported offsets of the user games counted (for a game: the user games with that `game_id`).
- `by=total` ranks by the sum of the sources, `by=tracked` by tracked seconds only (the "tracked only" toggle). A user
  appears with at least 60 s of the ranked value in the window.
- (lead) **Ties share a rank** (1, 1, 3), ordered by username within it. The answer has the first 100 entries and, when
  the caller is eligible and ranked below them, the caller's own entry as `me`. Reason: home servers have few users, and
  100 rows is a small answer, while a user always sees their own place.
- `Ranking { window, by, game?, from_day?, to_day?, computed_at, entries, me? }`; each entry is
  `{ rank, user: PublicUser, total_seconds, sources: SourceSeconds }`. `from_day` and `to_day` (`YYYY-MM-DD`) name a
  week's days.

### Shared stats of a game

- `GET /api/v1/games/{game_id}/stats` answers, for a verified catalog game, the number of players and their summed
  seconds by source, for the week and for all time: anonymous, no names. A player counts with at least 60 s in the
  window. (lead) It reads the per-game ranking cache of both windows. Reason: the sums are the same, and the page that
  shows the stats also shows the ranking.

### Public profiles

- `GET /api/v1/users/{id}` answers `PublicProfile { user, member_since, now_playing, totals, games }`:
  - `totals`: the user's public seconds by source for the week and for all time, over every game (as the overall
    ranking counts them), with the offsets in all time.
  - `games`: each identified, not deleted user game with public time or an offset, named by the rule of [ADR 0071], with
    its week and all-time sources, the most played first. Unidentified games are only in `totals`.
  - `now_playing`: the user's public live sessions, as in the feed.
- An unknown, ineligible or deleted user is `404`, like an ID that does not exist. (lead) The user's own profile is the
  exception: it answers with `visible_to_others: false` when the user is not eligible because of a private default, so
  the web UI can say that others do not see it. Reason: the user can see what others see without a second route.
- Profiles are not cached: each one is a sum over at most one row per day of the user's history.

### Keeping `all_*` out

- (lead) The public queries live in their own modules (rankings, shared stats, profiles, the feed). A unit test reads
  the source of those modules (`include_str!`) and fails when the text `all_` appears in them. Reason: a test on the
  text cannot be bypassed by a query built at run time, and a helper that a public module needs from elsewhere must
  move into it, where the test sees it.

## Consequences

- Rankings cost one query per window and game every 5 minutes per replica, plus one eligibility query per request.
- Privacy and disabling take effect at once in rankings, shared stats and profiles, stricter than [ADR 0056] required.
- A user ranked below 100 sees their own place; others below 100 are not listed.
- The shared stats of a game are as old as its cached ranking.

[ADR 0010]: 0010-rankings-count-every-source.md
[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0055]: 0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md
[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0071]: 0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md
[ADR 0072]: 0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
