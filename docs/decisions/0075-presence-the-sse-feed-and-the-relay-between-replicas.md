# 0075: Presence: an idempotent PUT with a 3-minute staleness, an SSE feed with a snapshot and start and end events, NOTIFY sent in the write's transaction, and streams that end after 5 minutes

**Status:** Accepted (2026-12-20). Amended by [ADR 0079](0079-s2-security-review-and-implementation-details.md) and [ADR 0089](0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md) (the desktop sends no presence for a private run).

## Context

cloud.md described presence: the desktop starts a live session, sends a heartbeat every 60 s and ends it; without a
heartbeat for 3 minutes the server marks it stale. The web UI gets "now playing" through Server-Sent Events. A
presence write publishes to an in-process `tokio::sync::broadcast` channel; Postgres `LISTEN/NOTIFY` relays it between
replicas; an SSE connection never polls the database and never holds a pool connection; private sessions never enter
the channel; a user holds at most 4 SSE connections; a comment line every 25 s keeps proxies from closing the stream
([cloud.md § Presence and public stats](../architecture/cloud.md#presence-and-public-stats)). Several replicas are
supported, and the relay must be tested with two ([ADR 0053]).

Open points: the shape of the calls, what "stale" does, the event format, when a NOTIFY is sent relative to the
commit, what a stream does after a gap, how long a stream lives, its limits per replica, and shutdown.

All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### Writing presence

- `PUT /api/v1/presence/{local_game_id}` with `{ started_at, visibility }` starts a live session and is also the
  heartbeat ([ADR 0072]). It resolves the game through the device's mapping (`409 games.not_mapped` without one, or
  for a deleted user game), and upserts the `live_sessions` row of `(device_id, user_game_id)`: a new row gets a new
  `id`; an existing one keeps its `id`, takes the new `started_at` and sets `last_heartbeat_at = now()`. The stored
  visibility follows [ADR 0073]. A device may have several games live at once; a user may have at most 16 live rows,
  and a 17th is `409 presence.too_many`.
- `DELETE /api/v1/presence/{local_game_id}` deletes the row; `204` whether or not one existed.
- **Stale.** (lead) A job every 60 s, one replica at a time (an advisory lock, as the M7 jobs), deletes the rows whose
  `last_heartbeat_at` is more than 180 s old, and publishes an `end` for each public one. Reason: a row that is gone is
  simpler than a stale flag that every reader must check, and the desktop's next heartbeat starts it again with a new
  `id`.
- Disabling or deleting a user deletes the user's live rows ([ADR 0077]); revoking a device deletes that device's.
  Each publishes the `end` events.

### Events

- One NOTIFY channel, `gtt_presence`. (lead) **The write sends `pg_notify` inside its own transaction**, so the event
  goes out only if the write commits, and after it. Reason: a stream that reads the snapshot and then an event can
  never see a start for a row that was rolled back.
- A payload is JSON, under the NOTIFY limit of 8 000 bytes: `{ "kind": "start", "entry": LivePresence }` or
  `{ "kind": "end", "id", "user_id" }`. A start carries the whole public entry, so no replica reads the database for an
  event. A heartbeat that changes nothing public sends nothing; a heartbeat that changes `started_at` sends a new start
  for the same `id`.
- (lead) **Every replica, the writer included, publishes into its broadcast channel only what its own listener
  receives.** Reason: one path for one replica and for several, so the single-replica tests exercise the relay too.
- Only public entries become `start` events. An `end` is sent for an entry that was public, when it ends, goes stale,
  turns private ([ADR 0073]) or its user stops being eligible.
- Each replica has one `PgListener` on its own connection, outside the pool. When it reconnects after an error, the
  replica sends a `resync` into its channel, because events may have been lost.

### The stream

- `GET /api/v1/presence/stream` (cookie, `stats.view_public`) answers `text/event-stream` with `retry: 5000`, then an
  `event: snapshot` with the `PresenceFeed` (one read of the database), then `start` and `end` events, and a comment
  line every 25 s.
- A stream whose receiver lags behind the broadcast channel (capacity 1 024), or that gets a `resync`, reads and sends a
  new `snapshot` instead of the missed events.
- (lead) **A stream ends after 5 minutes**, and the browser reconnects after the `retry` delay and gets a fresh
  snapshot. Reason: the stream checks the user's session and permission only when it starts; a session that is
  revoked, or a user who is disabled, keeps at most 5 minutes of the public feed, and no stream needs to poll.
- **Limits, per replica** ([ADR 0053]): at most 4 streams per user (`429 rate_limited`, `Retry-After: 5`) and at most
  256 streams in all (`503 presence.busy`, `Retry-After: 30`). A slot is taken before the snapshot is read and freed
  when the response body is dropped. (lead) Reason for the second limit: each stream holds one of the replica's
  `GTT_MAX_CONNECTIONS` connections (default 1 024).
- The request timeout (30 s) covers the work up to the response head; the body is not covered, as with downloads.
- **Shutdown.** Every stream ends when the server starts its graceful shutdown. Reason: the shutdown waits up to 10 s
  for open requests, and a stream never finishes on its own.

### The feed entry

`LivePresence { id, user: PublicUser, game: PublicGame, started_at }`. `PublicUser` is `{ id, username, display_name }`;
`PublicGame` is `{ game_id, name, verified }`, named by the rule of [ADR 0071]. Live sessions of unidentified games
are never in the feed. The device is never named.

### The test with two replicas

Two server states on one test database, each with its own listener and broadcast channel, serve two routers. A device
writes presence through one; an SSE client on the other must get the `start`, then the `end`. The stale job runs on one
and both streams get the `end`. A private write on either sends nothing to either.

## Consequences

- A replica that cannot reach Postgres's listener still serves streams, and they catch up with a snapshot when the
  listener is back.
- Each browser reconnects every 5 minutes, which costs one read of the live sessions; the web UI keeps one stream per
  browser ([ADR 0078]).
- A desktop that loses its network for more than 3 minutes drops out of the feed and comes back with its next
  heartbeat.
- The tests run the relay through a real Postgres, but not several server processes behind a real proxy.

[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0071]: 0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md
[ADR 0072]: 0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0077]: 0077-disabling-and-deleting-users-as-built.md
[ADR 0078]: 0078-the-s2-web-ui.md
