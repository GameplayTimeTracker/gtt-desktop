# 0054: The server moves to its own repository with its own version line, a shared repository for `protocol` and `sgdb`, and a signed multi-arch image on GHCR

**Status:** Accepted (2026-12-19), amended by [ADR 0057](0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md). Supersedes [ADR 0002] for the repository layout after the split.

## Context

The project publishes no image. Operators build it from `docker/Dockerfile` ([ADR 0040]), and the first build takes
several minutes. M6 decided not to publish one yet ([ADR 0049]), and left the question for the first public cloud
release. Open points: whether to publish and to which registry, the tags and how the server's version relates to the
desktop's, `arm64`, and the release workflow with signing and provenance.

Today one repository holds everything ([ADR 0002]), and one workspace version (`3.0.0`) is shared by every crate. The
desktop release starts from a `v3.*` tag that must equal that version ([ADR 0034]). Compatibility between a desktop and
a server does not depend on the version numbers: `GET /api/v1/server-info` returns `api_version` and
`min_desktop_version`, and the desktop checks them ([ADR 0044]).

Code that both products use:

- the `protocol` crate (the wire types), used by `cloud-server` and `desktop-core`
- the `sgdb` crate (the SteamGridDB client), used by `desktop-core` and by the server's proxy ([ADR 0046])
- `@gtt/ui` (`packages/ui`), used by `apps/desktop` and `apps/cloud-web` ([ADR 0041])

Items marked (lead) were decided by the lead engineer when the decisions were written down, with the reason. The
other items were decided by the project owner.

## Decision

### Versions

- The server is a new product in this stack, so it has **its own version line, starting at `1.0.0`**. The desktop
  stays on `3.x`.
- The two versions are independent. `api_version` and `min_desktop_version` in `server-info` decide which desktop
  works with which server, as today.

### Three repositories

| Repository                | Contents                                                                  | Version and tags          |
|---------------------------|---------------------------------------------------------------------------|---------------------------|
| this one (desktop)        | `apps/desktop`, `desktop-core`, `packages/ui` (`@gtt/ui`)                 | `3.x`, tags `v3.*`        |
| server (new)              | `cloud-server`, `apps/cloud-web`, `docker/`                               | `1.x`, tags `v1.*`        |
| shared (new)              | a Cargo workspace with `protocol` and `sgdb`                              | its own semantic version  |

- **The server moves to a repository of its own.**
- **`protocol` moves to a repository of its own**, and `sgdb` goes into the same one, as a second crate of a small
  Cargo workspace. Both the desktop and the server take them as git dependencies pinned to a tag of that repository.
- **`@gtt/ui` stays in the desktop repository.** The server's web UI takes it as a git dependency pinned to a desktop
  tag.
- (lead) An API change lands in the shared repository first and gets a tag. The server then moves its pin and
  releases, and then the desktop moves its pin. A change that breaks the wire raises `api_version`. Reason: the old
  desktop must keep working against the new server until users update, so the server goes first.
- (lead) The split happens before the first public cloud release, and after the milestone that is in progress when
  it starts is done. Reason: the image is published from the server repository, and history moved in the middle of a
  milestone is hard to follow. The history of each moved folder is kept (for example with `git filter-repo`).
- How the documentation and the ADRs are split between the repositories is still an
  [open question](../open-questions.md).

### The image

- The server repository publishes the image to the **GitHub Container Registry**, as
  `ghcr.io/gameplaytimetracker/gtt-cloud`, public. Reason: free for public images, no pull limits, and the workflow pushes
  with its own `GITHUB_TOKEN`.
- **Tags:** `1.2.0`, `1.2`, `1` and `latest`. (lead) A pre-release tag (`v1.3.0-rc.1`) publishes only `1.3.0-rc.1`,
  and moves none of the others. Reason: an operator who follows `1` or `latest` never gets a test build.
- **Architectures:** `linux/amd64` and `linux/arm64`, each built natively on its own GitHub runner (`ubuntu-24.04` and
  `ubuntu-24.04-arm`), then merged into one multi-arch manifest. Reason: many home servers are ARM boards, and a Rust
  build under QEMU is very slow.
- **Signing and provenance:** each pushed image gets a keyless cosign signature (Sigstore, through the workflow's OIDC
  identity), a GitHub build-provenance attestation, and an SBOM attestation. No key is stored anywhere.

### The release workflow

- A push of a tag `v1.*` in the server repository starts it. (lead) As in [ADR 0034], there is no
  `workflow_dispatch`, and the first job checks that the tag equals `v` + the version of `cloud-server`.
- (lead) The jobs: check the tag; run the server's tests; build each architecture and push it by digest; run the CI
  smoke test of [ADR 0040] on each architecture against Postgres; merge the manifest and set the tags; sign it and
  attach the provenance and the SBOM. Only the jobs that need them get `packages: write`, `id-token: write` and
  `attestations: write`.
- **One run publishes every tag at once.** The tag push is the maintainer's deliberate act, like `v3.*` for the
  desktop. There is no separate promotion step.
- The desktop release of [ADR 0034] does not change.

## Consequences

- An operator pulls an image that runs on amd64 and arm64, and can check where it came from with `cosign verify` and
  `gh attestation verify` before running it. The operator guide shows both commands.
- Building from source stays possible from the server repository.
- A change to the API is no longer one commit ([ADR 0002]'s main reason for the monorepo). It becomes up to three
  pull requests in three repositories, released in order. The compiler no longer catches a mismatch between the
  server and the desktop at once; the pins and `api_version` do.
- The desktop's CI no longer builds the server, and the server's CI no longer builds Tauri. The path filters of the
  current CI go away.
- A security fix in `sgdb` or `@gtt/ui` needs a release of the repository that holds it, then a pin bump in the other.
- Every release of the server also pushes a new `latest`. An operator who wants control pins `1` or an exact version.

[ADR 0002]: 0002-monorepo.md
[ADR 0034]: 0034-installers-updater-and-release-workflow.md
[ADR 0040]: 0040-docker-image-and-example-compose.md
[ADR 0041]: 0041-the-m5-web-ui.md
[ADR 0044]: 0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
[ADR 0046]: 0046-sgdb-proxy-search-and-game-lookup-in-m6.md
[ADR 0049]: 0049-recovering-an-admin-from-the-command-line-and-no-published-image-yet.md
