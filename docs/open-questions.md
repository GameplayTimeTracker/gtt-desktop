# Open questions

Each question here needs a decision before the milestone named in brackets. When a question is decided, move the
answer into the relevant document or ADR and delete the question from this list.

The Proton and Wine matching question is now a gate in the [roadmap](roadmap.md#m1-tracking-core), and S3 storage and
federation are in the [backlog](roadmap.md#backlog).

- **The saves of a deleted user game [S2].** Nothing in S1 deletes a user game, but S2 deletes users and may delete
  user games ([ADR 0056]). The snapshots of a deleted user game are hidden from every route and still count against
  the quota, and neither retention nor the trash purge reaches them. Decide whether deleting a user game moves its
  snapshots to the trash, purges them, or keeps them until the user game is restored.

[ADR 0056]: decisions/0056-disabled-and-deleted-users.md
