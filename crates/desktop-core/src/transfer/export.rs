//! Writing an export ([`Transfer::export_to`]).
//!
//! 1. Everything but the images is read in one read transaction, so the file holds one moment.
//! 2. With images: each game's icon and hero is read through the image store and written to the
//!    zip, one at a time. No transaction is open meanwhile. The JSON comes last, because only then
//!    is it known which images are in the zip: an image that cannot be read is left out, counted,
//!    and `null` in the JSON.
//! 3. The file gets its name ([`super::target`]).
//!
//! An export that an import would refuse for its size is not written
//! (`transfer.export_too_large`): the user must learn it now, not when the data is needed.

use std::collections::BTreeMap;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::archive::{LIMITS, MAX_IMAGE_BYTES, ZipWriter};
use super::check::{
    MAX_FILE_BYTES, MAX_GAMES, MAX_LAUNCH_CONFIGS, MAX_PALETTES, MAX_PROCESSES, MAX_SESSIONS,
    MAX_THEMES,
};
use super::format::{
    self, AtMost, BackupConfigRecord, ExportFile, FORMAT, GameRecord, Id, ImageRecord,
    LaunchConfigRecord, PaletteRecord, ProcessRecord, SessionRecord, ThemeRecord,
};
use super::target::{ExportKind, TempFile};
use super::{Transfer, blocking, in_transaction};
use crate::assets::{ImageKind, StoredImage};
use crate::error::{CoreError, CoreResult};
use crate::ids::{GameId, LaunchConfigId, LocalUserId, MatcherId, SessionId, ThemeProfileId};
use crate::model::{LaunchKind, MatcherKind, SessionSource, Timestamp, Visibility};
use crate::settings::{REGISTRY, STARTUP_LAUNCH_ON_LOGIN, SettingScope};

/// What an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ExportResult {
    /// The name of the written file, without its folder. It can differ from the chosen one: an
    /// existing file is never overwritten.
    pub file_name: String,
    /// Running sessions, which the file leaves out.
    pub running_sessions_left_out: u32,
    /// The images in the file.
    pub images: u32,
    /// Images that could not be read, so they are not in the file.
    pub images_left_out: u32,
}

/// The file name the save dialog offers for an export made now: `gtt-export-<date>-<time>.json` or
/// `.zip`, in the local time.
#[must_use]
pub fn export_file_name(kind: ExportKind) -> String {
    file_name_at(kind, local_time(crate::db::now(), &TimeZone::system()))
}

fn local_time(now: Timestamp, zone: &TimeZone) -> jiff::civil::DateTime {
    zone.to_datetime(jiff::Timestamp::from_millisecond(now).unwrap_or(jiff::Timestamp::UNIX_EPOCH))
}

fn file_name_at(kind: ExportKind, time: jiff::civil::DateTime) -> String {
    format!(
        "gtt-export-{}-{:02}{:02}{:02}{}",
        time.date(),
        time.hour(),
        time.minute(),
        time.second(),
        kind.extension()
    )
}

/// A buffer that refuses more than `max` bytes, so a huge library costs no more than that.
struct Limited {
    bytes: Vec<u8>,
    max: usize,
}

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + bytes.len() > self.max {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The JSON of an export: compact UTF-8 without a byte-order mark, at most `max` bytes.
fn json_text(file: &ExportFile, max: u64) -> CoreResult<Vec<u8>> {
    let mut out = Limited {
        bytes: Vec::new(),
        max: usize::try_from(max).unwrap_or(usize::MAX),
    };
    serde_json::to_writer(&mut out, file).map_err(|error| {
        if error.io_error_kind() == Some(io::ErrorKind::FileTooLarge) {
            CoreError::TransferExportTooLarge {
                reason: "there is more data than the 32 MiB that an import reads",
            }
        } else {
            CoreError::Internal {
                detail: error.to_string(),
            }
        }
    })?;
    Ok(out.bytes)
}

/// Refuses more entries than an import takes.
fn check_counts(file: &ExportFile) -> CoreResult<()> {
    for (count, max, reason) in [
        (file.games.len(), MAX_GAMES, "there are too many games"),
        (
            file.launch_configs.len(),
            MAX_LAUNCH_CONFIGS,
            "there are too many launch configs",
        ),
        (
            file.processes.len(),
            MAX_PROCESSES,
            "there are too many process matchers",
        ),
        (
            file.sessions.len(),
            MAX_SESSIONS,
            "there are too many sessions",
        ),
        (file.themes.len(), MAX_THEMES, "there are too many themes"),
        (
            file.palettes.len(),
            MAX_PALETTES,
            "there are too many chart palettes",
        ),
    ] {
        if count > max {
            return Err(CoreError::TransferExportTooLarge { reason });
        }
    }
    Ok(())
}

impl Transfer {
    /// Writes an export of the data as it is now to `path`, which the user chose in the native
    /// save dialog (`transfer_export_via_picker`), or next to it when something is there already.
    ///
    /// # Errors
    ///
    /// - `transfer.export_too_large` for an export that an import would refuse
    /// - `validation.invalid` (field `file`) for a path without a file name
    /// - `internal.database`, `internal.io`
    ///
    /// In each case no file stays behind.
    pub async fn export_to(&self, path: &Path, include_images: bool) -> CoreResult<ExportResult> {
        let user = self.inner.local_user_id;
        let now = crate::db::now();
        let (mut file, running_sessions_left_out) =
            in_transaction(&self.inner.pool, "BEGIN", async |conn| {
                export_in(conn, user, now).await
            })
            .await?;
        check_counts(&file)?;
        let kind = if include_images {
            ExportKind::Zip
        } else {
            ExportKind::Json
        };
        let chosen = path.to_owned();
        let (temp, out) = blocking(move || TempFile::create(&chosen, kind)).await?;

        let mut result = ExportResult {
            file_name: String::new(),
            running_sessions_left_out,
            images: 0,
            images_left_out: 0,
        };
        let out = if include_images {
            let time = local_time(now, &TimeZone::system());
            let mut zip = ZipWriter::new(BufWriter::new(out), LIMITS, time);
            for game in &mut file.games {
                let game_id = GameId::from_uuid(game.id.0);
                for kind in ImageKind::BOTH {
                    let stored = self
                        .inner
                        .assets
                        .stored_image(game_id, kind, MAX_IMAGE_BYTES)
                        .await?;
                    let record = match stored {
                        StoredImage::None => continue,
                        StoredImage::Unreadable => {
                            result.images_left_out += 1;
                            continue;
                        }
                        StoredImage::Png {
                            bytes,
                            picked,
                            sgdb_asset_id,
                        } => {
                            zip = blocking(move || {
                                zip.image(game_id, kind, &bytes)?;
                                Ok(zip)
                            })
                            .await?;
                            ImageRecord {
                                picked,
                                sgdb_asset_id,
                            }
                        }
                    };
                    result.images += 1;
                    match kind {
                        ImageKind::Icon => game.icon = Some(record),
                        ImageKind::Hero => game.hero = Some(record),
                    }
                }
            }
            blocking(move || {
                zip.json(&json_text(&file, LIMITS.json)?)?;
                let out = zip.finish()?;
                out.into_inner().map_err(|e| e.into_error().into())
            })
            .await?
        } else {
            blocking(move || {
                let mut out = out;
                out.write_all(&json_text(&file, MAX_FILE_BYTES)?)?;
                Ok(out)
            })
            .await?
        };
        result.file_name = blocking(move || temp.publish(out)).await?;
        tracing::info!(
            images = result.images,
            images_left_out = result.images_left_out,
            running_sessions_left_out,
            "export written"
        );
        Ok(result)
    }
}

/// A row of `game` for the export.
#[derive(sqlx::FromRow)]
struct GameRow {
    id: GameId,
    name: String,
    sgdb_id: Option<i64>,
    imported_seconds: i64,
    legacy_key: Option<Uuid>,
    is_deleted: bool,
    created_at: Timestamp,
    updated_at: Option<Timestamp>,
}

/// A row of `game_launch_config` for the export.
#[derive(sqlx::FromRow)]
struct ConfigRow {
    id: LaunchConfigId,
    game_id: GameId,
    name: String,
    kind: LaunchKind,
    target: String,
    launch_arguments: Option<String>,
    working_directory: Option<String>,
    is_default: bool,
    created_at: Timestamp,
    updated_at: Option<Timestamp>,
}

/// A row of `game_session` for the export.
#[derive(sqlx::FromRow)]
struct SessionRow {
    id: SessionId,
    game_id: GameId,
    started_at: Timestamp,
    ended_at: Timestamp,
    source: SessionSource,
    visibility: Visibility,
    created_at: Timestamp,
    updated_at: Option<Timestamp>,
}

/// Reads everything the file holds, in one transaction. Returns the file and the number of
/// running sessions it leaves out.
async fn export_in(
    conn: &mut SqliteConnection,
    user: LocalUserId,
    now: Timestamp,
) -> CoreResult<(ExportFile, u32)> {
    let games: Vec<GameRow> = sqlx::query_as(
        "SELECT id, name, sgdb_id, imported_seconds, legacy_key, is_deleted, created_at,
                updated_at
         FROM game ORDER BY created_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let configs: Vec<ConfigRow> = sqlx::query_as(
        "SELECT id, game_id, name, kind, target, launch_arguments, working_directory, is_default,
                created_at, updated_at
         FROM game_launch_config ORDER BY game_id, created_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let processes: Vec<(MatcherId, GameId, MatcherKind, String)> = sqlx::query_as(
        "SELECT id, game_id, match_kind, value FROM game_processes ORDER BY game_id, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let sessions: Vec<SessionRow> = sqlx::query_as(
        "SELECT id, game_id, started_at, ended_at, source, visibility, created_at, updated_at
         FROM game_session
         WHERE local_user_id = ?1 AND ended_at IS NOT NULL
         ORDER BY started_at, id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM game_session WHERE local_user_id = ?1 AND ended_at IS NULL",
    )
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    let backup_game_ids: Vec<GameId> =
        sqlx::query_scalar("SELECT game_id FROM game_backup_config ORDER BY game_id")
            .fetch_all(&mut *conn)
            .await?;
    let mut backup_configs = Vec::with_capacity(backup_game_ids.len());
    for game_id in backup_game_ids {
        if let Some(c) = crate::backups::load_config(&mut *conn, game_id).await? {
            backup_configs.push(BackupConfigRecord {
                game_id: Id(c.game_id.as_uuid()),
                save_path: c.save_path,
                include_globs: c.include_globs.map(AtMost),
                exclude_globs: c.exclude_globs.map(AtMost),
                auto_enabled: c.auto_enabled,
                min_session_minutes: c.min_session_minutes,
                auto_keep_last: c.auto_keep_last,
                auto_keep_days: c.auto_keep_days,
                auto_keep_rule: c.auto_keep_rule,
                manual_keep_last: c.manual_keep_last,
                manual_keep_days: c.manual_keep_days,
                manual_keep_rule: c.manual_keep_rule,
                cloud_sync: c.cloud_sync,
                created_at: c.created_at,
                updated_at: c.updated_at,
            });
        }
    }
    let themes: Vec<(ThemeProfileId, String, String, Timestamp, Option<Timestamp>)> =
        sqlx::query_as(
            "SELECT id, name, settings, created_at, updated_at FROM theme_profile
             WHERE local_user_id = ?1 AND is_builtin = 0
             ORDER BY created_at, id",
        )
        .bind(user)
        .fetch_all(&mut *conn)
        .await?;
    let palettes = crate::palettes::own_in(&mut *conn, user).await?;
    let app: BTreeMap<String, String> =
        sqlx::query_as("SELECT key, value FROM application_settings")
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .collect();
    let user_rows: BTreeMap<String, String> =
        sqlx::query_as("SELECT key, value FROM user_settings WHERE local_user_id = ?1")
            .bind(user)
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .collect();

    let settings: BTreeMap<String, Value> = REGISTRY
        .iter()
        .filter(|def| def.key != STARTUP_LAUNCH_ON_LOGIN.key())
        .map(|def| {
            let rows = match def.scope {
                SettingScope::Application => &app,
                SettingScope::User => &user_rows,
            };
            let value = crate::settings::effective(def, rows.get(def.key).map(String::as_str));
            (def.key.to_owned(), value)
        })
        .collect();
    let themes = themes
        .into_iter()
        .map(|(id, name, settings, created_at, updated_at)| {
            let document = crate::themes::stored_document(id, &settings).document;
            let document =
                serde_json::value::to_raw_value(&document).map_err(|e| CoreError::Internal {
                    detail: e.to_string(),
                })?;
            Ok(ThemeRecord {
                id: Id(id.as_uuid()),
                name,
                document,
                created_at,
                updated_at,
            })
        })
        .collect::<CoreResult<Vec<_>>>()?;
    let palettes = palettes
        .into_iter()
        .map(|palette| PaletteRecord {
            id: Id(palette.id.as_uuid()),
            name: palette.name,
            colors: AtMost(palette.colors),
            created_at: palette.created_at,
            updated_at: palette.updated_at,
        })
        .collect();
    let file = ExportFile {
        format: FORMAT,
        version: format::VERSION,
        exported_at: now,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        games: games
            .into_iter()
            .map(|g| GameRecord {
                id: Id(g.id.as_uuid()),
                name: g.name,
                sgdb_id: g.sgdb_id,
                imported_seconds: g.imported_seconds,
                legacy_key: g.legacy_key.map(Id),
                is_deleted: g.is_deleted,
                created_at: g.created_at,
                updated_at: g.updated_at,
                // With images, the zip fills these as it writes them.
                icon: None,
                hero: None,
            })
            .collect(),
        launch_configs: configs
            .into_iter()
            .map(|c| LaunchConfigRecord {
                id: Id(c.id.as_uuid()),
                game_id: Id(c.game_id.as_uuid()),
                name: c.name,
                kind: c.kind,
                target: c.target,
                launch_arguments: c.launch_arguments,
                working_directory: c.working_directory,
                is_default: c.is_default,
                created_at: c.created_at,
                updated_at: c.updated_at,
            })
            .collect(),
        processes: processes
            .into_iter()
            .map(|(id, game_id, match_kind, value)| ProcessRecord {
                id: Id(id.as_uuid()),
                game_id: Id(game_id.as_uuid()),
                match_kind,
                value,
            })
            .collect(),
        sessions: sessions
            .into_iter()
            .map(|s| SessionRecord {
                id: Id(s.id.as_uuid()),
                game_id: Id(s.game_id.as_uuid()),
                started_at: s.started_at,
                ended_at: s.ended_at,
                source: s.source,
                visibility: s.visibility,
                created_at: s.created_at,
                updated_at: s.updated_at,
            })
            .collect(),
        backup_configs,
        themes,
        palettes,
        settings,
    };
    Ok((file, u32::try_from(running).unwrap_or(u32::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offered_name_has_the_local_date_and_time() {
        // 2025-06-15T15:06:40Z.
        let now = 1_750_000_000_000;
        let name = |kind, zone: &TimeZone| file_name_at(kind, local_time(now, zone));
        let utc = TimeZone::UTC;
        assert_eq!(
            name(ExportKind::Json, &utc),
            "gtt-export-2025-06-15-150640.json"
        );
        // Another day already.
        let east = TimeZone::fixed(jiff::tz::offset(14));
        assert_eq!(
            name(ExportKind::Zip, &east),
            "gtt-export-2025-06-16-050640.zip"
        );
        assert_eq!(
            file_name_at(ExportKind::Json, local_time(0, &utc)),
            "gtt-export-1970-01-01-000000.json"
        );
    }

    #[test]
    fn the_json_stops_at_its_limit() {
        let file = ExportFile {
            format: FORMAT,
            version: format::VERSION,
            exported_at: 0,
            app_version: "x".repeat(1000),
            games: Vec::new(),
            launch_configs: Vec::new(),
            processes: Vec::new(),
            sessions: Vec::new(),
            backup_configs: Vec::new(),
            themes: Vec::new(),
            palettes: Vec::new(),
            settings: BTreeMap::new(),
        };
        let whole = json_text(&file, u64::MAX).expect("json").len() as u64;
        assert!(json_text(&file, whole).is_ok());
        let error = json_text(&file, whole - 1).expect_err("too large");
        assert_eq!(error.code(), "transfer.export_too_large");
    }
}
