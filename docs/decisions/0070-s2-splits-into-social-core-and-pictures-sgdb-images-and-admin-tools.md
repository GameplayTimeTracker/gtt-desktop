# 0070: S2 splits into the social core (S2) and pictures, SGDB images and admin tools (S3); C2 splits the same way, and the first public release becomes S4

**Status:** Accepted (2026-12-20). Amends [ADR 0058]. Amended by [ADR 0092](0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md).

## Context

[ADR 0058] gave each repository its own roadmap and put all of M8 ("Social and polish") into one server milestone,
S2, with its wire types in C2 and the desktop side in D2. S2 is larger than S1: presence with an SSE feed and a relay
between replicas, the private session and the effective visibility, the rollup and the user's own totals, public
profiles, rankings, disabled and deleted users, profile pictures, the SGDB asset and image routes with an image cache,
the admin catalog merge and the audit log view. A milestone that size cannot be finished, reviewed and tested in one
run.

## Decision

The project owner decided to split S2 in two milestones.

- **S2, the social core:** the private session from the web UI and the effective visibility; the rollup, the user's
  own totals from it, its consistency test and `rebuild-totals` ([ADR 0055]); presence, the SSE feed and the test of
  the relay with two replicas ([ADR 0053]); public profiles and shared stats for identified games; rankings; disabled
  users hidden from everything public, and account deletion ([ADR 0056]).
- **S3, pictures, SGDB images and admin tools:** profile pictures (upload, storage, serving, and the server's side of
  the two-way sync); the SGDB proxy's asset and image routes with the image cache and its status for admins; the admin
  catalog merge; the audit log view. The admin quota pages, which [ADR 0058] put into S2, were built in S1
  ([ADR 0064]).
- **S4** is the first public release, which [ADR 0058] named S3. Its content does not change.
- (lead) **C2 and C3.** The wire types split the same way: C2 holds the types of S2 (presence and the SSE feed, privacy
  settings and private sessions, public profiles, rankings), C3 those of S3 (profile pictures, the SGDB asset and image
  routes, the catalog merge, the audit log). Reason: each server milestone then needs exactly one `gtt-common`
  milestone, and the tag that S2 pins carries no types that S2 does not build.
- (lead) **D2 stays one milestone** and needs C2, C3, S2 and S3. Reason: its parts (presence, the private session from
  the tray, profile pictures, SGDB images through the proxy) are small on the desktop, and the desktop has nothing to
  build before S2 is done.
- (lead) **The order is S2 before S3.** Reason: the catalog merge rewrites the rollup, which S2 builds, and the purge
  of a deleted user (S2) deletes the profile picture blob, which works whether or not S3 exists.
- The docs written before the split keep naming M8; [docs/roadmap.md](../roadmap.md) maps M8 to C2, C3, S2, S3 and D2.

## Consequences

- S2 ends in a server that has the whole social part except avatars, SGDB images and the admin tools. Its web UI
  shows initials or a placeholder where an avatar would go until S3.
- One more `gtt-common` milestone, C3, and one more tag line to pin.
- Every mention of "S3" as the first public release is now S4. The backlog item "S3-compatible blob storage" names
  Amazon's S3 API, not a milestone.

[ADR 0053]: 0053-several-replicas-with-limits-per-replica.md
[ADR 0055]: 0055-own-totals-from-the-rollup-with-a-consistency-test-and-a-rebuild.md
[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0058]: 0058-each-repository-has-its-own-roadmap.md
[ADR 0064]: 0064-admin-storage-quotas-and-save-access.md
