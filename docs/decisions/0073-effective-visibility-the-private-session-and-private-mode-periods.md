# 0073: Effective visibility: private-mode periods record every private span, the default included; a new period hides sessions that still run; presence stays private once it was

**Status:** Accepted (2026-12-20). Amended by [ADR 0079](0079-s2-security-review-and-implementation-details.md) and [ADR 0089](0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md) (the desktop sends no presence for a private run).

## Context

The server decides the effective visibility of what a user plays
([cloud.md § Presence and public stats](../architecture/cloud.md#presence-and-public-stats)):

- A synced session is `public` only if the desktop sent `public` and no private-mode period overlaps it. The server
  records the periods in `private_mode_periods`, because `users.private_mode_until` holds only the current state.
- Presence stores the more restrictive of the desktop's value and the user's current setting.
- The feed, profiles and rankings also check the current setting when they read.

M6 stored a session as `public` only when the desktop sent `public`, `default_visibility` was `public` and
`private_mode_until` was unset or past at the moment the batch arrived ([sync.md § Sessions](../architecture/sync.md#sessions)).
That rule looks at the time of the sync, not the time of the play, so a session played in a private session and synced
after it ended was stored `public`, if the desktop's value was stale.

Open points: whether a private `default_visibility` also counts as a period, how a timed private session ends, what
happens to sessions stored before a period starts, and whether presence can become public again.

All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### The settings

- `users.default_visibility` is `public` or `private` (default `public`). `users.private_mode_until` is `NULL` (off),
  `infinity` (on until turned off) or the end of a timed private session. A time in the past reads as off.
- `PATCH /api/v1/me/privacy` changes either or both ([ADR 0072]). A timed private session lasts 1 to 168 hours from the
  server's clock. Turning it on while one runs replaces it.
- **The user is private at time `t`** when `default_visibility` is `private`, or `private_mode_until > t`.

### Periods

- (lead) **A period records every span in which the user is private, whatever the reason**: a private session, or a
  private default visibility. Reason: a session played while the default was `private` and synced after the user
  switched to `public` would otherwise be stored `public` if the desktop sent a stale value. The rule "public only if
  no period overlaps" is then the whole rule, and it looks at the time of the play.
- A period is `[started_at, ended_at)`; `ended_at` is `NULL` while the end is not known (a private default, or a
  private session until turned off), or the end of a timed private session, which may be in the future.
- (lead) Every change of the settings runs one function, under `SELECT … FOR NO KEY UPDATE` on the user row:
  1. It computes the new end of the private state from the new settings: none (the user is public now), `NULL`
     (private with no known end), or the end of the timed session.
  2. The current period is the one with `started_at <= now` and `ended_at` `NULL` or later than now; there is at most
     one.
  3. With a current period: a public state sets its `ended_at` to now; a private state sets it to the new end.
  4. Without one: a private state inserts a period from now to the new end.

  A timed private session needs no job to end it: its period already ends at `private_mode_until`. Reason: one place
  writes the table, and the lock on the user row serializes two changes.
- `private_mode_periods.ended_at > started_at` is a `CHECK`. A period is never deleted until the user's purge.

### Sessions

- `POST /api/v1/sessions:batch` stores a session as `public` only when the item says `public` and no period of the user
  overlaps `[started_at, ended_at)`. This replaces the M6 rule.
- (lead) **When the user becomes private** (a period is inserted), the server also stores as `private` every session of
  the user that is `public` and ends after the period's start, and recomputes the rollup of their days ([ADR 0074]).
  Reason: a session may end up to 5 minutes in the future ([sync.md § Sessions](../architecture/sync.md#sessions)), and
  one that overlaps the new period must follow the rule above. Ending or shortening a period changes no stored session:
  a session that overlapped it stays private.

### Presence

- (lead) A live session's stored visibility is `private` when the desktop sends `private`, when the user is private
  now, or when the row is already `private`. **Once private, a live session stays private** until the desktop ends it
  (`DELETE`) or it goes stale. Reason: the synced session will be private, because a period overlaps it, so showing it
  as "now playing" again after the private session ends would publish play that the user hid.
- When the user becomes private, every live session of the user is set to `private` in the same transaction, and the
  feed gets an `end` event for each one that was public ([ADR 0075]).

### Reading

- Every public read joins `users` and keeps only users that are active, not deleted, without a pending deletion and
  with `default_visibility = 'public'` (the eligible users). The feed reads only live sessions stored `public`, and also
  leaves out a user who is private now. A user with a private default appears nowhere: no feed, no profile (`404` for
  others), no ranking, no shared stats.
- A user in a private session with a public default keeps their public profile and rankings, built from the play that
  was public; only the running session is hidden.

## Consequences

- A stale `public` from the desktop can no longer publish play that happened while the user was private, for any
  reason, whenever it syncs.
- Switching the default from `private` back to `public` does not publish what was played while it was `private`.
- Sessions stored before S2 keep the visibility that the M6 rule gave them; no period exists before S2.
- A private session from the tray is one call ([ADR 0072]); the desktop's own copy of the setting may be up to one sync
  behind, and the server's rule covers that gap.

[ADR 0072]: 0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0074]: 0074-migration-0004-and-the-rollup.md
[ADR 0075]: 0075-presence-the-sse-feed-and-the-relay-between-replicas.md
