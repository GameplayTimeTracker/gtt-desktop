# 0065: The S1 web UI: saves per game with zip downloads, the trash, the retention editor, and the admin storage and save access pages

**Status:** Accepted (2026-12-19)

## Context

The server roadmap asks S1 for a web UI that browses snapshots and downloads them as a zip. [cloud.md § Web UI] lists
a saves page (browse, download, delete, trash) and admin pages for storage, quotas and save access. [ADR 0062] adds
trash restore and the retention editor, and [ADR 0064] the quota field and the unlock dialog.

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner or come from the docs.

## Decision

### Pages

- (lead) **Saves** (`/saves`) is a new entry in the navigation. It lists the games with snapshots (count, newest
  snapshot, size) and shows the user's storage use against the quota (`GET /api/v1/me/storage`). Reason: saves are a
  task of their own, and most games in `/games` have none.
  (Amended during the implementation) The page shows the count and the newest snapshot, without a size, because the user
  game type has no size.
- **A game's saves** (`/saves/:userGameId`): the snapshots, newest first, in pages, with time, trigger, device, file
  count and size, and a "Kept" mark. Each row opens its file list (the manifest), and has **Download zip** and
  **Delete** (moves to the trash, after a confirmation that says so). The game page (`/games/:id`) links here.
- **Retention** is a section of the game's saves page: the desktop's sentence, "Keep the newest [N] snapshots
  [and | or] snapshots newer than [X] days", once for auto and once for manual snapshots. **Save** first asks the
  server with `dry_run`; when snapshots would move to the trash, a confirmation names the number.
- **Trash** (`/saves/trash`): every snapshot in the trash, with its game, the time it was deleted and the time it
  will be purged, and **Restore** and **Delete permanently** (with a confirmation that says it cannot be undone).
- **Admin storage** (`/admin/storage`): every user with usage, reserved bytes, quota and snapshot counts, largest
  first, and the free space of the data volume.
- **Admin user page:** the usage and the quota field with **Unlimited**, and a link to the user's saves.
- **Admin save access** (`/admin/users/:id/saves`): the user's games. **Open saves…** opens a dialog that explains
  the audit entry and asks for `<username>/<game display name>`; the button stays disabled until the text matches.
  After the unlock, the page lists the game's snapshots (the trash included, marked), their file lists and
  **Download zip**, with the time left on the unlock. When it runs out, the page goes back to the dialog.

### How downloads start

(lead) A download is a plain link to the archive route, so the browser saves the stream itself, with its own progress
and without holding the zip in memory. Reason: `fetch` and a blob URL would load the whole archive into the page.
The cookie is sent because the link is on the same origin.

### Types

The pages use the generated types of `protocol` and of the server's admin types
([frontend.md § Tokens, requests and types]); no hand-written copy of an API type.

## Consequences

- A user can browse, download, delete and bring back snapshots, and tune cloud retention, without the desktop.
- Admins can set quotas and open a user's saves in S1; the audit log view still comes with S2.
- A download that fails half way is the browser's to retry; the page shows no progress of its own.

[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0064]: 0064-admin-storage-quotas-and-save-access.md
[cloud.md § Web UI]: ../architecture/cloud.md#web-ui
[frontend.md § Tokens, requests and types]: ../architecture/frontend.md#tokens-requests-and-types
