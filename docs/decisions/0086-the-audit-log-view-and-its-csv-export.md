# 0086: The audit log view: filters, paging, details as key and value, deleted users, and a CSV export safe against formula injection

**Status:** Accepted (2026-12-21). Amended by [ADR 0088](0088-s3-security-review-and-implementation-details.md).

## Context

Every admin write adds an `audit_log` row: the actor, the action, the target, details without secrets, and the IP
([cloud.md § Roles and permissions](../architecture/cloud.md#roles-and-permissions)). The table is append-only. The
permission `audit.read` has been seeded since M5, and no route reads the table. [ADR 0081] decided what the view
offers; [ADR 0082] decided the routes. All items here were decided by the lead engineer during the S3 planning, with
their reasons.

## Decision

### The list

- `GET /api/v1/admin/audit` (`audit.read`) answers `AuditPage { entries, next_before }`, newest first (`created_at`,
  then `id`, both descending), up to `limit` entries (1 to 200, default 50). `before` is the ID of the last entry of
  the page before; `next_before` is `null` on the last page.
- **Filters**, all optional and combined with "and":
  - `user`: a user ID, or (lead) a username, compared in its NFKC, lower-cased form. An entry matches when the user is
    the actor or the target (`target_type = 'user'`). Reason: an admin knows the name; a purged user has only the ID.
    An unknown username matches nothing.
  - `from` and `to`: RFC 3339 times; `from` is included, `to` is not. The web UI sends the start and the end of the
    chosen local days.
  - `action`: one of `AUDIT_ACTIONS`, the list of every action the server writes. (lead) A test fails when the code
    writes an action that the list lacks. Reason: the web UI offers the list as a menu.
  - `target_type`: one of the target types the server writes (`user`, `user_game`, `device`, `invite`, `game`).
- (lead) Migration `0005` adds an index on `(action, created_at)`; `created_at`, `(target_type, target_id)` and
  `actor_user_id` have one since M5.

### An entry

- `AuditEntry { id, created_at, action, actor, target_type, target_id, target_user, details, ip }`. `actor` and
  `target_user` (for a target of type `user`) are `AuditUser { id, username, deleted }`: the current username, or
  `deleted: true` with no name for a tombstone. The web UI shows "deleted user" and the ID ([ADR 0056], [ADR 0077]).
  An entry without an actor (the purge, `reset-password`) has `actor: null`.
- (lead) **Details as key and value.** The server flattens the JSON: an object's keys are joined with `.`, an array's
  items get their index, and a value is its JSON text (a string without quotes, `null` as `null`). At most 100 pairs
  an entry, and a value is cut at 1 000 characters. Reason: the web UI shows a list without parsing JSON, and the CSV
  needs the same text.

### The export

- `GET /api/v1/admin/audit/export` takes the same filters and answers `text/csv; charset=utf-8`, as an attachment
  named `audit-<YYYYMMDD-HHMMSS>.csv`, with `X-Content-Type-Options: nosniff`, `Content-Security-Policy: sandbox` and
  `Cache-Control: no-store`, newest first, at most 100 000 rows ([ADR 0082]). It is streamed from the database in
  pages.
- Columns: `time` (RFC 3339, UTC), `action`, `actor_id`, `actor`, `target_type`, `target_id`, `target`, `ip`,
  `details` (the pairs as `key=value`, joined by `; `). `actor` and `target` are the username, `deleted user`, or empty.
- **Formula injection.** (lead) Every cell is quoted, with `"` doubled, and a cell that starts with `=`, `+`, `-`, `@`,
  a tab or a carriage return gets a leading `'`. Reason: the OWASP rule for CSV injection; usernames, display names
  and details are user input, and a spreadsheet app would run a cell that starts with `=`.
- (lead) The file starts with a UTF-8 byte order mark. Reason: Excel reads a file without it in the local code page.
- An export writes no audit row: reading the log is not an admin write.

## Consequences

- An admin can find every entry about one user, including a purged one by ID.
- The CSV opens in a spreadsheet app without running any cell.
- An export of more than 100 000 rows needs a narrower filter.

[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0077]: 0077-disabling-and-deleting-users-as-built.md
[ADR 0081]: 0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0082]: 0082-c3-wire-types-their-release-and-the-s3-routes.md
