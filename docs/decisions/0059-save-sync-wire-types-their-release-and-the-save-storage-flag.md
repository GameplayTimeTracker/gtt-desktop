# 0059: The save sync wire types in `gtt-common` v0.2, released by tag, and a `save_storage` flag in server-info

**Status:** Accepted (2026-12-19)

## Context

S1 (save storage on the server) and D1 (snapshot upload and cloud restore on the desktop) speak one API. Its types
belong in the `protocol` crate of `gtt-common`, which the server and the desktop pin by tag
([ADR 0054]). C1 in the `gtt-common` roadmap is that work. `protocol` is at `v0.1.0` (the M6 types).

Open points: how C1 is released while S1 still changes it, how a desktop finds out that a server has save storage,
how 64-bit sizes cross into the web UI's TypeScript types, and which rules both sides must share as code rather than
as prose.

No desktop and no server with cloud sync has been released yet. The rewrite desktop accepts only
`api_version == 1` ([ADR 0044]).

Items marked (lead) were decided by the lead engineer during the S1 planning, with the reason. The other items were
decided by the project owner.

## Decision

### Release

- C1 is tagged `v0.2.0` once its types are written. Each later fix that S1 needs is a new tag `v0.2.x`. The server
  pins the tag in its `Cargo.toml`, never a branch or a commit.
- A local, uncommitted `.cargo/config.toml` patch with `path` dependencies is still the way to work on both at once
  (the comment in the server's `Cargo.toml`).

### How a desktop finds save storage

- `ServerInfo` gets `save_storage: bool`, `#[serde(default)]`. An S1 server always sends `true`. An M6 server does not
  send it, and a client reads it as `false`.
- `API_VERSION` stays `1`. The save routes are new routes; nothing that M6 clients use changes shape. A D1 desktop
  that sees `save_storage: false` keeps session sync and hides cloud backups.

### What C1 holds

A new module `protocol::saves` (re-exported from the root), following [ADR 0060] to [ADR 0062]:

- **Values:** `Sha256` (64 lower-case hex digits; anything else does not parse), `SnapshotTrigger` (`auto`, `manual`,
  `pre_restore`, `cloud_restore`), `RetentionRule` (`and`, `or`), `RetentionPolicy` and `GameRetention` (one policy
  for auto snapshots, one for the others).
- **Uploads:** the create request and its two answers (`exists` and `created`), the complete answer, and the tus
  header names and values as constants.
- **Snapshots:** `blobs:check`, the commit request, the snapshot summary, the manifest, the list page, the trash
  list, the retention read and update.
- **Storage:** the user's own usage and quota.
- **Errors:** the new codes in `protocol::codes`, and typed `details` for the codes that carry more than a field map
  (missing blobs, an invalid manifest, an offset mismatch, an exceeded quota).
- **Limits as constants:** the chunk size, 1 000 hashes per `blobs:check`, 100 000 files per manifest, 1 024 bytes per
  path, 8 open uploads per user, the retention ranges (1 to 1 000 snapshots, 1 to 3 650 days).
- **Changes to M6 types, all additive:**
  - `ServerInfo.save_storage`, above.
  - The items of `games:resolve` and the body of `:map` get an optional `retention: GameRetention`. The server uses
    it only when that call creates the user game ([ADR 0062]).
  - The user game of `GET /api/v1/user-games` gets `snapshot_count` and `latest_snapshot_at`, for the desktop's
    "Restore saves from an existing game?" step ([sync.md § Game mapping]).
- (lead) **Shared rules as code.** The path rules and the manifest check ([cloud.md § Snapshots]), and the retention
  decision ([desktop.md § Retention]), are pure functions in `protocol`, with their tests. The server calls them, and
  D1 can replace the desktop's own copies with them. Reason: the server must refuse exactly what the desktop refuses,
  and keep exactly what it keeps. Two copies of the same rules drift.

### Sizes

(lead) Byte sizes and offsets are `u64` in Rust and `number` in TypeScript, as the SGDB ID already is
([`protocol` crate docs]). Every size the server accepts is below 2^53 (the largest is `GTT_MAX_BLOB_BYTES` and the
quota), so a `number` holds it exactly. Reason: a blob can be larger than 4 GiB, so `u32` is too small, and a
`bigint` in the web UI would make every size awkward to show.

## Consequences

- The server can depend on the types as soon as they are written, and a fix is one small tag away. Old tags stay
  usable, because each one only adds.
- A desktop can tell an S1 server from an M6 server without a version bump, and the M6 desktops on the rewrite branch
  keep working against an S1 server.
- Clients that deny unknown fields on answers would break on the new fields. None does: only request types deny
  unknown fields ([`protocol` crate docs]).
- D1 uses the path rules and the retention decision of `protocol` and has no copies of its own ([ADR 0067]). The tests
  in `protocol` are the reference.

[ADR 0044]: 0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
[ADR 0054]: 0054-three-repositories-and-a-published-server-image.md
[ADR 0060]: 0060-save-storage-routes-limits-timeouts-and-error-codes.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[sync.md § Game mapping]: ../architecture/sync.md#game-mapping
[cloud.md § Snapshots]: ../architecture/cloud.md#snapshots
[desktop.md § Retention]: ../architecture/desktop.md#retention
[`protocol` crate docs]: https://github.com/GameplayTimeTracker/gtt-common/blob/main/crates/protocol/src/lib.rs
[ADR 0067]: 0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
