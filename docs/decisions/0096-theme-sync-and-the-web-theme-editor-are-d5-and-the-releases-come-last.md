# 0096: The scope of D4 after the owner's answers, theme sync and the web theme editor as D5, and the releases as the last milestones

**Status:** Accepted (2026-12-22). Amends [ADR 0092] and [ADR 0093] § 5.

## Context

[ADR 0093] § 5 lists the features of D4. Before the work started, the owner answered the open questions about them.
Some answers change an item, and some add work: chart palettes, themes that sync through the server, and a theme
editor in the web UI. Theme sync needs new wire types, server storage and routes, so it is a large part of its own.

The desktop's 3.0.0 release was a note at the top of the desktop's roadmap, not a milestone, so the roadmap did not
show what must come before it.

## Decision

### 1. The milestones

The owner decided that theme sync and the web theme editor are a separate milestone, that they come before the
release, and that all work before a release stands before the release's milestone.

| Work                                                                          | Desktop | Server | Common |
|-------------------------------------------------------------------------------|---------|--------|--------|
| The features from the review, with the shared charts                          | D4      | S5     | C4     |
| Theme and chart palette sync, and the theme and palette editors in the web UI | D5      | S6     | C5     |
| The first public release                                                      | D6      | S7     |        |

- (lead) Palette sync goes with theme sync, because both need the same server storage, routes and conflict rules. Until
  then the web UI draws its charts with a built-in palette.
- (lead) C4 is small: `GET /api/v1/stats/daily` takes at most 366 days (`STATS_DAILY_MAX_DAYS` in `protocol`), so ranges
  of several years in the web UI need a change of that API. The desktop reads its own database and does not need it.
- The first public server release, S5 in [ADR 0092], is now S7.

### 2. D4, S5 and C4

- **Save backup settings keep their Save button.** Nothing in the form saves itself. This replaces the auto-save of
  [ADR 0093]. The button shows "Saving…" while the save runs.
- **A stricter retention offers three answers** in its native question ([ADR 0035]): save and delete the snapshots
  now; save and leave them, with the warning that the next clean-up deletes them anyway; or cancel, which keeps the
  old limit.
- **Chart palettes** are a setting of their own. Changing the theme does not change the palette.
  - Two built-in palettes with 10 colours each, one pastel and one more saturated. They are read-only.
  - The user can duplicate a palette, name it and edit its colours, and can have several.
  - The 10 most played games of the range get a colour each. The rest are one grey "Other games".
  - (lead) A colour that is hard to see on the current theme gives a warning and is not refused.
- **A saved chart is a PNG that looks like the chart on the screen:** the same theme, palette, chart type, range and
  legend.
- **The web UI gets the same charts** as the desktop, from one shared chart in `@gtt/ui`.
- **SGDB images.** Previews show icons and heroes, the kinds that the app uses. Images are cached on disk by asset ID,
  so a refresh downloads only what is missing. A refresh keeps an icon or hero that the user picked, and an action "Use
  the best-rated image" drops the pick.
- **Export.** The user picks the place of each export; there is no central folder. "Include images" is off by default.
  With images the export is a `.zip` with the JSON and an images folder; without them it stays one JSON file. Import
  takes both.

The other items of [ADR 0093] § 5 stay as they are.

### 3. D5, S6 and C5

- **Themes sync.** The custom themes and the theme in use sync through the server. Each computer has a "Use the synced
  theme" switch, on by default. With the switch off, a computer keeps its own choice and still gets the custom themes.
- **Palettes sync** with the themes, and are edited on the desktop and in the web UI. The last change wins.
- **The web UI gets the full theme editor**, the theme list and the palette editor. It can also follow the browser
  between Dark and Light. (lead) The editors are shared parts in `@gtt/ui`, so there is one of each.

How themes that change in two places at once are handled, and the validation of theme documents on the server, are
designed when the milestone starts.

## Consequences

- Both releases wait for more work: the desktop's 3.0.0 for D4 and D5, and the server's first image for S5 and S6.
- [sync.md](../architecture/sync.md) and [frontend.md](../architecture/frontend.md) no longer rule out theme sync and
  web themes per user.
- The open questions tagged for the server's first release now name S7.

[ADR 0035]: 0035-m4-security-review-decisions.md
[ADR 0092]: 0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md
[ADR 0093]: 0093-the-redesign-list-from-the-audit-and-the-features-split-into-d4.md
