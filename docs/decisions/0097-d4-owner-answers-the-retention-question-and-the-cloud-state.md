# 0097: D4 owner answers, the retention question with "delete now", the state of the cloud account, and the filled device name

**Status:** Accepted (2026-12-22). Amends [ADR 0029] (when the policies run) and [ADR 0035] (the question for a
stricter retention).

## Context

[ADR 0096] § 2 gives the scope of D4. Four points were still open, and the owner answered them before the work started.
This ADR records the answers, and the design of the three small items of D4. The other items have their own ADRs:
long ranges in the stats ([ADR 0098]), the shared chart and the palettes ([ADR 0099]), the SteamGridDB images
([ADR 0100]) and the export with images ([ADR 0101]).

Items marked (lead) were decided by the lead engineer, with the reason. The others are the owner's.

## Decision

### 1. The owner's answers

- **The line chart draws one line per game**, in the game's color, and a grey one for "Other games". The legend is the
  same as the one of the bars.
- **A merge import keeps the images that are there.** Images from the file fill the gaps: they go to new games, and to
  games with no icon or no hero. A replace import takes the file's images.
- **"Icon from the program" and "Hero image from the icon" replace a picked image, and count as a pick.** The click is
  a choice too, so a later SteamGridDB refresh keeps that image.
- **The pastel palette is the default** in both apps.

### 2. A stricter retention that deletes snapshots offers three answers

Today `backups_config_update` asks **Change** or **Cancel** when the new policy can delete a snapshot that the old one
keeps ([ADR 0035]). When the new policies delete at least one more snapshot **now**, the native question has three
answers:

| Answer                | Effect                                                                                  |
|-----------------------|-----------------------------------------------------------------------------------------|
| **Save and delete now** | Stores the new config, then deletes these snapshots and their unused blobs             |
| **Save and keep for now** | Stores the new config and deletes nothing. The question says that the next clean-up deletes them anyway: after the next snapshot, or in the daily job |
| **Cancel**            | Changes nothing. Closing the question and a busy dialog slot are the same as Cancel     |

- (lead) A stricter policy that deletes nothing now keeps the question with two answers. Reason: a script in the page
  could otherwise make the policy strict first and the snapshots afterwards, which is the gap that [ADR 0035] closed.
- (lead) **Only what the question counted is deleted.** The core keeps the IDs of the snapshots that it counted. After
  the answer it takes the root lock, runs the decision again, and deletes only the snapshots that are in both lists.
  Reason: a snapshot that became old, or was made, while the question was open was not part of it. The next clean-up
  decides about it.
- (lead) **A late answer changes nothing.** If the retention of the game changed while the question was open, the
  command returns `declined`, as before. This check runs in the same transaction that stores the config.
- (lead) **The config is stored first, then the snapshots are deleted.** The command returns how many were deleted. If
  the delete cannot run (the backups root is not there, or another operation holds the lock for too long), the config
  stays stored, the answer says that the snapshots wait for the next clean-up, and nothing is half deleted. Reason: the
  user approved both parts, and the clean-up deletes the same snapshots later.

### 3. The state of the cloud account

- (lead) **"The server answered" means an answer in the API's own form**: a success, or an error with the API's error
  body. No connection, a timeout, a TLS error, a redirect and a body that is not the API's (a proxy's error page) are
  "no answer". Reason: the dot tells if this GTT server can be reached. A server that says "sign in again" was reached;
  that state has its own banner.
- (lead) **Every call of the account counts as a check**, and the newest one decides: sync runs, presence, pictures,
  the SGDB proxy. When Settings opens the Cloud section and the newest check is older than 30 s, the core reads
  `server-info` once. Reason: a sync run comes only every 10 minutes when nothing changes, so the dot could be old
  just when the user looks at it.
- (lead) `CloudStatus` gets `reachable` (`true`, `false`, or `null` before the first check after a start) and
  `last_answer_at`. The time is stored on the account, at most once a minute, so that it survives a restart. A change
  of `reachable` emits `cloud-sync-changed`.
- **On the page**: a green dot next to "Connected" when `reachable` is `true`; an exclamation mark in a circle when it is
  `false`, whose tooltip says when the last answer came. (lead) Before the first check there is no mark, only
  "Checking…". Each mark has a text for screen readers, so the color is not the only cue.

### 4. The device name

- (lead) The connect form asks the core for the default name (`cloud_default_device_name`) and fills the field with it.
  It is the name that the core already uses for an empty field: the host name without hidden characters, cut to 64
  characters, or "Desktop". The form fills the field only while the user has not typed in it. An empty field still
  gives the host name.

## Consequences

- A user who lowers a limit can free the disk space at once.
- A script in the page still cannot delete a snapshot without a native question.
- The dot can be up to 10 minutes old while the Settings page stays open and nothing else talks to the server.

[ADR 0029]: 0029-retention-and-blob-garbage-collection.md
[ADR 0035]: 0035-m4-security-review-decisions.md
[ADR 0096]: 0096-theme-sync-and-the-web-theme-editor-are-d5-and-the-releases-come-last.md
[ADR 0098]: 0098-stats-over-long-ranges-buckets-and-the-split-per-game.md
[ADR 0099]: 0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md
[ADR 0100]: 0100-sgdb-previews-the-image-cache-and-picked-images.md
[ADR 0101]: 0101-export-with-images-format-version-3.md
