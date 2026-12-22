# 0092: A visual redesign of both UIs before the first releases: D3 and S4, an audit first, look and layout only, shared Dark and Light themes, and screenshot tests

**Status:** Accepted (2026-12-21). Amends [ADR 0058] and [ADR 0070]. Amended by [ADR 0093]: the features from the
audit review are a separate milestone, D4, and the desktop's 3.0.0 release waits for it too. Amended by [ADR 0094]:
no screenshot picture is in the repositories; CI opens every page, and only a local run compares pictures. Amended by [ADR 0096]:
the first public server release is S7, and the desktop's 3.0.0 release is D6.

## Context

D1, D2, S1 to S3 and C1 to C3 are built. Two releases are open: the desktop's 3.0.0 release, whose workflow has not run
yet, and S4, the server's first public image ([ADR 0070]). The project owner expects to change a lot in how both UIs
look, and wants that work as a milestone of its own, before users see the apps.

Both UIs already share their visual base: `@gtt/ui` in this repository holds the theme engine and its token list, the
CSS classes of buttons, panels, forms and rows, and the icons; the server's web UI pins it to a desktop commit
([ADR 0057], [frontend.md](../architecture/frontend.md)). The desktop has the built-in Dark and Light themes and a
theme editor ([ADR 0017]); the web UI has one fixed theme. Nothing checks the rendered pages today: the tests are unit
tests, the contrast tests and the template check.

The owner answered five questions in the planning of the new milestone.

## Decision

1. **Before both releases.** The redesign is **D3** on the desktop and **S4** on the server. The server's first public
   release becomes **S5**, and the desktop's 3.0.0 release waits for D3. Reason (the owner's answer): no public build
   exists, so the redesign may rename or drop tokens, classes and built-in themes with no migration of saved custom
   themes, and users first see the new look.
2. **An audit first, then the owner's list.** The milestone starts with a visual audit: screenshots of every page of
   both apps in both built-in themes, and a list of the inconsistencies found (spacing, type sizes, button styles,
   empty states, icons). The owner marks what to change and adds their own wishes. The agreed list becomes an ADR, and
   only that list is built.
3. **Look and layout, no new behaviour.** The redesign may change the tokens, type, spacing, the shared component
   classes, the icons, and the layout and navigation of the pages of both apps. It adds no feature and changes no flow:
   anything that changes what the app does goes to a later milestone.
4. **Shared Dark and Light themes.** Both apps get the same redesigned built-in Dark and Light themes. The web UI
   follows the browser's `prefers-color-scheme`. The token list may change freely; the theme editor and the three
   library layouts (horizontal, vertical, compact) stay and are restyled. The contrast pairs of the accessibility
   baseline are kept for the new tokens.
5. **Screenshot tests.** Playwright screenshot tests render every page of both apps in Dark and Light at fixed window
   sizes (the desktop with a mocked core, as its vitest tests do) and fail when a page differs from its approved image.
   They run in CI on Linux. The approved images live in the repositories and change only on purpose; the audit's
   screenshots come from the same tool.

**The split** (lead): the shared part (the tokens, the built-in themes, the component classes, the icons, the screenshot
tooling) is built in D3, in `@gtt/ui`, together with the desktop's pages. S4 pins the `@gtt/ui` commit of D3 and moves
the web UI's pages and its light and dark switch onto it. S4 therefore needs D3's shared part.

## Consequences

- Neither the desktop 3.0.0 release nor the server's first image ships before the redesign.
- No theme migration is written; a custom theme made before D3 by a developer may stop validating.
- CI gains a browser and approved images to review in each UI change.
- The open questions tagged for the first release now name S5.

[ADR 0017]: 0017-built-in-dark-and-light-themes.md
[ADR 0057]: 0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md
[ADR 0058]: 0058-each-repository-has-its-own-roadmap.md
[ADR 0094]: 0094-screenshot-pictures-stay-out-of-the-repositories.md
[ADR 0093]: 0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
