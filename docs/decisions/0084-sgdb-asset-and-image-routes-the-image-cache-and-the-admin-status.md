# 0084: The SGDB asset and image routes, the image cache on the data volume with LRU eviction, and the admin's SGDB status

**Status:** Accepted (2026-12-21). Amended by [ADR 0088](0088-s3-security-review-and-implementation-details.md).

## Context

M6 built the search and game lookup of the SGDB proxy, with the Postgres cache `sgdb_cache`, single-flight, the
per-user limit and the global upstream limit ([ADR 0046]). cloud.md planned the asset and image routes for M8: an
image is fetched by asset ID, never by URL, from the URL in the server's own cached list, and images are cached on
disk under `GTT_SGDB_CACHE_MAX_BYTES` (default 2 GiB) with LRU eviction
([cloud.md § SteamGridDB proxy](../architecture/cloud.md#steamgriddb-proxy)). [ADR 0081] decided that images are served
as fetched; [ADR 0082] decided the routes. All items here were decided by the lead engineer during the S3 planning,
with their reasons.

## Decision

### Asset lists

- An asset list is cached in `sgdb_cache` under `assets:<sgdb_id>:<kind>`, for the same 7 days, with "SGDB does not
  know this game" for 1 day. Migration `0005` widens the key `CHECK` to `search:`, `game:` and `assets:`.
- (lead) The cached list holds each asset's ID, kind, size, format, score and URL. The URL never leaves the server: the
  answer `SgdbAssets` has the ID, kind, size and MIME type only. Reason: the image route must find the URL in the
  server's own data, and a client never needs it.
- Only PNG, JPEG and WebP assets are kept; an ICO icon is left out ([ADR 0082]).

### The image routes

- `…/assets/{asset_id}/image` finds the asset in the cached lists of that SGDB game (icons, then heroes; a list that is
  not cached is fetched). An asset that is in neither list is `404`. The route never reads a URL from the request.
- `…/image?kind=` picks with `sgdb::select::best_icon` or `best_hero` from the cached list, and serves that asset as
  the route above does. A game with no asset of the kind is `404`.
- (lead) The answer: the bytes as fetched, `Content-Type` from the format that the `sgdb` crate found in the bytes
  (`image/png`, `image/jpeg` or `image/webp`), `X-Content-Type-Options: nosniff`, `Content-Security-Policy: sandbox`,
  and `Cache-Control: private, max-age=86400` instead of `no-store`. Reason: the bytes of an asset ID do not change, a
  day keeps a removed asset off a screen within a day, and `private` keeps shared caches out.
- Without a key every route answers `404 sgdb.disabled`, as before.

### The image cache

- (lead) A table `sgdb_images (asset_id, sgdb_game_id, kind, format, size_bytes, storage_key, fetched_at,
  last_used_at)`, the key `asset_id`, with indexes on `last_used_at` and `fetched_at`. The file is
  `<data>/sgdb-images/<k0k1>/<storage_key>`, a random UUID as in the blob store, written to `tmp/` first and renamed.
  Reason: the rows and the files are shared by every replica, like the blob store ([ADR 0061]); a file name never comes
  from SGDB.
- A hit serves the file and sets `last_used_at` when it is more than an hour old. Reason: one write an hour per image,
  not one per view.
- A row older than the 7-day TTL is a miss: the list and the image are fetched again, so an asset that SGDB removed is
  not served from the cache for longer than the TTL.
- A miss goes through single-flight per asset ID and through the global upstream limit, and counts against the user's
  SGDB limit ([ADR 0082]). The `sgdb` crate's download already checks the host allowlist, the `Content-Type`, the magic
  number and the 10 MiB cap. A row that another replica inserted first wins; the second file is deleted.
- **Eviction.** (lead) After an insert puts the total of `size_bytes` over `GTT_SGDB_CACHE_MAX_BYTES`, the server
  deletes the least recently used rows until the total is at most 90 % of the cap, under a transaction-level advisory
  lock so that two replicas do not evict at once, and deletes their files after the commit. Reason: 10 % of room keeps
  eviction from running on every insert. The hourly job `PREFIX + 8` does the same, and the daily orphan sweep deletes
  files under `sgdb-images/` that have no row, when older than 24 hours.
- `GTT_SGDB_CACHE_MAX_BYTES` is a whole number of bytes, at least 16 MiB; the default is 2 GiB.

### The admin's status

- `GET /api/v1/admin/sgdb` (`server.settings`) answers: whether a key is set; the `sgdb_cache` rows by kind (search,
  game, assets, not found); the image cache's files, bytes, cap and the oldest `last_used_at`; this replica's counters
  since its start (upstream requests, failures, refusals for the upstream limit, the time of the last failure); and the
  numbers of verified and unverified catalog games. (lead) Reason: what an admin needs to see whether the key works,
  whether the cache is full, and how many games wait for the verifier. The counters are per replica ([ADR 0053]), and
  the page says so.

## Consequences

- A page of game icons costs the server one disk read per icon after the first view, and nothing in the user's SGDB
  limit.
- The image cache never grows past its cap by more than one image, and shrinks at once when an operator lowers it.
- Two replicas can fetch the same image once each; one row and one file stay.

[ADR 0046]: 0046-sgdb-proxy-search-and-game-lookup-in-m6.md
[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0061]: 0061-uploads-the-blob-store-and-quotas.md
[ADR 0081]: 0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
[ADR 0082]: 0082-c3-wire-types-their-release-and-the-s3-routes.md
