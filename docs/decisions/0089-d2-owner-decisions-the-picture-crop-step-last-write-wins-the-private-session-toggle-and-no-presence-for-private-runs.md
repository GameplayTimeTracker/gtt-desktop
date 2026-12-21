# 0089: D2 owner decisions: the picture with a crop step on the desktop, last write wins by timestamp, the private session as one tray toggle, and no presence at all for a private run

**Status:** Accepted (2026-12-21). Amends [ADR 0073], [ADR 0075] and [ADR 0079] for the desktop's side of presence.

## Context

D2 is the desktop's side of M8 ([ADR 0070]): presence, the private session from the tray, the privacy settings, the
profile picture's two-way sync and SGDB icons and heroes through the cloud proxy. The server side is built (S2 and S3,
[ADR 0071] to [ADR 0088]), and so are its wire types (`gtt-common` `v0.3.x` and `v0.4.0`).

The docs left four points open or settled them in a way that no longer fits:

- **The picture on the desktop.** sync.md had the desktop upload "with no crop: the centred square", and said nothing
  about how a user sets the picture on the desktop at all.
- **Which side wins.** sync.md said "last write wins" by `profile_picture_updated_at`, but not which local time the
  desktop compares, nor what a pick from the history or a removal does on the desktop.
- **The tray.** cloud.md said the user can toggle the private session "in the desktop tray menu", with no shape for
  the menu: on and off, or a duration.
- **Presence of a private run.** [ADR 0073] and [ADR 0079] made a live session that the desktop sends as `private`
  private on the server, and kept it private ("sticky"). They assumed that the desktop sends presence for a private
  run, with `visibility: private`. Such a call still tells the server that the user plays that game now.

The project owner decided the points below before the D2 planning. The planning asked one more question, how the
desktop treats an SVG; the owner's answer is part of this ADR.

## Decision

### 1. The picture on the desktop works like the web UI, with a crop step

- The desktop has a picture section with **Change…**, **Remove**, and the history to pick from, as on the web UI's
  profile page ([ADR 0087]).
- **Change…** opens the native file picker in Rust. No file path comes from the webview ([ADR 0014]).
- **The crop step** shows the image and a square frame that moves and resizes, like the web UI's. The upload carries
  the crop square: `x`, `y` and `size` in the image's own pixels (after the EXIF orientation; for an SVG in its
  intrinsic size).
- **The webview gets only a safe preview from the core**: a PNG that the core encoded from pixels it decoded itself.
  It never gets raw SVG markup or a file path.
- JPEG, PNG, WebP and SVG are accepted, at most 10 MiB (an SVG at most 1 MiB), as on the server.
- **SVG on the desktop** (the owner's answer in the planning): the core rasterizes it with `resvg`, built without text,
  with the server's SVG checks: no DOCTYPE, at most 64 levels of nesting, at most 10 000 elements as written, after
  every `<use>` is expanded and in the `usvg` tree, no external resource (no file, no URL, no `data:` URL), and no
  fonts ([ADR 0083], [ADR 0088]). The core renders the preview from it. The upload sends the original SVG with the crop,
  and the server converts it again with its own checks; the server stays authoritative.

### 2. The sync compares timestamps, last write wins

- A picture change on the desktop (a new picture, a pick from the history, or a removal) changes the user's cloud
  profile. It goes to the server at once, and through the `profile.update` outbox kind when the server cannot be
  reached, so the web UI shows it too.
- On every sync, the desktop compares its `local_users.avatar_updated_at` with the server's `updated_at`
  (`GET /api/v1/me/pictures`). The later one wins: the desktop downloads the server's picture (or clears its own), or
  uploads its own (or removes the server's).

### 3. The tray's private session is one toggle

- The tray menu has one checkable item, **Private session**, with no duration submenu.
- Checking it sends `{ "mode": "on" }`: private until the user turns it off. Unchecking it sends `{ "mode": "off" }`.
- The check mark shows the server's state, also a private session that the web UI started. A timed one
  (`{ "mode": "until" }`, still in the future) shows as checked, and unchecking it ends it.
- The item appears only while an account is connected and `server-info.social` is `true`.

### 4. A private run is fully anonymous: the desktop sends no presence for it

- A game whose session starts while the user is private (a private session, or a private default visibility) sends
  **no presence call at all** for its whole run: no `PUT`, no `DELETE`. This holds even when the private session ends
  while the game runs. It follows the rule that a session's visibility is fixed at its start
  ([desktop-schema.md](../data/desktop-schema.md), `game_session.visibility`).
- When the user turns private while a public game runs, the desktop sends `DELETE` for that game at once, and nothing
  more for that run.
- The play time still syncs through `sessions:batch` with `visibility = private`. The user's own totals need it, and
  the server never shows it to anyone ([ADR 0073]).
- **What this amends.** [ADR 0073] § Presence and [ADR 0079] (M1, the sticky rule) describe what the server does when a
  desktop sends `private`. The server's rules stay as they are: a `PUT` with `private` is still stored private and
  stays private, and the period rule still covers a stale row. A D2 desktop never sends such a `PUT`. A desktop that
  learns from a `PresenceAck` that the server stored `private` treats the run as turned private: it sends `DELETE` and
  nothing more for that run ([ADR 0090]). cloud.md § Presence and sync.md § Profile and settings say so.

## Consequences

- The desktop needs a rasterizer and an image pipeline for pictures that the asset pipeline did not need: SVG through
  `resvg`, EXIF orientation, and a crop. The SVG checks exist twice, on the server and on the desktop.
- A picture that a user sets on the desktop looks the same as one set in the web UI, because the server converts the
  same original with the same crop.
- The tray cannot start a timed private session; the web UI can. The tray shows it and can end it.
- The server's feed and its `live_sessions` never learn of a private run from a D2 desktop, not even its start.
- A wrong local clock can make an old picture win; [ADR 0090] bounds this.

[ADR 0014]: 0014-file-paths-from-native-pickers.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
[ADR 0071]: 0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md
[ADR 0073]: 0073-effective-visibility-the-private-session-and-private-mode-periods.md
[ADR 0075]: 0075-presence-the-sse-feed-and-the-relay-between-replicas.md
[ADR 0079]: 0079-s2-security-review-and-implementation-details.md
[ADR 0083]: 0083-profile-pictures-files-conversion-history-and-sync.md
[ADR 0087]: 0087-the-s3-web-ui.md
[ADR 0088]: 0088-s3-security-review-and-implementation-details.md
[ADR 0090]: 0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
