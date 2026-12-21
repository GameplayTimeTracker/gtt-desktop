# 0095: Theme and layout previews are drawn live by the build, not stored pictures

**Status:** Accepted (2026-12-22). Amends [ADR 0093] § 3.

## Context

[ADR 0093] § 3 gives every theme in Settings → Appearance, and every layout in Settings → Layout, a preview button: an
eye icon that shows the library in that theme or layout. It says that the pictures come from the screenshot tool, so
that they always match the build.

[ADR 0094] keeps every screenshot picture out of the repositories. A picture that the app shows would have to be
committed, or be taken during the release build, which would then need a browser in a container. A custom theme also
has no picture at all: the user made it.

## Decision

1. **The preview is drawn live.** The eye button opens a modal with a small library: three invented games in the
   real card components of the layout (`settings/preview/LibraryPreview.vue`). The games have no icon and no hero, so
   the cards show the letter tile and the theme's default hero.
2. **A theme preview has its own theme.** The theme engine writes the previewed theme's custom properties on the
   preview's element (`applyTheme` with a target), so the preview shows that theme and the page keeps its own. A
   layout preview uses the page's theme. A theme preview uses the chosen layout.
3. **The preview does nothing.** It is `inert`: its Play buttons and links cannot be pressed or focused, and opening
   it changes no setting.

## Consequences

- No picture is stored or built. The preview is what this build draws, for built-in and custom themes alike.
- A preview shows invented games, not the user's own: it shows the look, not the library.
- A change to the cards changes the previews with it, and the screenshot tests cover both dialogs.

[ADR 0093]: 0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md
[ADR 0094]: 0094-screenshot-pictures-stay-out-of-the-repositories.md
