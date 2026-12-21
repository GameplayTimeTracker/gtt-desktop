# 0078: The S2 web UI: privacy, the feed with one stream per browser and a lease where Web Locks are missing, public profiles, rankings, and account deletion

**Status:** Accepted (2026-12-20). Amended by [ADR 0080](0080-the-rolling-window-is-called-last-7-days.md).

## Context

cloud.md listed the M8 pages: privacy (default visibility, private session), the public feed and user profiles,
rankings on game pages and a leaderboard, **Delete account** on the profile page, and the admin's delete with its
cancel ([cloud.md § Web UI](../architecture/cloud.md#web-ui)). The web UI opens one presence stream per browser: one
tab holds it through the Web Locks API and passes the events to the other tabs through `BroadcastChannel`
([cloud.md § Presence and public stats](../architecture/cloud.md#presence-and-public-stats)). Avatars come with S3;
until then a placeholder shows ([ADR 0070]).

Browsers offer `navigator.locks` only in a secure context (HTTPS, or `localhost`). A server on a LAN over plain HTTP,
the case that the 6-connection limit of HTTP/1.1 hurts most, has no Web Locks. `BroadcastChannel` works in both.

All items here were decided by the lead engineer during the S2 planning, with their reasons.

## Decision

### Pages

- **Privacy** (`/privacy`, in the navigation): the default visibility (public or private, with a sentence on what
  each means) and the private session: its state ("Off", "On until you turn it off", "On until 18:30") and the buttons
  **For 1 hour**, **For 4 hours**, **Until I turn it off** and **Turn off**.
- **Now playing** (`/feed`, in the navigation): the public live sessions, newest start first, with the player (a link to
  the profile), the game and the time played so far, updated live.
- **Profile of a user** (`/users/:id`): the name, the time on the server, now playing, the totals of the week and of
  all time with the breakdown, and the games. Unknown or hidden users show the not-found page. The own profile, when
  others cannot see it, says so and links to the privacy page.
- **Rankings** (`/rankings`, in the navigation): overall, with **This week** (the last 7 days) and **All time**, and a
  **Tracked only** toggle. Each entry shows its total, and its breakdown by source in the row's tooltip and in text for
  screen readers. The caller's own entry is marked, and shown below the list when it is not in the first 100.
- **The game page** (`/games/:id`): for a verified game, the shared stats ("N players, X h this week") and the game's
  ranking with the same toggles.
- **Profile page**: a link to the user's public profile, and **Delete account** behind the current password, with the
  text of [ADR 0056]. After it, the page goes to the login page.
- **Admin users page**: **Delete** opens a dialog that asks for the username and says what happens; the button stays
  disabled until the name matches. A user whose deletion is pending shows "Deletion pending, purged on …" and
  **Cancel deletion**; **Enable** is not offered for that user.
- **Avatars**: a circle with the initials of the display name (or the username), until S3.

### One stream per browser

- (lead) The tabs elect one leader. With `navigator.locks`, the leader is the tab that holds the lock
  `gtt-presence-stream`. Without it, the leader holds a lease in `localStorage`: it writes its tab ID and the time every
  5 s, and another tab takes over when the lease is older than 15 s. Reason: the server is often reached over plain
  HTTP on a LAN, where Web Locks do not exist.
- The leader opens the `EventSource` and passes each event to the other tabs over `BroadcastChannel`
  (`gtt-presence`). A tab that starts asks the channel for the current list, and the leader answers with it. When the
  leader tab closes, its lock or lease ends and another tab takes over and opens a stream.
- The stream is opened only while a page that needs it is open in some tab (the feed, a profile), and closed when none
  is.

## Consequences

- A browser with any number of tabs uses one of its 6 connections for presence.
- Over plain HTTP a leader change can take up to 15 s, during which the feed does not update.
- The leader election is a module of its own with unit tests; the browsers other than the one the tests use are not
  tested.

[ADR 0056]: 0056-disabled-and-deleted-users.md
[ADR 0070]: 0070-s2-splits-into-social-core-and-pictures-sgdb-images-and-admin-tools.md
