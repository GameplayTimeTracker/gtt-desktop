//! Icons and hero images: where they come from, how they are checked, where they are kept
//! (docs/architecture/desktop.md § Assets, [ADR 0020]).
//!
//! - **Sources.** SteamGridDB through the [`SgdbSource`] trait ([`RefreshMode::SgdbFull`]), the
//!   game's executable or the icon hint of its shortcut ([`RefreshMode::IconFromExe`]), a hero made
//!   from the icon ([`RefreshMode::HeroFromIcon`], [`hero::generate`]), or a file the user picks in a
//!   native picker opened from Rust ([`Assets::set_custom_from_file`], [ADR 0014]).
//! - **Untrusted bytes.** Every image is decoded with limits and re-encoded as PNG ([`decode`]),
//!   on the blocking thread pool, [`MAX_DECODES`] at a time ([`Assets::decoding`]). PE files are
//!   read in parts ([`pe`]).
//! - **SteamGridDB** ([`remote`]): the two sources, the pace of their calls ([`pace`]), the queue
//!   of the previews ([`previews`]) and the disk cache of downloads ([`cache`]) ([ADR 0100]).
//! - **Picked images.** `game` says for each kind which SteamGridDB asset the image is, and whether
//!   the user picked it. [`Origin`] carries both to the one place that writes them. A SteamGridDB
//!   refresh keeps a picked image; [`Assets::use_best`] and [`Assets::clear`] drop the pick.
//! - **Storage.** [`ImageStore`]: versioned file names, atomic writes, old versions removed after
//!   the database points to the new one. `game.icon_path` and `game.hero_path` are relative to the
//!   images root.
//! - **One writer per game.** Every change to a game's images holds that game's lock from the first
//!   read to the event, so two refreshes of one game never interleave their writes. Other games
//!   and other commands are not blocked: network calls are async, and decoding runs on the
//!   blocking pool.
//! - **Events.** Each written or removed image emits `assets-changed { game_id }` after the
//!   database change. A change of `sgdb_id` emits `games-changed`.
//! - **Identity.** A refresh that finds the game on SteamGridDB by its name uses the top result's
//!   images but does not store `sgdb_id`. Only [`Assets::set_sgdb_id`], from an explicit pick by
//!   the user, sets it ([ADR 0005], [ADR 0020]).
//!
//! [ADR 0005]: ../../../docs/decisions/0005-sgdb-game-identity.md
//! [ADR 0014]: ../../../docs/decisions/0014-file-paths-from-native-pickers.md
//! [ADR 0020]: ../../../docs/decisions/0020-sgdb-images-and-game-identity.md
//! [ADR 0100]: ../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

mod cache;
pub mod decode;
pub mod hero;
mod local;
mod pace;
mod pe;
mod previews;
mod remote;
mod store;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sgdb::SgdbError;
use sqlx::SqlitePool;
use tokio::sync::{Mutex, OwnedMutexGuard, Semaphore};

use self::decode::Format;
use self::local::IconSource;
pub use self::previews::SgdbPreview;
use self::remote::Remote;
pub use self::remote::{MAX_CHOICES, SgdbChoice};
pub use self::store::ImageStore;
use crate::cloud::Cloud;
use crate::db;
use crate::error::{CoreError, CoreResult, Entity};
use crate::events::{AssetsChanged, EventBus, GamesChanged};
use crate::ids::GameId;
use crate::launcher::confirmation_hash;
use crate::model::LaunchKind;
use crate::secrets::Secrets;
use crate::settings::{self, Settings};
use crate::shortcuts::IconHint;

/// The fields of a default executable config that its confirmation covers.
#[derive(sqlx::FromRow)]
struct DefaultExecutable {
    target: String,
    launch_arguments: Option<String>,
    working_directory: Option<String>,
    confirmed_hash: Option<Vec<u8>>,
}

/// The most search results returned to the UI.
pub const MAX_SGDB_CANDIDATES: usize = 20;

/// The most images that are decoded at once, over the whole pipeline. A hostile image of 8192×8192
/// pixels takes about 800 MiB while it becomes a hero, so there is one: a normal image takes some
/// milliseconds, and nobody sees that the next one waits for it.
const MAX_DECODES: usize = 1;

/// The most images that are on their way into the store at once: each one from before its bytes are
/// read or downloaded (at most 20 MiB) until they are decoded and written. Everything that waits
/// holds a few bytes only, however many games a page refreshes at once.
const MAX_STORES: usize = 4;

/// An icon or a hero image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ImageKind {
    /// The square icon on the library card and the game header.
    Icon,
    /// The wide banner at the top of the game page.
    Hero,
}

impl ImageKind {
    /// The name in file names and in the API.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Icon => "icon",
            Self::Hero => "hero",
        }
    }

    const fn sgdb(self) -> sgdb::AssetKind {
        match self {
            Self::Icon => sgdb::AssetKind::Icon,
            Self::Hero => sgdb::AssetKind::Hero,
        }
    }

    /// Both kinds, the icon first.
    pub(crate) const BOTH: [Self; 2] = [Self::Icon, Self::Hero];
}

impl From<sgdb::AssetKind> for ImageKind {
    fn from(kind: sgdb::AssetKind) -> Self {
        match kind {
            sgdb::AssetKind::Icon => Self::Icon,
            sgdb::AssetKind::Hero => Self::Hero,
        }
    }
}

/// What `assets_refresh` fetches (v2's `Full SGDB`, `Hero Local` and `Icon Local`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RefreshMode {
    /// Icon and hero from SteamGridDB: by `game.sgdb_id` if set, else the top search result for
    /// the game's name. Needs the cloud proxy or the user's API key. An image that the user
    /// picked is kept.
    SgdbFull,
    /// A hero made from the game's current icon. It counts as picked.
    HeroFromIcon,
    /// The icon of the game's shortcut icon hint, or of its default launch config's executable.
    /// It counts as picked.
    IconFromExe,
}

/// What a refresh did with the image of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ImageOutcome {
    /// The game has a new image.
    Updated,
    /// The game already shows the best image. Nothing was downloaded or written.
    Unchanged,
    /// The user picked the image, so it stays.
    Kept,
    /// SteamGridDB has no image of this kind, or does not know the game.
    NotFound,
    /// The image could not be fetched or used. The old one stays.
    Failed,
}

/// What a refresh did, for each kind. `None`: the refresh is not about this kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, specta::Type)]
pub struct RefreshOutcome {
    pub icon: Option<ImageOutcome>,
    pub hero: Option<ImageOutcome>,
}

impl RefreshOutcome {
    const fn get(self, kind: ImageKind) -> Option<ImageOutcome> {
        match kind {
            ImageKind::Icon => self.icon,
            ImageKind::Hero => self.hero,
        }
    }

    const fn set(&mut self, kind: ImageKind, outcome: ImageOutcome) {
        match kind {
            ImageKind::Icon => self.icon = Some(outcome),
            ImageKind::Hero => self.hero = Some(outcome),
        }
    }

    /// Whether the game shows an image of `kind` after this.
    const fn shows(self, kind: ImageKind) -> bool {
        matches!(
            self.get(kind),
            Some(ImageOutcome::Updated | ImageOutcome::Unchanged | ImageOutcome::Kept)
        )
    }
}

/// Where a new image of a game comes from: what `game` keeps about it ([ADR 0100] § 4).
///
/// [ADR 0100]: ../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Origin {
    /// The SteamGridDB asset, or `None` for an image from this computer.
    asset_id: Option<i64>,
    /// Whether the user picked the image. A SteamGridDB refresh keeps it then.
    picked: bool,
}

impl Origin {
    /// An image from this computer.
    const fn local(picked: bool) -> Self {
        Self {
            asset_id: None,
            picked,
        }
    }

    fn sgdb(asset_id: u64, picked: bool) -> Self {
        Self {
            asset_id: i64::try_from(asset_id).ok(),
            picked,
        }
    }
}

/// A stored image, for an export ([`Assets::stored_image`]).
#[derive(Debug)]
pub(crate) enum StoredImage {
    /// The game has no image of this kind.
    None,
    /// The game has one, but its file is gone, damaged or too large.
    Unreadable,
    Png {
        bytes: Vec<u8>,
        picked: bool,
        sgdb_asset_id: Option<i64>,
    },
}

/// Which SteamGridDB sources the desktop has (`assets_sgdb_available`): the game page shows its
/// SGDB refresh and match section when either is `true`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SgdbAvailable {
    /// The user stored an API key.
    pub key: bool,
    /// The cloud account is `active` and its server has the SGDB proxy on.
    pub proxy: bool,
}

impl SgdbAvailable {
    /// Whether SGDB can be asked at all.
    #[must_use]
    pub const fn any(self) -> bool {
        self.key || self.proxy
    }
}

/// A SteamGridDB search result, for the user to pick the game's identity from. Never holds the
/// key or a URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SgdbCandidate {
    /// The SGDB game ID: the value of `game.sgdb_id` if the user picks it.
    pub id: u64,
    /// SGDB's name for the game, without control characters.
    pub name: String,
    /// The release year (UTC), if SGDB has a release date.
    pub year: Option<i32>,
    /// True if SGDB's moderators verified the entry.
    pub verified: bool,
}

/// What the pipeline reads of a game.
#[derive(Debug, sqlx::FromRow)]
struct GameRow {
    name: String,
    sgdb_id: Option<i64>,
    icon_path: Option<String>,
    hero_path: Option<String>,
    icon_source: Option<String>,
    icon_sgdb_asset_id: Option<i64>,
    icon_picked: bool,
    hero_sgdb_asset_id: Option<i64>,
    hero_picked: bool,
}

impl GameRow {
    fn sgdb_id(&self) -> Option<u64> {
        self.sgdb_id.and_then(|id| u64::try_from(id).ok())
    }

    fn path(&self, kind: ImageKind) -> Option<&str> {
        match kind {
            ImageKind::Icon => self.icon_path.as_deref(),
            ImageKind::Hero => self.hero_path.as_deref(),
        }
    }

    const fn asset_id(&self, kind: ImageKind) -> Option<i64> {
        match kind {
            ImageKind::Icon => self.icon_sgdb_asset_id,
            ImageKind::Hero => self.hero_sgdb_asset_id,
        }
    }

    const fn picked(&self, kind: ImageKind) -> bool {
        match kind {
            ImageKind::Icon => self.icon_picked,
            ImageKind::Hero => self.hero_picked,
        }
    }
}

/// Which games an operation takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// The games of the library.
    Library,
    /// Soft-deleted games too: an export and an import carry them with their images, so that a
    /// restored game has them.
    WithDeleted,
}

/// One lock per game that has an image change running.
#[derive(Debug, Default)]
struct GameLocks {
    map: std::sync::Mutex<HashMap<GameId, Arc<Mutex<()>>>>,
}

impl GameLocks {
    /// Waits for the game's lock. Locks that nobody holds or waits for are dropped from the map
    /// here, so the map holds only games with a change in flight.
    async fn lock(&self, game_id: GameId) -> OwnedMutexGuard<()> {
        let lock = {
            let mut map = self
                .map
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(map.entry(game_id).or_default())
        };
        lock.lock_owned().await
    }
}

/// The assets service (`assets_*`). Cheap to clone.
#[derive(Clone)]
pub struct Assets {
    inner: Arc<Inner>,
}

struct Inner {
    pool: SqlitePool,
    events: EventBus,
    settings: Settings,
    secrets: Secrets,
    store: Option<ImageStore>,
    locks: GameLocks,
    /// The cloud account: its server's SGDB proxy comes first for search and lookup ([ADR 0046]).
    ///
    /// [ADR 0046]: ../../../docs/decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
    cloud: Cloud,
    remote: Remote,
    /// The turns of [`Assets::decoding`].
    decodes: Arc<Semaphore>,
    /// The places of [`Assets::storing`].
    stores: Semaphore,
    /// Lets a test hold and count the decodes.
    #[cfg(test)]
    gate: tests::DecodeGate,
}

impl fmt::Debug for Assets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Assets")
            .field("store", &self.inner.store)
            .finish_non_exhaustive()
    }
}

/// Runs blocking work (file I/O) on the blocking thread pool. Decodes go through
/// [`Assets::decoding`].
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CoreResult<T> + Send + 'static,
) -> CoreResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| CoreError::Internal {
            detail: e.to_string(),
        })?
}

fn sgdb_not_found() -> CoreError {
    CoreError::Sgdb(SgdbError::NotFound)
}

impl Assets {
    pub(crate) fn new(
        pool: SqlitePool,
        events: EventBus,
        settings: Settings,
        secrets: Secrets,
        store: Option<ImageStore>,
        cloud: Cloud,
        data_folder: PathBuf,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                pool,
                events,
                settings,
                secrets,
                store,
                locks: GameLocks::default(),
                cloud,
                remote: Remote::new(data_folder),
                decodes: Arc::new(Semaphore::new(MAX_DECODES)),
                stores: Semaphore::new(MAX_STORES),
                #[cfg(test)]
                gate: tests::DecodeGate::default(),
            }),
        }
    }

    /// Runs a decode, with the resize and the encode after it, on the blocking thread pool. Every
    /// decode of the pipeline goes through here, at most [`MAX_DECODES`] at once.
    ///
    /// - The permit moves into the work: a caller that is dropped (a cancelled preview) stops
    ///   waiting, but the decode runs on, and its memory counts until it ends.
    /// - The wait for the permit is async and first come, first served, so callers that wait hold
    ///   no thread of the pool.
    /// - No deadlock: `work` gets no permit and waits for nothing but the disk. A game's lock is
    ///   taken before the permit, never by `work`. Read files that the user or a shortcut named
    ///   before this call: a slow disk would hold up every other image.
    async fn decoding<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> CoreResult<T> + Send + 'static,
    ) -> CoreResult<T> {
        let permit = Arc::clone(&self.inner.decodes)
            .acquire_owned()
            .await
            .map_err(|e| CoreError::Internal {
                detail: e.to_string(),
            })?;
        #[cfg(test)]
        let gate = self.inner.gate.clone();
        blocking(move || {
            let _permit = permit;
            #[cfg(test)]
            let _running = gate.enter();
            work()
        })
        .await
    }

    /// A place for one image that a page can ask for, for as long as this holds its bytes: take it
    /// before the read or the download, and keep it until the image is saved. At most
    /// [`MAX_STORES`], first come, first served.
    ///
    /// No deadlock: the order is a game's lock, a place, a decode. Who holds a place waits for a
    /// call's turn, the network, the decode or the disk, each with an end, and never for a game's
    /// lock or a second place. The previews take no place (their queue is their limit), and neither
    /// do an import and a file from the picker, which hold one image at a time.
    async fn storing(&self) -> CoreResult<tokio::sync::SemaphorePermit<'_>> {
        self.inner
            .stores
            .acquire()
            .await
            .map_err(|e| CoreError::Internal {
                detail: e.to_string(),
            })
    }

    /// Holds a game's lock, as a change of its images does.
    #[cfg(test)]
    pub(crate) async fn hold_game(&self, game_id: GameId) -> OwnedMutexGuard<()> {
        self.inner.locks.lock(game_id).await
    }

    /// The image store, or `None` for a core opened without an images root (most tests).
    #[must_use]
    pub fn store(&self) -> Option<&ImageStore> {
        self.inner.store.as_ref()
    }

    fn require_store(&self) -> CoreResult<ImageStore> {
        self.inner.store.clone().ok_or_else(|| CoreError::Internal {
            detail: "the core has no images folder".to_owned(),
        })
    }

    async fn game_row(&self, game_id: GameId) -> CoreResult<GameRow> {
        self.row_of(game_id, Scope::Library).await
    }

    async fn row_of(&self, game_id: GameId, scope: Scope) -> CoreResult<GameRow> {
        sqlx::query_as(
            "SELECT name, sgdb_id, icon_path, hero_path, icon_source, icon_sgdb_asset_id,
                    icon_picked, hero_sgdb_asset_id, hero_picked
             FROM game WHERE id = ?1 AND (is_deleted = 0 OR ?2)",
        )
        .bind(game_id)
        .bind(scope == Scope::WithDeleted)
        .fetch_optional(&self.inner.pool)
        .await?
        .ok_or_else(|| CoreError::not_found(Entity::Game, game_id))
    }

    /// Whether the file of the game's `kind` image is there.
    async fn has_file(&self, game_id: GameId, row: &GameRow, kind: ImageKind) -> bool {
        let path = self
            .store()
            .zip(row.path(kind))
            .and_then(|(store, relative)| store.resolve(game_id, kind, relative));
        let Some(path) = path else {
            return false;
        };
        blocking(move || {
            Ok(std::fs::symlink_metadata(path).is_ok_and(|file| file.is_file() && file.len() > 0))
        })
        .await
        .unwrap_or(false)
    }

    /// Whether the game shows an image that the user picked. A pick whose file is gone keeps
    /// nothing: a refresh fills the place.
    async fn keeps(&self, game_id: GameId, row: &GameRow, kind: ImageKind) -> bool {
        row.picked(kind) && self.has_file(game_id, row, kind).await
    }

    /// Whether the game shows this SteamGridDB asset.
    async fn shows_asset(
        &self,
        game_id: GameId,
        row: &GameRow,
        kind: ImageKind,
        asset_id: u64,
    ) -> bool {
        row.asset_id(kind).and_then(|id| u64::try_from(id).ok()) == Some(asset_id)
            && self.has_file(game_id, row, kind).await
    }

    /// The default launch config's executable, if the game has one, and whether its stored
    /// confirmation matches its current fields.
    ///
    /// The page can set a config's target to any path over IPC (`launch_configs_update`), and an
    /// icon read from it ends up as pixels the page can read. So the icon is read only from a
    /// target the user chose or approved natively: picked, located, or confirmed in the
    /// launcher's dialog ([ADR 0014], [ADR 0020]). Any change over IPC voids the confirmation.
    async fn default_executable(&self, game_id: GameId) -> CoreResult<Option<(String, bool)>> {
        let row: Option<DefaultExecutable> = sqlx::query_as(
            "SELECT target, launch_arguments, working_directory, confirmed_hash
                 FROM game_launch_config
                 WHERE game_id = ?1 AND is_default = 1 AND kind = ?2",
        )
        .bind(game_id)
        .bind(LaunchKind::Executable)
        .fetch_optional(&self.inner.pool)
        .await?;
        Ok(row.map(|row| {
            let current = confirmation_hash(
                LaunchKind::Executable,
                &row.target,
                row.launch_arguments.as_deref(),
                row.working_directory.as_deref(),
            );
            let confirmed = row.confirmed_hash.as_deref() == Some(current.as_slice());
            (row.target, confirmed)
        }))
    }

    /// Fetches or makes images of a game (`assets_refresh`).
    ///
    /// # Errors
    ///
    /// - `game.not_found` if the game does not exist or is deleted
    /// - [`SgdbFull`](RefreshMode::SgdbFull): `sgdb.no_key` without the cloud proxy and without an
    ///   API key; `sgdb.not_found`
    ///   if SGDB has no game, icon or hero for it; any other `sgdb.*` code of the client;
    ///   `assets.invalid_image` if neither download could be used. With one image fetched,
    ///   unchanged, or kept next to one that was not found, the outcome says what became of each
    /// - [`IconFromExe`](RefreshMode::IconFromExe): `assets.no_image` if the game has no
    ///   executable or icon hint, its executable is not confirmed (changed over IPC and not yet
    ///   approved in the launcher's dialog), or it holds no icon; `validation.invalid` (field
    ///   `icon`) if the file is missing; `assets.invalid_image` for a damaged icon
    /// - [`HeroFromIcon`](RefreshMode::HeroFromIcon): `assets.no_image` without an icon
    pub async fn refresh(&self, game_id: GameId, mode: RefreshMode) -> CoreResult<RefreshOutcome> {
        let _lock = self.inner.locks.lock(game_id).await;
        match mode {
            RefreshMode::SgdbFull => self.sgdb_images(game_id, &ImageKind::BOTH).await,
            // The user asked for exactly this image (ADR 0097 § 1).
            RefreshMode::IconFromExe => {
                self.icon_from_exe(game_id, true).await?;
                Ok(RefreshOutcome {
                    icon: Some(ImageOutcome::Updated),
                    hero: None,
                })
            }
            RefreshMode::HeroFromIcon => {
                self.hero_from_icon(game_id, true).await?;
                Ok(RefreshOutcome {
                    icon: None,
                    hero: Some(ImageOutcome::Updated),
                })
            }
        }
    }

    /// Picks images for a game that was just added: the automatic choice of desktop.md § Assets.
    /// The one entry point of the add-game flow, for executables and shortcuts alike.
    ///
    /// 1. `hint`, the icon hint of the shortcut the game was added from (ADR 0019), is checked
    ///    as text and stored in `game.icon_source`, so that a later
    ///    [`IconFromExe`](RefreshMode::IconFromExe) refresh uses it again (ADR 0020). A hint that
    ///    fails the checks is logged and dropped; the game is still populated.
    /// 2. With `assets.prefer_sgdb` on and an SGDB source (the cloud proxy or a stored API key,
    ///    [`sgdb_available`](Self::sgdb_available)): SteamGridDB first, then the local icon (the
    ///    hint, then the default executable) and the generated hero for what SGDB did not have.
    ///    Otherwise the local icon and the generated hero first, then SGDB (with a source) for
    ///    what is still missing. So a game that starts through a URI or a wrapper, with no hint,
    ///    still gets SGDB images when a source is there. A source that fails is logged and
    ///    skipped; the game then shows the default image.
    /// 3. No image of this counts as picked. An image that the user picked in the meantime stays.
    ///
    /// # Errors
    ///
    /// `game.not_found` if the game does not exist or is deleted. Failures of a source are not
    /// errors.
    pub async fn populate_new_game(
        &self,
        game_id: GameId,
        hint: Option<&IconHint>,
    ) -> CoreResult<RefreshOutcome> {
        self.populate(game_id, hint, false).await
    }

    /// [`populate_new_game`](Self::populate_new_game) for a game of an import: only the kinds that
    /// the game does not show yet, so an image from the file stays, picked or not ([ADR 0101]).
    ///
    /// [ADR 0101]: ../../../docs/decisions/0101-export-with-images-format-version-3.md
    pub(crate) async fn fill_new_game(&self, game_id: GameId) -> CoreResult<RefreshOutcome> {
        self.populate(game_id, None, true).await
    }

    async fn populate(
        &self,
        game_id: GameId,
        hint: Option<&IconHint>,
        keep_every_image: bool,
    ) -> CoreResult<RefreshOutcome> {
        let _lock = self.inner.locks.lock(game_id).await;
        let row = self.game_row(game_id).await?;
        if let Some(hint) = hint {
            match IconSource::from_hint(hint) {
                Ok(source) => self.store_icon_source(game_id, &source).await?,
                Err(error) => {
                    tracing::info!(code = %error.code(), "ignoring the icon hint of a shortcut");
                }
            }
        }
        let prefer_sgdb = self
            .inner
            .settings
            .get(settings::ASSETS_PREFER_SGDB)
            .await
            .unwrap_or(true);
        let has_sgdb = self.sgdb_available().await.any();
        let mut outcome = RefreshOutcome::default();
        for kind in ImageKind::BOTH {
            if self.keeps(game_id, &row, kind).await
                || (keep_every_image && self.has_file(game_id, &row, kind).await)
            {
                outcome.set(kind, ImageOutcome::Kept);
            }
        }
        if prefer_sgdb && has_sgdb {
            self.try_sgdb(game_id, &mut outcome).await;
        }
        if !outcome.shows(ImageKind::Icon)
            && log_skip(
                "icon from the executable",
                self.icon_from_exe(game_id, false).await,
            )
            .is_some()
        {
            outcome.icon = Some(ImageOutcome::Updated);
        }
        if !outcome.shows(ImageKind::Hero)
            && outcome.shows(ImageKind::Icon)
            && log_skip(
                "hero from the icon",
                self.hero_from_icon(game_id, false).await,
            )
            .is_some()
        {
            outcome.hero = Some(ImageOutcome::Updated);
        }
        if !prefer_sgdb && has_sgdb {
            self.try_sgdb(game_id, &mut outcome).await;
        }
        Ok(outcome)
    }

    /// [`populate_new_game`](Self::populate_new_game) as a background task, on the current tokio
    /// runtime. Its result and any failure are logged only: the add-game call has already
    /// returned the game.
    pub fn spawn_populate_new_game(&self, game_id: GameId, hint: Option<IconHint>) {
        let assets = self.clone();
        tokio::spawn(async move {
            match assets.populate_new_game(game_id, hint.as_ref()).await {
                Ok(outcome) => tracing::debug!(game_id = %game_id, ?outcome, "new game populated"),
                Err(error) => tracing::info!(code = %error.code(), "no images for the new game"),
            }
        });
    }

    async fn store_icon_source(&self, game_id: GameId, source: &IconSource) -> CoreResult<()> {
        let updated = sqlx::query(
            "UPDATE game SET icon_source = ?2, updated_at = ?3 WHERE id = ?1 AND is_deleted = 0",
        )
        .bind(game_id)
        .bind(source.to_stored())
        .bind(db::now())
        .execute(&self.inner.pool)
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(CoreError::not_found(Entity::Game, game_id));
        }
        Ok(())
    }

    /// The SteamGridDB images of the kinds that the game does not show yet.
    async fn try_sgdb(&self, game_id: GameId, outcome: &mut RefreshOutcome) {
        let mut missing = ImageKind::BOTH.to_vec();
        missing.retain(|kind| !outcome.shows(*kind));
        if missing.is_empty() {
            return;
        }
        if let Some(got) = log_skip(
            "images from SteamGridDB",
            self.sgdb_images(game_id, &missing).await,
        ) {
            for kind in missing {
                if let Some(done) = got.get(kind) {
                    outcome.set(kind, done);
                }
            }
        }
    }

    /// Decodes an image file the user picked and stores it as the game's `kind` image
    /// (`assets_set_custom_via_picker`; the shell opens the picker and passes its result). The
    /// image counts as picked.
    ///
    /// # Errors
    ///
    /// - `game.not_found` if the game does not exist or is deleted
    /// - `validation.invalid` (field `path`) if the path fails the text checks or the file cannot
    ///   be opened
    /// - `assets.invalid_image` for a file over 20 MiB, in another format, damaged, or larger than
    ///   the decoder limits
    pub async fn set_custom_from_file(
        &self,
        game_id: GameId,
        kind: ImageKind,
        path: &str,
    ) -> CoreResult<()> {
        let _lock = self.inner.locks.lock(game_id).await;
        self.game_row(game_id).await?;
        let path = path.to_owned();
        let bytes = blocking(move || local::read_image_file(&path)).await?;
        let png = self
            .decoding(move || decode::prepare(&bytes, Format::ALL, kind))
            .await?;
        self.save(game_id, kind, png, Origin::local(true)).await
    }

    /// Imports an image of an export file as the game's `kind` image, of a soft-deleted game too:
    /// decoded with the limits of [`decode::imported`] and encoded again. With `keep`, a game that shows
    /// an image of this kind keeps it, and `load` does not run. Returns whether the image was
    /// written. `load` reads the untrusted bytes, on the blocking pool.
    ///
    /// # Errors
    ///
    /// The error of `load`, `assets.invalid_image` for bytes that are no PNG that GTT can have stored,
    /// `game.not_found`, or `internal.*`.
    pub(crate) async fn import_image(
        &self,
        game_id: GameId,
        kind: ImageKind,
        picked: bool,
        sgdb_asset_id: Option<i64>,
        keep: bool,
        load: impl FnOnce() -> CoreResult<Vec<u8>> + Send + 'static,
    ) -> CoreResult<bool> {
        let _lock = self.inner.locks.lock(game_id).await;
        let row = self.row_of(game_id, Scope::WithDeleted).await?;
        if keep && self.has_file(game_id, &row, kind).await {
            return Ok(false);
        }
        let bytes = blocking(load).await?;
        let png = self
            .decoding(move || decode::imported(&bytes, kind))
            .await?;
        let origin = Origin {
            asset_id: sgdb_asset_id,
            picked,
        };
        self.save_in(game_id, kind, png, origin, Scope::WithDeleted)
            .await?;
        Ok(true)
    }

    /// The game's `kind` image as the store has it, of a soft-deleted game too, for an export.
    /// Takes no lock: a refresh can hold it for as long as the network takes.
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub(crate) async fn stored_image(
        &self,
        game_id: GameId,
        kind: ImageKind,
        max_bytes: u64,
    ) -> CoreResult<StoredImage> {
        let mut last_path = None;
        loop {
            let row = match self.row_of(game_id, Scope::WithDeleted).await {
                Ok(row) => row,
                Err(CoreError::NotFound { .. }) => return Ok(StoredImage::None),
                Err(error) => return Err(error),
            };
            let Some(path) = row.path(kind).map(str::to_owned) else {
                return Ok(StoredImage::None);
            };
            // An image that was replaced after the row was read is gone: the row names the new
            // one now. The same path again means that the file itself is the problem.
            if last_path.as_ref() == Some(&path) {
                return Ok(StoredImage::Unreadable);
            }
            let store = self.require_store()?;
            let relative = path.clone();
            let read =
                blocking(move || Ok(store.read_checked(game_id, kind, &relative, max_bytes)?))
                    .await;
            match read {
                Ok(bytes) => {
                    return Ok(StoredImage::Png {
                        bytes,
                        picked: row.picked(kind),
                        sgdb_asset_id: row.asset_id(kind),
                    });
                }
                Err(error) => {
                    tracing::info!(
                        %game_id, kind = kind.as_str(), code = %error.code(),
                        "cannot read a stored image"
                    );
                    last_path = Some(path);
                }
            }
        }
    }

    /// Removes the game's `kind` image (`assets_clear`), and with it the pick, so the next
    /// SteamGridDB refresh fills the place. The UI then shows its default: the initial tile for an
    /// icon, the theme's card background for a hero.
    ///
    /// # Errors
    ///
    /// `game.not_found` if the game does not exist or is deleted.
    pub async fn clear(&self, game_id: GameId, kind: ImageKind) -> CoreResult<()> {
        let _lock = self.inner.locks.lock(game_id).await;
        let sql = match kind {
            ImageKind::Icon => {
                "UPDATE game SET icon_path = NULL, icon_sgdb_asset_id = NULL, icon_picked = 0,
                                 updated_at = ?2
                 WHERE id = ?1 AND is_deleted = 0"
            }
            ImageKind::Hero => {
                "UPDATE game SET hero_path = NULL, hero_sgdb_asset_id = NULL, hero_picked = 0,
                                 updated_at = ?2
                 WHERE id = ?1 AND is_deleted = 0"
            }
        };
        let updated = sqlx::query(sql)
            .bind(game_id)
            .bind(db::now())
            .execute(&self.inner.pool)
            .await?
            .rows_affected();
        if updated == 0 {
            return Err(CoreError::not_found(Entity::Game, game_id));
        }
        self.prune_to_database(game_id, kind).await;
        tracing::debug!(game_id = %game_id, kind = kind.as_str(), "image removed");
        self.inner.events.emit(AssetsChanged { game_id });
        Ok(())
    }

    /// Sets or removes the game's SteamGridDB ID (`assets_set_sgdb_id`), from the user's explicit
    /// pick. It is the game's identity for shared stats later ([ADR 0005]): the UI warns that a
    /// wrong pick attaches the game to the wrong stats. Images are not fetched here; the UI calls
    /// `assets_refresh` afterwards if it wants them. Emits `games-changed`.
    ///
    /// When the ID changes and the game is mapped for a cloud account that takes changes, the
    /// same transaction writes `game.resolve` to the sync outbox, so the server remaps the game
    /// ([ADR 0045] § When the desktop resolves). An unmapped game gets no row.
    ///
    /// [ADR 0005]: ../../../docs/decisions/0005-sgdb-game-identity.md
    /// [ADR 0045]: ../../../docs/decisions/0045-game-identity-and-mapping.md
    ///
    /// # Errors
    ///
    /// - `validation.invalid` (field `sgdb_id`) for 0 or a value above 2^63 − 1
    /// - `game.not_found` if the game does not exist or is deleted
    /// - `game.conflict` if another game (also a deleted one) has this ID; `details.id` names it
    pub async fn set_sgdb_id(&self, game_id: GameId, sgdb_id: Option<u64>) -> CoreResult<()> {
        let value = sgdb_id
            .map(|id| {
                i64::try_from(id)
                    .ok()
                    .filter(|id| *id > 0)
                    .ok_or_else(|| CoreError::invalid_field("sgdb_id", "Not a SteamGridDB game ID"))
            })
            .transpose()?;
        crate::games::write_tx(&self.inner.pool, async |conn| {
            if let Some(value) = value {
                let other: Option<(GameId, String)> = sqlx::query_as(
                    "SELECT id, name FROM game WHERE sgdb_id = ?1 AND id != ?2 LIMIT 1",
                )
                .bind(value)
                .bind(game_id)
                .fetch_optional(&mut *conn)
                .await?;
                if let Some((other, name)) = other {
                    return Err(CoreError::conflict(
                        Entity::Game,
                        other,
                        format!("\"{name}\" is already this SteamGridDB game"),
                    ));
                }
            }
            let before: Option<Option<i64>> =
                sqlx::query_scalar("SELECT sgdb_id FROM game WHERE id = ?1 AND is_deleted = 0")
                    .bind(game_id)
                    .fetch_optional(&mut *conn)
                    .await?;
            let Some(before) = before else {
                return Err(CoreError::not_found(Entity::Game, game_id));
            };
            let now = db::now();
            sqlx::query("UPDATE game SET sgdb_id = ?2, updated_at = ?3 WHERE id = ?1")
                .bind(game_id)
                .bind(value)
                .bind(now)
                .execute(&mut *conn)
                .await?;
            // The game is resolved again, mapped or not, so the server (re)maps it (ADR 0045).
            if before != value {
                crate::cloud::outbox::game_sgdb_id_changed(conn, game_id, now).await?;
            }
            Ok(())
        })
        .await?;
        tracing::info!(game_id = %game_id, set = value.is_some(), "SteamGridDB ID changed");
        self.inner.events.outbox_written();
        self.inner.events.emit(GamesChanged {
            game_ids: vec![game_id],
        });
        Ok(())
    }

    /// The icon of the game's stored icon hint, else of its default executable if that is
    /// confirmed ([`default_executable`](Self::default_executable)). Call it with the game's lock
    /// held. The hint comes only from a shortcut the user picked natively; no IPC command sets it.
    async fn icon_from_exe(&self, game_id: GameId, picked: bool) -> CoreResult<()> {
        let row = self.game_row(game_id).await?;
        let mut sources: Vec<IconSource> = row
            .icon_source
            .as_deref()
            .and_then(IconSource::from_stored)
            .into_iter()
            .collect();
        match self.default_executable(game_id).await? {
            Some((target, true)) => sources.push(IconSource::File {
                path: target,
                index: 0,
            }),
            Some((_, false)) if sources.is_empty() => {
                tracing::debug!(%game_id, "not reading an unconfirmed launch target for an icon");
                return Err(CoreError::NoImage {
                    reason: "The game's program is not confirmed yet: start it once with Play, \
                             then try again",
                });
            }
            Some((_, false)) | None => {}
        }
        let _place = self.storing().await?;
        let png = self.first_icon(sources).await?;
        self.save(game_id, ImageKind::Icon, png, Origin::local(picked))
            .await
    }

    /// The first icon that one of `sources` gives, in order, as a PNG to store. An error of a
    /// source is logged and the next is tried; if none gives one, the error of the first source is
    /// returned, or `assets.no_image` without a source.
    async fn first_icon(&self, sources: Vec<IconSource>) -> CoreResult<Vec<u8>> {
        let mut first_error = None;
        for source in sources {
            let icon = match blocking(move || local::read_icon(&source)).await {
                Ok(bytes) => {
                    self.decoding(move || decode::finish(bytes.decode()?, ImageKind::Icon))
                        .await
                }
                Err(error) => Err(error),
            };
            match icon {
                Ok(png) => return Ok(png),
                Err(error) => {
                    tracing::debug!(code = %error.code(), "a local icon source gave no icon");
                    first_error.get_or_insert(error);
                }
            }
        }
        Err(first_error.unwrap_or(CoreError::NoImage {
            reason: "The game has no program file or icon to read",
        }))
    }

    /// A hero made from the game's current icon. Call it with the game's lock held.
    async fn hero_from_icon(&self, game_id: GameId, picked: bool) -> CoreResult<()> {
        let row = self.game_row(game_id).await?;
        let store = self.require_store()?;
        let path = row
            .icon_path
            .as_deref()
            .and_then(|relative| store.resolve(game_id, ImageKind::Icon, relative))
            .ok_or(CoreError::NoImage {
                reason: "The game has no icon to make a hero image from",
            })?;
        let _place = self.storing().await?;
        let bytes = blocking(move || Ok(store.read(&path)?)).await?;
        let png = self
            .decoding(move || {
                // The core wrote this file, but it is read back from disk: the same limits apply.
                let icon = decode::decode(&bytes, &[Format::Png])?;
                decode::finish(hero::generate(&icon), ImageKind::Hero)
            })
            .await?;
        self.save(game_id, ImageKind::Hero, png, Origin::local(picked))
            .await
    }

    /// Writes a PNG as the game's `kind` image, points the database at it, removes the old
    /// version and emits `assets-changed`. Call it with the game's lock held.
    async fn save(
        &self,
        game_id: GameId,
        kind: ImageKind,
        png: Vec<u8>,
        origin: Origin,
    ) -> CoreResult<()> {
        self.save_in(game_id, kind, png, origin, Scope::Library)
            .await
    }

    async fn save_in(
        &self,
        game_id: GameId,
        kind: ImageKind,
        png: Vec<u8>,
        origin: Origin,
        scope: Scope,
    ) -> CoreResult<()> {
        let store = self.require_store()?;
        let relative = blocking(move || Ok(store.write(game_id, kind, &png)?)).await?;
        let sql = match kind {
            ImageKind::Icon => {
                "UPDATE game SET icon_path = ?2, updated_at = ?3, icon_sgdb_asset_id = ?4,
                                 icon_picked = ?5
                 WHERE id = ?1 AND (is_deleted = 0 OR ?6)"
            }
            ImageKind::Hero => {
                "UPDATE game SET hero_path = ?2, updated_at = ?3, hero_sgdb_asset_id = ?4,
                                 hero_picked = ?5
                 WHERE id = ?1 AND (is_deleted = 0 OR ?6)"
            }
        };
        let updated = sqlx::query(sql)
            .bind(game_id)
            .bind(&relative)
            .bind(db::now())
            .bind(origin.asset_id)
            .bind(origin.picked)
            .bind(scope == Scope::WithDeleted)
            .execute(&self.inner.pool)
            .await;
        // Whatever happened, the folder ends up with only the file the database names.
        self.prune_to_database(game_id, kind).await;
        if updated?.rows_affected() == 0 {
            return Err(CoreError::not_found(Entity::Game, game_id));
        }
        tracing::debug!(game_id = %game_id, kind = kind.as_str(), "image stored");
        self.inner.events.emit(AssetsChanged { game_id });
        Ok(())
    }

    /// Changes only whether the user picked the game's `kind` image. Call it with the game's lock
    /// held, for a game that has the image.
    async fn set_picked(&self, game_id: GameId, kind: ImageKind, picked: bool) -> CoreResult<()> {
        let sql = match kind {
            ImageKind::Icon => {
                "UPDATE game SET icon_picked = ?2, updated_at = ?3
                 WHERE id = ?1 AND is_deleted = 0"
            }
            ImageKind::Hero => {
                "UPDATE game SET hero_picked = ?2, updated_at = ?3
                 WHERE id = ?1 AND is_deleted = 0"
            }
        };
        let updated = sqlx::query(sql)
            .bind(game_id)
            .bind(picked)
            .bind(db::now())
            .execute(&self.inner.pool)
            .await?
            .rows_affected();
        if updated == 0 {
            return Err(CoreError::not_found(Entity::Game, game_id));
        }
        self.inner.events.emit(AssetsChanged { game_id });
        Ok(())
    }

    /// Removes the game's `kind` files except the one the database names (deleted games too, so a
    /// restored game keeps its image). Failures are logged: an extra file costs disk space only.
    async fn prune_to_database(&self, game_id: GameId, kind: ImageKind) {
        let Some(store) = self.inner.store.clone() else {
            return;
        };
        let sql = match kind {
            ImageKind::Icon => "SELECT icon_path FROM game WHERE id = ?1",
            ImageKind::Hero => "SELECT hero_path FROM game WHERE id = ?1",
        };
        let current: Result<Option<Option<String>>, _> = sqlx::query_scalar(sql)
            .bind(game_id)
            .fetch_optional(&self.inner.pool)
            .await;
        let current = match current {
            Ok(current) => current.flatten(),
            Err(error) => {
                // Without the current name, removing could hit the file in use.
                tracing::warn!(%error, "cannot read the image path; old images stay");
                return;
            }
        };
        let keep = current
            .as_deref()
            .and_then(store::parse_relative)
            .filter(|(dir, file_kind, _)| *dir == game_id.to_string() && *file_kind == kind)
            .map(|(_, _, name)| name.to_owned());
        let result = blocking(move || Ok(store.prune(game_id, kind, keep.as_deref())?)).await;
        if let Err(error) = result {
            tracing::warn!(code = %error.code(), "cannot remove old images");
        }
    }
}

/// The value of a source that worked; a failure is logged with its code and gives `None`.
fn log_skip<T>(what: &str, result: CoreResult<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::info!(code = %error.code(), what, "skipped an image source");
            None
        }
    }
}

fn candidate(game: sgdb::Game) -> SgdbCandidate {
    SgdbCandidate {
        id: game.id,
        name: game.name,
        year: game.release_date.map(year_of),
        verified: game.verified,
    }
}

/// The UTC year of a Unix time in seconds (Howard Hinnant's `civil_from_days`).
fn year_of(seconds: i64) -> i32 {
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    i32::try_from(year).unwrap_or(if year < 0 { i32::MIN } else { i32::MAX })
}
