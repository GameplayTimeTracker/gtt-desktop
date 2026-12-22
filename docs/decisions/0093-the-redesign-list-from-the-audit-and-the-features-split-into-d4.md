# 0093: The redesign list from the audit: what D3 and S4 build, and the features split into D4

**Status:** Accepted (2026-12-21). Amends [ADR 0092]. Amended by [ADR 0095] (the previews) and
[ADR 0096] (the scope of D4, and the milestones up to the releases).

## Context

[ADR 0092] starts the redesign with a visual audit: screenshots of every page of both apps in Dark and Light, and a
list of inconsistencies. The owner marks what to change and adds their own wishes, and only the agreed list is built.

The audit is done:

- **Desktop:** 28 pages and states, taken with a fake core that Playwright injects into the page.
- **Web UI:** 57 pages and states, taken with a fake API.
- **The list:** 43 findings in three groups:
  - X: across both apps;
  - D: the desktop;
  - W: the web UI.

The screenshots and the list are kept outside the repositories, because they are not approved images.

The owner answered with their own wishes, given below, and three decisions:

1. **Separate milestone.** The wishes that add behaviour go to a separate milestone after D3, still before the
   releases.
2. **Export.** Export writes a new file each time and can include the game images. Import keeps its Merge and Replace
   choice.
3. **The audit findings.** All four groups of findings are fixed too:
   - theme consistency;
   - one look for the things both apps share;
   - the desktop's layout findings;
   - the web UI's layout findings.

## Decision

### 1. D3 and S4 stay look and layout; the new features are D4

D3 (the desktop and the shared `@gtt/ui`) and S4 (the web UI) build the lists below. These lists change how pages look
and how they are laid out: components, modals, collapsed lists, icons and navigation. Some of them add small
interactions:

- a preview button;
- a "show more" button;
- info icons that show help text;
- a header that hides when you scroll.

These interactions only change how existing content shows. Every wish that changes what the app does, or needs new data
from the core or the server, goes to a new milestone, **D4**. D4 comes after D3 and before the desktop's 3.0.0 release.
The desktop release therefore waits for D3 and D4. The server's S5 release waits for S4 only, because D4 needs nothing
new from the server (see 5).

### 2. Shared parts, built in D3 in `@gtt/ui`

- **Theme consistency** (audit X4–X8, X14, X15):
  - Primary buttons use the same text colour in both themes.
  - The red for negative actions is softer in Dark.
  - Disabled controls look clearly disabled.
  - Checkboxes, radios, inputs, selects and date inputs use the theme's colours in both themes, not the browser's blue.
  - Inputs stand out from the page in Light.
  - Panels have the same structure in both themes.
- **Toggles instead of checkboxes.** Every on/off setting is a switch whose knob slides left and right. The switch
  keeps the native checkbox semantics for keyboard and screen readers, and the slide follows reduced motion.
- **One look for shared things** (X2, X3, X9–X13):
  - Links that act as buttons look like buttons.
  - Text links are used only inside text.
  - Empty states have an icon, one line and, where one exists, the action.
  - An empty value is always "—".
  - Tags sit on the text's centre line and never wrap.
  - Selection buttons (Week, Month, Year and the ranking windows) are a segmented control, not action buttons.
- **Icon buttons.** An action whose icon says it all is an icon-only button: download, delete, restore, rename and
  similar. Each one has an accessible name and a tooltip with that name.
- **Info icons.** An (i) icon next to a label shows its help text on hover and on keyboard focus. It replaces long help
  paragraphs (see 3).
- **Confirmation modals.** One modal component for every confirmation in the webview of both apps: deletes, purges,
  password resets and the catalog merge. On the desktop, restoring or deleting a snapshot, purging a deleted game and
  moving the backups folder keep the core's system dialog ([ADR 0028], [ADR 0030]), because that confirmation must not
  come from the webview.
- **File type icons.** One icon each for images, data and save files, text and configuration files (`.ini`, `.cfg`,
  `.json`, `.xml`), archives, and logs. Any other file type gets a file icon with a "?" on it. Both apps use them in
  snapshot file lists.
- **Picture parts.** Both apps use the same parts for the profile picture:
  - The current picture in the history has a tick and a green outline, instead of the word "Current".
  - The crop step darkens everything outside the crop square.
  - The page shows no "This is your picture" text. The buttons sit beside the picture, in a column.
- **Icons.** New icons are drawn in the style of the existing set (24 px grid, 1.75 stroke). No icon library is added.
  The set grows for the nav, the file types, the privacy choices, the dialogs and the controls above.
- **A logo mark** for the web header, instead of the plain "GTT Cloud" text. It is drawn in D3, and the owner approves
  it in a screenshot.
- **The year chart** draws one bar per week, so that it stays readable (audit D12).

### 3. The desktop (D3)

- **Library:**
  - "Stats" and "Settings" are outlined buttons, not underlined links.
  - "Play" uses the primary colour, not a second green one (D1).
  - A game without an icon has one tile style in every layout and theme (D3).
  - The cloud warning is a coloured icon button, not a text link (D4).
- **Library cards:**
  - In the horizontal and vertical layouts, the hero shows over a larger part of the card, with a longer fade.
  - In every layout, "Playtime" and "Last played" are columns that line up from card to card, whatever the length of
    the values. The compact layout shows this most.
  - The GTT 2 import offer is a rounded panel like the cards, without the coloured stripe on the left.
- **Long pages** (D5, D9): the game page and Settings get a section navigation, so that a section can be reached
  without scrolling through the others. The sections stay on one page.
- **Long lists:**
  - The session history, the local snapshots and the cloud snapshots show 5 items first. The 5th item fades out, which
    shows that there are more. A "+" button shows the rest.
  - A list of 5 items or fewer shows in full, with no button.
- **Process matchers and launch configs:** their help text is short. The explanation of each matcher kind and each
  field is behind an (i) icon.
- **Appearance and Layout:** every theme and every layout has a preview button: one eye icon, no text, inside the
  entry it belongs to. It shows a pre-rendered picture of the library in that theme or layout. The pictures come from
  the screenshot tool, so they always match the build. ([ADR 0095] draws the preview live instead, because no picture
  is stored.)
- **Dialogs:**
  - Deleting a game opens the confirmation modal, not a panel in the page.
  - The two restore dialogs (a local snapshot and a cloud snapshot) each have their own icon in the title.
  - The SGDB search button and its input have the same height.
  - The identify dialog keeps a margin to the window's edges, and uses one word for its pick button (D11).
- **Stats:** with no playtime in the range, the page shows the empty state instead of an empty chart.

### 4. The web UI (S4)

- **Header:**
  - The logo mark replaces the plain text.
  - The nav items are buttons with an icon each, not underlined links. The active item is marked without changing the
    width of the others.
  - Scrolling down hides the header with a slide; scrolling up shows it again. This applies at every width, and the
    slide follows reduced motion.
- **Phone widths:**
  - The header shows only the logo and a menu button. The button opens a side bar with every nav item. No page scrolls
    sideways.
  - **Feed:** the player is on one line and the game on the next. The time follows the game on the same line when it
    fits, and goes under it when it does not.
  - **Picture history:** each row is the picture and the date, with a chevron on the right. The chevron opens the row
    to show its Use and Delete buttons.
- **Saves:**
  - Each snapshot row has its Download and Delete icon buttons on one line.
  - The snapshot time is plain text with a chevron to open the file list, not an outlined button.
  - The "In the trash" and "Kept" tags sit in their own place and never wrap.
  - The same applies to the admin's view of a user's saves.
- **Trash:** Restore and Delete are icon buttons, and the delete asks in the modal.
- **Devices:** the "Active" tag and the Rename button are centred on the device name.
- **Profile:** the picture's Delete is an outlined trash icon button, and it asks in the modal. The crop step and the
  history use the shared picture parts.
- **Privacy:** the public and private choices each have an icon.
- **Admin:**
  - The users page is laid out again, so that its fields and buttons line up as one form per user.
  - Deleting a user and resetting a password ask in the modal.
  - The catalog merge asks in the modal.
  - On the audit page, From and To are on one row, and the action and the target type on another.
- **Layout findings** (W2–W8, W10–W12):
  - one content width for logged-in pages;
  - one header height;
  - even gaps under headings and above submit buttons;
  - page buttons in fixed places;
  - tables always in panels;
  - the active admin tab on every admin page;
  - one size for hints and labels;
  - even ranking rows;
  - action cells that do not wrap;
  - no gap where an icon is missing.
- **Copy slips** ("1 sessions", "1 snapshots", "Sept") are bugs. S4 fixes them, or an earlier commit does.

### 5. D4: the features from the review

D4 builds these, each with its own design notes in the milestone:

- **Save backup settings save themselves.** A change waits for a short pause. One save then stores every change made in
  that time, and the button shows "Saving…" while the save runs.
- **The cloud account's state shows on the page.**
  - A green dot next to "Connected" means that the server answered the last check.
  - An exclamation mark in a circle means it did not. Its tooltip says when the last answer came.
- **The device name** in the connect form is filled with the computer's host name. The user can change it.
- **Stats:**
  - A custom range, from a single day up to several years.
  - Bar or line charts.
  - Bars split per game, with a legend. The chart part is shared with the web UI in `@gtt/ui`.
  - Saving the chart as an image, in the user's theme.
- **SGDB search shows the images of each result.** Choosing a verified game offers several icons and heroes to choose
  from.
- **The identify dialog shows each candidate's icon,** through the SGDB image routes that the desktop already uses.
- **Export writes a new file each time** (a time in its name, never an overwrite), and can include the game images.
  Import keeps Merge and Replace.

If a D4 item needs a server or `gtt-common` change, that change lands first, in a server milestone, as the split
requires ([ADR 0057]).

## Consequences

- The desktop's 3.0.0 release waits for D3 and D4. The server's S5 waits for S4.
- The audit tooling (the fake core and the fake API) becomes the base of the screenshot tests of D3 and S4.
- The confirmation modal, the icon buttons, the toggles and the info icons are new shared components. Each one needs
  its accessibility checks: focus trap and return, accessible names, and keyboard use.

[ADR 0028]: 0028-save-snapshots-and-restore.md
[ADR 0030]: 0030-the-backups-root-and-moving-it.md
[ADR 0057]: 0057-the-split-now-with-shared-docs-and-skills-in-every-repository.md
[ADR 0092]: 0092-a-visual-redesign-before-the-first-releases-d3-and-s4.md
[ADR 0095]: 0095-theme-and-layout-previews-are-drawn-live.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
