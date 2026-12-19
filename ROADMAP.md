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

- **The 3.0.0 release is not published.** The release notes and the [import guide](docs/guides/import-from-v2.md)
  are written, and the release workflow has not run yet ([release checklist](docs/release/README.md)).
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

## D2: Social on the desktop

**Needs:** C2 (the wire types of presence, profiles and privacy) and S2 (the server's social features).

- Presence: the desktop reports the running session to the server
  ([cloud.md § Presence](docs/architecture/cloud.md#presence-and-public-stats)).
- Private session from the tray. The privacy settings are read on every sync and written through the API, through the
  `privacy.update` outbox kind when the server cannot be reached ([sync.md](docs/architecture/sync.md)).
- Profile pictures with two-way sync, last write wins, through the `profile.update` outbox kind
  ([cloud.md § Profile pictures](docs/architecture/cloud.md#profile-pictures)).
- SGDB icons and heroes through the cloud proxy when the server offers it, as search and game lookup already do
  ([desktop.md](docs/architecture/desktop.md), [cloud.md § SGDB proxy](docs/architecture/cloud.md#steamgriddb-proxy)).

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
