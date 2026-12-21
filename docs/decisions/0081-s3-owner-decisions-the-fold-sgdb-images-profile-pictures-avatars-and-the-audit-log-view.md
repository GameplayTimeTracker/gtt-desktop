# 0081: S3 owner decisions: the fold of a user's two user games in a catalog merge, SGDB images as fetched, profile pictures as WebP files outside the blob store, avatars for every logged-in user, and the audit log view

**Status:** Accepted (2026-12-21)

## Context

S3 is the second half of M8: profile pictures, the asset and image routes of the SGDB proxy, the admin catalog merge
and the audit log view ([ADR 0070]). Its wire types are C3. The docs planned these parts before S2, and several points
were open or no longer fit:

- **The catalog merge** moves every `user_games.game_id` and external ID to the surviving row
  ([cloud.md § Game identity](../architecture/cloud.md#game-identity)). It did not say what happens when one user has a
  user game for each of the two games: the unique index `(user_id, game_id)` of the live user games forbids two.
- **SGDB images** were planned with an image cache, but not how the server serves an image that a third party made.
- **Profile pictures** were a blob of the user, re-encoded as one 512×512 WebP, referenced by
  `users.profile_picture_blob_id` ([cloud.md § Profile pictures](../architecture/cloud.md#profile-pictures)). The
  purge clears the column and blob GC skips such a blob ([ADR 0062], [ADR 0077]). Nothing said which formats are
  accepted, how the square is chosen, or whether earlier pictures are kept.
- **Who sees an avatar** was not settled against the privacy settings of S2 ([ADR 0073]).
- **The audit log view** was named (`audit.read`) but not designed.

The project owner decided the points below before the S3 planning. The planning then asked three more questions
(the target of the fold, the AVIF decoder and the WebP encoder); the owner's answers are part of this ADR.

## Decision

### 1. The fold in a catalog merge

- When one user has user games for both catalog games, the two become one. The user game of the losing catalog game
  is folded into the user's user game of the surviving catalog game. **The user game of the surviving catalog game
  always survives**, whichever of the two is older (the owner's answer in the planning).
- Its sessions, imported offsets, device mappings, snapshots and live sessions move to the surviving user game. The
  surviving user game's display name and retention policies win. Overlapping time counts once: the rollup recomputes
  the surviving user game. Retention may then move snapshots to the trash, where the user can restore them.
- The fold cannot be undone.
- Example: Alice's laptop mapped Hades to game A (40 h, 12 snapshots, keep the newest 10), her PC to the duplicate B
  ("Hades (PC)", 10 h, 3 snapshots). After the merge of B into A she has one "Hades" with about 50 h and 15 snapshots,
  both computers map to it, and the next retention run moves the 5 oldest snapshots to the trash.

### 2. SGDB images

- The server serves an SGDB image **as fetched**: no re-encoding. It serves only PNG, JPEG and WebP, the formats that
  the `sgdb` crate accepts for a download, with an exact `Content-Type`, `X-Content-Type-Options: nosniff` and
  `Content-Security-Policy: sandbox`.

### 3. Profile pictures

- **Accepted inputs:** JPEG (`.jpeg`, `.jpg`), PNG, WebP and SVG. The owner first listed AVIF too, and dropped it in
  the planning: the `image` crate decodes AVIF only through the dav1d C library or a port that is used through a C
  interface, and neither was worth the build cost and the risk for one input format. An AVIF upload is refused.
- The server converts every input to WebP and keeps no original. Quality may be a little lower than the input: the
  picture is never shown large. **The encoder is lossy WebP through `libwebp`** (the owner's answer in the planning):
  the `libwebp-sys` crate compiles the vendored C source with `cc`, and it only encodes pixels that the server decoded
  itself.
- The server stores square, normalised sizes: 512, 256 and 128 pixels, plus others that the UI needs, and serves the
  size asked for.
- **The crop.** The upload lets the user adjust the square crop: the web UI shows a crop step, and the request carries
  the crop square, which the server applies before it scales. Without a crop (for example from the desktop in D2), the
  server takes the centred square.
- **SVG is untrusted input.** The server rasterizes it with no scripts, no external resources (files, URLs, fonts
  outside the bundled ones), and limits on size, nesting and time, before the conversion. Every other format keeps the
  decompression-bomb rules of cloud.md: the dimensions are read first, `image::Limits` is set, and decoding runs on the
  blocking pool.
- **Storage.** Not in the blob store and not in the user's storage quota. The files live in their own folder of the
  data volume, nested by user ID and then by picture: `avatars/<user_id>/<picture_id>/512.webp`, `256.webp`,
  `128.webp`. Each picture has a row that the server uses to find it.
- **History.** The server keeps at most 5 pictures of a user, the current one included. The user can pick a previous
  picture to make it current again. An upload when 5 are stored first deletes the oldest picture (never the current
  one).
- **Removal.** The user can remove the current picture; the user then has no picture (the initials show), and the
  removal is a change with its own `profile_picture_updated_at`, so it syncs to the desktop like an upload (last write
  wins). The removed picture stays in the history until it is pushed out or deleted. A user can also delete a picture
  from the history.
- The purge of a deleted user deletes the user's whole picture folder. A sweep removes picture folders that have no
  row, as the blob orphan sweep does.
- `users.profile_picture_blob_id`, the purge's clearing of it, blob GC's "not a profile picture" check and the web
  uploads of `upload_sessions` (`device_id` `NULL`) go, because pictures leave the blob store.

### 4. Who sees an avatar

- Every logged-in user sees every user's current avatar, whatever the owner's privacy setting. The web UI shows
  nothing to a visitor who is not logged in, so the route needs a login like the rest of the API, but no eligibility
  check. The history is the owner's only.

### 5. The audit log view

- `audit.read`: a paged list, newest first, with filters on the user (actor or target), a date interval and the action
  type, and other filters where they are useful (for example the target type).
- The details are shown as key and value.
- An export to CSV of the filtered list, safe against formula injection in spreadsheet apps.
- An actor or target that is a purged user shows as "deleted user" and its ID ([ADR 0056], [ADR 0077]).

## Consequences

- A merge of a duplicate catalog game cannot fail on the unique index, and a user ends with one game where there were
  two. The admin cannot undo it, so the merge page names the users whose games are folded before the admin confirms.
- An SGDB image costs no CPU to serve, and a browser never renders it as a document of the origin.
- A picture costs at most a few hundred KB of the data volume per user, outside the quota, and every size the UI shows
  is a file read.
- The server needs a C compiler for `libwebp-sys`, as it already does for `aws-lc-sys`.
- An avatar is the one piece of a user that a private default does not hide from other logged-in users.
- [ADR 0082] to [ADR 0087] record the lead engineer's design on top of these decisions.

[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0077]: 0077-disabling-and-deleting-users-as-built.md
[ADR 0082]: 0082-c3-wire-types-their-release-and-the-s3-routes.md
[ADR 0087]: 0087-the-s3-web-ui.md
