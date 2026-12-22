//! Chart palettes: the built-in ones, the user's own and the palette in use (docs/architecture/
//! desktop.md § Chart palettes, [ADR 0099]). Modelled on [`crate::themes`].
//!
//! - **Colors.** A palette has exactly [`COLORS`] colors in the form `#RRGGBB`, stored in upper
//!   case. They become CSS custom properties in the webview, so they are checked before they are
//!   stored and again when they are read: a row edited by hand reads with the default palette's
//!   colors, and never reaches the page as it is.
//! - **Built-in palettes.** `Pastel` and `Vivid` are embedded from
//!   `packages/ui/src/chart/palettes.json` and seeded on every start ([`seed_builtins`]) under
//!   fixed ids. They are read-only (`palette.read_only`). To change one, the user duplicates it.
//! - **The palette in use.** `local_users.active_chart_palette_id`; `NULL` is the default palette.
//!   It does not depend on the theme.
//! - **Names** follow the rules of the theme names ([`crate::themes::checked_name`]), and are
//!   unique per user regardless of case (`palette.conflict`, with the clashing palette's id).
//! - **Cap.** At most [`MAX_CUSTOM_PALETTES`] palettes besides the built-in ones.
//! - **`updated_at`** is set on every change of a palette, because the palette sync (D5) lets the
//!   last change win. A save that changes nothing leaves it as it is, so it cannot win over a real
//!   change on another PC.
//! - **Events.** [`PalettesChanged`] (`palettes-changed`) is emitted after every commit that
//!   changes the list or the palette in use. The UI then calls `palettes_list` and
//!   `palettes_active`.
//!
//! [ADR 0099]: ../../../docs/decisions/0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md

mod builtin;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};

use self::builtin::BUILTINS;
use crate::db;
use crate::error::{CoreError, CoreResult, Entity};
use crate::events::{EventBus, PalettesChanged};
use crate::games::write_tx;
use crate::ids::{ChartPaletteId, LocalUserId};
use crate::model::Timestamp;
use crate::themes::{checked_name, first_free_name, name_key};

/// How many colors a palette has: one for each game that a chart names.
pub const COLORS: usize = crate::stats::TOP_GAMES;
/// The most palettes a user can have besides the built-in ones.
pub const MAX_CUSTOM_PALETTES: i64 = 200;
/// Shown for a stored name that breaks the rules (a row edited by hand).
const UNREADABLE_NAME: &str = "Palette";

/// A chart palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ChartPalette {
    pub id: ChartPaletteId,
    pub name: String,
    /// Built-in palettes are read-only.
    pub is_builtin: bool,
    /// Exactly 10 colors in the form `#RRGGBB`, in upper case. The first is the most played
    /// game's.
    pub colors: Vec<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The palette the charts use now (`palettes_active`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct ActivePalette {
    /// The palette the user picked, or `None` for the default.
    pub selected_id: Option<ChartPaletteId>,
    /// The palette to draw with: the picked one, or the default.
    pub palette: ChartPalette,
}

/// What `palettes_update` may change. `None` leaves a field as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PalettePatch {
    #[serde(default)]
    pub name: Option<String>,
    /// Exactly 10 colors in the form `#RRGGBB`.
    #[serde(default)]
    pub colors: Option<Vec<String>>,
}

/// A row of `chart_palette`.
#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: ChartPaletteId,
    name: String,
    is_builtin: bool,
    colors: String,
    created_at: Timestamp,
    updated_at: Timestamp,
}

/// The select of a [`Row`]. A macro, so that `concat!` can add the `WHERE` terms of each query.
macro_rules! select_row {
    () => {
        "SELECT id, name, is_builtin, colors, created_at, updated_at FROM chart_palette"
    };
}

impl Row {
    /// The palette, with its name and its colors checked again.
    fn into_palette(self) -> ChartPalette {
        let id = self.id;
        let name = checked_name(&self.name).unwrap_or_else(|_| {
            tracing::warn!(%id, "a stored palette has a name that is not allowed");
            UNREADABLE_NAME.to_owned()
        });
        let colors = serde_json::from_str::<Vec<String>>(&self.colors)
            .ok()
            .and_then(|colors| checked_colors(&colors).ok())
            .unwrap_or_else(|| {
                tracing::warn!(%id, "a stored palette cannot be read; showing the default colors");
                BUILTINS.default().colors.clone()
            });
        ChartPalette {
            id,
            name,
            is_builtin: self.is_builtin,
            colors,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// The colors of a palette, checked: exactly [`COLORS`] of them, each `#RRGGBB`. Returns them in
/// upper case.
pub(crate) fn checked_colors(colors: &[String]) -> CoreResult<Vec<String>> {
    if colors.len() != COLORS {
        return Err(CoreError::invalid_field(
            "colors",
            format!("A palette has exactly {COLORS} colors"),
        ));
    }
    colors
        .iter()
        .map(|color| {
            let is_color = color.len() == 7
                && color
                    .strip_prefix('#')
                    .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
            if is_color {
                Ok(color.to_ascii_uppercase())
            } else {
                Err(CoreError::invalid_field(
                    "colors",
                    "A color must have the form #RRGGBB",
                ))
            }
        })
        .collect()
}

/// Whether `id` is a built-in palette's, also when no row has it.
pub(crate) fn is_builtin_id(id: ChartPaletteId) -> bool {
    BUILTINS.position(id).is_some()
}

/// The text to store for checked colors: compact JSON.
pub(crate) fn colors_text(colors: &[String]) -> CoreResult<String> {
    serde_json::to_string(colors).map_err(|e| CoreError::Internal {
        detail: e.to_string(),
    })
}

/// The palettes of the user without the built-in ones, the oldest first, for the export.
pub(crate) async fn own_in(
    conn: &mut SqliteConnection,
    user: LocalUserId,
) -> CoreResult<Vec<ChartPalette>> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        select_row!(),
        " WHERE local_user_id = ?1 AND is_builtin = 0 ORDER BY created_at, id"
    ))
    .bind(user)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(Row::into_palette).collect())
}

/// Every palette name of the user, by [`name_key`], with its id.
async fn names_in(
    conn: &mut SqliteConnection,
    user: LocalUserId,
) -> CoreResult<Vec<(ChartPaletteId, String)>> {
    let rows: Vec<(ChartPaletteId, String)> =
        sqlx::query_as("SELECT id, name FROM chart_palette WHERE local_user_id = ?1")
            .bind(user)
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| (id, name_key(&name)))
        .collect())
}

/// Fails with `palette.conflict` if another palette of the user (not `except`) has the name.
async fn reject_taken_name(
    conn: &mut SqliteConnection,
    user: LocalUserId,
    name: &str,
    except: Option<ChartPaletteId>,
) -> CoreResult<()> {
    let key = name_key(name);
    let clash = names_in(conn, user)
        .await?
        .into_iter()
        .find(|(id, other)| Some(*id) != except && *other == key);
    match clash {
        Some((id, _)) => Err(CoreError::conflict(
            Entity::Palette,
            id,
            format!("A palette named \"{name}\" already exists"),
        )),
        None => Ok(()),
    }
}

/// The first of `<stem><tag>`, `<stem><tag> (2)`, … that no palette of the user has.
async fn free_name(
    conn: &mut SqliteConnection,
    user: LocalUserId,
    stem: &str,
    tag: &str,
) -> CoreResult<String> {
    let taken = names_in(conn, user)
        .await?
        .into_iter()
        .map(|(_, key)| key)
        .collect();
    first_free_name(&taken, stem, tag)
}

/// Fails with `validation.invalid` when the user has [`MAX_CUSTOM_PALETTES`] own palettes.
async fn reject_over_cap(conn: &mut SqliteConnection, user: LocalUserId) -> CoreResult<()> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chart_palette WHERE local_user_id = ?1 AND is_builtin = 0",
    )
    .bind(user)
    .fetch_one(conn)
    .await?;
    if count >= MAX_CUSTOM_PALETTES {
        return Err(CoreError::invalid(format!(
            "There can be at most {MAX_CUSTOM_PALETTES} palettes. Delete one first."
        )));
    }
    Ok(())
}

async fn load_row(
    conn: &mut SqliteConnection,
    user: LocalUserId,
    id: ChartPaletteId,
) -> CoreResult<Row> {
    sqlx::query_as(concat!(
        select_row!(),
        " WHERE id = ?1 AND local_user_id = ?2"
    ))
    .bind(id)
    .bind(user)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| CoreError::not_found(Entity::Palette, id))
}

fn read_only(id: ChartPaletteId) -> CoreError {
    CoreError::ReadOnly {
        entity: Entity::Palette,
        id: id.to_string(),
        message:
            "Built-in palettes cannot be changed or deleted. Duplicate the palette to change it."
                .to_owned(),
    }
}

async fn selected_in(
    conn: &mut SqliteConnection,
    user: LocalUserId,
) -> CoreResult<Option<ChartPaletteId>> {
    let selected: Option<Option<ChartPaletteId>> =
        sqlx::query_scalar("SELECT active_chart_palette_id FROM local_users WHERE id = ?1")
            .bind(user)
            .fetch_optional(conn)
            .await?;
    Ok(selected.flatten())
}

/// Seeds or rewrites the built-in palettes for `user`, in one transaction. Runs on every start
/// ([`crate::Core`]), with the rules of `themes::seed_builtins`: a palette of the user that has a
/// built-in palette's name gets a free name, a row that is no built-in palette any more becomes the
/// user's own, and a row that is already current is not written.
pub(crate) async fn seed_builtins(pool: &SqlitePool, user: LocalUserId) -> CoreResult<()> {
    let now = db::now();
    write_tx(pool, async |conn| {
        let marked: Vec<ChartPaletteId> =
            sqlx::query_scalar("SELECT id FROM chart_palette WHERE is_builtin = 1")
                .fetch_all(&mut *conn)
                .await?;
        for id in marked {
            if BUILTINS.position(id).is_none() {
                sqlx::query(
                    "UPDATE chart_palette SET is_builtin = 0, updated_at = ?1 WHERE id = ?2",
                )
                .bind(now)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            }
        }
        for builtin in &BUILTINS.all {
            let key = name_key(&builtin.name);
            let clashes = names_in(conn, user)
                .await?
                .into_iter()
                .filter(|(id, name)| *id != builtin.id && *name == key);
            for (id, _) in clashes {
                let name = free_name(conn, user, &builtin.name, " (custom)").await?;
                tracing::info!(%id, "renamed a palette that has a built-in palette's name");
                sqlx::query("UPDATE chart_palette SET name = ?1, updated_at = ?2 WHERE id = ?3")
                    .bind(name)
                    .bind(now)
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
            }
            sqlx::query(
                "INSERT INTO chart_palette
                     (id, local_user_id, name, is_builtin, colors, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?5)
                 ON CONFLICT (id) DO UPDATE SET
                     local_user_id = excluded.local_user_id,
                     name = excluded.name,
                     is_builtin = 1,
                     colors = excluded.colors,
                     updated_at = excluded.updated_at
                 WHERE chart_palette.local_user_id IS NOT excluded.local_user_id
                    OR chart_palette.name IS NOT excluded.name
                    OR chart_palette.is_builtin = 0
                    OR chart_palette.colors IS NOT excluded.colors",
            )
            .bind(builtin.id)
            .bind(user)
            .bind(&builtin.name)
            .bind(colors_text(&builtin.colors)?)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    })
    .await
}

/// The palettes service (`palettes_*`).
#[derive(Debug, Clone)]
pub struct Palettes {
    pool: SqlitePool,
    local_user_id: LocalUserId,
    events: EventBus,
}

impl Palettes {
    pub(crate) const fn new(
        pool: SqlitePool,
        local_user_id: LocalUserId,
        events: EventBus,
    ) -> Self {
        Self {
            pool,
            local_user_id,
            events,
        }
    }

    /// Every palette of the user with its colors: the built-in ones first, then the others by name
    /// without regard to case (`palettes_list`).
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub async fn list(&self) -> CoreResult<Vec<ChartPalette>> {
        let rows: Vec<Row> = sqlx::query_as(concat!(select_row!(), " WHERE local_user_id = ?1"))
            .bind(self.local_user_id)
            .fetch_all(&self.pool)
            .await?;
        let mut palettes: Vec<ChartPalette> = rows.into_iter().map(Row::into_palette).collect();
        palettes.sort_by_cached_key(|palette| {
            let builtin_rank = BUILTINS.position(palette.id).unwrap_or(usize::MAX);
            (builtin_rank, name_key(&palette.name), palette.id)
        });
        Ok(palettes)
    }

    /// The palette the charts use now (`palettes_active`).
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub async fn active(&self) -> CoreResult<ActivePalette> {
        let mut conn = self.pool.acquire().await?;
        let selected_id = selected_in(&mut conn, self.local_user_id).await?;
        // The foreign key keeps the picked palette in the table, and the seed the default one.
        let id = selected_id.unwrap_or(BUILTINS.default().id);
        let row = load_row(&mut conn, self.local_user_id, id).await?;
        Ok(ActivePalette {
            selected_id,
            palette: row.into_palette(),
        })
    }

    /// Emits `palettes-changed` with the palette in use as it is now. Call it after the commit.
    pub(crate) async fn emit_changed(&self) {
        match self.active().await {
            Ok(active) => self.events.emit(PalettesChanged {
                active_id: active.palette.id,
            }),
            Err(error) => {
                tracing::warn!(code = %error.code(), %error, "cannot read the palette in use");
            }
        }
    }

    /// Picks the palette of the charts, or with `None` the default (`palettes_set_active`). Emits
    /// `palettes-changed` when the choice changes.
    ///
    /// # Errors
    ///
    /// `palette.not_found` if the user has no such palette.
    pub async fn set_active(&self, id: Option<ChartPaletteId>) -> CoreResult<()> {
        let user = self.local_user_id;
        let changed = write_tx(&self.pool, async |conn| {
            if let Some(id) = id {
                load_row(conn, user, id).await?;
            }
            if selected_in(conn, user).await? == id {
                return Ok(false);
            }
            sqlx::query("UPDATE local_users SET active_chart_palette_id = ?1 WHERE id = ?2")
                .bind(id)
                .bind(user)
                .execute(&mut *conn)
                .await?;
            Ok(true)
        })
        .await?;
        if changed {
            self.emit_changed().await;
        }
        Ok(())
    }

    /// Copies a palette, built-in or not, as a new palette of the user (`palettes_duplicate`).
    /// Without a name, the copy is called "`<name>` (copy)", or "`<name>` (copy) (2)" and so on.
    ///
    /// # Errors
    ///
    /// - `palette.not_found`
    /// - `validation.invalid` (field `name`) for a bad name; also when the user has
    ///   [`MAX_CUSTOM_PALETTES`] palettes
    /// - `palette.conflict` if the name is taken
    pub async fn duplicate(
        &self,
        id: ChartPaletteId,
        name: Option<&str>,
    ) -> CoreResult<ChartPalette> {
        let name = name.map(checked_name).transpose()?;
        let user = self.local_user_id;
        let copy = write_tx(&self.pool, async |conn| {
            let source = load_row(conn, user, id).await?.into_palette();
            reject_over_cap(conn, user).await?;
            let name = match name {
                Some(name) => {
                    reject_taken_name(conn, user, &name, None).await?;
                    name
                }
                None => free_name(conn, user, &source.name, " (copy)").await?,
            };
            let now = db::now();
            let copy = ChartPalette {
                id: ChartPaletteId::generate(),
                name,
                is_builtin: false,
                colors: source.colors,
                created_at: now,
                updated_at: now,
            };
            sqlx::query(
                "INSERT INTO chart_palette
                     (id, local_user_id, name, is_builtin, colors, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6)",
            )
            .bind(copy.id)
            .bind(user)
            .bind(&copy.name)
            .bind(colors_text(&copy.colors)?)
            .bind(copy.created_at)
            .bind(copy.updated_at)
            .execute(&mut *conn)
            .await?;
            Ok(copy)
        })
        .await?;
        self.emit_changed().await;
        Ok(copy)
    }

    /// Changes the name, the colors or both of a palette of the user (`palettes_update`). A patch
    /// that changes nothing writes nothing.
    ///
    /// # Errors
    ///
    /// - `palette.not_found`, `palette.read_only` for a built-in palette
    /// - `validation.invalid` (field `name` or `colors`)
    /// - `palette.conflict` if the name is taken
    pub async fn update(
        &self,
        id: ChartPaletteId,
        patch: PalettePatch,
    ) -> CoreResult<ChartPalette> {
        let name = patch.name.as_deref().map(checked_name).transpose()?;
        let colors = patch
            .colors
            .as_deref()
            .map(checked_colors)
            .transpose()?
            .map(|colors| colors_text(&colors))
            .transpose()?;
        let user = self.local_user_id;
        let (palette, changed) = write_tx(&self.pool, async |conn| {
            let row = load_row(conn, user, id).await?;
            if row.is_builtin {
                return Err(read_only(id));
            }
            if let Some(name) = &name {
                reject_taken_name(conn, user, name, Some(id)).await?;
            }
            let changed = name.as_ref().is_some_and(|name| *name != row.name)
                || colors.as_ref().is_some_and(|colors| *colors != row.colors);
            if !changed {
                return Ok((row.into_palette(), false));
            }
            sqlx::query(
                "UPDATE chart_palette
                 SET name = coalesce(?1, name), colors = coalesce(?2, colors), updated_at = ?3
                 WHERE id = ?4",
            )
            .bind(name.as_deref())
            .bind(colors.as_deref())
            // Always later than the stored time, also when the clock moved back: a later change must
            // not look like an older one.
            .bind(db::now().max(row.updated_at.saturating_add(1)))
            .bind(id)
            .execute(&mut *conn)
            .await?;
            Ok((load_row(conn, user, id).await?.into_palette(), true))
        })
        .await?;
        if changed {
            self.emit_changed().await;
        }
        Ok(palette)
    }

    /// Deletes a palette of the user (`palettes_delete`). Deleting the palette in use goes back to
    /// the default one.
    ///
    /// # Errors
    ///
    /// `palette.not_found`, or `palette.read_only` for a built-in palette.
    pub async fn delete(&self, id: ChartPaletteId) -> CoreResult<()> {
        let user = self.local_user_id;
        write_tx(&self.pool, async |conn| {
            if load_row(conn, user, id).await?.is_builtin {
                return Err(read_only(id));
            }
            // The foreign key sets the palette in use to NULL if it was this one.
            sqlx::query("DELETE FROM chart_palette WHERE id = ?1")
                .bind(id)
                .execute(&mut *conn)
                .await?;
            Ok(())
        })
        .await?;
        self.emit_changed().await;
        Ok(())
    }
}
