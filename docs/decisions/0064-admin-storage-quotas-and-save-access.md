# 0064: Admin storage: quotas and usage in S1, and save access behind the confirmation string with an unlock per admin and an audit entry for each unlock and download

**Status:** Accepted (2026-12-19)

## Context

S1 enforces quotas ([ADR 0061]), but the server roadmap put the admin quota pages in S2.
[cloud.md § Roles and permissions] describes admin access to saves: the `files.read_any` permission, a confirmation
string `<username>/<game display name>`, an unlock for that user game for 15 minutes stored in `admin_save_unlocks`,
and an audit entry for every unlock and every download. Admins see storage use per user without an unlock.

Open points: whether S1 lets admins change a quota, which routes the unlock covers, what an admin may see before an
unlock, how the string is compared, and which audit actions are written.

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner or come from the docs.

## Decision

### Quotas and usage (moved from S2)

- `PUT /api/v1/admin/users/{id}/quota` (`users.manage`) with `{ quota_bytes }`: a number of bytes from 0 to 2^53 − 1,
  or `null` for unlimited. The audit action is `user.quota`, with the old and the new value; the same value again
  writes nothing.
- `GET /api/v1/admin/storage` (`storage.view`): every user with `quota_bytes`, `used_bytes` (stored blobs),
  `reserved_bytes` (open uploads), `snapshot_count` and `trashed_snapshot_count`; the totals; and the free and total
  bytes of the data volume.
- New users get `GTT_DEFAULT_QUOTA_BYTES` (default 10 GiB) whichever way they are created: setup, the env bootstrap,
  registration, an admin.
- The admin user page shows the usage and a quota field with an **Unlimited** choice. The storage page lists every
  user, largest first.
- A lowered quota deletes nothing. It refuses new uploads until the user is under it.

### Save access

- `GET /api/v1/admin/users/{id}/user-games` (`files.read_any`) lists the user's games with their display names,
  snapshot counts and sizes, without an unlock. (lead) Reason: the admin must see the game's name to type the
  confirmation string, and the name and the size say nothing about what the saves hold.
- `POST /api/v1/admin/user-games/{id}/unlock` (`files.read_any`) with `{ confirmation }`. The string must equal
  `<username>/<display name>` exactly: (lead) no trimming and no case folding. Reason: the point is that the admin
  types what they are about to open, as in GitHub's delete dialog. A wrong string is `422 admin.confirmation_mismatch`.
  The right one inserts an `admin_save_unlocks` row valid for 15 minutes and answers `201 { expires_at }`.
- (lead) An unlock is for one admin and one user game. Another admin needs their own. A new unlock while one is live
  adds a row with a new expiry.
- (lead) At most 10 unlock attempts a minute per admin, in memory per replica ([ADR 0053]); more get
  `429 rate_limited`.
- With a live unlock, and still `files.read_any`, the admin can list every snapshot of that game, the trash included
  (`GET /api/v1/admin/user-games/{id}/snapshots`), read a manifest, and download an archive. Without one:
  `403 admin.unlock_required`. A snapshot of another game is `404`, whatever the admin unlocked.
- (lead) The admin routes download only archives, not single blobs. Reason: one audit entry per download that names
  the snapshot is what the docs ask for, and the archive is the whole snapshot.
- The admin save routes are read-only. An admin cannot delete, undelete or purge another user's snapshots.

### Audit

New actions, each with the admin as actor and the IP:

| Action          | Target                 | Details                                  |
|-----------------|------------------------|------------------------------------------|
| `user.quota`    | the user               | `{ old, new }` in bytes, `null` for unlimited |
| `save.unlock`   | the user game          | `{ user_id, expires_at }`                |
| `save.download` | the user game          | `{ user_id, snapshot_id }`               |

A failed confirmation writes no row: it changes nothing. The user is not told, and cannot read these entries, as
before.

## Consequences

- An operator can fix a quota in S1 without SQL, and the existing accounts that the migration capped can get more
  space at once ([ADR 0061]).
- Every look at another user's saves needs a deliberate, typed confirmation, lasts 15 minutes at most, and leaves an
  audit row for the unlock and for each archive. Listing a user's games without an unlock reveals their names and
  sizes to holders of `files.read_any`.
- S2 still adds the audit log view; until then the entries are in the database only.

[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0061]: 0061-uploads-the-blob-store-and-quotas.md
[cloud.md § Roles and permissions]: ../architecture/cloud.md#roles-and-permissions
