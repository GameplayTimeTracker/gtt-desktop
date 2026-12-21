# 0091: The D2 security review: a privacy read before the first presence call, the start's privacy kept, a compare-and-set for an offline "off", one render at a time, safe picked and pending files; and the D2 implementation details

**Status:** Accepted (2026-12-21). Amends [ADR 0090].

## Context

A security review of the whole D2 diff covered: the pin to `gtt-common` `v0.4.0`, migration 0011, the privacy state
and the private session toggle, presence, the profile picture (the image pipeline, the SVG rasterizer, the local store,
the sync step), the SGDB images through the proxy, the new IPC commands, the tray and the UI. Its main question was the
owner's rule of [ADR 0089] § 4: no request reveals a private run. It found the image paths, the downloads, the webview's
inputs and the SGDB proxy sound. It found these gaps:

- **H1.** Presence decided on the stored privacy settings, which a sync run refreshes only every 10 minutes, and which
  are unknown right after a pairing. A run that started after the user turned private in the web UI sent a `PUT`; the
  server stored it private and acked `private`, but it had learned the run's start.
- **M1.** A session's visibility was computed when its row was written (at `tracking.min_session_s` after its start)
  from the settings of that moment, not of its start. A run that started private and whose private session ended
  within those seconds was written public, and presence sent its start.
- **M2.** An offline **off** from the tray was sent blindly at the next run, also when the user had turned the private
  session on in the web UI meanwhile. That ended a private session that the user had started later: a public exposure
  of every later run.
- **L1.** A session that started while an online toggle waited for its answer did not see the toggle.
- **L2.** Privacy was checked once per heartbeat pass, so a pass that waited for the token bucket could send a `PUT`
  after the user turned private.
- **L3.** A presence task that missed events did not look at privacy again when it read the running sessions back.
- **L4.** A timed private session's end came from the server's clock and was compared with the local one; a local clock
  that runs ahead ended it early.
- **L5.** The SVG render of an upload ran under the picture lock, which the sync run waits for, and nothing kept a page
  from starting many renders that cannot be cancelled.
- **L6.** Two tray refreshes at once could leave the shown check mark and the value that a click sends apart.
- **I1, I2.** A FIFO picked in the native dialog, or planted at the pending picture's path, blocked a thread of the
  blocking pool; a link planted at the pending path was followed.
- **I3.** At start, a `DELETE` went out for every recovered public session, also for one that never sent a `PUT`.
- **I4.** Presence went out while session sync was **None**.
- **I5.** Two quick toggles could deliver their `privacy-changed` events out of order.

The project owner asked for the fixes and for the decisions to be recorded. All items here were decided by the lead
engineer, with their reasons, except where a question for the owner is named.

## Decision

### The fixes

- **H1, L1.** (lead) Before the first `PUT` of each run, presence reads `GET /api/v1/me/privacy` under the privacy
  lock, stores the answer and decides on it. While a `privacy.update` row waits, the stored local state is the newest,
  and presence decides on it without a read. A read that fails sends nothing; the next heartbeat reads again. Settings
  that were never read mean no presence. Reason: the decision must rest on the server's state of now; the lock also
  makes a session that starts during a toggle wait for its answer.
- **M1.** (lead) `cloud_accounts.privacy_private_until` (migration 0011) records when the desktop learned that the
  user went from private to public. A time at or before it counts as private for a session's visibility. The privacy
  state of "now" (the tray, presence) does not use it. Reason: a session's visibility is its start's
  ([ADR 0089] § 4), and the desktop only knows the moment it learned of the change; erring on the private side is
  safe.
- **L4.** (lead) Locally, a timed private session lasts 5 minutes past its `until`. Reason: a local clock that runs a
  little ahead must not end it early; the server's periods decide what is stored anyway.
- **M2.** (lead) A `privacy.update` row holds its **base**, the server's private session mode that the desktop last read
  before the first offline toggle. A waiting **off** is a compare-and-set: the run reads first, and sends the `PATCH`
  only when the server's mode is still the base; otherwise it drops the row and stores the server's state. A waiting
  **on** is always sent. Reason: the web UI's later change is the user's newer choice; an **on** can only make the user
  more private, so it never needs the check (amends [ADR 0090] § Privacy: "reads after it sends").
- **L2, L3.** (lead) Presence checks the local privacy state again right before each `PUT`, after it waited for a token,
  and after it read the running sessions back. Reason: a toggle must win over a call already scheduled.
- **L5.** (lead) The upload renders the crop before it takes the picture lock. One render runs at a time; a second is
  `pictures.busy`. A pick's token is used once. The SVG render keeps no time limit of its own: the file is the user's
  own pick, the checks are the server's, and a subprocess like the server's is not worth it on the desktop. Reason: a
  slow render must not stall the sync run, and a page cannot start more than one.
- **L6.** (lead) The tray's refreshes run one at a time, and the check mark that a click inverts is stored only with
  the menu that is shown.
- **I1, I2.** (lead) A picked file is checked as a regular file before it is opened, and opened with `O_NONBLOCK` on
  Unix; the handle is checked again. A link at the pending picture's path is removed and never followed (`O_NOFOLLOW`).
- **I3.** (lead) `game_session.presence_sent` (migration 0011) is 1 from a run's first `PUT` attempt to its last
  `DELETE`. At start, presence sends a `DELETE` only for a recovered session with `presence_sent = 1`. Exports and
  imports do not carry it.
- **I4.** (lead, an open question for the owner) While the account's session sync is **None**, presence sends nothing,
  and switching it off during a run sends one `DELETE`. Reason: the user chose not to share play; this is the safe
  reading until the owner decides ([open questions](../open-questions.md)).
- **I5.** (lead) `privacy-changed` is emitted while the privacy lock is held.

### Implementation details of D2 (lead)

- **A pick offline.** A change made offline gets `avatar_updated_at` = the later of now and the stored
  `avatar_updated_at` plus 1 ms. After a sync the stored value is the server's `updated_at`, so this is the rule of
  [ADR 0090], and several offline changes keep their order.
- **A waiting picture change that lost.** When the server's picture is newer than a waiting `profile.update` (another
  device changed it later), the row and its pending file are dropped. A row whose pending file is missing, or whose
  payload cannot be read, goes to `sync_rejection` (`pictures.pending_missing`, `pictures.invalid_row`).
- **The desktop wins but the server refuses.** When the desktop's newer picture is refused with a `4xx`, the refusal is
  recorded and the server's picture is applied at once.
- **A pairing with another user** forgets the local picture, as **Forget server** does.
- **The history** fails as a whole when one download breaks the rules (`cloud.bad_response`).
- **Raster decoding** decodes the whole image within its limits; the server decodes only the crop through a view.
- **SGDB icons through the proxy** may be PNG, JPEG or WebP (the proxy never serves ICO). An image over 20 MiB is
  `sgdb.bad_response`. Only the proxy's first error decides whether the user's key is tried for the rest.
- **Presence**: a `PUT` counts as sent once it was attempted. A call without a token waits for the next one (at most
  2 s); at shutdown only free tokens are used. A `DELETE` with no answer is not repeated; one that falls in a `429` wait
  goes out when the wait ends, unless it is older than 3 minutes. `422`, `404`, `403` and other `4xx` silence the run.
- **The end-to-end test** pairs through a small recording proxy inside the test, so it can show that the desktop sent
  no presence call for a private run. The script builds the server without BuildKit cache mounts when the `buildx`
  plugin is missing ([guide](../guides/e2e-save-sync.md)).

## Consequences

- The server never learns the start of a run that began while the user was private, also when the desktop's stored
  settings are stale, unknown or changing at that moment. A run's first `PUT` costs one more request.
- An offline **off** never undoes a later **on** from the web UI.
- A session that started just before the user turned private, and is written after it, may be stored private.
- A slow SVG keeps one core busy while it renders, but blocks neither the sync run nor a second upload.
- Whether presence follows the session sync choice is open for the owner.

[ADR 0089]: 0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
[ADR 0090]: 0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
