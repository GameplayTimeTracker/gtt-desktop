# 0058: Each repository has its own roadmap, with milestones named by repository

**Status:** Accepted (2026-12-19). Amends [ADR 0057]. Amended by [ADR 0070](0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md): S2 splits into S2 and S3, C2 into C2 and C3, and the first public release is S4. Amended by [ADR 0092](0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md): a visual redesign becomes D3 and S4, and the first public release S5.

## Context

[ADR 0057] keeps one roadmap for the whole project, the same in each repository. Milestones M0 to M6 were built that
way. Work now goes on in the desktop and the server separately, at its own pace, and M7, M8 and the steps before the
first public cloud release each mix desktop, server and `gtt-common` work. One list makes each repository wait for the
others' milestones, and it does not say which repository a bullet belongs to.

The project owner decided the items below.

## Decision

- **Each repository has its own roadmap**, in `ROADMAP.md` at its root. It is not in `docs/`, so
  `scripts/sync-shared.sh` does not copy it, and each repository changes its roadmap on its own.
- **Milestones are named by repository**, each with its own numbering from 1:

  | Repository    | Roadmap      | Milestones     |
  |---------------|--------------|----------------|
  | `gtt-desktop` | `ROADMAP.md` | D1, D2, …      |
  | `gtt-server`  | `ROADMAP.md` | S1, S2, …      |
  | `gtt-common`  | `ROADMAP.md` | C1, C2, …      |

- **M0 to M6 keep their names.** The ADRs, the docs and the commit history refer to them. The shared
  [docs/roadmap.md](../roadmap.md) is now the record of the project-wide milestones: M0 to M6 as they were done, and a
  table that maps the unfinished M7, M8 and the pre-release steps to the new milestones. It is not changed again,
  except to fix a link.
- **The unfinished work is split** as follows:

  | Before                              | After                                                            |
  |-------------------------------------|------------------------------------------------------------------|
  | M7: Save sync                       | C1 (wire types), S1 (server and web UI), D1 (desktop)            |
  | M8: Social and polish               | C2 (wire types), S2 (server and web UI), D2 (desktop)            |
  | Before the first public cloud release | S3 (image release workflow, operator guide)                    |
  | Backlog                             | The backlog of the repository that the item changes              |

- A milestone that needs work in another repository says so in a **Needs** line, with the milestone it waits for.
  The order of [ADR 0054] stays: a change to the API lands in `gtt-common` first and gets a tag, then the server,
  then the desktop.
- Docs that already name M7 or M8 stay as they are; the mapping above resolves them. New text names the new
  milestones.

## Consequences

- Each repository plans and closes its milestones without the other two.
- The `/progress` and `/milestone-prompt` skills read the `ROADMAP.md` of a repository, and take a milestone name with
  its prefix (`D1`, `S1`, `C1`).
- A cross-repository feature is in up to three roadmaps. The **Needs** lines are the only link between them, and
  nothing checks them.
- [ADR 0057]'s consequence "the roadmap, the open questions and the ADR index are one list for the whole project" no
  longer holds for the roadmap. The open questions and the ADR index stay shared.

[ADR 0054]: 0054-three-repositories-and-a-published-server-image.md
[ADR 0057]: 0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md
