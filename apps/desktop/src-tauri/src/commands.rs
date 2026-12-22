//! The IPC commands (docs/architecture/desktop.md § IPC surface).
//!
//! Each command is a thin call into the core. Its error is the core's [`ErrorPayload`]
//! (`{ code, message, details? }`), and no other error type crosses IPC. Internal errors reach the
//! UI as a generic message; their detail goes to the log only.
//!
//! The core checks every input itself (desktop.md § Webview hardening): paths, names, matchers and
//! setting values from the UI are never trusted here or there. No command returns a secret: the
//! SGDB API key goes from the page to the core once, in [`secrets_sgdb_key_set`], and never comes
//! back; [`secrets_sgdb_key_status`] says only whether a key is stored and where.
//!
//! No command takes the path of a file to read from the page ([ADR 0014]). A command that needs a
//! file the user chooses opens the native picker itself, from Rust, with options the page cannot
//! set: [`games_add_via_picker`], [`launcher_locate_via_picker`], [`themes_import_via_picker`],
//! [`themes_export_via_picker`], [`stats_chart_save_via_picker`],
//! [`assets_set_custom_via_picker`], [`transfer_export_via_picker`],
//! [`transfer_import_via_picker`], [`legacy_import_via_picker`] (a folder),
//! [`backups_config_set_save_path_via_picker`] (a folder) and
//! [`backups_root_change_via_picker`] (a folder).
//!
//! [`launcher_launch`] starts programs. It takes only ids; the core reads the launch config, checks
//! it again, and asks for any confirmation in a native dialog opened from Rust ([ADR 0018]).
//!
//! [`links_open`] opens a web page in the system browser. It takes an ID from a fixed list, never
//! an address ([ADR 0033]).
//!
//! [`updates_check`] checks for a new version, and installs it only after the user approves in a
//! native dialog ([ADR 0034]).
//!
//! The cloud commands ([ADR 0044]) take no token and return none: [`cloud_status`] says where the
//! refresh token is stored, never what it is. [`cloud_connect_begin`] takes only the text the user
//! typed; Rust normalizes it, asks in a native dialog that names the server, and builds and opens
//! the authorize address itself. [`cloud_account_change_url`] is a new pairing of the same kind:
//! it sends no token to the new address. The sync and identify commands ([`cloud_sync_now`],
//! [`cloud_game_candidates`], [`cloud_user_games`], [`cloud_game_map`]) talk only to the stored
//! server address. [`cloud_forget`] and [`cloud_connect_replace`] drop waiting changes only after
//! a native confirmation; [`cloud_game_map`] replaces a game's mapping only after one.
//!
//! [ADR 0014]: ../../../../docs/decisions/0014-file-paths-from-native-pickers.md
//! [ADR 0018]: ../../../../docs/decisions/0018-launch-confirmations.md
//! [ADR 0033]: ../../../../docs/decisions/0033-external-links-through-fixed-link-ids.md
//! [ADR 0034]: ../../../../docs/decisions/0034-installers-updater-and-release-workflow.md
//! [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
//!
//! A new command needs three changes: the function here, its entry in [`collect`], and its name in
//! `command_names.rs`, which build.rs turns into a permission that capabilities/main.json grants.

use std::collections::BTreeMap;

use desktop_core::Core;
use desktop_core::assets::{
    ImageKind, RefreshMode, RefreshOutcome, SgdbAvailable, SgdbCandidate, SgdbChoice, SgdbPreview,
};
use desktop_core::backups::{
    BackupConfig, BackupConfigPatch, BackupsRootInfo, ConfigUpdateOutcome, RestoreOutcome,
    RestorePreview, RootChangeOutcome, Snapshot, SnapshotCreated, SnapshotDeleteOutcome,
    SnapshotFile,
};
use desktop_core::cloud::{
    BackfillChoice, CloudRejection, CloudRestored, CloudSnapshotPage, CloudStatus, ConnectOutcome,
    ExistingSnapshots, ExistingSnapshotsChoice, ForgetOutcome, GameCandidates, GameCloudMapping,
    MapChoice, MapOutcome, PictureChoice, PictureCrop, PictureHistoryItem, PicturesStatus,
    PrivacyState, UnidentifiedGame, UserGame,
};
use desktop_core::error::{CoreError, CoreResult, ErrorPayload};
use desktop_core::games::{
    DeletedGame, GameDetail, GamePatch, GameSummary, LaunchConfig, LaunchConfigPatch, Matcher,
    MatcherPatch, NewLaunchConfig, NewMatcher, PurgeOutcome, Relocated,
};
use desktop_core::ids::{
    ChartPaletteId, GameId, LaunchConfigId, MatcherId, SessionId, SnapshotId, ThemeProfileId,
};
use desktop_core::launcher::LaunchOutcome;
use desktop_core::legacy::{LegacyDetection, LegacyImportOutcome};
use desktop_core::model::Timestamp;
use desktop_core::palettes::{ActivePalette, ChartPalette, PalettePatch};
use desktop_core::secrets::{SecretInput, SecretStatus};
use desktop_core::sessions::Session;
use desktop_core::settings::WeekStart;
use desktop_core::stats::{PlaytimeQuery, PlaytimeStats, StatsTotals, StatsUnit};
use desktop_core::themes::{ActiveTheme, ImportedTheme, ThemePatch, ThemeProfile, ThemeSummary};
use desktop_core::transfer::ExportKind;
use tauri::ipc::Request;
use tauri::{AppHandle, State, WebviewWindow, Wry};
use tauri_specta::{Commands, collect_commands};

use crate::chart_files::ChartSaveOutcome;
use crate::links::LinkId;
use crate::updater::UpdateCheckOutcome;

/// What every command returns.
type IpcResult<T> = Result<T, ErrorPayload>;

fn ipc<T>(result: CoreResult<T>) -> IpcResult<T> {
    result.map_err(ErrorPayload::from)
}

/// Every command, for tauri-specta: the invoke handler and the TypeScript bindings. Keep the order
/// of `command_names::COMMANDS`.
pub(crate) fn collect() -> Commands<Wry> {
    collect_commands![
        games_list,
        games_get,
        games_add_via_picker,
        games_update,
        games_delete,
        games_list_deleted,
        games_restore,
        games_purge_via_dialog,
        launch_configs_list,
        launch_configs_create,
        launch_configs_update,
        launch_configs_delete,
        launch_configs_set_default,
        processes_list,
        processes_create,
        processes_update,
        processes_delete,
        sessions_active,
        settings_get_all,
        settings_set,
        secrets_sgdb_key_status,
        secrets_sgdb_key_set,
        secrets_sgdb_key_clear,
        launcher_launch,
        themes_list,
        themes_get,
        themes_active,
        themes_set_active,
        themes_create,
        themes_update,
        themes_duplicate,
        themes_delete,
        launcher_locate_via_picker,
        themes_import_via_picker,
        themes_export_via_picker,
        assets_refresh,
        assets_set_custom_via_picker,
        assets_clear,
        assets_sgdb_search,
        assets_set_sgdb_id,
        assets_sgdb_available,
        assets_sgdb_preview,
        assets_sgdb_choices,
        assets_sgdb_choice_preview,
        assets_sgdb_previews_cancel,
        assets_sgdb_choose,
        assets_use_best,
        stats_playtime,
        stats_totals,
        stats_chart_save_via_picker,
        palettes_list,
        palettes_active,
        palettes_set_active,
        palettes_duplicate,
        palettes_update,
        palettes_delete,
        sessions_list,
        sessions_add_manual,
        sessions_delete,
        transfer_export_via_picker,
        transfer_import_via_picker,
        legacy_detect,
        legacy_import_detected,
        legacy_import_via_picker,
        legacy_offer_dismiss,
        backups_config_get,
        backups_config_set_save_path_via_picker,
        backups_config_update,
        backups_config_clear,
        backups_root_get,
        backups_root_change_via_picker,
        backups_snapshots_list,
        backups_snapshot_files,
        backups_snapshot_create,
        backups_snapshot_delete,
        backups_restore_preview,
        backups_restore,
        backups_config_set_cloud_sync,
        links_open,
        updates_check,
        cloud_status,
        cloud_check_connection,
        cloud_default_device_name,
        cloud_connect_begin,
        cloud_connect_replace,
        cloud_connect_cancel,
        cloud_disconnect,
        cloud_forget,
        cloud_account_change_url,
        cloud_sync_now,
        cloud_backfill,
        cloud_set_session_sync,
        cloud_upload_history,
        cloud_games_unidentified,
        cloud_game_candidates,
        cloud_user_games,
        cloud_game_map,
        cloud_game_mapping,
        cloud_rejections,
        cloud_set_cloud_backups,
        cloud_existing_snapshots,
        cloud_answer_existing_snapshots,
        cloud_snapshots,
        cloud_restore,
        cloud_restorable_user_games,
        cloud_privacy,
        cloud_set_private_session,
        pictures_status,
        pictures_choose_via_picker,
        pictures_upload,
        pictures_remove,
        pictures_history,
        pictures_pick,
    ]
}

/// The games that are not deleted, by name.
#[tauri::command]
pub(crate) async fn games_list(core: State<'_, Core>) -> IpcResult<Vec<GameSummary>> {
    ipc(core.games().list().await)
}

/// One game with its launch configs and matchers.
#[tauri::command]
pub(crate) async fn games_get(core: State<'_, Core>, id: GameId) -> IpcResult<GameDetail> {
    ipc(core.games().get(id).await)
}

/// Opens the native file picker over the window, and adds the game that the picked executable or
/// shortcut (`.lnk`, `.url`, `.desktop`) starts. Returns `null` when the user cancels, or when a picker is already open. The page sets
/// no option of the picker; the core checks the picked path as it checks any other.
#[tauri::command]
pub(crate) async fn games_add_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<Option<GameDetail>> {
    let Some(path) = crate::picker::pick_game_file(&window).await else {
        return Ok(None);
    };
    let Some(path) = path.to_str() else {
        return Err(ErrorPayload::from(CoreError::invalid_field(
            "path",
            "The path of the file is not valid Unicode",
        )));
    };
    ipc(core.games().create_from_picked(path).await.map(Some))
}

/// Changes a game.
#[tauri::command]
pub(crate) async fn games_update(
    core: State<'_, Core>,
    id: GameId,
    patch: GamePatch,
) -> IpcResult<GameDetail> {
    ipc(core.games().update(id, patch).await)
}

/// Deletes a game. Its sessions stay; a running session ends.
#[tauri::command]
pub(crate) async fn games_delete(core: State<'_, Core>, id: GameId) -> IpcResult<()> {
    ipc(core.games().delete(id).await)
}

/// The soft-deleted games, with their session count, total time and snapshot count (ADR 0050).
#[tauri::command]
pub(crate) async fn games_list_deleted(core: State<'_, Core>) -> IpcResult<Vec<DeletedGame>> {
    ipc(core.games().list_deleted().await)
}

/// Undeletes a game and returns it (ADR 0050). `game.not_deleted` for a game that is not deleted,
/// `game.conflict` (naming the other game) when an active game has its SGDB ID or program.
#[tauri::command]
pub(crate) async fn games_restore(core: State<'_, Core>, id: GameId) -> IpcResult<GameDetail> {
    ipc(core.games().restore(id).await)
}

/// Purges a deleted game after a native confirmation that Rust shows, with the game, its session
/// count and its snapshot count (ADR 0050). Returns `declined` when the user does not confirm or
/// another native dialog is open: then nothing changed. The page cannot answer the dialog.
/// `game.not_deleted` for a game that is not deleted.
#[tauri::command]
pub(crate) async fn games_purge_via_dialog(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    id: GameId,
) -> IpcResult<PurgeOutcome> {
    // The confirmer takes the one native-dialog slot while the dialog is open.
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core.games().purge(id, &confirmer).await)
}

/// The launch configs of a game, the default first.
#[tauri::command]
pub(crate) async fn launch_configs_list(
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<Vec<LaunchConfig>> {
    ipc(core.games().launch_configs().list(game_id).await)
}

/// Adds a launch config to a game.
#[tauri::command]
pub(crate) async fn launch_configs_create(
    core: State<'_, Core>,
    game_id: GameId,
    config: NewLaunchConfig,
) -> IpcResult<LaunchConfig> {
    ipc(core.games().launch_configs().create(game_id, config).await)
}

/// Changes a launch config.
#[tauri::command]
pub(crate) async fn launch_configs_update(
    core: State<'_, Core>,
    id: LaunchConfigId,
    patch: LaunchConfigPatch,
) -> IpcResult<LaunchConfig> {
    ipc(core.games().launch_configs().update(id, patch).await)
}

/// Deletes a launch config.
#[tauri::command]
pub(crate) async fn launch_configs_delete(
    core: State<'_, Core>,
    id: LaunchConfigId,
) -> IpcResult<()> {
    ipc(core.games().launch_configs().delete(id).await)
}

/// Makes a launch config its game's default.
#[tauri::command]
pub(crate) async fn launch_configs_set_default(
    core: State<'_, Core>,
    id: LaunchConfigId,
) -> IpcResult<LaunchConfig> {
    ipc(core.games().launch_configs().set_default(id).await)
}

/// The process matchers of a game.
#[tauri::command]
pub(crate) async fn processes_list(
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<Vec<Matcher>> {
    ipc(core.games().matchers().list(game_id).await)
}

/// Adds a process matcher to a game.
#[tauri::command]
pub(crate) async fn processes_create(
    core: State<'_, Core>,
    game_id: GameId,
    matcher: NewMatcher,
) -> IpcResult<Matcher> {
    ipc(core.games().matchers().create(game_id, matcher).await)
}

/// Changes a process matcher.
#[tauri::command]
pub(crate) async fn processes_update(
    core: State<'_, Core>,
    id: MatcherId,
    patch: MatcherPatch,
) -> IpcResult<Matcher> {
    ipc(core.games().matchers().update(id, patch).await)
}

/// Deletes a process matcher.
#[tauri::command]
pub(crate) async fn processes_delete(core: State<'_, Core>, id: MatcherId) -> IpcResult<()> {
    ipc(core.games().matchers().delete(id).await)
}

/// The running sessions, oldest first. The UI calls it when the window opens, to restore its
/// clocks (desktop.md § Live clock).
#[tauri::command]
pub(crate) async fn sessions_active(core: State<'_, Core>) -> IpcResult<Vec<Session>> {
    ipc(core.sessions().active().await)
}

/// Every setting with its effective value, by key.
#[tauri::command]
pub(crate) async fn settings_get_all(
    core: State<'_, Core>,
) -> IpcResult<BTreeMap<String, serde_json::Value>> {
    ipc(core.settings().get_all().await)
}

/// Validates and stores a setting. The core refuses unknown keys and invalid values.
#[tauri::command]
pub(crate) async fn settings_set(
    core: State<'_, Core>,
    key: String,
    value: serde_json::Value,
) -> IpcResult<()> {
    ipc(core.settings().set(&key, value).await)
}

/// Every theme: the built-in ones first, then the others by name.
#[tauri::command]
pub(crate) async fn themes_list(core: State<'_, Core>) -> IpcResult<Vec<ThemeSummary>> {
    ipc(core.themes().list().await)
}

/// One theme with its validated document.
#[tauri::command]
pub(crate) async fn themes_get(
    core: State<'_, Core>,
    id: ThemeProfileId,
) -> IpcResult<ThemeProfile> {
    ipc(core.themes().get(id).await)
}

/// The theme the app shows now: the mode, the pinned theme if any, and the resolved theme with
/// its validated document and color scheme.
#[tauri::command]
pub(crate) async fn themes_active(core: State<'_, Core>) -> IpcResult<ActiveTheme> {
    ipc(core.themes().active().await)
}

/// Pins a theme, or with `null` returns to System mode.
#[tauri::command]
pub(crate) async fn themes_set_active(
    core: State<'_, Core>,
    id: Option<ThemeProfileId>,
) -> IpcResult<()> {
    ipc(core.themes().set_active(id).await)
}

/// Creates a theme. The core validates the document; nothing unvalidated is stored.
#[tauri::command]
pub(crate) async fn themes_create(
    core: State<'_, Core>,
    name: String,
    document: serde_json::Value,
) -> IpcResult<ThemeProfile> {
    ipc(core.themes().create(&name, &document).await)
}

/// Changes a custom theme's name or document. Built-in themes are read-only.
#[tauri::command]
pub(crate) async fn themes_update(
    core: State<'_, Core>,
    id: ThemeProfileId,
    patch: ThemePatch,
) -> IpcResult<ThemeProfile> {
    ipc(core.themes().update(id, patch).await)
}

/// Copies a theme as a new custom theme, named `name` or "<name> (copy)".
#[tauri::command]
pub(crate) async fn themes_duplicate(
    core: State<'_, Core>,
    id: ThemeProfileId,
    name: Option<String>,
) -> IpcResult<ThemeProfile> {
    ipc(core.themes().duplicate(id, name.as_deref()).await)
}

/// Deletes a custom theme. Deleting the pinned theme returns to System mode.
#[tauri::command]
pub(crate) async fn themes_delete(core: State<'_, Core>, id: ThemeProfileId) -> IpcResult<()> {
    ipc(core.themes().delete(id).await)
}

/// Opens the native file picker over the window, and imports the theme file that the user picks
/// as a new custom theme. Returns `null` when the user cancels, or when a picker is already open.
/// The page sets no option of the picker and sends no path; the core reads the file with its size
/// and type limits and validates the document, and the result lists what it had to repair.
#[tauri::command]
pub(crate) async fn themes_import_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<Option<ImportedTheme>> {
    let Some(path) = crate::theme_files::pick_theme_to_import(&window).await else {
        return Ok(None);
    };
    ipc(core.themes().import_file(&path).await.map(Some))
}

/// Opens the native save dialog over the window, and writes the theme as a `.gtt-theme.json` file
/// to the place the user picks (a temporary file, then a rename, so a failure leaves no partial
/// file). The offered file name comes from the theme's name. Returns `false` when the user
/// cancels, or when a picker is already open; `true` when the file is written. The page sends only
/// the theme's id and never learns the path.
#[tauri::command]
pub(crate) async fn themes_export_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    id: ThemeProfileId,
) -> IpcResult<bool> {
    // Fails with `theme.not_found` before the user is asked where to save.
    let name = ipc(core.themes().get(id).await)?.name;
    let Some(path) = crate::theme_files::pick_theme_to_export(&window, &name).await else {
        return Ok(false);
    };
    // The text is made after the pick, so it holds the theme as it is when the file is written.
    let text = ipc(core.themes().export_document(id).await)?;
    tracing::debug!(path = %path.display(), "exporting a theme");
    let written = tokio::task::spawn_blocking(move || {
        crate::theme_files::write_atomic(&path, text.as_bytes())
    })
    .await
    .map_err(|e| {
        ErrorPayload::from(CoreError::Internal {
            detail: e.to_string(),
        })
    })?;
    ipc(written.map(|()| true).map_err(CoreError::from))
}

/// The chart palettes with their colors: the built-in ones first, then the user's own by name
/// (ADR 0099).
#[tauri::command]
pub(crate) async fn palettes_list(core: State<'_, Core>) -> IpcResult<Vec<ChartPalette>> {
    ipc(core.palettes().list().await)
}

/// The palette the charts use now, and the one the user picked, if any.
#[tauri::command]
pub(crate) async fn palettes_active(core: State<'_, Core>) -> IpcResult<ActivePalette> {
    ipc(core.palettes().active().await)
}

/// Picks the palette of the charts, or with `null` the default one.
#[tauri::command]
pub(crate) async fn palettes_set_active(
    core: State<'_, Core>,
    id: Option<ChartPaletteId>,
) -> IpcResult<()> {
    ipc(core.palettes().set_active(id).await)
}

/// Copies a palette as a new palette of the user, named `name` or "<name> (copy)".
#[tauri::command]
pub(crate) async fn palettes_duplicate(
    core: State<'_, Core>,
    id: ChartPaletteId,
    name: Option<String>,
) -> IpcResult<ChartPalette> {
    ipc(core.palettes().duplicate(id, name.as_deref()).await)
}

/// Changes the name or the 10 colors (`#RRGGBB`) of a palette. Built-in palettes are read-only.
#[tauri::command]
pub(crate) async fn palettes_update(
    core: State<'_, Core>,
    id: ChartPaletteId,
    patch: PalettePatch,
) -> IpcResult<ChartPalette> {
    ipc(core.palettes().update(id, patch).await)
}

/// Deletes a palette of the user. Deleting the palette in use goes back to the default one.
#[tauri::command]
pub(crate) async fn palettes_delete(core: State<'_, Core>, id: ChartPaletteId) -> IpcResult<()> {
    ipc(core.palettes().delete(id).await)
}

/// Starts a game: the launch config `launch_config_id`, or the game's default when it is `null`.
/// Returns `declined` when the user declined the native confirmation (or another native dialog
/// was open): that is no error. The page cannot answer or skip the confirmation.
#[tauri::command]
pub(crate) async fn launcher_launch(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    game_id: GameId,
    launch_config_id: Option<LaunchConfigId>,
) -> IpcResult<LaunchOutcome> {
    let confirmer = crate::confirm::NativeConfirmer::new(window);
    ipc(core
        .launcher()
        .launch(game_id, launch_config_id, &confirmer)
        .await)
}

/// **Locate…** for a launch config whose program is missing: opens the native file picker over the
/// window, in the nearest folder of the stored target that still exists, and points the config at
/// the file the user picks. Returns `null` when the user cancels, or when a picker is already open.
/// Otherwise returns the changed config and the matcher changes to offer; the core applies none of
/// them. The page names only the launch config: the start folder and the file come from Rust, and
/// the picked file gets the checks of Add game (ADR 0014).
#[tauri::command]
pub(crate) async fn launcher_locate_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    launch_config_id: LaunchConfigId,
) -> IpcResult<Option<Relocated>> {
    let configs = core.games().launch_configs();
    // Before the picker opens: a config that is gone or is no program has nothing to locate.
    let start = ipc(configs.nearest_existing_folder(launch_config_id).await)?;
    let Some(path) = crate::picker::pick_program_to_locate(&window, start).await else {
        return Ok(None);
    };
    let Some(path) = path.to_str() else {
        return Err(ErrorPayload::from(CoreError::invalid_field(
            "path",
            "The path of the file is not valid Unicode",
        )));
    };
    ipc(configs.relocate(launch_config_id, path).await.map(Some))
}

/// Whether an SGDB API key is stored, and where (`keyring` or `file`). Never the key.
#[tauri::command]
pub(crate) async fn secrets_sgdb_key_status(core: State<'_, Core>) -> IpcResult<SecretStatus> {
    ipc(core.secrets().sgdb_key_status().await)
}

/// Validates and stores the user's SGDB API key. The key is sent once and never returned.
// `SecretInput` prints as `<redacted>` and is zeroed when dropped; neither this function nor the
// core logs it. Tauri's own `tracing` feature, which records request bodies, stays off: see the
// test below.
#[tauri::command]
pub(crate) async fn secrets_sgdb_key_set(
    core: State<'_, Core>,
    key: SecretInput,
) -> IpcResult<SecretStatus> {
    ipc(core.secrets().set_sgdb_api_key(key).await)
}

/// Deletes the SGDB API key from the credential store and the fallback file.
#[tauri::command]
pub(crate) async fn secrets_sgdb_key_clear(core: State<'_, Core>) -> IpcResult<()> {
    ipc(core.secrets().clear_sgdb_api_key().await)
}

/// Fetches or makes a game's images: `sgdb_full` (icon and hero from SteamGridDB), `icon_from_exe`
/// or `hero_from_icon`. Runs until the images are written; other commands are not blocked. The
/// answer says for each kind what became of it, `null` for a kind that the mode is not about.
/// `sgdb_full` keeps an image that the user picked; the images of the other two count as picked
/// (ADR 0100).
#[tauri::command]
pub(crate) async fn assets_refresh(
    core: State<'_, Core>,
    game_id: GameId,
    mode: RefreshMode,
) -> IpcResult<RefreshOutcome> {
    ipc(core.assets().refresh(game_id, mode).await)
}

/// Opens the native picker for an image file (PNG, JPEG, WebP or ICO) over the window, and makes
/// it the game's icon or hero. Returns `null` when the user cancels, or when a picker is already
/// open. The page sets no option of the picker and sends no path (ADR 0014).
#[tauri::command]
pub(crate) async fn assets_set_custom_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    game_id: GameId,
    kind: ImageKind,
) -> IpcResult<Option<GameDetail>> {
    // No picker for a game that does not exist.
    ipc(core.games().get(game_id).await)?;
    let Some(path) = crate::picker::pick_image_file(&window, kind).await else {
        return Ok(None);
    };
    let Some(path) = path.to_str() else {
        return Err(ErrorPayload::from(CoreError::invalid_field(
            "path",
            "The path of the file is not valid Unicode",
        )));
    };
    ipc(core
        .assets()
        .set_custom_from_file(game_id, kind, path)
        .await)?;
    ipc(core.games().get(game_id).await.map(Some))
}

/// Removes a game's icon or hero, and the pick with it. The UI shows the default image instead.
#[tauri::command]
pub(crate) async fn assets_clear(
    core: State<'_, Core>,
    game_id: GameId,
    kind: ImageKind,
) -> IpcResult<GameDetail> {
    ipc(core.assets().clear(game_id, kind).await)?;
    ipc(core.games().get(game_id).await)
}

/// Searches SteamGridDB by name, for the user to pick the game's identity. Needs the API key;
/// returns IDs, names, years and the verified flag, never the key or a URL.
#[tauri::command]
pub(crate) async fn assets_sgdb_search(
    core: State<'_, Core>,
    query: String,
) -> IpcResult<Vec<SgdbCandidate>> {
    ipc(core.assets().sgdb_search(&query).await)
}

/// Which SteamGridDB sources there are: a stored API key, and the cloud account's SGDB proxy. The
/// game page shows its SteamGridDB refresh and match section when either is there. Never the key.
#[tauri::command]
pub(crate) async fn assets_sgdb_available(core: State<'_, Core>) -> IpcResult<SgdbAvailable> {
    ipc(Ok(core.assets().sgdb_available().await))
}

/// The best icon or hero of any SteamGridDB game as a small picture (ADR 0100): a `data:` URL of a
/// PNG that the core made, at most 96 pixels a side for an icon and 480 for a hero. The core loads
/// at most 4 at once, the ones that were asked for last first, in a pace that the source allows,
/// so an answer can take long. `request` is a number that the page chose for one search or one
/// dialog, for `assets_sgdb_previews_cancel`. It must not be used again after a cancel.
#[tauri::command]
pub(crate) async fn assets_sgdb_preview(
    core: State<'_, Core>,
    request: u64,
    sgdb_id: u64,
    kind: ImageKind,
) -> IpcResult<SgdbPreview> {
    ipc(core.assets().sgdb_preview(request, sgdb_id, kind).await)
}

/// The icons or heroes of a SteamGridDB game to choose from: their IDs and sizes, best first, at
/// most 30.
#[tauri::command]
pub(crate) async fn assets_sgdb_choices(
    core: State<'_, Core>,
    sgdb_id: u64,
    kind: ImageKind,
) -> IpcResult<Vec<SgdbChoice>> {
    ipc(core.assets().sgdb_choices(sgdb_id, kind).await)
}

/// One of the images of `assets_sgdb_choices` as a small picture, as `assets_sgdb_preview` gives
/// the best one.
#[tauri::command]
pub(crate) async fn assets_sgdb_choice_preview(
    core: State<'_, Core>,
    request: u64,
    sgdb_id: u64,
    asset_id: u64,
    kind: ImageKind,
) -> IpcResult<SgdbPreview> {
    ipc(core
        .assets()
        .sgdb_choice_preview(request, sgdb_id, asset_id, kind)
        .await)
}

/// Cancels the previews of a request: the ones that wait and the ones that load answer
/// `cancelled`.
#[tauri::command]
pub(crate) async fn assets_sgdb_previews_cancel(
    core: State<'_, Core>,
    request: u64,
) -> IpcResult<()> {
    core.assets().sgdb_previews_cancel(request);
    Ok(())
}

/// Makes one of the images of `assets_sgdb_choices` the game's icon or hero, and marks it as
/// picked. The page names the asset by its ID only, and the core takes it only from its own list
/// for the game's SteamGridDB match.
#[tauri::command]
pub(crate) async fn assets_sgdb_choose(
    core: State<'_, Core>,
    game_id: GameId,
    kind: ImageKind,
    asset_id: u64,
) -> IpcResult<GameDetail> {
    ipc(core.assets().sgdb_choose(game_id, kind, asset_id).await)?;
    ipc(core.games().get(game_id).await)
}

/// **Use the best-rated image**: the best SteamGridDB image of the kind, and the pick is dropped,
/// so later refreshes change the image again. If it fails, the image and the pick stay.
#[tauri::command]
pub(crate) async fn assets_use_best(
    core: State<'_, Core>,
    game_id: GameId,
    kind: ImageKind,
) -> IpcResult<GameDetail> {
    ipc(core.assets().use_best(game_id, kind).await)?;
    ipc(core.games().get(game_id).await)
}

/// Sets the game's SteamGridDB ID from the user's explicit pick, or removes it with `null`. It is
/// the game's identity for shared stats later (ADR 0005); the UI warns before it calls this.
#[tauri::command]
pub(crate) async fn assets_set_sgdb_id(
    core: State<'_, Core>,
    game_id: GameId,
    sgdb_id: Option<u64>,
) -> IpcResult<GameDetail> {
    ipc(core.assets().set_sgdb_id(game_id, sgdb_id).await)?;
    ipc(core.games().get(game_id).await)
}

/// The playtime from `from` to `to` (`YYYY-MM-DD`, both included, at most 7320 days) in the IANA
/// zone `time_zone`, in buckets of a day, a week (from `week_start`) or a month, at most 400 of
/// them (ADR 0098). Every bucket holds the times of the 10 most played games of the range, in the
/// order of `games`, and one sum for all others. With `game_id`, the answer has that game only. A
/// running session counts up to the returned `as_of`.
#[tauri::command]
pub(crate) async fn stats_playtime(
    core: State<'_, Core>,
    from: String,
    to: String,
    time_zone: String,
    unit: StatsUnit,
    week_start: WeekStart,
    game_id: Option<GameId>,
) -> IpcResult<PlaytimeStats> {
    ipc(core
        .stats()
        .playtime(PlaytimeQuery {
            from: &from,
            to: &to,
            time_zone: &time_zone,
            unit,
            week_start,
            game_id,
        })
        .await)
}

/// The all-time totals of every game that is not deleted, and their sum. Ended sessions and
/// imported playtime only; the UI adds the running time from its clock.
#[tauri::command]
pub(crate) async fn stats_totals(core: State<'_, Core>) -> IpcResult<StatsTotals> {
    ipc(core.stats().totals().await)
}

/// Saves the picture of a chart (ADR 0099). The request body is the PNG itself, as raw bytes (at
/// most 16 MiB and 8192 pixels a side), and the headers `gtt-chart-from` and `gtt-chart-to` hold
/// the dates of the range (`YYYY-MM-DD`). Rust checks the picture and encodes it again, then opens
/// the native save dialog with a name made from the dates. Returns `cancelled` when the user
/// cancels, or when a native dialog is already open. The page never learns the path.
#[tauri::command]
pub(crate) async fn stats_chart_save_via_picker(
    window: WebviewWindow<Wry>,
    request: Request<'_>,
) -> IpcResult<ChartSaveOutcome> {
    ipc(crate::chart_files::save(&window, &request).await)
}

/// The sessions of a game, at most 200: the running one first, then newest first. `before` (a
/// `started_at`) pages back. Works for a deleted game too (ADR 0025).
#[tauri::command]
pub(crate) async fn sessions_list(
    core: State<'_, Core>,
    game_id: GameId,
    before: Option<Timestamp>,
) -> IpcResult<Vec<Session>> {
    ipc(core.sessions().list(game_id, before).await)
}

/// Adds a manual session of `duration_s` seconds from `started_at` (epoch ms). The core checks the
/// bounds and refuses an overlap with any session of the game (`session.overlap`), then emits
/// `games-changed` (ADR 0025).
#[tauri::command]
pub(crate) async fn sessions_add_manual(
    core: State<'_, Core>,
    game_id: GameId,
    started_at: Timestamp,
    duration_s: i64,
) -> IpcResult<Session> {
    ipc(core
        .add_manual_session(game_id, started_at, duration_s)
        .await)
}

/// Deletes an ended session of any source; a running one is refused (`session.running`). Emits
/// `games-changed`. There is no undo: the page asks first (ADR 0025).
#[tauri::command]
pub(crate) async fn sessions_delete(core: State<'_, Core>, id: SessionId) -> IpcResult<()> {
    ipc(core.sessions().delete(id).await)
}

/// Opens the native save dialog over the window and writes all data to the place the user picks:
/// one JSON file, or with `include_images` a zip of that JSON and the game images (ADR 0024,
/// ADR 0101). The offered name is `gtt-export-<local date>-<time>` with the ending of the kind.
/// An existing file is never overwritten, whatever the user answered in the dialog: the export
/// gets a free name next to it. Returns the name of the written file (without its folder) and
/// what the file leaves out, or `null` when the user cancels, a picker is already open, or an
/// import runs.
#[tauri::command]
pub(crate) async fn transfer_export_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    include_images: bool,
) -> IpcResult<Option<desktop_core::transfer::ExportResult>> {
    let kind = if include_images {
        ExportKind::Zip
    } else {
        ExportKind::Json
    };
    // An export during the images of an import would miss some without saying so.
    let Some(_turn) = core.transfer().begin() else {
        return Ok(None);
    };
    let Some((_guard, path)) = crate::picker::pick_export_target(&window, kind).await else {
        return Ok(None);
    };
    tracing::debug!(path = %path.display(), "writing an export");
    // Built after the pick, so it holds the data as it is when the file is written.
    ipc(core
        .transfer()
        .export_to(&path, include_images)
        .await
        .map(Some))
}

/// Opens the native file picker over the window, checks the picked export (a JSON file or a zip),
/// shows a native confirmation with the counts (for `replace`: that all data is replaced and a
/// backup is made first), then makes a database backup and imports in one transaction, and after
/// it the images of a zip (ADR 0024, ADR 0101). Answers after the last image. Returns the
/// summary, `declined` when the user did not approve (or another import runs), or `null` when the
/// user cancels the picker or a picker is already open. The page sends only the mode: it never
/// supplies a path and cannot answer the dialog.
///
/// The native-dialog slot is free again with the answer to the confirmation: the images can take
/// minutes, and the user may delete a game or restore a save meanwhile. The core's turn keeps
/// other imports, exports and an update away until the import is done.
#[tauri::command]
pub(crate) async fn transfer_import_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    mode: desktop_core::transfer::ImportMode,
) -> IpcResult<Option<desktop_core::transfer::ImportOutcome>> {
    let Some(turn) = core.transfer().begin() else {
        return Ok(Some(desktop_core::transfer::ImportOutcome::Declined));
    };
    let Some((slot, path)) = crate::picker::pick_export_to_import(&window).await else {
        return Ok(None);
    };
    let confirmer = crate::confirm::NativeImportConfirmer::new(window, slot);
    ipc(core
        .transfer()
        .import_file(turn, &path, mode, &confirmer)
        .await
        .map(Some))
}

/// What is at v2's default location (Windows only; `null` on Linux or when there is no
/// `data.json`): the number of games, their playtime, and whether the library shows the offer.
/// Writes nothing (docs/legacy-import.md § Detection).
#[tauri::command]
pub(crate) async fn legacy_detect(core: State<'_, Core>) -> IpcResult<Option<LegacyDetection>> {
    ipc(core.legacy().detect().await)
}

/// Imports v2's data from the default location (Windows; the folder comes from the Known Folders
/// API, not from the page). Rust shows a native confirmation with the counts first; `declined`
/// when the user does not confirm, or while another native dialog (a picker, a confirmation) is
/// open or another import or an export runs. Then, on Windows, it offers to
/// delete v2's Startup shortcut in a second native dialog.
#[tauri::command]
pub(crate) async fn legacy_import_detected(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<LegacyImportOutcome> {
    // The one native-dialog slot, held to the end: no picker or other confirmation meanwhile.
    let Some(slot) = crate::picker::begin() else {
        return Ok(LegacyImportOutcome::Declined);
    };
    let Some(turn) = core.transfer().begin() else {
        return Ok(LegacyImportOutcome::Declined);
    };
    let plan = ipc(core.legacy().plan_detected().await)?;
    ipc(crate::legacy_import::run(&window, &core, plan, turn, &slot).await)
}

/// Opens a native folder picker over the window (on Windows in v2's default location) and imports
/// the `data.json` and `settings.json` of the folder the user picks, after the native
/// confirmation. Returns `null` when the user cancels the picker, `declined` when the user does
/// not confirm, another native dialog (a picker, a confirmation) is open, or another import or an
/// export runs. The page
/// sends no path (ADR 0014).
#[tauri::command]
pub(crate) async fn legacy_import_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<Option<LegacyImportOutcome>> {
    // The one native-dialog slot, held from the picker to the last dialog.
    let Some(slot) = crate::picker::begin() else {
        return Ok(Some(LegacyImportOutcome::Declined));
    };
    let Some(turn) = core.transfer().begin() else {
        return Ok(Some(LegacyImportOutcome::Declined));
    };
    let start = desktop_core::legacy::default_folder().filter(|folder| folder.is_dir());
    let Some(folder) =
        crate::picker::pick_folder(&window, crate::legacy_import::PICKER_TITLE, start, &slot).await
    else {
        return Ok(None);
    };
    tracing::debug!(folder = %folder.display(), "importing v2 data from a picked folder");
    let plan = ipc(core.legacy().plan_picked(&folder).await)?;
    ipc(crate::legacy_import::run(&window, &core, plan, turn, &slot)
        .await
        .map(Some))
}

/// **Not now** on the library's v2 banner: the offer does not come back. The import by hand in
/// the settings stays.
#[tauri::command]
pub(crate) async fn legacy_offer_dismiss(core: State<'_, Core>) -> IpcResult<()> {
    ipc(core.legacy().dismiss_offer().await)
}

/// The title of the save folder picker.
const SAVE_FOLDER_PICKER_TITLE: &str = "Choose the game's save folder";

/// A game's save backup config, or `null` when it has none (ADR 0028).
#[tauri::command]
pub(crate) async fn backups_config_get(
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<Option<BackupConfig>> {
    ipc(core.backups().config_get(game_id).await)
}

/// Opens a native folder picker over the window and makes the picked folder the game's save
/// folder, after the core's checks (ADR 0028 § The save path check). The first pick creates the
/// config with the defaults. Returns `null` when the user cancels or another native dialog is
/// open. The page sends no path (ADR 0014); the picker opens in the current save folder, which
/// Rust reads from the core.
#[tauri::command]
pub(crate) async fn backups_config_set_save_path_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<Option<BackupConfig>> {
    // An unknown or deleted game fails before any dialog opens.
    let current = ipc(core.backups().config_get(game_id).await)?;
    let Some(slot) = crate::picker::begin() else {
        return Ok(None);
    };
    let start = current
        .map(|config| std::path::PathBuf::from(config.save_path))
        .filter(|folder| folder.is_dir());
    let Some(folder) =
        crate::picker::pick_folder(&window, SAVE_FOLDER_PICKER_TITLE, start, &slot).await
    else {
        return Ok(None);
    };
    ipc(core
        .backups()
        .set_save_path_picked(game_id, &folder)
        .await
        .map(Some))
}

/// Changes the globs, the triggers or the retention of a game's save backups. The save folder is
/// not in the patch: it comes from the picker only. A change that makes a retention policy
/// stricter (it could delete more snapshots) is applied only after a native question that Rust
/// shows. When it deletes no snapshot now, the approve button is **Change**. When it does, the
/// answers are **Save and keep for now**, **Save and delete now** and **Cancel** ([ADR 0097] § 2).
/// Other changes need no dialog. The page cannot answer the dialog.
///
/// Returns `{ outcome: "updated", config, deleted, waiting, wait_reason }`, where `waiting`
/// snapshots stay for the next clean-up because of `wait_reason`; or `{ outcome: "declined" }`
/// when the user does not confirm, another native dialog is open, or the retention changed while
/// the question was open: then nothing changed.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[tauri::command]
pub(crate) async fn backups_config_update(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    game_id: GameId,
    patch: BackupConfigPatch,
) -> IpcResult<ConfigUpdateOutcome> {
    // The confirmer takes the one native-dialog slot only when it is asked.
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core
        .backups()
        .config_update(game_id, patch, &confirmer)
        .await)
}

/// Deletes a game's save backup config. Its snapshots stay.
#[tauri::command]
pub(crate) async fn backups_config_clear(core: State<'_, Core>, game_id: GameId) -> IpcResult<()> {
    ipc(core.backups().config_clear(game_id).await)
}

/// The backups root: its path, whether it is the default, and whether it is there now (ADR 0030).
#[tauri::command]
pub(crate) async fn backups_root_get(core: State<'_, Core>) -> IpcResult<BackupsRootInfo> {
    ipc(core.backups().root_get().await)
}

/// The title of the backups root picker.
const BACKUPS_ROOT_PICKER_TITLE: &str = "Choose a folder for the save backups";

/// Moves the save backups to another folder (ADR 0030): a native folder picker, the core's
/// checks, then a native confirmation with the size, then the copy under the root lock. Returns
/// `null` when the user cancels the picker or another native dialog is open, `declined` when the
/// user does not confirm, and `moved` with the new root and the number of old files left behind.
/// `backups.root_rejected` (with a reason) for a folder that fails a check, and
/// `backups.move_failed` when the copy fails; the old folder then stays in use. Progress goes out
/// as `backup-progress` (operation `move`). The page sends no path (ADR 0014).
#[tauri::command]
pub(crate) async fn backups_root_change_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<Option<RootChangeOutcome>> {
    let current = ipc(core.backups().root_get().await)?;
    // The slot stays claimed from the picker through the confirmation.
    let Some(slot) = crate::picker::begin() else {
        return Ok(None);
    };
    let start = Some(std::path::PathBuf::from(current.path)).filter(|folder| folder.is_dir());
    let Some(folder) =
        crate::picker::pick_folder(&window, BACKUPS_ROOT_PICKER_TITLE, start, &slot).await
    else {
        return Ok(None);
    };
    let confirmer = crate::confirm::NativeSlotBackupConfirmer::new(window, &slot);
    ipc(core
        .backups()
        .root_change(&folder, &confirmer)
        .await
        .map(Some))
}

/// A game's snapshots, newest first (ADR 0028 § IPC and events). A soft-deleted game's snapshots
/// are listed too.
#[tauri::command]
pub(crate) async fn backups_snapshots_list(
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<Vec<Snapshot>> {
    ipc(core.backups().snapshots_list(game_id).await)
}

/// At most 500 files of a snapshot in `relative_path` order, after `after` when it is given.
#[tauri::command]
pub(crate) async fn backups_snapshot_files(
    core: State<'_, Core>,
    snapshot_id: SnapshotId,
    after: Option<String>,
) -> IpcResult<Vec<SnapshotFile>> {
    ipc(core.backups().snapshot_files(snapshot_id, after).await)
}

/// Makes a manual snapshot of the game's save folder, with an optional note of up to 200
/// characters. Returns the snapshot and the first 100 files it skipped. Progress goes out as
/// `backup-progress`. `backups.busy` while a snapshot of the game waits or runs.
#[tauri::command]
pub(crate) async fn backups_snapshot_create(
    core: State<'_, Core>,
    game_id: GameId,
    note: Option<String>,
) -> IpcResult<SnapshotCreated> {
    ipc(core.backups().snapshot_create(game_id, note).await)
}

/// Deletes a snapshot after a native confirmation that Rust shows, with the game, the time, the
/// trigger and the file count (ADR 0028 § Deleting a snapshot). Returns `declined` when the user
/// does not confirm or another native dialog is open. The page cannot answer the dialog.
#[tauri::command]
pub(crate) async fn backups_snapshot_delete(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    id: SnapshotId,
) -> IpcResult<SnapshotDeleteOutcome> {
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core.backups().snapshot_delete(id, &confirmer).await)
}

/// What a restore of the snapshot would do: the files it writes, and for an exact restore the
/// files it deletes (at most 1000 listed) and the links it leaves (ADR 0028 § Restore). It
/// decides nothing: `backups_restore` asks in a native dialog built from its own plan.
#[tauri::command]
pub(crate) async fn backups_restore_preview(
    core: State<'_, Core>,
    snapshot_id: SnapshotId,
    exact: bool,
) -> IpcResult<RestorePreview> {
    ipc(core.backups().restore_preview(snapshot_id, exact).await)
}

/// Restores a snapshot into its game's save folder after a native confirmation that Rust shows:
/// the game, the snapshot's time and trigger, the save folder, the counts, and for an exact
/// restore the files it deletes (ADR 0028 § Restore). Returns `{ outcome: "restored", summary }`,
/// or `{ outcome: "declined" }` when the user does not confirm or another native dialog is open.
/// The page cannot answer the dialog. Progress goes out as `backup-progress`.
#[tauri::command]
pub(crate) async fn backups_restore(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    snapshot_id: SnapshotId,
    exact: bool,
) -> IpcResult<RestoreOutcome> {
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core.backups().restore(snapshot_id, exact, &confirmer).await)
}

/// Turns the game's cloud backups toggle on or off ([ADR 0067]). Turning it on queues the game's
/// newest snapshot when it is not synced; turning it off keeps the waiting uploads. Returns the
/// game's config. `game.not_found`, `backups.no_config`.
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
#[tauri::command]
pub(crate) async fn backups_config_set_cloud_sync(
    core: State<'_, Core>,
    game_id: GameId,
    on: bool,
) -> IpcResult<BackupConfig> {
    ipc(core.backups().set_cloud_sync(game_id, on).await)
}

/// Opens one of the app's fixed web pages in the system browser ([ADR 0033]). The page sends an
/// ID, never an address. Returns `false` when the rate limit (one a second, 10 in 10 minutes)
/// drops the call and nothing opens; `true` when the page opened. `links.open_failed` when the OS
/// could not open it.
///
/// [ADR 0033]: ../../../../docs/decisions/0033-external-links-through-fixed-link-ids.md
#[tauri::command]
pub(crate) async fn links_open(app: AppHandle<Wry>, link: LinkId) -> IpcResult<bool> {
    crate::links::open(&app, link).await
}

/// Checks GitHub for a new version now ([ADR 0034]). When there is one, Rust asks in a native
/// dialog; only **Install** downloads it (with `update-status` events), checks its signature, shuts
/// the app down and installs it. Returns `up_to_date` (also when the latest release has no
/// `latest.json`), `declined` (**Later**, or another native dialog or check is open, or the user
/// declined a question less than 10 minutes ago: then nothing is asked),
/// `installing`, or, for a deb install, `opened_releases_page`. Fails with
/// `updates.check_failed`, `updates.install_failed`, `updates.bad_signature`, or
/// `links.open_failed` when the releases page cannot open.
///
/// [ADR 0034]: ../../../../docs/decisions/0034-installers-updater-and-release-workflow.md
#[tauri::command]
pub(crate) async fn updates_check(app: AppHandle<Wry>) -> IpcResult<UpdateCheckOutcome> {
    crate::updater::check_now(&app).await
}

/// The cloud account (`null` when there is none): the server address, the display name, the
/// status, session sync, where the refresh token is stored (`keyring`, or `file` with a warning),
/// the number of waiting changes, and whether the server answered the newest call
/// (`reachable`, `null` before the first one) with the time of its last answer ([ADR 0044],
/// [ADR 0097] § 3). Never a token.
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[tauri::command]
pub(crate) async fn cloud_status(core: State<'_, Core>) -> IpcResult<Option<CloudStatus>> {
    ipc(core.cloud().status().await)
}

/// Asks the account's server for its `server-info` once, when nothing talked to it in the last
/// 30 s, and returns `cloud_status` after it ([ADR 0097] § 3). Calls at the same time share one
/// request, and it takes at most 10 s. A server that does not answer is no error: `reachable` is
/// `false`. Without an account, or with one that is not `active`, it calls nothing.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[tauri::command]
pub(crate) async fn cloud_check_connection(
    core: State<'_, Core>,
) -> IpcResult<Option<CloudStatus>> {
    ipc(core.cloud().check_connection().await)
}

/// The device name that `cloud_connect_begin` uses for an empty field: the host name without
/// hidden characters, cut to 64 characters, or `Desktop` ([ADR 0097] § 4). The connect form
/// fills its field with it.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
#[tauri::command]
pub(crate) fn cloud_default_device_name() -> String {
    desktop_core::cloud::default_device_name()
}

/// Connects to the server at the address the user typed ([ADR 0044]). Rust normalizes the
/// address, checks `server-info`, asks in a native dialog that names the server (with the
/// plain-HTTP warning for `http`), opens the server's sign-in page in the browser, waits for the
/// loopback callback and exchanges the code. Returns `connected`, `declined` (the dialog was not
/// confirmed, another native dialog was open, or the browser open was rate limited), `cancelled`
/// (Deny in the browser, or a newer `cloud_connect_begin`), or `other_user` with the number of
/// waiting changes when the pairing is for another remote user (answer with
/// `cloud_connect_replace`). An empty `device_name` means the host name.
///
/// Fails with `cloud.url_invalid`, `cloud.scheme_downgrade`, `cloud.account_exists`,
/// `cloud.unreachable`, `cloud.bad_response`, `cloud.server_too_old`, `cloud.server_too_new`,
/// `cloud.desktop_too_old`, `cloud.server_not_set_up`, `cloud.open_failed`,
/// `cloud.pairing_timeout`, `cloud.pairing_failed`, `validation.invalid` (`device_name`), or a
/// `secrets.*` code when the token cannot be stored.
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
#[tauri::command]
pub(crate) async fn cloud_connect_begin(
    app: AppHandle<Wry>,
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    url: String,
    device_name: String,
) -> IpcResult<ConnectOutcome> {
    // The one native-dialog slot, before any request: busy means nothing happens.
    let Some(slot) = crate::picker::begin() else {
        return Ok(ConnectOutcome::Declined);
    };
    let ui = crate::cloud::NativeConnectUi::new(app, window, slot);
    ipc(core.cloud().connect_begin(&url, &device_name, &ui).await)
}

/// Answers `other_user`. With `true`, Rust asks in a native dialog that names the old server, the
/// new account and the waiting changes that would be dropped; once the user approves, the old
/// account goes, with its mappings and waiting changes, and the new pairing is stored
/// (`connected`). With `false`, or when the dialog is not approved or another native dialog is
/// open, the new device is revoked and nothing changes (`declined`). `cloud.no_pending_pairing`
/// when nothing waits.
#[tauri::command]
pub(crate) async fn cloud_connect_replace(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    confirm: bool,
) -> IpcResult<ConnectOutcome> {
    // The confirmer takes the one native-dialog slot while the dialog is open.
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core.cloud().connect_replace(confirm, &confirmer).await)
}

/// Cancels the pairing that waits for the browser: its listener stops, and the waiting
/// `cloud_connect_begin` or `cloud_account_change_url` returns `cancelled`. Nothing happens when
/// no pairing waits.
#[tauri::command]
pub(crate) fn cloud_connect_cancel(core: State<'_, Core>) {
    core.cloud().connect_cancel();
}

/// Disconnect: revokes this device on the server (best effort, 10 s), deletes the stored token and
/// sets `disconnected`. The mappings and the waiting changes stay. `cloud.no_account`.
#[tauri::command]
pub(crate) async fn cloud_disconnect(core: State<'_, Core>) -> IpcResult<()> {
    ipc(core.cloud().disconnect().await)
}

/// Forget server: only while disconnected or `needs_reauth`. Rust asks in a native dialog that
/// names the server and the waiting changes; once the user approves, the account goes with its
/// mappings and waiting changes (`forgotten`). `declined` when the dialog is not approved or
/// another native dialog is open: then nothing changed. `cloud.no_account`,
/// `cloud.account_active`.
#[tauri::command]
pub(crate) async fn cloud_forget(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<ForgetOutcome> {
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core.cloud().forget(&confirmer).await)
}

/// Change address ([ADR 0044] § Change address): a new pairing with a new `https` address. Rust
/// normalizes the text, checks `server-info` there (without a token), asks in a native dialog
/// that names the old and the new server, and then pairs as `cloud_connect_begin` does, at the
/// new address. The stored address changes only after the pairing succeeds. Returns the outcomes
/// of `cloud_connect_begin` (`declined` also for the stored address). `cloud.https_required`,
/// `cloud.url_invalid`, `cloud.no_account`, the `server-info` codes and the pairing codes.
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
#[tauri::command]
pub(crate) async fn cloud_account_change_url(
    app: AppHandle<Wry>,
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    url: String,
) -> IpcResult<ConnectOutcome> {
    // The one native-dialog slot, before any request: busy means nothing happens.
    let Some(slot) = crate::picker::begin() else {
        return Ok(ConnectOutcome::Declined);
    };
    let ui = crate::cloud::NativeConnectUi::new(app, window, slot);
    ipc(core.cloud().change_url(&url, &ui).await)
}

/// Sync now ([ADR 0047]): a sync run now, also after a version pause and without waiting for the
/// worker's backoff. It returns when the run ends; the result shows in `cloud_status` and
/// `cloud-sync-changed` (`paused_reason`, `last_error`). `cloud.no_account`,
/// `cloud.needs_reauth`, `cloud.not_connected`.
///
/// [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
#[tauri::command]
pub(crate) async fn cloud_sync_now(core: State<'_, Core>) -> IpcResult<()> {
    ipc(core.cloud().sync_now().await)
}

/// Answers the backfill question of the first connect: `all` queues every ended session of the
/// games that are not deleted, `from_now` nothing, `none` turns session sync off. The answer is
/// kept (`cloud_status.backfill_choice`). `cloud.no_account`, `cloud.not_connected`.
#[tauri::command]
pub(crate) async fn cloud_backfill(core: State<'_, Core>, choice: BackfillChoice) -> IpcResult<()> {
    ipc(core.cloud().backfill(choice).await)
}

/// Turns session sync on or off. Off drops the sessions that wait; deletes still reach the
/// server. `cloud.no_account`.
#[tauri::command]
pub(crate) async fn cloud_set_session_sync(core: State<'_, Core>, on: bool) -> IpcResult<()> {
    ipc(core.cloud().set_session_sync(on).await)
}

/// Upload all history: turns session sync on and queues every ended session of the games that
/// are not deleted. Returns how many. `cloud.no_account`, `cloud.not_connected`.
#[tauri::command]
pub(crate) async fn cloud_upload_history(core: State<'_, Core>) -> IpcResult<u32> {
    ipc(core.cloud().upload_history().await)
}

/// The games that need identifying (not deleted, not mapped, not waiting to be resolved), by
/// name. Empty without an account.
#[tauri::command]
pub(crate) async fn cloud_games_unidentified(
    core: State<'_, Core>,
) -> IpcResult<Vec<UnidentifiedGame>> {
    ipc(core.cloud().games_unidentified().await)
}

/// Asks the server for one game's candidates: `needs_decision` with the best matches, `mapped`
/// when the server mapped it on its own (the mapping is written), or `rejected` with a code.
/// `game.not_found`, and the cloud codes of a call (`cloud.unreachable`, `cloud.rate_limited`,
/// `cloud.needs_reauth`, …).
#[tauri::command]
pub(crate) async fn cloud_game_candidates(
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<GameCandidates> {
    ipc(core.cloud().game_candidates(game_id).await)
}

/// All the user's user games on the server, for the Identify game dialog's filter.
#[tauri::command]
pub(crate) async fn cloud_user_games(core: State<'_, Core>) -> IpcResult<Vec<UserGame>> {
    ipc(core.cloud().user_games().await)
}

/// Sends the Identify game decision: a user game, an SGDB ID, or `unidentified`. An identified
/// user game or an SGDB result sets the local SGDB ID; `game.conflict` names the local game that
/// has it already (nothing is sent). A decision that replaces the game's mapping with another
/// server game asks first in a native dialog that Rust shows, naming the game and the old and the
/// new server game ([ADR 0069] § M1); a game without a mapping needs none. Returns
/// `{ outcome: "mapped", user_game }`, or `{ outcome: "declined" }` when the user does not confirm
/// or another native dialog is open: then nothing changed. `cloud.user_game_not_found`,
/// `cloud.sgdb_unknown`, `cloud.offset_out_of_range`, `validation.invalid` (`sgdb_id`), and the
/// cloud codes of a call.
///
/// [ADR 0069]: ../../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
#[tauri::command]
pub(crate) async fn cloud_game_map(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    game_id: GameId,
    choice: MapChoice,
) -> IpcResult<MapOutcome> {
    // The confirmer takes the one native-dialog slot only when it is asked.
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core.cloud().game_map(game_id, choice, &confirmer).await)
}

/// The game's mapping for the account: `{ user_game_id }`, or `null` without an account or a
/// mapping. The desktop does not store the user game's name; `cloud_user_games` has it.
#[tauri::command]
pub(crate) async fn cloud_game_mapping(
    core: State<'_, Core>,
    game_id: GameId,
) -> IpcResult<Option<GameCloudMapping>> {
    ipc(core.cloud().game_mapping(game_id).await)
}

/// What the server refused (the newest 200), newest first, for the sync details.
#[tauri::command]
pub(crate) async fn cloud_rejections(core: State<'_, Core>) -> IpcResult<Vec<CloudRejection>> {
    ipc(core.cloud().rejections().await)
}

/// Turns the global Cloud backups switch on or off ([ADR 0067]). Returns how many snapshot
/// uploads it queued (turning on only). `cloud.no_account`.
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
#[tauri::command]
pub(crate) async fn cloud_set_cloud_backups(core: State<'_, Core>, on: bool) -> IpcResult<u32> {
    ipc(core.cloud().set_cloud_backups(on).await)
}

/// What the cloud backups modal shows: whether it waits, and the number of games and the total
/// size (bytes) of the newest existing snapshots that **Upload** would queue. `cloud.no_account`.
#[tauri::command]
pub(crate) async fn cloud_existing_snapshots(
    core: State<'_, Core>,
) -> IpcResult<ExistingSnapshots> {
    ipc(core.cloud().existing_snapshots().await)
}

/// Answers the cloud backups modal: `upload` queues the newest existing snapshot of each game,
/// `skip` nothing. The answer is kept. Returns how many uploads it queued. `cloud.no_account`,
/// `cloud.not_connected`.
#[tauri::command]
pub(crate) async fn cloud_answer_existing_snapshots(
    core: State<'_, Core>,
    choice: ExistingSnapshotsChoice,
) -> IpcResult<u32> {
    ipc(core.cloud().answer_existing_snapshots(choice).await)
}

/// One page (50) of the game's server snapshots, newest first; `before` is the `next_before` of
/// the page before. `cloud.not_mapped`, `cloud.no_save_storage`, `cloud.download_not_allowed`,
/// and the cloud codes of a call.
#[tauri::command]
pub(crate) async fn cloud_snapshots(
    core: State<'_, Core>,
    game_id: GameId,
    before: Option<String>,
) -> IpcResult<CloudSnapshotPage> {
    ipc(core.cloud().cloud_snapshots(game_id, before).await)
}

/// Restores a server snapshot into the game's save folder ([ADR 0068]): downloads it into a local
/// `cloud_restore` snapshot, then runs the local restore with its native confirmation. Returns
/// the local snapshot and `{ outcome: "restored", summary }` or `{ outcome: "declined" }` (the
/// local snapshot stays). Progress goes out as `backup-progress` (`cloud_download`, then
/// `restore`). `cloud.not_mapped`, `cloud.download_not_allowed`, `cloud.bad_response`, and the
/// codes of `backups_restore`.
///
/// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
#[tauri::command]
pub(crate) async fn cloud_restore(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
    game_id: GameId,
    remote_id: uuid::Uuid,
    exact: bool,
) -> IpcResult<CloudRestored> {
    let confirmer = crate::confirm::NativeBackupConfirmer::new(window);
    ipc(core
        .cloud()
        .cloud_restore(core.backups(), game_id, remote_id, exact, &confirmer)
        .await)
}

/// The add-game step's list: the user's games on the server that have snapshots, newest first.
/// Empty unless the account is `active`, the server has save storage and cloud backups are on.
#[tauri::command]
pub(crate) async fn cloud_restorable_user_games(core: State<'_, Core>) -> IpcResult<Vec<UserGame>> {
    ipc(core.cloud().restorable_user_games().await)
}

/// The privacy state for the tray and Settings → Cloud: whether the toggle is available (an
/// `active` account whose server has the social core), private now, the private session's check
/// mark, the stored default visibility, a timed session's end, and whether a change waits for the
/// server (ADR 0090). Not available without an account.
#[tauri::command]
pub(crate) async fn cloud_privacy(core: State<'_, Core>) -> IpcResult<PrivacyState> {
    ipc(core.cloud().privacy().await)
}

/// The **Private session** toggle (ADR 0089 § 3): turns the private session on (until turned off)
/// or off, on the server at once. When the server cannot be reached, the change applies locally
/// and waits in the outbox (`pending: true`). Returns the new state and emits `privacy-changed`.
/// `cloud.no_account`, `cloud.needs_reauth`, `cloud.not_connected` (also without the social core),
/// `cloud.server_error`.
#[tauri::command]
pub(crate) async fn cloud_set_private_session(
    core: State<'_, Core>,
    on: bool,
) -> IpcResult<PrivacyState> {
    ipc(core.cloud().set_private_session(on).await)
}

/// The profile picture section ([ADR 0090] § Pictures): whether it shows (`available`: an
/// `active` account whose server keeps pictures), the absolute path of the local picture for the
/// asset protocol (`null` without one), whether a change waits for the server, and
/// `avatar_updated_at`. `profile-changed` tells the UI to call it again.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
#[tauri::command]
pub(crate) async fn pictures_status(core: State<'_, Core>) -> IpcResult<PicturesStatus> {
    ipc(core.cloud().pictures_status().await)
}

/// **Change…**: opens the native file picker over the window (JPEG, PNG, WebP and SVG files), and
/// has the core read and check the picked file ([ADR 0014]). Returns the token for
/// `pictures_upload`, the image's own width and height (the crop square is in these pixels) and
/// a PNG preview as a `data:` URL; `null` when the user cancels or a picker is already open. The
/// page never gets the path or the file's bytes. `pictures.too_large`,
/// `pictures.unsupported_type` (also anything but a regular file), `pictures.invalid`,
/// `pictures.busy` while another picked file is decoded or rendered.
///
/// [ADR 0014]: ../../../../docs/decisions/0014-file-paths-from-native-pickers.md
#[tauri::command]
pub(crate) async fn pictures_choose_via_picker(
    window: WebviewWindow<Wry>,
    core: State<'_, Core>,
) -> IpcResult<Option<PictureChoice>> {
    let Some(path) = crate::picker::pick_picture_file(&window).await else {
        return Ok(None);
    };
    ipc(core.cloud().pictures_choose(path).await.map(Some))
}

/// Uploads the picked file with its crop square (`x`, `y`, `size` in the image's own pixels;
/// clamped into the image). When the server cannot be reached, the change applies locally and
/// waits in the outbox. A token is used once: after a failed upload the user picks the file
/// again. `pictures.choice_expired` (no pick, a newer one, over 10 minutes, or already used),
/// `pictures.busy` while another picked file is rendered (the pick stays kept),
/// `pictures.unavailable`, `pictures.upload_not_allowed`, `pictures.too_large`,
/// `pictures.unsupported_type`, `pictures.invalid`, the `cloud.*` codes.
#[tauri::command]
pub(crate) async fn pictures_upload(
    core: State<'_, Core>,
    token: String,
    crop: PictureCrop,
) -> IpcResult<()> {
    ipc(core.cloud().pictures_upload(&token, crop).await)
}

/// **Remove**: no picture. When the server cannot be reached, the removal applies locally and
/// waits in the outbox. `pictures.unavailable`, `pictures.upload_not_allowed`, the `cloud.*`
/// codes.
#[tauri::command]
pub(crate) async fn pictures_remove(core: State<'_, Core>) -> IpcResult<()> {
    ipc(core.cloud().pictures_remove().await)
}

/// The server's picture history, newest first (at most 5), each with a 128-pixel PNG preview as a
/// `data:` URL and whether it is current. Needs the server: `cloud.unreachable`,
/// `cloud.bad_response`, `pictures.unavailable`.
#[tauri::command]
pub(crate) async fn pictures_history(core: State<'_, Core>) -> IpcResult<Vec<PictureHistoryItem>> {
    ipc(core.cloud().pictures_history().await)
}

/// Makes a picture of the history current. When the server cannot be reached, a picture of the
/// last `pictures_history` read applies locally and waits in the outbox; another one is
/// `cloud.unreachable`. `pictures.not_found`, `pictures.unavailable`,
/// `pictures.upload_not_allowed`.
#[tauri::command]
pub(crate) async fn pictures_pick(core: State<'_, Core>, id: uuid::Uuid) -> IpcResult<()> {
    ipc(core.cloud().pictures_pick(id).await)
}

#[cfg(test)]
mod tests {
    /// Tauri's `tracing` feature records every IPC request body in a trace span, and that body
    /// holds the SGDB API key during `secrets_sgdb_key_set`. With the feature on, the lock file
    /// lists `tracing` among `tauri`'s dependencies; this fails if any crate turns it on.
    #[test]
    fn tauri_tracing_stays_off_so_request_bodies_are_never_logged() {
        let lock = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../Cargo.lock");
        // A Windows checkout may have CRLF line endings.
        let text = std::fs::read_to_string(lock)
            .expect("read Cargo.lock")
            .replace("\r\n", "\n");
        let tauri = text
            .split("[[package]]")
            .find(|block| block.contains("\nname = \"tauri\"\n"))
            .expect("tauri is in Cargo.lock");
        assert!(
            !tauri.contains("\"tracing\""),
            "the `tracing` feature of tauri is on; it logs IPC request bodies, secrets included"
        );
    }
}
