# 0100: SteamGridDB previews through the core, an image cache by asset ID, and images that the user picked

**Status:** Accepted (2026-12-22). Amends [ADR 0020] (a refresh and the user's images) and [ADR 0090] (SGDB images
through the proxy). Amended by [ADR 0102](0102-d4-security-review-and-implementation-details.md) (one
decode at a time, and the pace of the calls).

## Context

D4 shows the images of each search result, lets the user choose among several icons and heroes, caches images on disk by
asset ID, and keeps an image that the user picked ([ADR 0096] § 2, [ADR 0097] § 1). What limits the design:

- The CSP allows no remote image, so every preview comes through the core.
- One preview costs two calls: the asset list and the image. A search returns up to 20 games, so all their icons and
  heroes cost 80 calls. The server gives a user 10 upstream calls at once and then one every 2 s ([ADR 0046]).
- The database does not know where an image came from, so a refresh replaces an image that the user chose.

All items here were decided by the lead engineer, with their reasons, unless they are named as the owner's.

## Decision

### 1. Previews

- `assets_sgdb_preview(request, sgdb_id, kind)` returns the best image of a kind as a small picture, and
  `assets_sgdb_choices(sgdb_id, kind)` lists the assets of a verified game: the ID and the size of each, best first,
  at most 30. `assets_sgdb_choice_preview(request, sgdb_id, asset_id, kind)` returns the small picture of one of them.
  `assets_sgdb_choose(game_id, kind, asset_id)` gives it to the game. The core takes the asset ID only from its own list
  for the game's `sgdb_id` and the kind.
- **A preview is a PNG that the core made**, as a `data:` URL: an icon of at most 96 pixels a side, a hero of at most 480
  pixels wide. It is decoded with the limits of the asset pipeline. Reason: the page gets pixels, never SGDB's bytes and
  never a URL, and the CSP already allows `data:` images.
- **The page asks only for the rows that can be seen**, the icon first, and shows a placeholder until the answer comes.
  Reason: most searches end at the first rows.
- **The core paces the calls.** At most 4 previews load at once, the ones that were asked for last first. Through the
  proxy, the core keeps a bucket of its own just below the server's limit. After a `429` every waiting preview waits for
  `Retry-After`. Reason: a refused call costs the user's limit too, and the refresh of a game needs that limit as well.
  So every call through the proxy counts in the bucket, and when a preview and another call both wait, they take turns.
  With a key of the user as second source, a long pause of the proxy sends the previews to the key.
- **The core decodes one image at a time**, in the whole asset pipeline. A decode that has begun runs to its end and
  keeps its turn, also when its preview is cancelled. Reason: a hostile image of 8192×8192 pixels takes about 800 MiB
  while it is decoded and scaled, and a page or a server could pile such decodes up.
- **A request can be cancelled.** `request` is a number that the page chose for one search or one dialog.
  `assets_sgdb_previews_cancel(request)` drops what waits and stops what runs. A new search and a closed dialog
  cancel the old ones.
- Asset lists stay in memory for 10 minutes, at most 200 of them.
- A preview that fails shows the placeholder. Only a missing key or a refused key shows a message.

### 2. The image cache

- The bytes of a downloaded image are kept in `<data>/cache/sgdb/`, one file per source and asset, as they came. The
  name has the source, the kind and the asset ID: `key-icon-<id>` for the user's own key, `p<16 hex digits>-icon-<id>`
  for a server's proxy, with the start of the SHA-256 of the server's address. The folder is outside the images folder,
  so the asset protocol does not serve it. Reason: the images of an asset ID do not change ([ADR 0084]), and one
  download serves the preview, the choice and the game.
- **What one source said counts for that source only.** The proxy of another address is another source. The asset lists
  in memory and the pause after a `429` belong to one pairing, and end with it. Reason: a hostile server could
  otherwise leave a wrong picture that is shown later for the same asset ID with another server or with the key.
- **A cached file is untrusted.** It is opened without following a link, read with the size cap, checked by its magic
  number and decoded with the limits, as a download is. A file that fails is deleted and downloaded again.
- **At most 256 MiB.** When a new file goes over the cap, the files that were not used for the longest time are deleted
  until the cache has 90 % of the cap. The time of the last use is the file's modification time. Reason: no table has
  to match the folder, and the user can delete the folder at any time.
- The cache is not in the database backup and not in an export.

### 3. A refresh downloads only what is missing

- `game` gets the asset ID of its SGDB icon and hero. When the best asset is the one that the game already shows, and the
  file is there, the refresh downloads and writes nothing. When it is another one, the cache is asked first.

### 4. Picked images

Migration 0014 adds to `game`, for the icon and for the hero: the asset ID (or `NULL`), and whether the user picked the
image. An image from before the migration is not picked. Reason: nothing is released, and nobody can tell afterwards.

| How the image came                                               | Picked |
|------------------------------------------------------------------|--------|
| The automatic choice for a new game, and a SteamGridDB refresh   | no     |
| A choice among the icons and heroes of SteamGridDB               | yes    |
| A file from the picker                                           | yes    |
| "Icon from the program", "Hero image from the icon" (the owner's decision) | yes |

- **A SteamGridDB refresh skips a picked icon or hero**, and its answer says so. When both are picked it makes no call.
  A picked image whose file is gone is not skipped. Reason: there is nothing left to keep.
- **"Use the best-rated image"** (`assets_use_best(game_id, kind)`) gets the best SGDB image of that kind and drops the
  pick. If that fails, the image and the pick stay. Reason: an action that fails must not leave the game without its
  image.
- **Remove** takes the image and the pick away, so the next refresh fills the place.
- **A new match** (`assets_set_sgdb_id` with "download the images") keeps picked images too.

### 5. The identify dialog

Each candidate of the identify dialog that has an SGDB ID shows its icon, with the same preview command. The server's
candidates and the SGDB results use the same rows as the search.

## Consequences

- The first screen of a search costs the server about 10 calls at most, and a second look costs none.
- Through the proxy, a long list of results fills slowly: the icons of rows further down come one every few seconds.
- The cache adds at most 256 MiB to the data folder.
- An image that the user chose changes only by an action on that image.

[ADR 0020]: 0020-sgdb-images-and-game-identity.md
[ADR 0046]: 0046-sgdb-proxy-search-and-game-lookup-in-m6.md
[ADR 0084]: 0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md
[ADR 0090]: 0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0097]: 0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
