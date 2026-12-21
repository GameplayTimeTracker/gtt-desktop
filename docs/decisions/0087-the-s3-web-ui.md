# 0087: The S3 web UI: the picture with its crop step and history, avatars, SGDB images, the SGDB status, the catalog merge and the audit log pages

**Status:** Accepted (2026-12-21). Amended by [ADR 0088](0088-s3-security-review-and-implementation-details.md).

## Context

cloud.md listed "profile and avatar" among the user pages, and the audit log view, the SGDB proxy status and the
catalog merge among the admin pages that come with S3 ([cloud.md § Web UI](../architecture/cloud.md#web-ui)). Until S3
a circle with the initials stands where an avatar goes ([ADR 0078]). [ADR 0081] to [ADR 0086] decided what the server
offers. All items here were decided by the lead engineer during the S3 planning, with their reasons.

## Decision

### The picture

- The **profile page** gets a **Picture** section: the current picture (or the initials), **Upload a picture…**,
  **Remove picture**, and the history of up to 5 pictures with **Use this picture** and **Delete** on each.
- **Upload** opens a file picker for `.jpg`, `.jpeg`, `.png`, `.webp` and `.svg`. The page refuses a file over 10 MiB
  or of another type before it sends anything, then shows the **crop step**: the image with a square frame that the
  user moves and resizes (mouse, touch, and the arrow keys with **Shift** for the size), and a round preview. **Save**
  sends the file with the square in the image's own pixels (`naturalWidth` and `naturalHeight`). (lead) The browser
  shows the image from an object URL in an `<img>`, never inline as markup, so an SVG runs no script in the page.
  Reason: an `<img>` renders an SVG without scripts.
- A history of 5 says that the oldest picture that is not current is deleted at the next upload. **Delete** asks for a
  confirmation; deleting the current picture says that the user then has no picture.

### Avatars

- (lead) One component, `UserAvatar`, replaces `AvatarPlaceholder`: the picture of the size that fits (64 for the
  small circles, 128 and 256 for the profile), from `GET /api/v1/pictures/{id}/{size}`, with `loading="lazy"`; the
  initials when the user has no picture or the image fails. The name stays next to it, so the image has an empty
  `alt`. It shows in the header, the feed, profiles, rankings and the admin users list. Reason: one place for the
  fallback and the sizes; lazy loading keeps a list of 100 within the request limits.

### SGDB images

- (lead) When `server-info.sgdb_proxy` is `true`, a game with an SGDB ID shows its icon from
  `GET /api/v1/sgdb/games/{sgdb_id}/image?kind=icon` in the games list, the feed, profiles and the game page, and the
  game page shows its hero as a banner. Without the proxy, or when the image fails, nothing shows in its place (an
  empty box of the same size, so the layout does not move). The images have an empty `alt`: the name is next to them.

### Admin pages

- **SGDB** (`/admin/sgdb`, `server.settings`): the status of [ADR 0084] in a list, with a note that the counters are
  this replica's since its start, and **Refresh**.
- **Catalog** (`/admin/catalog`, `catalog.merge`): the catalog list with a search box and **Unverified only**, each row
  with its SGDB IDs, verified mark and number of players, in pages. **Merge into…** on a row picks the target from the
  same search; the page then reads the preview and shows a confirmation that names both games, the number of user
  games that move, and each user whose two games are folded, with the name that stays. It says that the merge cannot
  be undone and that retention may then move snapshots to the trash. **Merge** is the only button that writes.
- **Audit log** (`/admin/audit`, `audit.read`): the filters (user, from and to dates in the browser's time zone,
  action, target type) in the URL's query, so a filtered view can be linked; the entries newest first with **Load
  more**; each entry with its time, action, actor, target and the details as a key and value list; "deleted user" and
  the ID for a purged user; and **Export CSV**, a plain link to the export with the same filters, so the browser
  saves the file.
- The admin navigation shows each page only with its permission, and the router sends a user without it to the
  profile page, as for the other admin pages.

## Consequences

- No page renders user-supplied markup: pictures and SGDB images are `<img>` sources served with `nosniff` and a
  sandbox policy.
- Every list with avatars and icons loads only the images on the screen.
- The merge confirmation is the admin's only view of who is affected; the audit entry keeps the counts.

[ADR 0078]: 0078-the-s2-web-ui.md
[ADR 0081]: 0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0084]: 0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md
[ADR 0086]: 0086-the-audit-log-view-and-its-csv-export.md
