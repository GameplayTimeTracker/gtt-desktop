# 0056: Disabled users are hidden from everything public; a deletion disables at once and purges after the retention period into an anonymous tombstone row

**Status:** Accepted (2026-12-19)

## Context

An admin can disable a user in M5: the user cannot log in, and their sessions and devices end. Nothing deletes a user
([ADR 0036]). The foreign key from `audit_log` to `users` has `NO ACTION`, so a user with audit entries cannot be
deleted, and `SET NULL` cannot replace it, because the append-only trigger refuses the update that it would run.

M8 adds what other users see: the presence feed, public profiles, public totals and rankings. Open points: whether a
disabled user still shows there and still counts; whether the server deletes users at all, or only disables them and
removes their personal data; and if it deletes, how the audit rows keep their actor and what happens to the user's
data.

A user who leaves may ask for their data to be removed, and an operator in the EU must do it on request.

Items marked (lead) were decided by the lead engineer when the decisions were written down, with the reason. The
other items were decided by the project owner.

## Decision

### A disabled user is hidden everywhere

- From M8, a user with `is_active = false` is left out of **everything other users see**: the presence feed, public
  profiles (`404`, as for an unknown user), per-game and overall rankings, and the anonymous per-game totals. The
  queries filter on `users.is_active`, so enabling the user brings everything back.
- Their data stays: sessions, the rollup rows, snapshots, blobs and their quota use.
- (lead) Disabling also ends the user's live presence and sends the end event to the feed. Rankings and public totals
  follow within their 5-minute cache. Reason: the feed is live, and a cached ranking is already allowed to be 5
  minutes old.

### Deletion is an anonymous tombstone

- The server deletes users by **anonymizing them in place**. The `users` row stays, with its ID, so the foreign key
  from `audit_log`, its `NO ACTION` rule and the append-only trigger stay as they are.
- The purge sets `deleted_at`, and clears `email`, `username`, `password_hash`, `display_name` and
  `profile_picture_blob_id`. The email and the username are free to use again.
- The purge deletes every row that belongs to the user: `user_roles`, `auth_sessions`, `devices`, OAuth codes,
  invites that the user made, `user_games` with their mappings, `game_sessions`, `imported_offsets`,
  `user_game_daily_totals`, `private_mode_periods`, `live_sessions`, `save_snapshots` with their entries,
  `upload_sessions`, `admin_save_unlocks` for the user's games, and `blobs`, with the blob files on the volume.
- Shared catalog rows (`games`, `game_external_ids`) stay: they describe games, not the user.
- Audit rows stay. An audit row whose actor or target is a deleted user shows "deleted user" and the ID.

### Who deletes, and when

- **An admin** deletes a user from the users page (`DELETE /api/v1/admin/users/{id}`, `users.manage`).
- **A user** deletes their own account from the profile page (`POST /api/v1/me/delete` with `current_password`).
  (lead) A wrong password gets the same `401` as a login, under the login limits. Reason: a stolen session cookie
  alone must not delete the account.
- The last active admin cannot be deleted (`409 users.last_admin`), under the same advisory lock as a disable. An
  admin can delete their own account only from the profile page, like any user.
- **A deletion disables first and purges later.** The request sets `is_active = false` and `deletion_requested_at`,
  revokes all sessions and devices, and the user is hidden at once. A daily job purges each user whose
  `deletion_requested_at` is older than `GTT_TRASH_RETENTION_DAYS` (default 30), the period of the snapshot trash.
- **An admin can cancel** a pending deletion in that period
  (`POST /api/v1/admin/users/{id}/cancel-deletion`), which also enables the user. (lead) Enabling a user with a
  pending deletion through `PATCH` gets `409 users.deletion_pending`. Reason: one explicit action that undoes a
  deletion is clearer than an enable that also does it.
- (lead) The purge deletes the blob files first, then every row in one transaction. Deleting a file that is already
  gone is not an error, so a purge that stops half-way runs again at the next tick and ends the same way. Reason: a row
  without its file is harmless for a user who is already gone, and a file without its row would never be found again.
- **Audit rows:** `user.delete_request` (actor: the admin, or the user, with `{ "via": "admin" | "self", "purge_after" }`),
  `user.delete_cancel`, and `user.purge` with no actor and the counts of what it deleted. None of them holds the
  email or the username.

### Schema

- (lead) The M8 migration adds `deletion_requested_at` and `deleted_at` to `users`, makes `email`, `username` and
  `password_hash` nullable, and adds a `CHECK` that they are set exactly when `deleted_at` is not. Reason: a tombstone
  must not hold a made-up email or username that could clash with a real one. This is the one exception to the rule
  that M5 tables get no new columns ([ADR 0036]).
- Login, the email and username indexes and every user lookup already skip rows without an email or a username.

## Consequences

- A disabled or deleted user disappears from every public page, and the per-game totals of other players change with
  it.
- An operator can honor a request to delete an account without SQL and without changing the audit log.
- Old audit rows may still hold the user's earlier display name or email in their details (for example a
  `user.update`). The log is append-only, so they stay. The operator guide says so, as part of the security record that
  the log keeps.
- A deletion by mistake, or from a hijacked admin account, can be undone for 30 days. After the purge it cannot: the
  operator's own backups are the only copy.
- The consistency test of [ADR 0055] includes the purge, which deletes rollup rows.

[ADR 0036]: 0036-postgres-schema-migrations-and-test-database.md
[ADR 0055]: 0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md
