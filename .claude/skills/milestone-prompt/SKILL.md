---
name: milestone-prompt
description: Write a ready-to-paste prompt that starts a new, mostly unattended Claude session implementing one roadmap milestone (D<n>, S<n> or C<n>), with Opus and Sonnet subagents picked by task complexity and the open decisions asked up front. Use when the user types /milestone-prompt D<n> (or S<n>, C<n>) or asks for a prompt to start implementing a milestone.
argument-hint: D<n> | S<n> | C<n>
---

# Milestone kickoff prompt

The user starts each milestone in a new session by pasting a prompt, and then leaves it to run. Write that prompt.
Do not start the implementation here; only research and write the prompt.

## 1. Find the milestone

- Each repository has its own roadmap, `ROADMAP.md` at its root, and the milestone's prefix names the repository:
  `D` is `gtt-desktop`, `S` is `gtt-server`, `C` is `gtt-common`
  ([ADR 0058](../../../docs/decisions/0058-each-repository-has-its-own-roadmap.md)). The checkouts sit side by side in
  one folder, so read the roadmap from the sibling checkout when it is not this one. The old names M0 to M6 are done;
  `docs/roadmap.md` is their record and maps M7 and M8 to the new names.
- The argument names the milestone (`D1`, `S2`, …). With only a number, or with none, use this repository's prefix;
  with none, take the first milestone in its `ROADMAP.md` that has no `**Done**` paragraph, and say which one you
  chose.
- If the milestone is already done, say so and stop.
- If the milestone before it, or a milestone in its **Needs** line, is not done, warn the user, and still write the
  prompt only if they confirm.

## 2. Research (keep it quick)

- Read the milestone's section in its repository's `ROADMAP.md`, and any gate, note or **Needs** line around it.
- Read the ADRs and architecture docs that the section links to, and grep `docs/` for other mentions of the
  milestone (for example "in S1", "until S1") to find promises earlier work made to it. Grep also for the old name
  that maps to it in `docs/roadmap.md` (for example M7 for S1 and D1).
- Check `docs/open-questions.md` for questions that touch this milestone.
- The project has three repositories, checked out side by side in one folder: `gtt-desktop` (desktop),
  `gtt-server` and `gtt-common` ([overview](../../../docs/architecture/overview.md#repository-layout)). The prompt must
  say which of them the milestone changes (its prefix names the main one), that a change to `protocol` or `sgdb` lands in `gtt-common` first and gets a
  tag that the others then pin, and that a change to `docs/` or `.claude/skills/` is copied to the other checkouts with
  `scripts/sync-shared.sh` ([ADR 0057](../../../docs/decisions/0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md)).
- Look at `git log --oneline` in each repository for how the last milestone was run (ADRs first, then features, then a security
  review, then a docs pass and "mark done").
- Skim the code areas the milestone touches (`crates/`, `apps/` in the repository that holds them), enough to split the work and judge its
  difficulty. Do not read everything.

## 3. Find the decisions

List what the roadmap and ADRs leave open: choices of format, library, UX, scope or ordering that the new
session cannot settle from the docs or a sensible default. For each one, note the options and the one you would
recommend. Leave out choices that have an obvious default; the session can pick those and record them.

## 4. Write the prompt

Output one prompt in a single fenced code block, so the user can copy it. It must stand on its own: the new
session has not seen this conversation. Write it in plain, direct English. It contains:

1. **Goal.** Implement the milestone from its repository's `ROADMAP.md` on the current branch. Copy in the milestone's bullets, and name
   the ADRs and docs to read first.
2. **Questions first.** Before any code, the session asks all open decisions in one `AskUserQuestion` round
   (several questions in one call, each with a recommended option first). List the decisions you found in step 3
   as a starting point, and tell the session to add any it finds while it plans. After that round the session
   runs unattended: for anything that comes up later, it picks the safest reasonable option, records it in an ADR
   or in `docs/open-questions.md`, and goes on. It does not stop to ask again unless continuing would do something
   destructive or irreversible.
3. **Plan.** Write new ADRs for the milestone's decisions first (next free number in `docs/decisions/`, same
   style as the existing ones), and align the docs. Then split the work into ordered tasks, each one ending in a
   commit that builds and passes its tests.
4. **Agents by complexity.** The main session plans, reviews and commits; subagents do the tasks.
   - Spawn with `model: "opus"` for hard tasks: new subsystems, security-sensitive code (paths, restore,
     import, auth, crypto, anything from the webview), concurrency, data formats and migrations, and reviews.
   - Spawn with `model: "sonnet"` for well-specified, local tasks: UI components to an agreed design, docs
     updates, tests for code that exists, wiring, mechanical refactors.
   - Give your own classification of the milestone's tasks as a starting point (a short list: task → model, and
     why).
   - Run independent tasks in parallel only in separate worktrees (`isolation: "worktree"`), and never two builds
     in the same `target/` at once. Brief each agent with the goal, files, ADRs and the tests it must add; review
     its diff before committing.
5. **Finish like the last milestones.** A security review of the whole milestone by an Opus agent, fixing what it
   finds; a docs pass so the docs match the code; a `**Done.**` paragraph in the repository's `ROADMAP.md` in the style of
   the ones in `docs/roadmap.md`; then push the branch and watch CI.
6. **Project rules** the session must keep (they are also in memory, but state them):
   - No pull requests: push to the branch directly and watch CI until it passes. If only a Windows test fails,
     rerun just that test with the manual one-test workflow, then do one full CI run.
   - `cargo clean` after each verified, committed step, but never while another build uses the same `target/`.
     Remove the `target/` of finished agent worktrees.
   - Diagrams in docs are Mermaid. No real local paths in docs; use placeholders such as `<prefix>`.
   - Commit messages in the repo's style: short imperative subject, with the ADR number when there is one.
7. **Report at the end:** what was done, what was decided without the user (with links to the ADRs or
   open questions), what is not tested (for example Windows-only paths), and anything left over.

Keep the prompt as short as these points allow: brief, not a copy of the docs.

## 5. After the prompt

Below the code block, list in two or three lines the decisions you put in the prompt, so the user can see what
the new session will ask them.
