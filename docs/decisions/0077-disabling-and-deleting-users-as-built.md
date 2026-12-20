# 0077: Disabling and deleting users as built: one lock for disable, delete and cancel, the self-delete under the login limits, an hourly purge in two steps, and tombstones that no route shows

**Status:** Accepted (2026-12-20). Amended by [ADR 0079](0079-s2-security-review-and-implementation-details.md).

## Context

[ADR 0056] decided what disabling and deleting a user means: hidden from everything public, a deletion that disables
at once and purges after `GTT_TRASH_RETENTION_DAYS` into an anonymous tombstone, the routes, the last-admin rule, the
cancel, the order of the purge (files first, then the rows in one transaction) and the audit rows.

Open points: what a repeated delete does; whether an admin's delete of their own account is refused; how often the
purge runs; what the admin users list shows; which other routes see a tombstone; and the cancel of a user who is not
pending.

All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### Disabling

- `PATCH /api/v1/admin/users/{id}` with `is_active: false` keeps the M5 rules, and also deletes the user's live
  sessions and publishes their `end` events ([ADR 0075]). An enable of a user whose deletion is pending is
  `409 users.deletion_pending`.

### Requesting a deletion

- `DELETE /api/v1/admin/users/{id}` (`users.manage`) and `POST /api/v1/me/delete` (`current_password`) run one
  function, under the advisory lock and the `FOR NO KEY UPDATE` row lock that a disable takes
  ([cloud.md § Users](../architecture/cloud.md#users)):
  - the last-admin check: deleting the last active admin is `409 users.last_admin`
  - `is_active = false`, `deletion_requested_at = now()`
  - every session and device revoked; the live sessions deleted, with their `end` events
  - the audit row `user.delete_request` with `{ "via": "admin" | "self", "purge_after" }`
- An admin who deletes their own account through the admin route gets `409 users.cannot_disable_self`, as for a
  disable ([ADR 0056]).
- (lead) A delete of a user whose deletion is already pending answers `200` with the user and writes no audit row.
  Reason: a request that changes nothing writes no row ([cloud.md § Roles and permissions](../architecture/cloud.md#roles-and-permissions)),
  and the client's retry must not fail.
- **The self-delete** counts as a login attempt of the user's email from the client IP, like a password change: the
  same limits run before the password is checked, and a wrong password is `401 auth.invalid_credentials` and counts as
  a failure. On success the cookie is cleared and the answer is `204`.
- `purge_after` is `deletion_requested_at` plus `GTT_TRASH_RETENTION_DAYS`, as the server's setting was when the
  answer was made; a later change of the setting moves it.

### Cancelling

- `POST /api/v1/admin/users/{id}/cancel-deletion` clears `deletion_requested_at` and sets `is_active = true`, under the
  same locks, and writes `user.delete_cancel` with the admin as actor. A user without a pending deletion is
  `409 users.deletion_not_pending`. The user's sessions and devices stay revoked: the user logs in again and pairs again.

### The purge

- (lead) **A job every hour**, the first run 10 minutes after the start, one replica at a time (an advisory lock, as
  the M7 jobs), purges each user whose `deletion_requested_at` is older than `GTT_TRASH_RETENTION_DAYS`, one user at a
  time. Reason: "daily" in [ADR 0056] is a bound, not a schedule; an hourly tick costs one indexed query and purges a
  user within an hour of the date that the admin was shown.
- For each user, first the files: every blob file of the user and the temp file of every open upload, where a file that
  is already gone is not an error. Then one transaction, which locks the user row and checks again that the deletion is
  still pending and old enough, so a cancel that won the race is kept:
  - clears `profile_picture_blob_id`;
  - deletes, children first: `admin_save_unlocks` of the user's games and of the user as an admin, `upload_sessions`,
    `save_snapshot_entries` (through `save_snapshots`), `save_snapshots`, `blobs`, `user_game_daily_totals`,
    `live_sessions`, `game_sessions`, `imported_offsets`, `device_game_mappings`, `user_games`,
    `private_mode_periods`, `oauth_refresh_grace` and `auth_sessions`, `oauth_authorization_codes`, `devices`,
    `invites` that the user created, `user_roles`;
  - sets `deleted_at = now()` and clears `email`, `username`, `password_hash` and `display_name`;
  - writes `user.purge` with no actor and the counts of what it deleted.
- A file deleted in the first step whose row stays because the transaction failed belongs to a user who is gone; the
  next run deletes the rest.
- An invite that the user redeemed keeps its row without the user (`SET NULL`); `audit_log` keeps every row.

### Tombstones

- (lead) **A tombstone is in no list and answers `404` on every route**, the admin routes included (the users list, a
  `PATCH`, roles, the password reset, quotas, storage, save access, delete, cancel). `reset-password` treats it as an
  unknown name. Reason: there is nothing left to manage, and the audit log view of S3 shows it as "deleted user" and
  its ID.
- The admin users list shows a pending deletion with its `purge_after`, and the storage overview keeps the user until
  the purge.

## Consequences

- An admin can undo a deletion for 30 days by default. The user must log in again and pair the desktop again, because
  the request revoked everything.
- A purge that stops half way ends at the next hourly run.
- The purge is in the rollup's consistency test ([ADR 0074]).
- The saves of the user's user games go with the user; the trash rule of [ADR 0071] is for a single user game.

[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0071]: 0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md
[ADR 0074]: 0074-migration-0004-and-the-rollup.md
[ADR 0075]: 0075-presence-the-sse-feed-and-the-relay-between-replicas.md
