# 0085: The admin catalog merge: the redirect, the fold of a user's two user games, the rollup, the locks and the audit entry

**Status:** Accepted (2026-12-21). Amended by [ADR 0088](0088-s3-security-review-and-implementation-details.md).

## Context

An admin merges two catalog games, for example a duplicate SGDB entry, or an unverified row that SGDB does not know
into the right one ([cloud.md § Game identity](../architecture/cloud.md#game-identity), [ADR 0045]). The merged row
stays as a redirect (`games.merged_into_game_id`): `games:resolve` and `:map` already follow it, and public reads treat
it as `404` ([ADR 0079]). The rollup copies `game_id` from `user_games` at each recompute, and the merge must join the
write paths of the consistency test ([ADR 0074]). [ADR 0081] decided the fold of a user's two user games. All items
here were decided by the lead engineer during the S3 planning, with their reasons.

## Decision

### What an admin can merge

- `POST /api/v1/admin/games/{id}/merge` with `{ into_game_id }` merges the game `{id}` (the source) into the target
  (`catalog.merge`). Both must exist; a game into itself is `409 catalog.same_game`; a source or target that is merged
  already is `409 catalog.already_merged`. Any two games can be merged, verified or not. (lead) The target keeps its
  own name, release year and `verified_at`. Reason: the admin picks the target as the right row.
- `GET /api/v1/admin/games/{id}/merge-preview?into=` answers what the merge would do: both games, the number of user
  games that only move, and one `CatalogFold` per user who has both, with the user's ID and username and the two
  display names (which one stays). The preview writes nothing.
- `GET /api/v1/admin/games` lists the catalog for the merge page: name, release year, SGDB IDs, verified, the number of
  live user games, and the target of a merged row; filtered by a text in the name, by unverified, and by merged (hidden
  unless asked), ordered by the lower-cased name and the ID, in pages of up to 100 with an `after` cursor.

### The merge, in one transaction

1. (lead) **Locks**, in this order: the two `games` rows in ID order (`FOR UPDATE`); the rows of every user with a
   user game of either game, in ID order (`FOR NO KEY UPDATE`); then, through the rollup, the `user_games` rows in ID
   order. Reason: the order of [ADR 0079] (the user row first, then sessions, then user games), so a session batch,
   a presence write, a `:map` or a snapshot commit of an affected user waits for the merge, or the merge waits for it.
   The catalog writers (`games:resolve`, `:map`, the verifier) read the game row `FOR SHARE` and follow
   `merged_into_game_id` after the lock, so none of them stores a new user game of the source once the merge commits.
2. **The redirect.** The source gets `merged_into_game_id = target`; every row merged into the source is pointed at the
   target too, so a redirect is never more than one step. The source's external IDs move to the target.
3. **User games that only move** (the user has none of the target, or only a deleted one): `game_id` becomes the target.
   A user game that is deleted (`deleted_at` set) moves too, and is never folded.
4. **The fold**, for each user with a live user game of each game ([ADR 0081]). The user game of the target survives,
   with its display name and retention policies. From the source's user game:
   - the sessions, the imported offsets, the device mappings and the snapshots (live, kept and in the trash) move to the
     surviving user game;
   - a live session moves too; (lead) when the same device has a live session of both, the one with the later
     `started_at` stays and the other is deleted, with an `end` event when the feed could show it. Reason: the key is
     `(device_id, user_game_id)`, and a device plays one copy of a game at a time;
   - the admin save unlocks of it are deleted;
   - its rollup rows are deleted, and then (lead) the source's user game row is deleted. Reason: nothing references it
     any more, and the fold cannot be undone ([ADR 0081]); a deleted row would linger in every list of deleted user
     games.
5. **The rollup.** Every user game whose `game_id` changed, and every surviving user game of a fold, is recomputed for
   every day with `rollup::recompute_user_game`, so overlapping time counts once and `game_id` is right. The merge is
   one more write path of the consistency test.
6. **The audit entry** `catalog.merge`: the admin as actor, the source game as target, and the details
   `{ into_game_id, user_games_moved, user_games_folded, external_ids_moved }`. The users of the folds are not listed:
   the counts are enough, and the user games are the users' own data.

### After the merge

- Retention is not run by the merge. The next daily run applies the surviving user game's policies to the moved
  snapshots, and moves what they expire to the trash ([ADR 0081]).
- The ranking and stats caches of each replica can show the source for up to their 5 minutes ([ADR 0076]).
- A desktop that maps a local game to the folded user game finds its mapping pointing at the surviving one at its next
  `games:resolve`; nothing is sent to it.

## Consequences

- A merge of a large game holds the locks of all its players for the length of the transaction. Merges are rare and
  admin-only.
- The fold deletes one user game per folded user, and the audit log keeps only the counts.
- The consistency test covers the merge.

[ADR 0045]: 0045-game-identity-and-mapping.md
[ADR 0074]: 0074-migration-0004-and-the-rollup.md
[ADR 0076]: 0076-public-profiles-shared-game-stats-and-rankings.md
[ADR 0079]: 0079-s2-security-review-and-implementation-details.md
[ADR 0081]: 0081-s3-owner-decisions-the-fold-sgdb-images-profile-pictures-avatars-and-the-audit-log-view.md
