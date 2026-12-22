# GTT Desktop roadmap

The milestones of this repository, in build order. Each one ends in something that runs. They are named D1, D2, …
([ADR 0058](docs/decisions/0058-each-repository-has-its-own-roadmap.md)). The server and the shared crates have their
own roadmaps: [gtt-server](https://github.com/GameplayTimeTracker/gtt-server/blob/main/ROADMAP.md) (S1, S2, …) and
[gtt-common](https://github.com/GameplayTimeTracker/gtt-common/blob/main/ROADMAP.md) (C1, C2, …).

A milestone that needs work in another repository says so in a **Needs** line. A change to the API lands in
`gtt-common` first and gets a tag, then in the server, then here
([ADR 0054](docs/decisions/0054-three-repositories-and-a-published-server-image.md)).

## Before the split

The project-wide milestones M0 to M6 built the desktop app: the tracker, the launcher, assets and themes, stats,
manual sessions, export and import, the v2 importer, local save backups, the installers and the updater (M0 to M4),
and then pairing with a GTT Cloud server and session sync (M6). The record of each one, with what is not tested, is in
[docs/roadmap.md](docs/roadmap.md).

Left open from those milestones:

- **The 3.0.0 release is not published.** It is now the milestone D6, after the redesign (D3, built), the features from
  its review (D4, built) and theme sync (D5) ([ADR 0092], [ADR 0096]).
- The Windows code paths are tested only by CI or not at all: junctions and reparse points, handle-based deletes, the
  NSIS installer and its update, the Windows Credential Manager with a refresh token, and the native dialogs and the
  browser opening on Windows.
- Pairing is not tested end to end against the real server, nor through a real reverse proxy with TLS.

## D1: Save sync

**Needs:** C1 (the wire types of save sync, in a `gtt-common` tag) and S1 (the server's save storage).

- Snapshot upload and restore from the cloud, through the `snapshot.upload` outbox kind
  ([sync.md](docs/architecture/sync.md)).
- The cloud columns of the backup tables, `game_backup_config.cloud_sync` and `backup_snapshot.cloud_synced_at`, and
  the `cloud_restore` snapshot trigger ([desktop-schema.md](docs/data/desktop-schema.md)).
- The "restore saves from an existing game?" step in the add-game flow.
- A private DACL on `blobs/` on Windows, with the owner check of a root move
  ([ADR 0052](docs/decisions/0052-a-private-blob-store-on-windows.md)). This item does not need S1.

**Done.** The desktop pins `gtt-common` `v0.2.2` and uses only its rules: the path rules, the manifest check and the
retention decision of `protocol::saves` replace the desktop's own copies, and the two rules that only the desktop had
(`< > " | ? *`, `COM0` and `LPT0`) moved into `gtt-common`, so the server refuses them too
([ADR 0067](docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md)).
Migration 0010 with the cloud columns of the backup tables, the `cloud_restore` trigger and the state of the global
**Cloud backups** switch on the account; the switch turns on when the desktop first sees a server with save storage, a
modal says so after the backfill question and asks once to upload the newest existing snapshot of each game, and each
game has its own toggle. `games:resolve` and `:map` send the game's retention, and a server without save storage keeps
session sync and hides cloud backups. The `snapshot.upload` step of the sync worker: `blobs:check`, resumable uploads
one blob at a time with the offset in the outbox row, an idempotent commit, `cloud_synced_at`, pauses on the account
for a lost permission or a full quota, and every save row of the failure matrix. Cloud restore from the game page's
Cloud section: the manifest is checked with the local rules, each blob is hashed before it is stored, under the root
lock, into a local `cloud_restore` snapshot, and then the normal restore runs
([ADR 0068](docs/decisions/0068-the-upload-worker-and-cloud-restore.md)). The add-game step "Restore saves from an
existing game?". The private DACL on `blobs/` on Windows, with the owner check of a root move; on the Windows CI runner
it showed that an elevated process owns new folders through the Administrators group, which the owner check now
accepts ([ADR 0052](docs/decisions/0052-a-private-blob-store-on-windows.md)). A local end-to-end test starts the real
server with docker compose and pairs, uploads two snapshots, lists them and restores one byte for byte; it ran and
passed ([guide](docs/guides/e2e-save-sync.md)). A security review of the whole milestone closed its gaps: the cloud
restore dialog names the server snapshot, its device and its game, replacing a game's mapping asks in a native dialog,
uploads and downloads are bounded against a hostile server, a switch turned off stops the next blob, a wrong local
clock never rejects a snapshot, and exact deletes compare names as NTFS does
([ADR 0069](docs/decisions/0069-d1-security-review-and-implementation-details.md)). Not tested: the Windows code paths
beyond the CI runner (the DACL on real NTFS volumes with other user accounts, an owner that is another account, FAT32
and exFAT volumes, exact deletes with NTFS case rules), the native dialogs and the UI against a real server, a real
server over a real network or through a reverse proxy with TLS, plain HTTP through a real man in the middle, very large
saves (blobs of several GiB, 100 000 files) and slow lines, token refresh during a long upload, and the stall timeout
of a download, which the fake server cannot produce.

## D2: Social on the desktop

**Needs:** C2 and C3 (the wire types of presence, privacy, profiles, profile pictures and the SGDB asset routes), and
S2 and S3 (the server's social core, and its profile pictures and SGDB images). The split of M8 is
[ADR 0070](docs/decisions/0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md).

- Presence: the desktop reports the running session to the server
  ([cloud.md § Presence](docs/architecture/cloud.md#presence-and-public-stats)).
- Private session from the tray. The privacy settings are read on every sync and written through the API, through the
  `privacy.update` outbox kind when the server cannot be reached ([sync.md](docs/architecture/sync.md)).
- Profile pictures with two-way sync, last write wins, through the `profile.update` outbox kind
  ([cloud.md § Profile pictures](docs/architecture/cloud.md#profile-pictures)).
- SGDB icons and heroes through the cloud proxy when the server offers it, as search and game lookup already do
  ([desktop.md](docs/architecture/desktop.md), [cloud.md § SGDB proxy](docs/architecture/cloud.md#steamgriddb-proxy)).

**Done.** The desktop pins `gtt-common` `v0.4.0`, and migration 0011 stores the server's `social` and `pictures` flags,
the last privacy settings and the server's picture on the account ([ADR 0089], [ADR 0090]). Privacy: every sync run
reads the settings, the tray's checkable **Private session** item and the same switch in Settings → Cloud send
`{ "mode": "on" }` or `{ "mode": "off" }` at once, and an offline change waits in a `privacy.update` row; a waiting
**off** is a compare-and-set, so it never ends a private session that the web UI started later. A tracked session takes
the privacy of its start, also when its row is written after the user turned public. Presence: a run sends a `PUT` at
its start and every 60 s and a `DELETE` at its end, only when it starts public; a private run sends no call at all, a run
whose user turns private gets one `DELETE` and nothing more, and the first `PUT` of each run waits for a fresh read of
the server's privacy. It keeps the device limit itself, handles `409 games.not_mapped` and `429`, sends no presence
while session sync is **None** (an open question for the owner), and clears its live sessions after a crash and at
shutdown. The profile picture: a section in Settings → Cloud with **Change…** (the native picker, then a crop step like
the web UI's), **Remove** and the history; the core decodes JPEG, PNG and WebP with its limits and EXIF orientation,
rasterizes SVG with `resvg` and the server's checks, gives the page only PNG previews, and uploads the original with the
crop. Every sync compares the times, last write wins, and an offline change waits in a `profile.update` row. SGDB icons
and heroes come through the cloud proxy first, then the user's key. A local end-to-end test against the real server
covers presence for a public run, no request at all for a private one (through a recording proxy), the toggle's round
trip with the web UI, and a picture changed on the desktop and read through the web routes; it ran and passed
([guide](docs/guides/e2e-save-sync.md)). A security review of the whole milestone closed its gaps: a privacy read
before the first presence call, the start's privacy kept locally, a 5-minute margin on a timed private session, the
compare-and-set, one picture render at a time with single-use pick tokens, and picked or pending files that are never a
FIFO or a link ([ADR 0091]). Not tested: the tray, the native picker and the picture section on Windows and macOS
(Windows only through CI), the crop step in the real webview, presence and pictures against a real server behind a
real reverse proxy with TLS, the SSE feed seen by a second user while the desktop plays, very large or hostile pictures
from a real server, a slow SVG's render time, clock skew between the desktop and the server for the picture times and
for a timed private session beyond the 5-minute margin, and SGDB images through a real proxy with a real SGDB key.

## D3: A visual redesign

**Needs:** nothing. The server's web UI follows in S4, which pins the `@gtt/ui` commit of this milestone. The decisions
are [ADR 0092] and the agreed list is [ADR 0093].

- Look and layout only: the tokens, type, spacing, the shared component classes and the icons in `@gtt/ui`, and the
  layout and navigation of the desktop's pages. No new feature and no new flow.
- Redesigned built-in Dark and Light themes, shared with the web UI. The token list may change; the theme editor and the
  three library layouts stay and are restyled, and the contrast pairs cover the new tokens.
- Playwright screenshot tests of every desktop page in Dark and Light, with a mocked core. No picture is committed:
  CI opens every page, and only a local run compares pictures ([ADR 0094]). New pages and dialogs get their tests as
  they are redesigned.

**Done.** The visual audit came first: screenshots of every page of the desktop (28 states) and of the web UI (57
states) in both built-in themes, and a list of 43 findings. The owner's answer is [ADR 0093], and D3 builds its
sections 2 and 3. The shared base: new Dark and Light themes (the tokens gain `link` and `input` and lose the footer),
the shared styles (switches, a segmented control, tags, dashed disabled buttons, tooltips, modals, empty states), the
shared components in `@gtt/ui/components`, 36 new icons and a first logo mark, the bundled Inter font, the component
gallery, and the Playwright tests of every page ([ADR 0094]). The library: outlined Stats and Settings, a primary Play,
aligned stats columns, one letter tile, longer hero fades, the import offer as a panel, and the cloud warning as an
icon. The game page and Settings: a section navigation, short lists with a "+", icon buttons, switches, (i) help, and
the confirmation modal, while the core keeps its native dialogs. Settings also has live theme and layout previews
([ADR 0095]) and the shared picture parts. The dialogs have one modal look, with icons in the titles, and Stats has a
segmented range control, an empty state and weekly bars for a year. Not tested: the redesigned pages in the real
webviews (WebKitGTK and WebView2; the screenshot tests use Chromium with a fake core), a screen reader on the new
components, and custom themes beyond the contrast pairs of the built-in ones. CI catches a page that breaks, but not a
visual change that nobody meant ([ADR 0094]).

## D4: The features from the redesign review

**Needs:** D3. The web UI's charts are S5, which pins the `@gtt/ui` commit of this milestone and needs C4. The
decisions are [ADR 0093] § 5 and [ADR 0096] § 2; each item gets its design notes when the milestone starts.

- Save backup settings keep their Save button, with "Saving…" while a save runs. A stricter retention asks whether to
  delete the snapshots now, leave them to the next clean-up, or cancel.
- The cloud account's state on the Settings page: a green dot when the server answered the last check, an exclamation
  mark in a circle with a tooltip when it did not.
- The connect form's device name filled with the computer's host name.
- Stats: a custom range from a single day to several years, bar or line charts, and bars split per game with a legend.
  The chart is a shared part of `@gtt/ui`.
- Chart palettes, separate from the theme: two built-in ones with 10 colours each, and the user's own.
- Saving the chart as a PNG that looks like the chart on the screen.
- SGDB search with the icon and hero of each result, a choice of several icons and heroes for a verified game, a disk
  cache, and a refresh that keeps the user's pick.
- The identify dialog with each candidate's icon.
- Export writes a new file each time, where the user picks, and can include the game images in a `.zip`; import keeps
  Merge and Replace.

**Done.** The owner's answers and the small items: the retention question with **Save and delete now**, **Save and keep
for now** and **Cancel**, the green dot and the exclamation mark of the cloud account, and the filled device name
([ADR 0097]).
The stats: ranges of 1 day to 20 years in buckets of days, weeks or months, the ten most played games and a grey "Other
games" ([ADR 0098]), the shared chart in `@gtt/ui` with bars or one line per game, the palettes Pastel and Vivid, the
user's own palettes with an editor, and the chart as a PNG that is drawn from the same scene ([ADR 0099]). SteamGridDB:
previews through the core in the search, the identify dialog and a choice of images, a disk cache by asset ID, and
picked images that a refresh keeps until **Use the best-rated image** ([ADR 0100]). Export and import: format version 3,
a native dialog for the place, a name with the date and the time, never over an existing file, and a `.zip` with the
images ([ADR 0101]). A security review of the whole milestone closed its gaps ([ADR 0102]).
Not tested: the native dialogs in a real window (the question with three buttons, and the save and open dialogs) on
Linux and Windows, the pages in the real WebKitGTK and WebView2 (the canvas behind the PNG, the raw body of the chart
command, the date fields), the previews and the choice against the real SteamGridDB and through a real server, an export
to FAT or to a network drive, a real zip near 4 GiB, GTT stopping between the commit of an import and its images, and a
screen reader on the chart and the palette editor. The Windows code paths run only in CI. Known limit: the line colours
of Pastel on Light are not all apart for colour-blind users; the marker shapes and the table carry the difference.

## D5: Theme and palette sync

**Needs:** D4 (the palettes), C5 (the wire types, in a `gtt-common` tag) and the routes of S6. The web UI's part is S6,
which pins the `@gtt/ui` commit with the shared editors. The decisions are [ADR 0096] § 3.

- The custom themes, the theme in use and the chart palettes sync through the server, also after offline changes.
- A "Use the synced theme" switch on each computer, on by default. With the switch off, the computer keeps its own
  choice and still gets the custom themes.
- The theme editor and the palette editor as shared parts in `@gtt/ui`, for both apps.

## D6: The 3.0.0 release

**Needs:** D4 and D5. All work that must be in the first public release stands before this milestone ([ADR 0096]).

- The release notes and the [import guide](docs/guides/import-from-v2.md) are written. They are checked again against
  what D3 to D5 built.
- The release workflow runs for the first time, with the [release checklist](docs/release/README.md).

## Backlog

These items are not scheduled. Each one needs its own design round before it is put into a milestone.

- **1.x data converter.** Do this only if users ask for it. It would be a static public web page that converts a 1.x
  `data.json` to the v2.0.0 format, so the desktop app never needs 1.x code.
- **Launching Windows games through Wine on Linux.** A Windows `.exe` picked on Linux has no execute bit, so Play
  fails with `launcher.not_executable` ([ADR 0018](docs/decisions/0018-launch-confirmations.md)). Games from a
  launcher start through its link, and a plain Wine install through its `.desktop` shortcut; only an `.exe` picked
  directly has no way to start. The design round needs an ADR for: which prefix and which `wine` or Proton binary to
  use, how a prefix becomes trusted without the webview naming a path
  ([ADR 0014](docs/decisions/0014-file-paths-from-native-pickers.md)), and what the confirmation hash covers.
- **Several servers.** Connecting one desktop install to several servers at the same time. The schema allows several
  `cloud_accounts`, but nothing is designed beyond that. The server part, sharing catalog data between servers, is in
  the server's backlog.

[ADR 0089]: docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
[ADR 0090]: docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
[ADR 0091]: docs/decisions/0091-d2-security-review-and-implementation-details.md
[ADR 0092]: docs/decisions/0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md
[ADR 0095]: docs/decisions/0095-theme-and-layout-previews-are-drawn-live.md
[ADR 0094]: docs/decisions/0094-screenshot-pictures-stay-out-of-the-repositories.md
[ADR 0096]: docs/decisions/0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0093]: docs/decisions/0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md
[ADR 0097]: docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
[ADR 0098]: docs/decisions/0098-stats-over-long-ranges-buckets-and-the-split-per-game.md
[ADR 0099]: docs/decisions/0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md
[ADR 0100]: docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md
[ADR 0101]: docs/decisions/0101-export-with-images-format-version-3.md
[ADR 0102]: docs/decisions/0102-d4-security-review-and-implementation-details.md
