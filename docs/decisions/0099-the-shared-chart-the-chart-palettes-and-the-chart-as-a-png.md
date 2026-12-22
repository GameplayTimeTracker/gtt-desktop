# 0099: The shared chart in `@gtt/ui`, the chart palettes, and the chart as a PNG drawn from the same scene

**Status:** Accepted (2026-12-22). Amends [ADR 0023] (one color, bars only, one app) and [ADR 0021] (values that are not
theme tokens).

## Context

Each app has its own chart: the desktop draws one bar per day, and the web UI a stack of four games with stand-in colors.
D4 and S5 need one chart in both, with bars or lines, up to ten games with a color each, palettes that are separate from
the theme, and an image of the chart ([ADR 0096] § 2, [ADR 0097] § 1).

Two rules make this hard:

- A mark must have a contrast of 3:1 to what is behind it (WCAG 1.4.11). A pastel on a white panel has about 1.5:1.
- The page has a strict CSP and no `style` attributes, and a canvas or a picture made from an SVG does not have the
  page's styles and fonts.

All items here were decided by the lead engineer, with their reasons, unless they are named as the owner's.

## Decision

### 1. One chart

- `PlaytimeChart` in `@gtt/ui/chart` draws the answer of [ADR 0098] for both apps. It takes the buckets, the names of
  the games, the chart type (`bar` or `line`), the unit and today's date. It calls no API and no Tauri command.
- **A pure function makes a scene**: a list of rectangles, lines, markers and texts with their places, each with a
  **role** (a series, the axis, a label) instead of a color. The component draws the scene as SVG with classes, as
  [ADR 0023] decided. There is still no chart library.
- The chart is drawn at the width that it has on the page, so its text keeps its size on a phone.
- **Bars** are stacked, the most played game at the bottom and "Other games" on top. **Lines** are one per game and one
  for "Other games" (the owner's decision). A range with one bucket shows a marker, because a line needs two points.
  A line is not drawn between two empty buckets. Reason: up to eleven lines would lie on each other on the zero line.
- **The plot has thin grid lines** in `border`, and no vertical axis line. This replaces "no grid lines" of [ADR 0023].
  Reason: a bar in the middle of a wide chart is too far from the hours at its left. The grid is decoration, like the
  border of a panel, so it needs no contrast pair; the labels carry the hours.
- The legend, the caption with the range and the total, the tooltips and **Show as table** stay as in [ADR 0023]. The
  table has a column for each series.

### 2. Color is never the only cue

- The legend has the order of the stack, and each entry has the game's name and its time in the range.
- Each line has its own marker shape, which the legend shows too. Where the points are close together, only some of them
  have a marker, but each line has at least one.
- Segments of a stack are apart by a gap in the panel's color.
- The tooltip of a mark names its game, its time and its dates.

### 3. The palettes

- A palette has a stable ID (a UUID), a name, **10 colors** in the form `#RRGGBB`, and the times of its creation and of
  its last change. "Other games" is not in the palette: its grey belongs to the chart.
- **Two built-in palettes**, `Pastel` (the default, the owner's decision) and `Vivid`. They are read-only and have fixed
  IDs. Both live in `packages/ui/src/chart/palettes.json`, which the page imports and the core embeds, as the built-in
  themes do ([ADR 0017]).
- **The desktop keeps the user's palettes** in a table of their own, `chart_palette`. The palette in use is on the local
  user, next to the theme in use. `NULL` is the default. Deleting the palette in use goes back to the default. Reason:
  the shape of the theme profiles, which D5 will sync in the same way.
- Commands: `palettes_list`, `palettes_active`, `palettes_set_active`, `palettes_duplicate`, `palettes_update` (name or
  colors) and `palettes_delete`, and the event `palettes-changed`. The core checks every name and color, on write and on
  read. A user has at most 200 palettes.
- **The colors reach the page as custom properties**, `--chart-1` to `--chart-10` and `--chart-other`, set with
  `style.setProperty` after a check of the form, as the theme engine does.
- The palette editor is a shared component in `@gtt/ui`. It takes a palette and emits changes, and it knows no command.
  Reason: D5 and S6 use it in the web UI.

### 4. Colors that can be seen on every theme

- **The fill is the palette's color, and its edge is derived.** A pure function, `edgeColor(color, surface)`, keeps the
  hue and moves the lightness until the edge has 3:1 to the panel. Where the fill has 3:1 itself, the edge is the
  fill. Bars, markers and legend swatches have this edge; a line is
  drawn in it, and so is a bar that is too thin for an edge and a fill. Reason: the user sees the color that
  they chose, a pastel stays a pastel on white, and each mark still has a border that can be seen, on every theme, the
  user's own themes too.
- **The built-in palettes are checked by tests** on `Dark` and `Light`: the edge of every color has 3:1, the fill can be
  told from the panel, and every two colors are apart by a measured distance, also for the common kinds of color
  blindness. The numbers and the method are in the test and in frontend.md. The derived edges of a pastel on white
  cannot be told apart by color blind people, because 3:1 fixes their lightness; there the marker shapes do it.
- **An own color gives a warning, and is not refused**, when its fill is hard to tell from the panel of the theme in use,
  or from another color of the palette.

### 5. The PNG

- **The picture is drawn from the same scene** on a canvas, with the colors that the page has at that moment, at twice
  the size of the chart on the screen. It holds the range and the total as a title, the chart and the legend, on the
  panel's color. The font is the page's own Inter, which the code loads before it draws. When it does not load,
  the page gets an error and no picture. Reason: a picture made from the SVG would lose the classes and the font, and
  both painters read one scene, so they cannot drift apart.
- **On the desktop** the page sends the PNG's bytes to `stats_chart_save_via_picker`. The core takes at most 16 MiB,
  checks that it is a PNG of at most 8192 pixels a side, decodes it with the limits of the image pipeline and
  encodes it again. Then Rust opens the save dialog, with a name made in Rust from the dates of the range. Reason: a
  script in the page can call the command; the file is then always a plain picture, at a place that the user chose.
- **In the web UI** the browser downloads the file.

## Consequences

- One chart to maintain, and one look. A change of the scene changes the screen and the picture.
- The contrast table gets the pairs of the chart. The chart is the one place where colors come from outside the theme.
- D5 can sync the palettes as they are: they have an ID, a time of the last change and a checked form.

[ADR 0017]: 0017-built-in-dark-and-light-themes.md
[ADR 0021]: 0021-theme-token-list-for-the-core.md
[ADR 0023]: 0023-stats-chart-svg-without-a-library.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0097]: 0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
[ADR 0098]: 0098-stats-over-long-ranges-buckets-and-the-split-per-game.md
