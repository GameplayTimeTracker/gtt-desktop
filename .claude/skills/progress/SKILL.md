---
name: progress
description: Estimate how far along the GTT rewrite is, as percentages of each repository's roadmap and of its first public release. Use when the user types /progress or asks how far along the rewrite is.
---

# Rewrite progress

Report how far along the rewrite is, as percentages. Read only; change no files.

## Steps

1. Read the roadmaps. The project has three repositories, checked out side by side in one folder
   ([overview](../../../docs/architecture/overview.md#repository-layout)): `gtt-desktop` (desktop), `gtt-server` and
   `gtt-common`. Each has its own `ROADMAP.md` at its root, with milestones in build order: D1, D2, … in the desktop,
   S1, S2, … in the server, C1, C2, … in common
   ([ADR 0058](../../../docs/decisions/0058-each-repository-has-its-own-roadmap.md)). Read the one of each checkout
   that is there. The milestones before them, M0 to M6, are all done; `docs/roadmap.md` is their record. A milestone
   is done when it has a `**Done**` paragraph. Also note each product's release milestone: the desktop's is M4
   (3.0.0), with the publishing still open as the desktop roadmap says; the server's is the one that says "first
   public release".
2. Check git for work on milestones that are not done yet. Look in each checkout that is there:
   - In `gtt-desktop`, `git log --oneline legacy/v2..HEAD | wc -l` for the commits on the rewrite. In the
     other two, `git log --oneline | wc -l`.
   - `git log --oneline -30` in each, to see the newest work.
   - For the first milestone that is not done, compare its bullets with the recent commits and the code
     (`crates/`, `apps/` of the repository that holds that part). Mark each bullet as done, partly done or not started. Do not count a bullet as done
     only because a commit message names it: look for the code.
3. Weight the milestones by size, not by count. Base the size on the scope of the bullets:
   - Scaffolding and setup milestones are small.
   - A milestone that adds a new subsystem (a backend, a sync protocol, a storage format) is large.
   - The cloud milestones together are a second project: a new server, auth, sync and a web UI.
     Give each milestone a relative weight, and say what the weights are.
4. Work out two numbers for the desktop and two for the server. Count M0 to M4 for the desktop, M5 for the server,
   and M6 for both, then each repository's own milestones. Count a C milestone with the S and D milestones that need it.
   - **Whole plan:** the share of the weighted work in all milestones that is done. Count a partly done milestone
     by the share of its bullets that are done.
   - **To the first release:** the same, for the milestones up to and including the release milestone.
     Give each one as a range (for example 35–40%), because the weights are a judgment.

## Output

- One line with the percentages first: desktop and server, each with the whole plan and the first release.
- A table: milestone, short title, status (✅ Done, 🟡 In progress with the done bullets named, ⬜ Not started).
- A short "How I got this" list: the raw count (done/total milestones), the weights, and why the weighted
  number differs from the count.
- Risks or caveats the roadmap itself states (for example, code paths tested only by CI). Do not invent others.

Keep it short. Say plainly that the percentages are an estimate based on scope, not measured effort.
