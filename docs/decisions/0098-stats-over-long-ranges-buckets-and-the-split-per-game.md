# 0098: Stats over long ranges: buckets of days, weeks or months, the split per game with the top 10, and the same rules on the desktop and the server

**Status:** Accepted (2026-12-22). Amends [ADR 0022] (the 366-day cap) and [ADR 0048] (the answer of the daily stats).
Amended by [ADR 0102](0102-d4-security-review-and-implementation-details.md) (at most half of the connection pool).

## Context

D4 and S5 need charts from a single day to several years, with the playtime split per game ([ADR 0096] § 2). Today:

- The desktop's `stats_daily` returns one sum per day for at most 366 days, with no split per game.
- The server's `GET /api/v1/stats/daily` returns the seconds per game and day, for at most 366 days
  (`STATS_DAILY_MAX_DAYS`).
- The page groups the days of a year into weeks itself.

Ten years are 3 653 days. One entry per game and day would be a large answer that the chart cannot draw: it is about
700 pixels wide. The number of games is not limited either, but the chart shows ten of them and one sum.

All items here were decided by the lead engineer, with their reasons.

## Decision

### 1. The query

Both apps ask for `from`, `to`, the time zone, a **unit** (`day`, `week` or `month`) and the first day of the week
(`monday`, `sunday` or `saturday`; only a `week` query uses it). The desktop can also ask for one game.

- **A range has at most 7 320 days** (20 years), both ends included. Reason: GTT has no older data than its users'
  imports, and a limit keeps a hostile query small.
- **An answer has at most 400 buckets.** A query with more is refused. So `day` covers a year, `week` more than 7
  years, and `month` every allowed range. Reason: a chart with more bars cannot be read, and the cap bounds the answer.
- The page chooses the unit with one shared function: `day` up to 92 days (as [ADR 0093] decided), `week` up to 2 years
  (731 days), and `month` above that. Reason: the number of bars stays between 1 and about 240, and the user has one
  control less.

### 2. The buckets

- A bucket is a run of whole local days: its first and last date, both inside the range. The first and the last bucket
  can be short, because a range may start in the middle of a week or a month.
- The edges are the day starts of [ADR 0022], in the zone of the query. A bucket is therefore as long as its days
  are, with 23 h and 25 h days. Only the edges of the buckets are computed, not every day start.
- Every bucket of the range is in the answer, in order, also the empty ones.

### 3. The split per game

- The answer names the **10 most played games of the range**, the longest first; a tie goes to the smaller ID. Each
  bucket holds their times and one number for **all other games together**. It also holds the number of the other games.
  Reason: the ranking needs every game of the range, so the side that has them makes it; and the answer has at most
  400 × 11 numbers, however many games there are.
- The sums are in milliseconds on the desktop, as today. The server sends whole seconds, as today, and rounds each number
  once, down.
- The desktop counts a running session up to `as_of`, as today. Sessions of deleted games count nowhere.
- With one game (the desktop's filter), the answer has that game only and no others.

### 4. The wire types (C4)

- `GET /api/v1/stats/daily` keeps its address. The query gets `unit` and `week_start`, and the answer changes from days
  with games to the shape above. `STATS_DAILY_MAX_DAYS` goes; `STATS_MAX_DAYS`, `STATS_MAX_BUCKETS` and
  `STATS_TOP_GAMES` replace it. Reason: nothing is released, so the old shape needs no second route.
- `week_start` is required for every unit, also where it changes nothing. Reason: the query then has one shape, and no
  rule about which fields go together.
- Each limit error (`validation.out_of_range`) is on the field that the user can change to fix it: `from` when it is
  after `to`, `to` when the range has more than 7 320 days, and `unit` when an allowed range has more than 400 buckets,
  because a longer unit fits.
- A game counts with any time above 0 ms in the range, so its whole seconds can be 0. The ranking uses the milliseconds
  before they are rounded. Reason: `other_games` and the order then do not depend on the rounding.
- C4 is the tag `v0.5.0` of `gtt-common`.

### 5. Speed and limits

- Both sides read the sessions of the range once and add each one to the buckets that it touches. The work grows with
  the sessions, not with the days.
- The server reads the rows as a stream, so its memory grows with the games and the buckets, not with the sessions. The
  union of overlapping sessions of one game ([ADR 0010]) needs them in the order of their start, which the query gives.
- The server limits these requests with slots, as it does for uploads ([ADR 0053]): 2 at once for one user and 4 on one
  replica. A request waits up to 5 s for a slot, and then gets `429 rate_limited` with `Retry-After: 1`. Reason: a
  request holds a database connection while it reads, and the pool has 10 by default. One user with 500 000 sessions (68
  a day for 20 years) needs 1.5 to 3 s for the whole range, and a user with 5 000 sessions less than 0.1 s. With 40
  requests of the large user at once, 30 failed, and a query of another user waited 5 s for a connection, which is where
  a request fails. With the slots, that query took a few milliseconds. The general rate limit alone allows 120 requests
  at once.
- When the client goes away, the slot stays taken until the statement ends. Reason: the statement runs on without its
  client, so a client that disconnects again and again could still take every connection.
- The statement has a limit of 15 s; after that the answer is `408 request.timeout`. With the waits for a slot and for a
  connection (5 s each) this stays under the 30 s of the whole request.
- The query needs no new index: the one on `(user_id, started_at)` serves it, and its lower bound is the start of the
  range minus 7 days, because no session is longer ([ADR 0010]). When one user's range covers a large part of the whole
  table, Postgres reads the table instead.
- A test on each side uses 20 years of dense data and has a limit for the time, wide enough for a slow CI runner.

## Consequences

- The chart gets what it draws, and neither page groups or ranks anything itself.
- A game's color can change with the range, because the ranking follows the range. The legend names each color.
- A user with more than 20 years of sessions sees them in two ranges.

[ADR 0010]: 0010-rankings-count-every-source.md
[ADR 0022]: 0022-time-zones-and-dst-for-stats.md
[ADR 0048]: 0048-the-m6-web-ui-games-sessions-stats-devices-consent.md
[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0093]: 0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
