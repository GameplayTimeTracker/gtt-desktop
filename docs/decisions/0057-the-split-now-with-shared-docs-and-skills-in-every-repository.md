# 0057: The repository split happens now, and every repository carries the same docs and Claude skills

**Status:** Accepted (2026-12-19), amended by [ADR 0058](0058-each-repository-has-its-own-roadmap.md). Amends [ADR 0054].

## Context

[ADR 0054] split the project into three repositories, to happen after the milestone in progress and before the first
public cloud release. It left open how the documentation, the ADRs and the Claude skills in `.claude/skills/` are split
between them. The project owner decided to split at once, after M6, and how the shared files are kept.

Items marked (lead) were decided by the lead engineer during the split, with the reason. The other items were decided
by the project owner.

## Decision

### The split, now

- Three public repositories in the `GameplayTimeTracker` organization, grouped by the topic `gameplay-time-tracker`:

  | Repository                          | Contents                                                     | Version |
  |-------------------------------------|--------------------------------------------------------------|---------|
  | `GameplayTimeTracker/gtt-desktop`   | the desktop app, `desktop-core`, `@gtt/ui`                   | `3.x`   |
  | `GameplayTimeTracker/gtt-server`    | `cloud-server`, `apps/cloud-web`, `docker/`                  | `1.x`   |
  | `GameplayTimeTracker/gtt-common`    | `protocol` and `sgdb`, one Cargo workspace                   | `0.x`   |

- Locally the three checkouts sit side by side in one folder (`~/Programming/gtt/`), which is opened as one project.
- Each new repository keeps the history of the folders it took over (`git filter-repo`). The desktop repository keeps
  its whole history.
- The desktop and the server pin `gtt-common` by tag in `Cargo.toml` (`v0.1.0` first). The server pins `@gtt/ui` to a
  commit of the desktop repository (`github:…#<commit>&path:packages/ui`) until the desktop has a tag that contains
  it.
- (lead) In the server, Vite and Vitest load their config with `--configLoader runner`, and `pnpm lint:templates` runs
  `@gtt/ui`'s checker through Vite's `runnerImport`. Reason: `@gtt/ui` ships TypeScript, and Node refuses to strip
  types from a file inside `node_modules`, which is where a git dependency lives.
- (lead) Each repository has its own CI: `gtt-common` runs fmt, clippy and the tests on Linux and Windows; the server
  runs the Rust job with Postgres, the web job, the release build with a smoke test, and the image build; the desktop
  keeps its jobs without the cloud ones. The image release workflow of [ADR 0054] comes before the first public cloud
  release, as planned.

### Shared files

- **Every repository carries the same `docs/` folder and the same `.claude/skills/` folder**, whole and identical. The
  docs describe all three products, so a reader or an agent in any one repository sees the full design.
- **One set of ADRs** with one numbering, in every copy. A new ADR takes the next free number across the project.
- (lead) A change to a shared file is made in one repository and copied to the other two in the same working session,
  with `scripts/sync-shared.sh`: run from one checkout, it copies that checkout's `docs/` and `.claude/skills/` to the
  sibling checkouts in the same parent folder; `--check` only reports differences. Each repository then commits the
  copy. Reason: three copies drift unless copying is one command, and a check that compares them needs all three
  checkouts, which only the local folder has.
- `LICENSE` (GPL-3.0) and `.gitattributes` are the same in every repository. Each repository has its own `README.md`.

## Consequences

- An agent or a contributor in any one repository has the whole design and the same skills.
- Three copies of the docs can drift. The sync script makes copying cheap, but nothing in CI enforces it.
- The roadmap, the open questions and the ADR index are one list for the whole project, in each copy.
- The paths in the docs (`crates/cloud-server/…`, `apps/desktop/…`) are paths inside the repository that holds that
  code. The [overview](../architecture/overview.md#repository-layout) says which repository that is.

[ADR 0054]: 0054-three-repositories-and-a-published-server-image.md
