# Architecture decision records

Each ADR records one decision: its context, the decision itself, and its consequences. ADRs are immutable once they
are accepted. To change a decision, add a new ADR that supersedes the old one, and set the old one's status to
`Superseded by NNNN`.

| #    | Title                                                         | Status   |
|------|---------------------------------------------------------------|----------|
| 0001 | [Desktop business logic runs in-process](0001-in-process-desktop-core.md) | Accepted |
| 0002 | [Monorepo; the C# code is removed from the rewrite branch](0002-monorepo.md) | Accepted; superseded in part by 0054 |
| 0003 | [Cloud server allows plain HTTP, with warnings](0003-plain-http-allowed.md) | Accepted |
| 0004 | [v2 playtime is imported as a per-game offset](0004-legacy-playtime-as-offset.md) | Superseded by 0009 |
| 0005 | [The SteamGridDB ID anchors game identity](0005-sgdb-game-identity.md) | Accepted |
| 0006 | [Save backups are content-addressed snapshots](0006-content-addressed-backups.md) | Accepted |
| 0007 | [Polling tracker; sessions stored as timestamps](0007-polling-tracker-timestamp-sessions.md) | Accepted |
| 0008 | [One local user per install](0008-single-local-user.md) | Accepted |
| 0009 | [Legacy import supports v2.0.0 only, and imports the last session as a session](0009-legacy-import-v2-only-with-last-session.md) | Accepted |
| 0010 | [Rankings count every playtime source, deduplicated and labeled](0010-rankings-count-every-source.md) | Accepted |
| 0011 | [The Vue compiler checks templates for raw HTML, not oxlint](0011-raw-html-check-in-vue-compiler.md) | Accepted |
| 0012 | [The Dark theme keeps v2's footer colors below AA, for now](0012-dark-footer-contrast-accepted.md) | Superseded by 0017 |
| 0013 | [A tracked session is written once it reaches the minimum length](0013-sessions-written-at-minimum-length.md) | Accepted |
| 0014 | [Files the user picks come from native pickers in Rust, not from the webview](0014-file-paths-from-native-pickers.md) | Accepted |
| 0015 | [A game added from an exe matches on its file name and its folder; Wine paths come from `argv[0]`](0015-default-matchers-name-and-folder.md) | Accepted, amended by 0016 |
| 0016 | [The most specific matcher wins; a game in a shared folder matches on its path](0016-most-specific-matcher-wins.md) | Accepted |
| 0017 | [The built-in themes are Dark and Light, a new install follows the OS, and both meet AA](0017-built-in-dark-and-light-themes.md) | Accepted |
| 0018 | [Launch confirmations](0018-launch-confirmations.md) | Accepted |
| 0019 | [Shortcut import: what `.lnk`, `.url` and `.desktop` files become](0019-shortcut-import.md) | Accepted |
| 0020 | [SteamGridDB images and game identity in M2](0020-sgdb-images-and-game-identity.md) | Accepted, amended by 0024 and 0100 |
| 0021 | [The core reads the theme token list from a JSON file that a test generates from `tokens.ts`](0021-theme-token-list-for-the-core.md) | Accepted, amended by 0099 |
| 0022 | [Stats split sessions into local days with `jiff`; a day runs from one local date start to the next](0022-time-zones-and-dst-for-stats.md) | Accepted, amended by 0098 |
| 0023 | [The stats chart is an SVG that Vue renders, with a table as its text alternative](0023-stats-chart-svg-without-a-library.md) | Accepted, amended by 0099 |
| 0024 | [The export format, and what an import may do before the M4 review](0024-export-format-and-import-safety-in-m3.md) | Accepted, amended by 0101 |
| 0025 | [Manual sessions, the overlap rule, and deleting sessions](0025-manual-sessions-and-session-deletion.md) | Accepted, amended by 0047 |
| 0026 | [Database backups: `VACUUM INTO` a private temporary file, then rename; at most one a day, on exit](0026-database-backup.md) | Accepted |
| 0027 | [The v2 importer in M3: no save paths, no images, checked paths, and a library banner instead of a wizard](0027-v2-importer-in-m3.md) | Accepted |
| 0028 | [Save snapshots and restore: picked save folders, a shared save path check, and native restore confirmations](0028-save-snapshots-and-restore.md) | Accepted, amended by 0050, 0052 and 0102 |
| 0029 | [Retention is a pure function over each game's snapshots; garbage collection runs under the root lock](0029-retention-and-blob-garbage-collection.md) | Accepted, amended by 0097 |
| 0030 | [The backups root is internal state, changed only through a folder picker that moves the blob store](0030-the-backups-root-and-moving-it.md) | Accepted, amended by 0052 |
| 0031 | [Export format version 2 carries save backup configs, and every import shows a native review of what it would run or write](0031-export-format-version-2-and-the-import-review.md) | Accepted, amended by 0101 and 0102 |
| 0032 | [The v2 import, run again, fills the save backup settings of the games it matches by `legacy_key`](0032-v2-import-re-run-fills-save-backup-settings.md) | Accepted |
| 0033 | [External links: the page sends a link ID, and Rust opens the fixed address for it](0033-external-links-through-fixed-link-ids.md) | Accepted, amended by 0044 |
| 0034 | [Unsigned NSIS, AppImage and deb installers, the Tauri updater from Rust only, and a tag-driven draft release](0034-installers-updater-and-release-workflow.md) | Accepted; release workflow superseded by 0035 |
| 0035 | [The M4 security review: resolved save paths, a dialog for stricter retention, and signing in a job of its own](0035-m4-security-review-decisions.md) | Accepted, amended by 0097 |
| 0036 | [One Postgres migration per milestone, an append-only audit log by trigger, and DB tests against a pinned Postgres 17](0036-postgres-schema-migrations-and-test-database.md) | Accepted, amended by 0042, 0043 and 0056 |
| 0037 | [Accounts: Argon2id behind a semaphore, email login, a setup token or env bootstrap, and hashed single-use invites](0037-accounts-passwords-bootstrap-registration-invites.md) | Accepted, amended by 0042 |
| 0038 | [Web sessions: a hashed cookie token, an Origin and header check on every write, and permissions as marker types](0038-web-sessions-csrf-and-permission-checks.md) | Accepted, amended by 0042 and 0043 |
| 0039 | [HTTP hardening: headers, a 64 KiB body limit, trusted proxies, per-replica rate limits and the server-info endpoint](0039-http-hardening-headers-limits-proxies-rate-limits.md) | Accepted, amended by 0042, 0043 and 0053 |
| 0040 | [A distroless nonroot image that you build yourself, a healthcheck subcommand, and an example compose file](0040-docker-image-and-example-compose.md) | Accepted, amended by 0042, 0049 and 0054 |
| 0041 | [The M5 web UI: shared `@gtt/ui` parts, account and admin pages, tokens kept out of the address bar, and generated API types](0041-the-m5-web-ui.md) | Accepted |
| 0042 | [The M5 security review: connection timeouts and a cap, rate-limited password changes, invites bound to their creator, a non-superuser database role, a stricter CSRF origin and ASCII usernames](0042-m5-security-review-decisions.md) | Accepted |
| 0043 | [Desktop pairing on the server: the OAuth endpoints, devices, refresh rotation with an encrypted retry grace, bearer auth and revocation](0043-desktop-pairing-oauth-devices-token-rotation-revocation.md) | Accepted, amended by 0051 |
| 0044 | [Connecting the desktop: the server URL, a native confirmation, the browser opened from Rust, the loopback listener and the stored token](0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md) | Accepted, amended by 0051 and 0102 |
| 0045 | [Game identity and mapping: the resolve and map endpoints, catalog rows checked through the proxy, imported offsets, and the Identify game dialog](0045-game-identity-and-mapping.md) | Accepted, amended by 0051 |
| 0046 | [A part of the SGDB proxy in M6: search and game lookup, with a Postgres cache, single-flight and an upstream limit](0046-sgdb-proxy-search-and-game-lookup-in-m6.md) | Accepted, amended by 0051 |
| 0047 | [Session sync: the outbox, the sync worker, the batch API, tombstones and the history backfill](0047-session-sync-outbox-worker-batch-api-tombstones.md) | Accepted |
| 0048 | [The M6 web UI: read-only games, sessions and stats in the browser's time zone, the devices page, and the consent page](0048-the-m6-web-ui-games-sessions-stats-devices-consent.md) | Accepted, amended by 0051, 0055 and 0098 |
| 0049 | [Recovering an admin from the command line, and no published image yet](0049-recovering-an-admin-from-the-command-line-and-no-published-image-yet.md) | Accepted; the image decision superseded by 0054 |
| 0050 | [The deleted-games view on the desktop: list, restore, and purge behind a native confirmation](0050-the-deleted-games-view-on-the-desktop.md) | Accepted |
| 0051 | [The M6 security review: Change address as a new pairing, the bearer CSRF exemption only on bearer routes, SGDB names on verified catalog rows, limits on catalog growth, and native dialogs for lost changes](0051-m6-security-review-decisions.md) | Accepted |
| 0052 | [A private blob store on Windows: a DACL set when `blobs/` is created, an owner check on a root move, and no DACL on volumes without permissions](0052-a-private-blob-store-on-windows.md) | Accepted, amended by 0069 |
| 0053 | [Several replicas are supported, and the rate limits stay per replica](0053-several-replicas-with-limits-per-replica.md) | Accepted |
| 0054 | [The server moves to its own repository with its own version line, a shared repository for `protocol` and `sgdb`, and a signed multi-arch image on GHCR](0054-three-repositories-and-a-published-server-image.md) | Accepted, amended by 0057 |
| 0055 | [The user's own totals read the M8 rollup, which also holds every visibility, kept true by one recompute, a consistency test and a rebuild command](0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md) | Accepted |
| 0056 | [Disabled users are hidden from everything public; a deletion disables at once and purges after the retention period into an anonymous tombstone row](0056-disabled-and-deleted-users.md) | Accepted |
| 0057 | [The repository split happens now, and every repository carries the same docs and Claude skills](0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md) | Accepted, amended by 0058 |
| 0058 | [Each repository has its own roadmap, with milestones named by repository](0058-each-repository-has-its-own-roadmap.md) | Accepted, amended by 0070 and 0092 |
| 0059 | [The save sync wire types in `gtt-common` v0.2, released by tag, and a `save_storage` flag in server-info](0059-save-sync-wire-types-their-release-and-the-save-storage-flag.md) | Accepted |
| 0060 | [Save storage routes: who may call each one, the CSRF groups, body limits, the chunk size, timeouts for uploads and downloads, and the error codes](0060-save-storage-routes-limits-timeouts-and-error-codes.md) | Accepted |
| 0061 | [Uploads, the blob store and quotas: a shared data volume, the hash state in Postgres, chunks buffered before the row lock, and quota reservations under a user lock](0061-uploads-the-blob-store-and-quotas.md) | Accepted, amended by 0066 |
| 0062 | [Snapshots, retention, the trash and blob GC: shared path rules, retention into the trash, kept snapshots, a refreshed grace period, and jobs that every replica runs](0062-snapshots-retention-trash-and-blob-gc.md) | Accepted, amended by 0066 |
| 0063 | [Downloads: a zip streamed with `async_zip`, single ranges for blobs, a stall timeout, and headers that never render a save](0063-downloads-the-streamed-zip-range-and-headers.md) | Accepted, amended (own zip writer), by 0066 and by 0079 |
| 0064 | [Admin storage: quotas and usage in S1, and save access behind the confirmation string with an unlock per admin and an audit entry for each unlock and download](0064-admin-storage-quotas-and-save-access.md) | Accepted |
| 0065 | [The S1 web UI: saves per game with zip downloads, the trash, the retention editor, and the admin storage and save access pages](0065-the-s1-web-ui-saves-trash-retention-and-admin-storage.md) | Accepted, amended |
| 0066 | [The S1 security review: a linear manifest check with commit slots, snapshot entries counted against the quota, no file deleted after an ambiguous commit, uncancellable chunk writes, and look-alike traversal refused](0066-s1-security-review-decisions.md) | Accepted, amended by 0079 |
| 0067 | [D1 cloud backups: a global switch and a per-game toggle, the newest existing snapshot after one confirmation, only the shared path and retention rules, and cloud restore in the game page](0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md) | Accepted, amended by 0069 |
| 0068 | [The upload worker and cloud restore: one blob at a time with the offset in the outbox row, pauses on the account for permission and quota, and downloads hashed under the root lock](0068-the-upload-worker-and-cloud-restore.md) | Accepted, amended by 0069 |
| 0069 | [The D1 security review: the source in the cloud restore dialog, a confirmation before a remap, bounded uploads and downloads, gates read again during a run, local clocks that never reject, and NTFS case rules for exact deletes](0069-d1-security-review-and-implementation-details.md) | Accepted |
| 0070 | [S2 splits into the social core (S2) and pictures, SGDB images and admin tools (S3); C2 splits the same way, and the first public release becomes S4](0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md) | Accepted, amended by 0092 |
| 0071 | [S2 owner decisions: the saves of a deleted user game go to the trash, S2 deletes no single user game, unverified games show under the player's own name, and "this week" is the last 7 UTC days](0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md) | Accepted |
| 0072 | [The C2 social wire types in `gtt-common` v0.3, a `social` flag in server-info, and the S2 routes, groups, limits and error codes](0072-c2-social-wire-types-their-release-and-the-s2-routes.md) | Accepted |
| 0073 | [Effective visibility: private-mode periods record every private span, the default included; a new period hides sessions that still run; presence stays private once it was](0073-effective-visibility-the-private-session-and-private-mode-periods.md) | Accepted, amended by 0079 and 0089 |
| 0074 | [Migration 0004 and the rollup: one recompute per user game and UTC day, a session count and last end for the user's own totals, and a rebuild that fills it](0074-migration-0004-and-the-rollup.md) | Accepted |
| 0075 | [Presence: an idempotent PUT with a 3-minute staleness, an SSE feed with a snapshot and start and end events, NOTIFY sent in the write's transaction, and streams that end after 5 minutes](0075-presence-the-sse-feed-and-the-relay-between-replicas.md) | Accepted, amended by 0079 and 0089 |
| 0076 | [Public profiles, shared game stats and rankings: eligibility read fresh on every request, a per-replica cache of the sums with single-flight, the top 100 and the caller, and a source test that keeps `all_*` out](0076-public-profiles-shared-game-stats-and-rankings.md) | Accepted |
| 0077 | [Disabling and deleting users as built: one lock for disable, delete and cancel, the self-delete under the login limits, an hourly purge in two steps, and tombstones that no route shows](0077-disabling-and-deleting-users-as-built.md) | Accepted, amended by 0079 |
| 0078 | [The S2 web UI: privacy, the feed with one stream per browser and a lease where Web Locks are missing, public profiles, rankings, and account deletion](0078-the-s2-web-ui.md) | Accepted, amended by 0080 |
| 0079 | [The S2 security review: stale presence keeps its privacy, stream slots outside the body, periods for private users at the upgrade, no cancel once the purge is due; and the S2 implementation details](0079-s2-security-review-and-implementation-details.md) | Accepted, amended by 0089 |
| 0080 | [The rolling window is called "Last 7 days", not "This week"](0080-the-rolling-window-is-called-last-7-days.md) | Accepted |
| 0081 | [S3 owner decisions: the fold of a user's two user games in a catalog merge, SGDB images as fetched, profile pictures as WebP files outside the blob store, avatars for every logged-in user, and the audit log view](0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md) | Accepted |
| 0082 | [The C3 wire types in `gtt-common` v0.4, a `pictures` flag in server-info, and the S3 routes, groups, limits and error codes](0082-c3-wire-types-their-release-and-the-s3-routes.md) | Accepted |
| 0083 | [Profile pictures: migration 0005, the conversion with its limits, the SVG rasterizer, the files and rows, the history, serving, the purge and the sweep](0083-profile-pictures-files-conversion-history-and-sync.md) | Accepted, amended by 0088 |
| 0084 | [The SGDB asset and image routes, the image cache on the data volume with LRU eviction, and the admin's SGDB status](0084-sgdb-asset-and-image-routes-the-image-cache-and-the-admin-status.md) | Accepted, amended by 0088 |
| 0085 | [The admin catalog merge: the redirect, the fold of a user's two user games, the rollup, the locks and the audit entry](0085-the-catalog-merge-and-the-fold.md) | Accepted, amended by 0088 |
| 0086 | [The audit log view: filters, paging, details as key and value, deleted users, and a CSV export safe against formula injection](0086-the-audit-log-view-and-its-csv-export.md) | Accepted, amended by 0088 |
| 0087 | [The S3 web UI: the picture with its crop step and history, avatars, SGDB images, the SGDB status, the catalog merge and the audit log pages](0087-the-s3-web-ui.md) | Accepted, amended by 0088 |
| 0088 | [The S3 security review: picture conversions in a worker process, SVG copies counted, streamed SGDB hits, a fold ends the unlocks, no-store unless marked; and the S3 implementation details](0088-s3-security-review-and-implementation-details.md) | Accepted |
| 0089 | [D2 owner decisions: the picture with a crop step on the desktop, last write wins by timestamp, the private session as one tray toggle, and no presence at all for a private run](0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md) | Accepted |
| 0090 | [D2 on the desktop: the pin to `gtt-common` v0.4.0, migration 0011, presence, the privacy state and the tray, the picture sync and its image pipeline, and SGDB images through the proxy](0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md) | Accepted, amended by 0091 and 0100 |
| 0091 | [The D2 security review: a privacy read before the first presence call, the start's privacy kept, a compare-and-set for an offline "off", one render at a time, safe picked and pending files; and the D2 implementation details](0091-d2-security-review-and-implementation-details.md) | Accepted |
| 0092 | [A visual redesign of both UIs before the first releases: D3 and S4, an audit first, look and layout only, shared Dark and Light themes, and screenshot tests](0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md) | Accepted, amended by 0093, 0094 and 0096 |
| 0093 | [The redesign list from the audit: what D3 and S4 build, and the features split into D4](0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md) | Accepted, amended by 0095 and 0096 |
| 0094 | [Screenshot pictures stay out of the repositories: CI opens every page, and only a local run compares pictures](0094-screenshot-pictures-stay-out-of-the-repositories.md) | Accepted |
| 0095 | [Theme and layout previews are drawn live by the build, not stored pictures](0095-theme-and-layout-previews-are-drawn-live.md) | Accepted |
| 0096 | [The scope of D4 after the owner's answers, theme sync and the web theme editor as D5, and the releases as the last milestones](0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md) | Accepted |
| 0097 | [D4 owner answers, the retention question with "delete now", the state of the cloud account, and the filled device name](0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md) | Accepted |
| 0098 | [Stats over long ranges: buckets of days, weeks or months, the split per game with the top 10, and the same rules on the desktop and the server](0098-stats-over-long-ranges-buckets-and-the-split-per-game.md) | Accepted, amended by 0102 |
| 0099 | [The shared chart in `@gtt/ui`, the chart palettes, and the chart as a PNG drawn from the same scene](0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md) | Accepted |
| 0100 | [SteamGridDB previews through the core, an image cache by asset ID, and images that the user picked](0100-sgdb-previews-the-image-cache-and-picked-images.md) | Accepted, amended by 0102 |
| 0101 | [Export with images: format version 3, a zip with the JSON and an images folder, and exports that never overwrite](0101-export-with-images-format-version-3.md) | Accepted, amended by 0102 |
| 0102 | [The D4 security review: one image decoded at a time, what an image source said counts for that source only, stats slots within the connection pool, and the import's limits and review; and the D4 implementation details](0102-d4-security-review-and-implementation-details.md) | Accepted |

Template: copy any ADR, and keep the headings **Status / Context / Decision / Consequences**.
