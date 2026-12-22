//! The export and import of all data (`transfer_*`, desktop.md § Export, import and database backup,
//! [ADR 0024], [ADR 0031], [ADR 0101]).
//!
//! **Export** ([`Transfer::export_to`]) reads the database in one read transaction and writes a
//! version 3 file ([`format`]): games (soft-deleted ones too), launch configs, matchers, ended
//! sessions, save backup configs, custom themes, own chart palettes and the registry settings.
//! With images it is a zip of that JSON and the image files, else the JSON alone. Never exported:
//! `confirmed_hash`, `target_key`, image paths, `icon_source`, `added_by_id`, `local_user_id`,
//! built-in themes and palettes, the active ones, `startup.launch_on_login`, internal state (the
//! backups root too), snapshots, blobs and secrets. Running sessions are left out and counted. An
//! existing file is never overwritten ([`target`]).
//!
//! **Import** ([`Transfer::import_file`]), for a file from a native picker:
//!
//! 1. [`check`]: read at most 32 MiB of JSON from a regular file, or from a zip that passes every
//!    rule of [`archive`]; refuse another version, unknown fields and any value that the IPC
//!    command creating it would refuse. A backup config whose save path fails the save path check
//!    is dropped and listed.
//! 2. [`plan`](mod@plan) in a read transaction: what merge or replace does, in counts, and the
//!    programs, addresses and save paths that it adds or changes, and the games that keep fewer
//!    save snapshots ([`review`]).
//! 3. The native import review ([`ImportConfirmer`], text from [`confirm_request`]).
//! 4. A pre-import database backup ([ADR 0026]). If it fails, nothing is written.
//! 5. In one `BEGIN IMMEDIATE` transaction: plan again on the current state, skipping anything
//!    to run or write to that the review did not show, and [`apply`](mod@apply).
//! 6. After the commit: the image folders of games a replace deleted are removed (best effort),
//!    and the change events are emitted as needed.
//! 7. The images of the zip, one at a time ([`images`]). Then the import answers, and the asset
//!    pipeline picks the images that the new games still miss, in the background.
//!
//! **One at a time** ([`TransferTurn`]). An import of an export, an import of v2 data and an export
//! never overlap: an export during the images of an import would miss some without saying so, and
//! two imports would each write what the other one's review did not know. The shell frees its
//! native-dialog slot with the answer to the review ([ADR 0102]), so the turn is what keeps them
//! apart from then on. Everything else may run meanwhile, as it may next to any other write: the
//! second plan of step 5 and the game's lock in step 7 see what changed.
//!
//! From step 4 on the import runs in its own task, so it goes on when the page that asked for it is
//! gone.
//!
//! **When GTT stops in step 7**, the data is complete, and the games whose turn had not come show
//! their old image or the default one. No image is half written ([`crate::assets::ImageStore`]).
//! Importing the same file again with merge writes the missing ones.
//!
//! [ADR 0024]: ../../../docs/decisions/0024-export-format-and-import-safety-in-m3.md
//! [ADR 0026]: ../../../docs/decisions/0026-database-backup.md
//! [ADR 0031]: ../../../docs/decisions/0031-export-format-version-2-and-the-import-review.md
//! [ADR 0101]: ../../../docs/decisions/0101-export-with-images-format-version-3.md
//! [ADR 0102]: ../../../docs/decisions/0102-d4-security-review-and-implementation-details.md

mod apply;
mod archive;
mod check;
mod export;
pub mod format;
mod images;
mod plan;
pub mod review;
mod target;
mod text;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use self::archive::Archive;
pub use self::archive::{MAX_IMAGE_BYTES, MAX_ZIP_BYTES};
use self::check::{Checked, Source};
pub use self::check::{
    MAX_FILE_BYTES, MAX_GAMES, MAX_PALETTES, MAX_SESSIONS, MAX_THEMES, read_limited,
};
pub use self::export::{ExportResult, export_file_name};
pub use self::images::{ImageSkipReason, ImportedImages, SkippedImage};
pub use self::review::{ConfigDropReason, Review};
pub use self::target::ExportKind;
pub use self::text::{ImportConfirmRequest, confirm_request};
use crate::assets::Assets;
use crate::backups::save_path::KnownFolders;
use crate::db_backup::DbBackups;
use crate::error::{CoreError, CoreResult};
use crate::events::{BackupsChanged, EventBus, GamesChanged, SettingsChanged, ThemeChanged};
use crate::ids::{GameId, LocalUserId, ThemeProfileId};
use crate::launcher::Confirmation;
use crate::palettes::Palettes;
use crate::sessions::Sessions;
use crate::themes::{ActiveTheme, ThemeIssueCode, Themes};

/// How many skipped entries the summary lists; the rest are only counted.
pub const MAX_LISTED: usize = 100;
/// How many theme repairs and skipped setting keys the summary lists.
pub const MAX_REPAIRS: usize = 20;

/// What an import does with the data that is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    /// Rows are matched by ID, and the file wins for the fields it carries.
    Merge,
    /// Every game, session, launch config, matcher, custom theme, own chart palette and exported
    /// setting is deleted first.
    Replace,
}

/// The kinds of entries an import counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ImportKind {
    Game,
    LaunchConfig,
    Matcher,
    Session,
    Theme,
    /// A chart palette of the user.
    Palette,
    /// A save backup config ([ADR 0031]); its `id` in a skipped entry is the game's ID.
    ///
    /// [ADR 0031]: ../../../docs/decisions/0031-export-format-version-2-and-the-import-review.md
    BackupConfig,
}

/// Why an entry of the file was not imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Another game has the game's `legacy_key` (ADR 0010).
    LegacyKeyTaken,
    /// Another game has the game's SteamGridDB ID (ADR 0005).
    SgdbIdTaken,
    /// Its game was skipped.
    GameSkipped,
    /// The ID belongs to a launch config or matcher of another game.
    OtherGame,
    /// The game already has a matcher of this kind and value.
    DuplicateMatcher,
    /// A session with this ID is already here.
    AlreadyPresent,
    /// The session overlaps a session of the same game (ADR 0025).
    Overlap,
    /// The session starts before 2000-01-01.
    #[serde(rename = "starts_before_2000")]
    StartsBefore2000,
    /// The session ends before it starts.
    EndsBeforeStart,
    /// The session is longer than 7 days.
    #[serde(rename = "longer_than_7_days")]
    LongerThan7Days,
    /// The session ends after now.
    EndsInFuture,
    /// The theme has the ID of a built-in theme.
    BuiltinTheme,
    /// The palette has the ID of a built-in palette.
    BuiltinPalette,
    /// The program, address or save path, or the snapshots that a stricter retention deletes,
    /// were not in the import review: the data changed while the review was open ([ADR 0031]).
    ///
    /// [ADR 0031]: ../../../docs/decisions/0031-export-format-version-2-and-the-import-review.md
    NotReviewed,
}

/// A save backup config of the file that was dropped, because its save path fails the checks.
/// The game imports without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DroppedConfig {
    pub game_id: GameId,
    pub reason: ConfigDropReason,
}

/// A game that a replace import kept, soft-deleted, for its save snapshots, and lost its
/// `legacy_key` or SteamGridDB ID to a game of the file ([ADR 0028]).
///
/// [ADR 0028]: ../../../docs/decisions/0028-save-snapshots-and-restore.md
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct KeptForBackups {
    pub game_id: GameId,
    pub legacy_key_cleared: bool,
    pub sgdb_id_cleared: bool,
}

/// One entry that was not imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SkippedEntry {
    pub kind: ImportKind,
    pub id: Uuid,
    pub reason: SkipReason,
}

/// What an import did with the entries of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ImportCounts {
    pub new: u32,
    pub changed: u32,
    pub unchanged: u32,
    pub skipped: u32,
}

/// A value of an imported theme that the theme validator replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ThemeRepair {
    pub theme_id: ThemeProfileId,
    /// The dotted path of the value, made safe by the validator.
    pub path: String,
    pub code: ThemeIssueCode,
}

/// What a replace deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DeletedCounts {
    pub games: u32,
    pub launch_configs: u32,
    pub matchers: u32,
    pub sessions: u32,
    pub themes: u32,
    pub palettes: u32,
    /// Games that have save snapshots and are not in the file: kept as soft-deleted games with
    /// their backup config and snapshots ([ADR 0028]). Not counted in `games`.
    ///
    /// [ADR 0028]: ../../../docs/decisions/0028-save-snapshots-and-restore.md
    pub games_kept_for_backups: u32,
}

/// The result of an import, and the counts the confirmation shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ImportSummary {
    pub mode: ImportMode,
    pub games: ImportCounts,
    pub launch_configs: ImportCounts,
    pub matchers: ImportCounts,
    /// Sessions are new or skipped: an ID that is already here is skipped.
    pub sessions: ImportCounts,
    pub themes: ImportCounts,
    pub palettes: ImportCounts,
    /// Save backup configs, matched by game.
    pub backup_configs: ImportCounts,
    /// Backup configs dropped because their save path fails the checks, at most [`MAX_LISTED`].
    pub backup_configs_dropped: Vec<DroppedConfig>,
    pub backup_configs_dropped_total: u32,
    /// Replace only: the games kept for their snapshots that lost their `legacy_key` or
    /// SteamGridDB ID to a game of the file, at most [`MAX_LISTED`]. Their number is in
    /// `deleted.games_kept_for_backups`.
    pub kept_for_backups: Vec<KeptForBackups>,
    /// Launch configs that are new or changed, so the launcher asks before it first starts them.
    pub unconfirmed_launch_configs: u32,
    /// The registry settings whose value changes.
    pub settings_changed: Vec<String>,
    /// Setting keys of the file that were skipped (unknown, internal, or
    /// `startup.launch_on_login`), made safe and cut, at most [`MAX_REPAIRS`].
    pub settings_skipped: Vec<String>,
    pub settings_skipped_total: u32,
    /// At most [`MAX_LISTED`] entries.
    pub skipped: Vec<SkippedEntry>,
    pub skipped_total: u32,
    /// At most [`MAX_REPAIRS`] entries.
    pub theme_repairs: Vec<ThemeRepair>,
    pub theme_repairs_total: u32,
    /// Replace only: what was deleted.
    pub deleted: Option<DeletedCounts>,
    /// The images of a zip. All 0 for a JSON file.
    pub images: ImportedImages,
}

impl ImportSummary {
    pub(crate) const fn empty(mode: ImportMode) -> Self {
        Self {
            mode,
            games: zero(),
            launch_configs: zero(),
            matchers: zero(),
            sessions: zero(),
            themes: zero(),
            palettes: zero(),
            backup_configs: zero(),
            backup_configs_dropped: Vec::new(),
            backup_configs_dropped_total: 0,
            kept_for_backups: Vec::new(),
            unconfirmed_launch_configs: 0,
            settings_changed: Vec::new(),
            settings_skipped: Vec::new(),
            settings_skipped_total: 0,
            skipped: Vec::new(),
            skipped_total: 0,
            theme_repairs: Vec::new(),
            theme_repairs_total: 0,
            deleted: None,
            images: ImportedImages::empty(),
        }
    }
}

const fn zero() -> ImportCounts {
    ImportCounts {
        new: 0,
        changed: 0,
        unchanged: 0,
        skipped: 0,
    }
}

/// What `transfer_import_via_picker` returns when the user did not cancel the picker. In JSON:
/// `{ "outcome": "imported", "summary": { … } }` or `{ "outcome": "declined" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "outcome", content = "summary", rename_all = "snake_case")]
pub enum ImportOutcome {
    Imported(Box<ImportSummary>),
    /// The user declined the confirmation, or another import or an export was running. Nothing was
    /// written.
    Declined,
}

/// Asks the user to approve an import. The shell implements it with a native dialog opened
/// from Rust ([ADR 0014]); the webview never sees or answers it.
///
/// [ADR 0014]: ../../../docs/decisions/0014-file-paths-from-native-pickers.md
pub trait ImportConfirmer: Sync {
    /// Shows the request and waits for the answer without blocking the async runtime. A dialog
    /// that closes without an answer is [`Confirmation::Declined`].
    fn confirm(&self, request: &ImportConfirmRequest) -> impl Future<Output = Confirmation> + Send;
}

/// The right to run an import or an export ([`Transfer::begin`]). It ends when this is dropped.
#[derive(Debug)]
pub struct TransferTurn(#[allow(dead_code)] tokio::sync::OwnedMutexGuard<()>);

/// The transfer service. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Transfer {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    pool: SqlitePool,
    local_user_id: LocalUserId,
    events: EventBus,
    sessions: Sessions,
    themes: Themes,
    palettes: Palettes,
    assets: Assets,
    db_backups: DbBackups,
    /// GTT's data folder, for the save path check.
    data_folder: PathBuf,
    /// The turn of [`Transfer::begin`].
    busy: Arc<tokio::sync::Mutex<()>>,
}

/// What the commit changed, for the events and the work after it.
struct Effects {
    summary: ImportSummary,
    touched: BTreeSet<GameId>,
    deleted_games: Vec<GameId>,
    new_games: Vec<GameId>,
    /// Games whose backup config the import wrote.
    backup_configs: BTreeSet<GameId>,
}

/// Runs `body` in a transaction started with `begin`, and finishes the rollback before an error
/// returns (see `games::in_transaction` for why).
async fn in_transaction<T>(
    pool: &SqlitePool,
    begin: &'static str,
    body: impl AsyncFnOnce(&mut SqliteConnection) -> CoreResult<T>,
) -> CoreResult<T> {
    let mut tx = pool.begin_with(begin).await?;
    match body(&mut tx).await {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            if let Err(rollback_error) = tx.rollback().await {
                tracing::warn!(error = %rollback_error, "rollback failed");
            }
            Err(error)
        }
    }
}

/// Runs blocking work on the blocking thread pool.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CoreResult<T> + Send + 'static,
) -> CoreResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| CoreError::Internal {
            detail: e.to_string(),
        })?
}

fn same_theme(a: Option<&ActiveTheme>, b: Option<&ActiveTheme>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.mode == b.mode && a.resolved_id == b.resolved_id && a.document == b.document
        }
        _ => a.is_none() && b.is_none(),
    }
}

impl Transfer {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        pool: SqlitePool,
        local_user_id: LocalUserId,
        events: EventBus,
        sessions: Sessions,
        themes: Themes,
        palettes: Palettes,
        assets: Assets,
        db_backups: DbBackups,
        data_folder: PathBuf,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                pool,
                local_user_id,
                events,
                sessions,
                themes,
                palettes,
                assets,
                db_backups,
                data_folder,
                busy: Arc::default(),
            }),
        }
    }

    /// The turn of an import or an export, or `None` while another one runs. Take it before the
    /// picker opens: then the user picks no file for nothing.
    #[must_use]
    pub fn begin(&self) -> Option<TransferTurn> {
        match Arc::clone(&self.inner.busy).try_lock_owned() {
            Ok(guard) => Some(TransferTurn(guard)),
            Err(_) => {
                tracing::debug!("an import or an export is already running");
                None
            }
        }
    }

    /// [`begin`](Self::begin) after the import or export that runs, for an update: its installer
    /// must not end the app between the data and the images.
    pub async fn wait_for_idle(&self) -> TransferTurn {
        TransferTurn(Arc::clone(&self.inner.busy).lock_owned().await)
    }

    /// Imports an export file that the user picked in a native picker
    /// (`transfer_import_via_picker`). See the module docs for the steps.
    ///
    /// # Errors
    ///
    /// - `transfer.invalid_file`, `transfer.too_large`, `transfer.unsupported_version` for a
    ///   file that cannot be imported
    /// - `transfer.session_running` for a replace while a game runs
    /// - `transfer.backup_failed` if the pre-import backup failed
    /// - `internal.*`
    ///
    /// In each case nothing was written. An image that cannot be written is no error: the summary
    /// lists it.
    pub async fn import_file<C: ImportConfirmer>(
        &self,
        turn: TransferTurn,
        path: &Path,
        mode: ImportMode,
        confirmer: &C,
    ) -> CoreResult<ImportOutcome> {
        tracing::debug!(path = %path.display(), ?mode, "importing an export file");
        let path = path.to_owned();
        let source = blocking(move || check::read_file(&path)).await?;
        let known = review::known_folders_from_os().await?;
        self.import_source(source, mode, confirmer, known, turn)
            .await
    }

    /// [`import_file`](Self::import_file) with the file's bytes, for tests. The save path check
    /// uses the known folders of [`review::test_known_folders`] with the Unix rules, on every
    /// platform.
    #[cfg(test)]
    pub(crate) async fn import_bytes<C: ImportConfirmer>(
        &self,
        bytes: Vec<u8>,
        mode: ImportMode,
        confirmer: &C,
    ) -> CoreResult<ImportOutcome> {
        use std::io::Write;

        let Some(turn) = self.begin() else {
            return Ok(ImportOutcome::Declined);
        };
        let mut file = tempfile::tempfile()?;
        file.write_all(&bytes)?;
        let source = check::read_source(file)?;
        let known = review::test_known_folders(crate::games::validate::Platform::Unix);
        self.import_source(source, mode, confirmer, known, turn)
            .await
    }

    async fn import_source<C: ImportConfirmer>(
        &self,
        source: Source,
        mode: ImportMode,
        confirmer: &C,
        known: KnownFolders,
        turn: TransferTurn,
    ) -> CoreResult<ImportOutcome> {
        let context = {
            let mut conn = self.inner.pool.acquire().await?;
            review::save_path_context(&mut conn, &self.inner.data_folder, known).await?
        };
        let (checked, archive) = blocking(move || {
            let images = source.archive.iter().flat_map(Archive::images);
            let checked = check::check(&source.json, &context, images)?;
            Ok((checked, source.archive))
        })
        .await?;
        let user = self.inner.local_user_id;
        let sessions = &self.inner.sessions;

        let (preview, reviewed) = in_transaction(&self.inner.pool, "BEGIN", async |conn| {
            let (now, unwritten) = sessions.now_and_unwritten();
            let plan = plan::plan(conn, user, &checked, mode, now, &unwritten, None).await?;
            Ok((plan.summary, plan.review))
        })
        .await?;
        if confirmer
            .confirm(&confirm_request(&preview, &reviewed))
            .await
            != Confirmation::Approved
        {
            tracing::info!("the import was declined");
            return Ok(ImportOutcome::Declined);
        }

        // Its own task: a command is dropped when its page goes away, and that must not stop an
        // import between the commit and the events or the images. The turn goes along.
        let transfer = self.clone();
        let summary = tokio::spawn(async move {
            let _turn = turn;
            transfer.write(checked, mode, &reviewed, archive).await
        })
        .await
        .map_err(|e| CoreError::Internal {
            detail: e.to_string(),
        })??;
        Ok(ImportOutcome::Imported(Box::new(summary)))
    }

    /// Everything after the review: the backup, the transaction, the events and the images.
    async fn write(
        &self,
        checked: Checked,
        mode: ImportMode,
        reviewed: &Review,
        archive: Option<Archive>,
    ) -> CoreResult<ImportSummary> {
        let user = self.inner.local_user_id;
        let sessions = &self.inner.sessions;
        let active_before = self.inner.themes.active().await.ok();
        self.inner.db_backups.pre_import().await?;

        let (mut effects, with_images) =
            in_transaction(&self.inner.pool, "BEGIN IMMEDIATE", async |conn| {
                // Read under the write lock: no row can change between the plan and the writes.
                let (now, unwritten) = sessions.now_and_unwritten();
                let plan =
                    plan::plan(conn, user, &checked, mode, now, &unwritten, Some(reviewed)).await?;
                apply::apply(conn, user, &plan, crate::db::now()).await?;
                let effects = Effects {
                    touched: plan.touched.clone(),
                    backup_configs: plan
                        .backup_configs
                        .iter()
                        .map(|c| c.config.game_id)
                        .chain(plan.kept_games.iter().map(|k| k.game_id))
                        .collect(),
                    deleted_games: plan.deleted_games.clone(),
                    new_games: plan
                        .game_inserts
                        .iter()
                        .filter(|g| !g.is_deleted)
                        .map(|g| g.id)
                        .collect(),
                    summary: plan.summary,
                };
                Ok((effects, plan.games_with_images))
            })
            .await?;
        tracing::info!(
            ?mode,
            games = effects.summary.games.new + effects.summary.games.changed,
            sessions = effects.summary.sessions.new,
            skipped = effects.summary.skipped_total,
            "import written"
        );
        self.after_commit(&effects, active_before.as_ref()).await;
        if let Some(archive) = archive {
            images::import(
                &self.inner.assets,
                archive,
                &with_images,
                mode,
                &mut effects.summary.images,
            )
            .await;
        }
        self.fill_images(effects.new_games);
        Ok(effects.summary)
    }

    /// The work right after the commit: image folders and events.
    async fn after_commit(&self, effects: &Effects, active_before: Option<&ActiveTheme>) {
        if !effects.deleted_games.is_empty()
            && let Some(store) = self.inner.assets.store().cloned()
        {
            let games = effects.deleted_games.clone();
            let removed = blocking(move || {
                for game in games {
                    if let Err(error) = store.remove_game(game) {
                        tracing::warn!(kind = ?error.kind(), "cannot remove a deleted game's images");
                    }
                }
                Ok(())
            })
            .await;
            if let Err(error) = removed {
                tracing::warn!(code = %error.code(), "cannot remove the images of deleted games");
            }
        }

        let game_ids: Vec<GameId> = effects
            .touched
            .iter()
            .chain(&effects.deleted_games)
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.inner.events.outbox_written();
        if !game_ids.is_empty() {
            self.inner.events.emit(GamesChanged { game_ids });
        }
        for game_id in &effects.backup_configs {
            self.inner.events.emit(BackupsChanged { game_id: *game_id });
        }
        if !effects.summary.settings_changed.is_empty() {
            self.inner.events.emit(SettingsChanged {
                keys: effects.summary.settings_changed.clone(),
            });
        }
        match self.inner.themes.active().await {
            Ok(active) if !same_theme(active_before, Some(&active)) => {
                self.inner.events.emit(ThemeChanged {
                    mode: active.mode,
                    resolved_id: active.resolved_id,
                    color_scheme: active.color_scheme,
                });
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(code = %error.code(), "cannot read the active theme"),
        }
        let summary = &effects.summary;
        if summary.palettes.new + summary.palettes.changed > 0
            || summary.deleted.is_some_and(|deleted| deleted.palettes > 0)
        {
            self.inner.palettes.emit_changed().await;
        }
    }

    /// The automatic choice for the images that new games did not get from the file, in the
    /// background, one game at a time as after **Add game** (ADR 0020).
    fn fill_images(&self, games: Vec<GameId>) {
        if games.is_empty() {
            return;
        }
        let assets = self.inner.assets.clone();
        tokio::spawn(async move {
            for game_id in games {
                match assets.fill_new_game(game_id).await {
                    Ok(outcome) => tracing::debug!(%game_id, ?outcome, "imported game populated"),
                    Err(error) => {
                        tracing::info!(code = %error.code(), "no images for an imported game");
                    }
                }
            }
        });
    }
}
