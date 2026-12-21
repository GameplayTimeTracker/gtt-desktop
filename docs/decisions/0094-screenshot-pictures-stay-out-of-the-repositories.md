# 0094: Screenshot pictures stay out of the repositories: CI opens every page, and only a local run compares pictures

**Status:** Accepted (2026-12-21). Amends [ADR 0092].

## Context

[ADR 0092] decided screenshot tests of every page of both apps in Dark and Light. They fail when a page differs from
its approved picture, and the approved pictures live in the repositories. D3 built these tests for the desktop
([ADR 0093]): 30 pictures, about 9 MB, which every change to a page would replace.

The project owner does not want the pictures in the repositories.

Without stored pictures, CI has nothing to compare with. The owner chose among three answers:

- comparing each commit with its parent in CI, with a commit trailer to approve a change;
- comparing with the last green run's artifact;
- comparing only locally.

They chose the last.

## Decision

1. **No screenshot picture is committed.** `apps/desktop/e2e/__screenshots__/` is in `.gitignore`. The same applies to
   the web UI's tests in S4.
2. **CI opens every page.** The screenshot job runs every test in the Playwright container. Each test opens its page in
   Dark and Light with the fake core and fails when the page logs an error, such as a command that the fake does not
   answer, or a page that does not reach its heading. It compares no picture. When it fails, the job keeps the
   Playwright results as an artifact.
3. **Only a local run compares pictures.** `scripts/screenshots.sh` runs the same tests in the same container with
   `SCREENSHOTS_COMPARE=1`, against the pictures in the ignored local folder.
   - `scripts/screenshots.sh --update` takes them: the first time, and after a change that is meant.
   - A failure keeps the actual picture and the difference in `apps/desktop/test-results/`.
4. **The container stays.** Locally the pictures must not change with the machine's fonts, so the tests still run in
   Microsoft's Playwright container, whose tag follows `@playwright/test`. The bundled Inter font ([ADR 0093]) makes
   the pictures match what users see.

## Consequences

- The repositories do not grow with every visual change.
- CI no longer catches a visual change that nobody meant. Whoever changes a page runs `scripts/screenshots.sh` before
  the change, to take the pictures, and after it, to compare. Pages that break, or that miss a fake answer, still
  fail in CI.
- The pictures of a machine show only what that machine last approved. They are not shared between machines.

[ADR 0092]: 0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md
[ADR 0093]: 0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md
