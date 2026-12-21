# 0080: The rolling window is called "Last 7 days", not "This week"

**Status:** Accepted (2026-12-21). Amends [ADR 0078].

## Context

[ADR 0071] made the weekly window of rankings, profiles and the shared game stats the last 7 UTC days: today and the
6 days before it. [ADR 0078] named the toggle of the rankings page **This week**, and the web UI used "this week" on
profiles and in the shared stats of a game. "This week" reads as a calendar week, which the window is not.

The project owner decided this.

## Decision

- The web UI calls the window **Last 7 days**: the rankings toggle (**Last 7 days** and **All time**), the profile's
  totals and its games table, and the shared stats of a game ("N players, X h in the last 7 days").
- Nothing else changes: the window stays the last 7 UTC days, and the wire names stay `week` (`RankingWindow::Week`,
  the `week` fields of `PublicTotals`, `PublicProfileGame` and `GameStats`).

## Consequences

- The label says what the numbers count. The profile no longer needs a note that explains "this week".
- The API and the desktop are not affected.

[ADR 0071]: 0071-s2-owner-decisions-deleted-user-game-saves-unverified-games-and-the-rolling-week.md
[ADR 0078]: 0078-the-s2-web-ui.md
