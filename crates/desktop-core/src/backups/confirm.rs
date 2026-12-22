//! The native confirmations of save backups ([ADR 0028] § Deleting a snapshot, § Restore).
//!
//! The core writes the text in pure functions; the shell shows it in a native dialog, modal to
//! the main window, and returns the answer through a [`BackupConfirmer`]. The page never sees or
//! answers the dialog. Only the button labelled [`BackupConfirmRequest::approve`] approves.
//! One question has three answers, a stricter retention that deletes snapshots now
//! ([`RetentionConfirmRequest`]).
//!
//! Every value is on its own labelled line, and the game's name comes last. A control or Unicode
//! format character in a value is shown as a `\u{…}` escape, so a value cannot start a line of
//! its own or reorder the text.
//!
//! [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md

use std::future::Future;

use jiff::tz::TimeZone;

use super::SnapshotTrigger;
use crate::games::validate;
use crate::launcher::Confirmation;
use crate::model::Timestamp;

/// What the shell shows in the native dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupConfirmRequest {
    pub title: String,
    pub message: String,
    /// The label of the approve button.
    pub approve: String,
    /// The label of the other button.
    pub cancel: String,
}

/// Asks the user to approve a backup operation. The shell implements it with a native dialog
/// opened from Rust ([ADR 0014]).
///
/// [ADR 0014]: ../../../../docs/decisions/0014-file-paths-from-native-pickers.md
pub trait BackupConfirmer: Sync {
    /// Shows the request and waits for the answer without blocking the async runtime. A dialog
    /// that closes without an answer, or that cannot open, is [`Confirmation::Declined`].
    fn confirm(&self, request: &BackupConfirmRequest) -> impl Future<Output = Confirmation> + Send;
}

/// The question of a stricter retention that deletes snapshots now ([ADR 0097] § 2): three
/// answers. Only this question has three; every other one is a [`BackupConfirmRequest`].
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionConfirmRequest {
    pub title: String,
    pub message: String,
    /// The label of [`RetentionAnswer::KeepForNow`].
    pub keep: String,
    /// The label of [`RetentionAnswer::DeleteNow`].
    pub delete: String,
    /// The label of [`RetentionAnswer::Cancel`].
    pub cancel: String,
}

/// The answer to a [`RetentionConfirmRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionAnswer {
    /// Store the new config, then delete the snapshots that the question counted.
    DeleteNow,
    /// Store the new config and delete nothing.
    KeepForNow,
    /// Change nothing.
    Cancel,
}

/// A [`BackupConfirmer`] that can also ask the question with three answers.
pub trait RetentionConfirmer: BackupConfirmer {
    /// Shows the request and waits for the answer without blocking the async runtime. A dialog
    /// that closes without an answer, that cannot open, or whose answer is not known is
    /// [`RetentionAnswer::Cancel`].
    fn confirm_retention(
        &self,
        request: &RetentionConfirmRequest,
    ) -> impl Future<Output = RetentionAnswer> + Send;
}

/// `text` with every control character, Unicode format character and line or paragraph
/// separator written as a `\u{…}` escape. For file paths, which can hold any character.
#[must_use]
pub fn escape_hidden(text: &str) -> String {
    escape_with(text, validate::is_hidden)
}

fn escape_with(text: &str, hidden: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if hidden(c) {
            out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// A game's name as a dialog shows it: every run of white space made one space, and the
/// characters that a name refuses escaped (names keep the format characters that emoji use).
pub(crate) fn shown_name(name: &str) -> String {
    let collapsed = name.split_whitespace().collect::<Vec<_>>().join(" ");
    escape_with(&collapsed, validate::is_hidden_in_name)
}

/// The local time of `at` as `2026-12-17 21:05`.
pub(crate) fn local_time(at: Timestamp, zone: &TimeZone) -> String {
    jiff::Timestamp::from_millisecond(at).map_or_else(
        |_| "(unknown time)".to_owned(),
        |time| {
            let local = zone.to_datetime(time);
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                local.year(),
                local.month(),
                local.day(),
                local.hour(),
                local.minute()
            )
        },
    )
}

/// How a dialog names a trigger.
pub(crate) const fn trigger_label(trigger: SnapshotTrigger) -> &'static str {
    match trigger {
        SnapshotTrigger::Auto => "Automatic, after a session",
        SnapshotTrigger::Manual => "Manual",
        SnapshotTrigger::PreRestore => "Before a restore",
        SnapshotTrigger::CloudRestore => "From the cloud",
    }
}

/// What the delete confirmation shows of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotDeleteInfo {
    pub game_name: String,
    pub trigger: SnapshotTrigger,
    pub created_at: Timestamp,
    pub file_count: i64,
}

/// The confirmation of `backups_snapshot_delete` ([ADR 0028] § Deleting a snapshot). The
/// approve button is **Delete**.
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
#[must_use]
pub fn delete_confirm_request(info: &SnapshotDeleteInfo, zone: &TimeZone) -> BackupConfirmRequest {
    let lines = [
        "This snapshot of the game's saves is deleted. It cannot be restored afterwards. The \
         files in the save folder are not touched."
            .to_owned(),
        String::new(),
        format!("Taken: {}", local_time(info.created_at, zone)),
        format!("Trigger: {}", trigger_label(info.trigger)),
        format!("Files: {}", info.file_count),
        format!("Game: {}", shown_name(&info.game_name)),
    ];
    BackupConfirmRequest {
        title: "Delete this snapshot?".to_owned(),
        message: lines.join("\n"),
        approve: "Delete".to_owned(),
        cancel: "Cancel".to_owned(),
    }
}

/// The most deleted files that the restore confirmation names; the rest are counted.
pub const MAX_SHOWN_DELETES: usize = 15;

/// A size for the user: `512 bytes`, `1.5 KB`, `2.0 MB`, `3.1 GB` (1 KB = 1024 bytes).
#[must_use]
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return if bytes == 1 {
            "1 byte".to_owned()
        } else {
            format!("{bytes} bytes")
        };
    }
    #[allow(clippy::cast_precision_loss)] // One decimal is all that is shown.
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The server snapshot of a cloud restore, as its confirmation names it ([ADR 0069] § M1). The
/// local snapshot is only a copy made a moment ago; this is the save that it holds.
///
/// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudSource {
    /// When the server snapshot was taken, on the device that made it.
    pub created_at: Timestamp,
    /// The device that uploaded it, cleaned; `None` when the server names none.
    pub device_name: Option<String>,
    /// The game's name on the server, cleaned; `None` when it could not be read.
    pub game_name: Option<String>,
}

/// What the restore confirmation shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreConfirmInfo {
    pub game_name: String,
    pub trigger: SnapshotTrigger,
    /// When the snapshot was taken.
    pub created_at: Timestamp,
    /// The save folder, as stored.
    pub save_path: String,
    /// The save folder with every link resolved, when that is not the stored path.
    pub resolved_path: Option<String>,
    /// The files that the restore writes, and their total size in bytes.
    pub write_count: u64,
    pub write_bytes: u64,
    /// `true` for an exact restore.
    pub exact: bool,
    /// For an exact restore: the relative paths of the files it deletes, all of them.
    pub deletes: Vec<String>,
    /// For a cloud restore: the server snapshot. Its time replaces the local snapshot's.
    pub cloud: Option<CloudSource>,
}

/// The confirmation of `backups_restore` ([ADR 0028] § Restore, step 2). Every path (the save
/// folder, its resolved form when that differs, and the deleted files) goes through
/// [`escape_hidden`]; at most
/// [`MAX_SHOWN_DELETES`] deleted files are named, then "and N more". The game's name is last, on
/// its own labelled line. The approve button is **Restore**, or **Restore and delete** for an
/// exact restore.
///
/// A cloud restore ([`RestoreConfirmInfo::cloud`]) shows the server snapshot's time as "Taken",
/// and names the device that uploaded it and the game's name on the server, each on its own
/// labelled line right before the game's name, escaped as names are ([ADR 0069] § M1). A line
/// whose value the server did not give is left out.
///
/// [ADR 0028]: ../../../../docs/decisions/0028-save-snapshots-and-restore.md
/// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
#[must_use]
pub fn restore_confirm_request(info: &RestoreConfirmInfo, zone: &TimeZone) -> BackupConfirmRequest {
    let mut intro = if info.cloud.is_some() {
        "The files of this snapshot from the cloud are written into the save folder, and replace \
         the files of the same name there."
    } else {
        "The files of this snapshot are written into the save folder, and replace the files of \
         the same name there."
    }
    .to_owned();
    if info.exact {
        intro.push_str(
            " The files in the save folder that are in the backup's scope and not in this \
             snapshot are deleted. Links and folders are never deleted.",
        );
    }
    intro.push_str(
        " A snapshot of the current files is made first, so that you can undo this restore.",
    );
    let mut lines = vec![
        intro,
        String::new(),
        format!(
            "Taken: {}",
            local_time(
                info.cloud
                    .as_ref()
                    .map_or(info.created_at, |cloud| cloud.created_at),
                zone
            )
        ),
        format!("Trigger: {}", trigger_label(info.trigger)),
        format!("Save folder: {}", escape_hidden(&info.save_path)),
    ];
    if let Some(resolved) = &info.resolved_path {
        lines.push(format!(
            "Through links, the files go to: {}",
            escape_hidden(resolved)
        ));
    }
    lines.extend([format!(
        "Files to write: {} ({})",
        info.write_count,
        size_text(info.write_bytes)
    )]);
    if info.exact {
        lines.push(format!("Files to delete: {}", info.deletes.len()));
        for path in info.deletes.iter().take(MAX_SHOWN_DELETES) {
            lines.push(format!("    {}", escape_hidden(path)));
        }
        if info.deletes.len() > MAX_SHOWN_DELETES {
            lines.push(format!(
                "    and {} more",
                info.deletes.len() - MAX_SHOWN_DELETES
            ));
        }
    }
    if let Some(cloud) = &info.cloud {
        if let Some(device) = &cloud.device_name {
            lines.push(format!("Uploaded from: {}", shown_name(device)));
        }
        if let Some(name) = &cloud.game_name {
            lines.push(format!("Game on the server: {}", shown_name(name)));
        }
    }
    lines.push(format!("Game: {}", shown_name(&info.game_name)));
    BackupConfirmRequest {
        title: "Restore this snapshot?".to_owned(),
        message: lines.join("\n"),
        approve: if info.exact {
            "Restore and delete"
        } else {
            "Restore"
        }
        .to_owned(),
        cancel: "Cancel".to_owned(),
    }
}

/// What the confirmation of a stricter retention shows: each policy that changes, in words,
/// before and after ([`super::retention::describe`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionChangeInfo {
    pub game_name: String,
    /// The automatic snapshots' policy, before and after, when it changes.
    pub auto: Option<(String, String)>,
    /// The manual snapshots' policy (manual and before-restore snapshots), before and after,
    /// when it changes.
    pub manual: Option<(String, String)>,
    /// How many of the game's snapshots the new policies delete that the old ones keep.
    pub deleted_now: usize,
}

/// The lines that both questions about a stricter retention share: what it means, and each policy
/// that changes.
fn retention_lines(info: &RetentionChangeInfo) -> Vec<String> {
    let mut lines = vec![
        "The new settings keep fewer snapshots of this game's saves. A snapshot that retention \
         deletes cannot be restored afterwards. The files in the save folder are not touched."
            .to_owned(),
        String::new(),
    ];
    for (label, change) in [
        ("Automatic snapshots", &info.auto),
        ("Manual and before-restore snapshots", &info.manual),
    ] {
        if let Some((before, after)) = change {
            lines.push(format!("{label}: {before} → {after}"));
        }
    }
    lines
}

const RETENTION_TITLE: &str = "Keep fewer snapshots?";

/// The confirmation of a `backups_config_update` that makes a retention policy stricter and
/// deletes no snapshot now. The approve button is **Change**. The game's name is last, on its own
/// labelled line. When the change deletes snapshots now, the question is
/// [`retention_delete_request`].
#[must_use]
pub fn retention_confirm_request(info: &RetentionChangeInfo) -> BackupConfirmRequest {
    let mut lines = retention_lines(info);
    lines.push(
        "Snapshots deleted now: none. The new settings delete more snapshots over time.".to_owned(),
    );
    lines.push(format!("Game: {}", shown_name(&info.game_name)));
    BackupConfirmRequest {
        title: RETENTION_TITLE.to_owned(),
        message: lines.join("\n"),
        approve: "Change".to_owned(),
        cancel: "Cancel".to_owned(),
    }
}

/// The question of a `backups_config_update` whose new policies delete `deleted_now` more
/// snapshots now ([ADR 0097] § 2). It says that the next clean-up deletes them anyway. The game's
/// name is last, on its own labelled line.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[must_use]
pub fn retention_delete_request(info: &RetentionChangeInfo) -> RetentionConfirmRequest {
    let mut lines = retention_lines(info);
    lines.push(format!("Snapshots to delete: {}", info.deleted_now));
    lines.push(String::new());
    lines.push(
        "If you keep them for now, the next clean-up deletes them anyway: after the next snapshot \
         of the game, or in the daily clean-up."
            .to_owned(),
    );
    lines.push(format!("Game: {}", shown_name(&info.game_name)));
    RetentionConfirmRequest {
        title: RETENTION_TITLE.to_owned(),
        message: lines.join("\n"),
        keep: "Save and keep for now".to_owned(),
        delete: "Save and delete now".to_owned(),
        cancel: "Cancel".to_owned(),
    }
}

/// The confirmation of `backups_root_change_via_picker` ([ADR 0030] § Moving the root): from,
/// to, and the number and size of the blobs. The approve button is **Move**. The paths come from
/// the core and the native picker; they are shown with [`escape_hidden`].
///
/// [ADR 0030]: ../../../../docs/decisions/0030-the-backups-root-and-moving-it.md
#[must_use]
pub fn root_move_confirm_request(
    from: &str,
    to: &str,
    blob_count: u64,
    blob_bytes: u64,
) -> BackupConfirmRequest {
    let lines = [
        "Every backed-up file is copied to the new folder, into a blobs folder inside it. When \
         all of them are there, the new folder is used, and the copies in the old folder are \
         deleted. The new drive needs free space for all of them."
            .to_owned(),
        String::new(),
        format!("Files: {blob_count}"),
        format!("Size: {}", size_text(blob_bytes)),
        format!("From: {}", escape_hidden(from)),
        format!("To: {}", escape_hidden(to)),
    ];
    BackupConfirmRequest {
        title: "Move the save backups?".to_owned(),
        message: lines.join("\n"),
        approve: "Move".to_owned(),
        cancel: "Cancel".to_owned(),
    }
}
