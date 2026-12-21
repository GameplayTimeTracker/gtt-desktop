# 0082: The C3 wire types in `gtt-common` v0.4, a `pictures` flag in server-info, and the S3 routes, groups, limits and error codes

**Status:** Accepted (2026-12-21)

## Context

S3 (pictures, SGDB images and admin tools on the server) and D2 (the desktop's side of the picture sync and of SGDB
images through the proxy) speak one API. Its types belong in `protocol`, which both pin by tag ([ADR 0054]); C3 in the
`gtt-common` roadmap is that work ([ADR 0070]). `protocol` is at `v0.3.1`. C2 was released as `v0.3.0` with its fixes
as `v0.3.x` ([ADR 0072]).

cloud.md named the avatar route (`GET /api/v1/users/{id}/avatar`) and the four SGDB routes with `kind=icon|hero|grid`.
It did not name the picture upload, history, pick and removal routes, the catalog merge and audit routes, their
shapes, groups or error codes. [ADR 0081] records the owner's decisions; neither the server nor the desktop has a
public release, so no compatibility code is written for earlier builds.

All items here were decided by the lead engineer during the S3 planning, with their reasons.

## Decision

### Release

- (lead) C3 is tagged `v0.4.0` once its types are written, and each later fix that S3 needs is a `v0.4.x` tag. The
  server pins the tag. Reason: the process of [ADR 0059] and [ADR 0072], which worked.
- (lead) `ServerInfo` gets `pictures: bool`, `#[serde(default)]`. An S3 server sends `true`. `API_VERSION` stays `1`.
  Reason: as with `save_storage` and `social`, a D2 desktop learns whether the picture routes exist without a version
  bump, and skips the picture sync when the flag is `false`.

### What C3 holds

- (lead) `protocol::pictures`: `ProfilePictures { current, updated_at, pictures }`, `ProfilePicture { id,
  created_at }`, the pick request `PictureSelect { picture_id }`, the crop query `PictureCrop { x, y, size }`,
  `PictureSize` (64, 128, 256, 512) and the limits as constants (10 MiB a body, 1 MiB an SVG, 8192 pixels a side, 5
  pictures, the accepted MIME types).
- (lead) `PublicUser` gets `avatar: Option<Uuid>`, the ID of the current picture, and `PublicGame` gets `sgdb_id`.
  Reason: a list of 100 users or games must not cost 100 requests that answer `404` to learn that no picture exists,
  and a picture URL that names the picture can be cached (below). The fields are added in place: no release has
  shipped C2.
- (lead) `protocol::sgdb` gets `SgdbAssetKind` (`icon`, `hero`), `SgdbAsset { id, kind, width, height, mime }` and
  `SgdbAssets { assets }`. The `sgdb` crate is not changed: it already lists and downloads.
- (lead) `protocol::catalog`: `CatalogGame`, `CatalogPage`, `CatalogMergeRequest { into_game_id }`,
  `CatalogMergePreview` with its `CatalogFold` entries, and `CatalogMergeResult`.
- (lead) `protocol::audit`: `AuditEntry` (with `AuditUser { id, username, deleted }` for the actor and a target user,
  and the details as a list of `AuditDetail { key, value }`), `AuditPage`, the query `AuditQuery`, and the list of
  action names `AUDIT_ACTIONS`. Reason: the roadmap puts the merge and audit types in C3. The admin SGDB status stays
  local to the server, like the other admin types of M5: no desktop reads it.
- New error codes in `protocol::codes` (below).

### Routes

"Either" takes the cookie or a bearer token, "a session" only the cookie, as in
[cloud.md § API routes (M6)](../architecture/cloud.md#api-routes-m6). A route in the bearer group takes either.

| Route | Needs | Group | Answer |
|-------|-------|-------|--------|
| `GET /api/v1/me/pictures` | either | bearer | `ProfilePictures`: the current picture's ID and `updated_at`, and the history, newest first |
| `POST /api/v1/me/pictures?x=&y=&size=` | either; a device needs `can_upload` | bearer | The image as the raw body (up to 10 MiB), with its `Content-Type`. `201 ProfilePictures`; the new picture is current |
| `PUT /api/v1/me/pictures/current` | either; a device needs `can_upload` | bearer | Body `PictureSelect { picture_id }`: a picture of the history becomes current. `ProfilePictures` |
| `DELETE /api/v1/me/pictures/current` | either; a device needs `can_upload` | bearer | The removal: no current picture. `ProfilePictures` |
| `DELETE /api/v1/me/pictures/{id}` | either; a device needs `can_upload` | bearer | Deletes a picture of the history; the current one is removed too. `ProfilePictures` |
| `GET /api/v1/pictures/{picture_id}/{size}` | either; a bearer token reads only its own user's pictures | bearer | `image/webp` |
| `GET /api/v1/sgdb/games/{sgdb_id}/assets?kind=icon\|hero` | either | bearer | `SgdbAssets` |
| `GET /api/v1/sgdb/games/{sgdb_id}/assets/{asset_id}/image` | either | bearer | The image as fetched |
| `GET /api/v1/sgdb/games/{sgdb_id}/image?kind=icon\|hero` | either | bearer | The best image of the kind, as fetched |
| `GET /api/v1/admin/sgdb` | `server.settings` | session | `SgdbStatus` (local to the server) |
| `GET /api/v1/admin/games?q=&merged=&unverified=&after=&limit=` | `catalog.merge` | session | `CatalogPage` |
| `GET /api/v1/admin/games/{id}/merge-preview?into=` | `catalog.merge` | session | `CatalogMergePreview` |
| `POST /api/v1/admin/games/{id}/merge` | `catalog.merge` | session | Body `CatalogMergeRequest { into_game_id }`. `CatalogMergeResult` |
| `GET /api/v1/admin/audit?user=&from=&to=&action=&target_type=&before=&limit=` | `audit.read` | session | `AuditPage` |
| `GET /api/v1/admin/audit/export?user=&from=&to=&action=&target_type=` | `audit.read` | session | `text/csv`, as an attachment |

- (lead) **The upload is one request with the raw image as its body**, not a resumable upload and not multipart.
  Reason: 10 MiB fits the request limits ([ADR 0060]); the picture never enters the blob store ([ADR 0081]); and a raw
  body needs no multipart parser. The crop is the query `x`, `y`, `size` (all three or none).
- (lead) **A picture URL names the picture, not the user.** `GET /api/v1/users/{id}/avatar` of the old plan is
  replaced by `GET /api/v1/pictures/{picture_id}/{size}`. Reason: the bytes behind a picture ID never change, so the
  answer can be cached by the browser, and a list then loads each avatar once. A picture of another user is served
  only while it is that user's current picture and the user is active ([ADR 0083]).
- (lead) **The picture routes are in the bearer group**, because the desktop syncs the picture both ways (D2). A
  device needs `can_upload` to change the picture. Reason: a device that the user limited should not change what other
  users see; reading needs nothing, like the user game list.
- (lead) **The best-image route** answers the image of `sgdb::select::best_icon` or `best_hero` over the listed
  assets. Reason: the web UI shows one icon per game in a list, and one request per icon is half the cost of a list
  request and an image request. It still takes no URL.
- (lead) **`grid` is not a kind.** The `sgdb` crate lists icons and heroes only, and the web UI needs no grid. An icon
  in ICO format is left out of every list, because [ADR 0081] serves only PNG, JPEG and WebP.
- The admin SGDB status, the catalog merge and the audit view take only the cookie, like every admin route.

### Limits

- Body limits: the picture upload 10 MiB (an SVG body over 1 MiB is refused after the read with
  `pictures.invalid`); the other new routes keep 64 KiB.
- (lead) **Picture writes** (the upload, the pick, the removal and the delete) are limited per user to 30 an hour,
  burst 10, per replica ([ADR 0053]): `429 rate_limited`. **Conversions** run at most 2 at once per replica; a request
  waits up to 10 s for a slot, then gets `503 pictures.busy` with `Retry-After: 5`. Reason: a conversion can use a few
  hundred MB and a few seconds of CPU.
- (lead) **SGDB asset lists and images count against the user's SGDB limit only when they go upstream.** A cache hit
  costs nothing. Reason: a page of game icons would otherwise spend the 30 requests a minute in one view. Search and
  game lookup keep counting every request.
- The audit export holds at most 100 000 rows, the newest first, and one export runs at once per admin per replica; a
  second gets `429 rate_limited` with `Retry-After: 5`.

### Error codes

- `pictures.unsupported_type`, `415`: a `Content-Type` that is not `image/jpeg`, `image/png`, `image/webp` or
  `image/svg+xml`, or bytes that are not the declared format (an AVIF or GIF, say).
- `pictures.invalid`, `422`: the image does not decode, a side is over 8192 pixels or is 0, the SVG breaks a limit or
  declares a DOCTYPE, or the conversion took too long.
- `pictures.busy`, `503` with `Retry-After: 5`: no conversion slot within 10 s.
- `catalog.same_game`, `409`: a merge of a game into itself.
- `catalog.already_merged`, `409`: the game or the target was merged already.
- A crop with only some of `x`, `y` and `size`, or a `size` of 0, is `422` with `crop: validation.invalid_body`. A crop
  that reaches past the image is moved and shrunk into it, not refused ([ADR 0083]).
- An unknown picture, asset, catalog game or size is `404 not_found`. An audit filter that does not parse is `422`
  with the field's name.

## Consequences

- The server and the desktop build against `v0.4.0` at once, and a fix is one small tag away.
- A D2 desktop can tell an S3 server from an S2 server without a version bump.
- Every list that shows users or games can show their pictures without a request per row that may fail.
- The old avatar route is gone from the plan; nothing built used it.

[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0054]: 0054-three-repositories-and-a-published-server-image.md
[ADR 0059]: 0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md
[ADR 0060]: 0060-save-storage-routes-limits-timeouts-and-error-codes.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
[ADR 0072]: 0072-c2-social-wire-types-their-release-and-the-s2-routes.md
[ADR 0081]: 0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0083]: 0083-profile-pictures-files-conversion-history-and-sync.md
