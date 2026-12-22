# 0102: The D4 security review: one image decoded at a time, what an image source said counts for that source only, stats slots within the connection pool, and the import's limits and review; and the D4 implementation details

**Status:** Accepted (2026-12-22). Amends [ADR 0028] (the config of a picked save folder), [ADR 0031] and
[ADR 0101] (the limits and the review of an import), [ADR 0044] (the tokens when the address changes), [ADR 0098] (the
stats slots) and [ADR 0100] (decodes, the cache and the pauses).

## Context

A security review of the whole of D4, C4 and S5 covered: the retention question, the state of the cloud account, the
stats on the desktop and the server, the palettes and the chart picture, the SteamGridDB previews, cache and picks, the
export and import with images, the new IPC commands, and the pages of both apps. It assumed a hostile page in the
webview, a hostile server, hostile answers of SteamGridDB, and hostile import files. It found no way to read or write a
file that the user did not pick, no path that reaches the page, and nothing of high severity. It found these gaps:

- **M1.** A preview that the page cancelled gave its place back while its decode still ran. A page that asked and
  cancelled in a loop could start any number of decodes, each with up to 800 MiB of memory for a hostile image.
- **M2.** An import could give a game a stricter retention, and the review only counted "1 changed". The next clean-up
  then deleted older save snapshots for good. The v2 import had the same gap: a game can have snapshots and no config,
  which keeps everything, and the import adds a limit of 30 days or the one of v2. So had a picked save folder, which
  creates the default config with its 30 days.
- **M3.** A zip of 24 MB could hold 10 000 images of 8192 × 8192 pixels. GTT decoded them for hours and held the one
  native-dialog slot all that time, so every other native question was declined.
- **L1.** The disk cache, the asset lists and the pause after a `429` of one server were still used after the account
  moved to another server or to the user's own key. A hostile server could leave a wrong picture or a long pause behind.
- **L2.** The server let 4 stats requests run at once, also when its connection pool was that small. Then the stats could
  hold every connection, and all other requests waited.
- **L3.** The review of a replace did not say that all icons and hero images go too, and that the database backup does
  not contain them.
- **T1** (from D2). **Change address** keeps the account's ID, and the core read the address and the token one after the
  other. A call that waited for a refresh could send the new server's access token to the old address. While a pairing
  was stored, the old access token could go to the new address, and after a crash at that point the old refresh token
  too. A refresh that ended after **Disconnect** stored a token again.
- **C1.** Each refresh, **Use the best-rated image** and choice held its download (up to 20 MiB) while it waited for its
  decode, and a page could start one for each game.

The project owner asked for the fixes and for the decisions to be recorded. All items here were decided by the lead
engineer.

## Decision

### The fixes

- **M1. One image is decoded at a time.** All decodes of the asset pipeline share one permit. It moves into the blocking
  work, so it is held until the decode ends, also when the caller was cancelled. Files, the disk cache and the network
  are read before the permit is taken, and a game's lock comes before it. The chart picture and the profile picture keep
  their own slots. Reason: a hostile image of 8192 × 8192 pixels takes about 800 MiB while it becomes a hero, so two
  permits would allow 1.6 GiB, and a normal image takes 7 to 36 ms.
- **M2. The review counts the snapshots that go.** For each config that an import writes to a game with snapshots, the
  core compares the new policies with the config in the database. No config means "keep every snapshot". A replace
  compares too, because it keeps the snapshots of the games in the file.
  - The stricter games are the first section of the review, for example `12 snapshots. Game: Hades`. Those that lose the
    most come first, so "and N more" never hides the worst, and the last line has the total. A stricter policy that
    deletes nothing yet is listed too, as [ADR 0097] § 2 does.
  - This is the one place where a review shows the name of a game, because the user can recognise the game by nothing
    else. It is the name in the library, not the one in the file. It is escaped, cut to 60 characters, and last on a
    line that starts with the number, so it cannot pose as another line.
  - The second plan writes the config only when the review had this game with exactly these policies and every snapshot
    that they now delete. Otherwise the config is skipped as `not_reviewed`. So a snapshot made during the review can
    cost the user this one config, but never a snapshot that was not counted.
  - A picked save folder gives a game that has snapshots and no config a config without a limit. A limit that the user
    then sets asks the usual question.
- **M3. Imported images are no larger than stored ones, and the slot is free after the review.** An imported image may
  have at most 512 pixels on each side for an icon and 3840 for a hero, because an export never holds a larger one. The
  header decides, before any pixel gets memory. The zip reader refuses a compressed image, because the export only
  stores them. The native-dialog slot is free with the answer to the review.
  - What must not overlap has a turn of its own in the core: an import, a v2 import and an export run one at a time. An
    export during the images of an import would miss some without saying so. An approved update waits for the turn before
    it closes the app.
  - Deletes, purges and restores may run meanwhile. A purged game gets no image. A restore stops with
    `backups.unsafe_path` when an import changed the game's save folder during its dialog, because its undo snapshot
    would hold another folder.
- **L1. What a SteamGridDB source said counts for that source only.** The name of a cached file has its source: `key`,
  or `p` and the first 16 hex digits of the SHA-256 of the server's address. Asset lists, the pace of the calls and its
  pauses belong to one pairing with one address, and end when the account is paired, replaced, moved or forgotten. A
  call that began for one address is never sent to another.
- **L2. The stats use at most half of the connection pool.** A replica has 4 stats slots, or half of
  `GTT_DB_MAX_CONNECTIONS` when that is less, and at least 1. Reason: the sign-in, the sync and the pages must work
  while the stats are busy.
- **L3.** The review of a replace and the help text on the page say both.
- **T1. A token goes only to the address that issued it.** The access token is kept with its address, and both are
  returned together, only while the account is still there. A pairing waits for a running refresh and deletes the old
  refresh token before it stores the new address; if storing then fails, the account needs a new pairing. The answer to
  a refresh, also a refusal, counts only while the account is active at the same address. The changes of tokens and
  status share a short lock that is never held over a call.
- **C1. At most four images are on their way into the store.** An action takes a place before it reads or downloads an
  image and keeps it until the image is saved, so at most 80 MiB wait. The order is always the game's lock, a place, the
  decode, and nobody with a place waits for a lock or a second place. Previews keep the limit of their queue. An import
  and a picked file have one image at a time.

### Known limits, accepted

- Two users with long histories can take all stats slots of a replica. Others then get `429 rate_limited` on the chart
  only. A pool of 1 connection can still be held by one stats request; the
  [operator guide](../guides/cloud-operator.md) asks for at least 4.
- The desktop's own stats queries have no slot. They read the user's own database on the user's own machine.
- The slots of the image decode, the chart picture and the profile picture add up to about 1.8 GiB in the worst case.
- Opening the identify dialog sends the SteamGridDB IDs of the listed games to the server's proxy or to SteamGridDB
  ([ADR 0100] § 5).
- An import file or a server can claim a wrong asset ID for an image. A refresh then says that nothing changed. Removing
  the image and refreshing again repairs it.
- An export leaves out a stored image between 20 and 64 MiB, and counts it as one that could not be read.
- An imported palette can have an `updated_at` far in the future, and a deleted palette leaves no mark. Neither matters
  before palettes are synced. D5 must cap the time and add the mark ([open questions](../open-questions.md)).
- **Cancel** must stay the third button of a native question. On Linux, closing the window answers with the third one.

## Consequences

- A hostile image can hold up other pictures for about 5 s.
- After a change of the server, previews are downloaded again.
- An export file that another program packed again with compressed images is refused.
- An export that the user starts while an import runs does nothing, and so does a second import.
- **Change address** waits for a refresh that runs, up to about 2 minutes when the old server does not answer. This was
  so before.
- A game that lost its config and gets a save folder again keeps all its snapshots until the user sets a limit.

[ADR 0028]: 0028-save-snapshots-and-restore.md
[ADR 0031]: 0031-export-format-version-2-and-the-import-review.md
[ADR 0044]: 0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
[ADR 0097]: 0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
[ADR 0098]: 0098-stats-over-long-ranges-buckets-and-the-split-per-game.md
[ADR 0100]: 0100-sgdb-previews-the-image-cache-and-picked-images.md
[ADR 0101]: 0101-export-with-images-format-version-3.md
