# 0071: S2 owner decisions: the saves of a deleted user game go to the trash, S2 deletes no single user game, unverified games show under the player's own name, and "this week" is the last 7 UTC days

**Status:** Accepted (2026-12-20)

## Context

S2 is the social core of M8 ([ADR 0070]). Planning it left four points that the docs and the earlier ADRs did not
settle:

- **The saves of a deleted user game** (open question in [open-questions.md](../open-questions.md) before S2). The
  snapshots of a deleted user game are hidden from every route and still count against the quota, and neither
  retention nor the trash purge reaches them ([ADR 0062]).
- **Whether S2 deletes single user games.** Nothing in S1 does. S2 deletes users ([ADR 0056]).
- **Unverified games on public pages.** Shared stats and rankings count only catalog games with `verified_at` set
  ([cloud.md § Game identity](../architecture/cloud.md#game-identity)). Nothing said what the presence feed and public
  profiles show for a game that is identified (it has an SGDB ID) but not verified. On a server without an SGDB key,
  that is every game.
- **The weekly window.** cloud.md said both "Weeks are UTC weeks" and "a weekly ranking sums at most 8 days per user".

The project owner decided all four.

## Decision

- **Deleting a user game moves its live snapshots to the trash**, as a user's delete of a snapshot does
  ([ADR 0062]). The usual purge after `GTT_TRASH_RETENTION_DAYS` then frees the quota, and the user can bring them back
  from the trash until then. The question is removed from [open-questions.md](../open-questions.md).
- **S2 adds no way to delete a single user game**; the roadmap does not list one. The rule above holds for whichever
  milestone adds it. The purge of a deleted user still deletes every user game with its saves ([ADR 0056]).
- **The feed and public profiles show every identified game** (`user_games.game_id` set). A game whose catalog row is
  verified shows under the catalog name; an unverified one shows under the player's own display name of that user
  game. An unidentified game stays invisible to other users. Rankings and the shared per-game stats keep counting
  only verified games.
- **"This week" is the last 7 UTC days**: today (UTC) and the 6 days before it, whole days of the rollup. A weekly
  ranking sums at most 7 rows per user game. The window moves at 00:00 UTC each day and is never empty on a Monday.

## Consequences

- A deleted user game never keeps hidden saves that fill the quota for good. Undoing a user game delete would need
  the snapshots restored from the trash one by one; whichever milestone adds the delete decides whether a restore of
  the game brings them back.
- A player chooses the name that others see for an unverified game, as they choose their display name. Another user
  cannot rename that game for them through the shared catalog row. Two players of one unverified game may show it
  under two names.
- Social features work on a server without an SGDB key: the feed and the profiles show games, while rankings per game
  and the shared stats stay empty until the games are verified.
- The weekly ranking compares the same 7 days for everyone, and a session counts in it for 7 to 8 days after it ends,
  depending on the hour.

[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0062]: 0062-snapshots-retention-trash-and-blob-gc.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
