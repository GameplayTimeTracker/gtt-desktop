//! Everything that asks SteamGridDB: the search, the asset lists, the previews, the choices and
//! the images of a game ([ADR 0020], [ADR 0090], [ADR 0100]).
//!
//! - **Two sources**, in this order: the cloud account's proxy ([`Via::Proxy`]), then the user's
//!   own key ([`Via::Key`]). An asset has the same ID in both, but their lists differ: the proxy
//!   has no ICO, and only it has JPEG and WebP icons. So a list is kept for the source it came
//!   from, and an image is downloaded from the source whose list names it.
//! - **A source answers for itself only** ([`SourceId`]). The proxy of another server is another
//!   source, and so is the same one after a new pairing: lists, cached images and pauses do not
//!   pass from one to the next, so a hostile server cannot leave a wrong picture behind.
//! - **Every call has a pace** ([`Pace`]): [`turn`](Assets::turn) before a call,
//!   [`noted`](Assets::noted) after it.
//! - **Asset lists** stay in memory for [`LIST_AGE`], at most [`MAX_LISTS`] of them, each with
//!   its best [`MAX_CHOICES`] assets, best first.
//! - **Images** come from the disk cache ([`DiskCache`]) when it has them. A cached file is as
//!   untrusted as a download: it is decoded with the same limits, and one that fails is deleted
//!   and downloaded again. Reading the file waits for nothing; only the decode takes a turn
//!   ([`Assets::decoding`]).
//!
//! [ADR 0020]: ../../../../docs/decisions/0020-sgdb-images-and-game-identity.md
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
//! [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use sgdb::{Asset, SgdbError, SgdbSource};
use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::cache::{DiskCache, Owner};
use super::decode::{self, Format, Picture};
use super::pace::{LONG_PAUSE, Pace};
use super::previews::{self, Loader, PreviewKey, Previews, SgdbPreview, Step};
use super::{
    Assets, GameRow, ImageKind, ImageOutcome, MAX_SGDB_CANDIDATES, Origin, RefreshOutcome,
    SgdbAvailable, SgdbCandidate, blocking, candidate, sgdb_not_found,
};
use crate::cloud::{CloudSgdb, ServerUrl};
use crate::error::{CoreError, CoreResult};
use crate::ids::GameId;

/// The most assets of a list that are kept and shown.
pub const MAX_CHOICES: usize = 30;

/// How long an asset list is used again.
const LIST_AGE: Duration = Duration::from_secs(10 * 60);

/// The most asset lists in memory.
const MAX_LISTS: usize = 200;

/// The longest wait of an action for its call, when it is first in line and there is no second
/// source ([`LONG_PAUSE`] with one). After a refusal with a longer pause the action fails at once.
const WAIT: Duration = Duration::from_secs(15);

/// The most `assets_sgdb_choices` that run at once. A dialog needs two.
const MAX_CHOICE_CALLS: usize = 8;

/// Where an answer of SteamGridDB comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Via {
    /// The SGDB proxy of the cloud account's server.
    Proxy,
    /// SteamGridDB itself, with the user's own key.
    Key,
}

impl Via {
    pub(super) const ALL: [Self; 2] = [Self::Proxy, Self::Key];

    /// The formats that an image of `kind` may have.
    fn formats(self, kind: ImageKind) -> Vec<Format> {
        let formats = match self {
            Self::Proxy => crate::cloud::proxy::proxy_formats(kind.sgdb()),
            Self::Key => kind.sgdb().allowed_formats(),
        };
        formats.iter().map(|&format| Format::from(format)).collect()
    }
}

/// Whose word an answer is: the source, and for the proxy its server and the pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SourceId {
    owner: Owner,
    /// [`Cloud::pairings`](crate::cloud::Cloud::pairings) from before the address was read. 0 for
    /// the key.
    pairing: u64,
}

impl SourceId {
    const KEY: Self = Self {
        owner: Owner::Key,
        pairing: 0,
    };

    const fn via(self) -> Via {
        match self.owner {
            Owner::Key => Via::Key,
            Owner::Proxy(_) => Via::Proxy,
        }
    }
}

/// A source to call.
struct Source {
    id: SourceId,
    client: Arc<dyn SgdbSource>,
}

/// An asset list and the source that gave it.
struct AssetList {
    from: SourceId,
    assets: Arc<[Asset]>,
}

/// One image to choose from (`assets_sgdb_choices`). Never a URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct SgdbChoice {
    /// The SteamGridDB asset ID, for `assets_sgdb_choice_preview` and `assets_sgdb_choose`.
    pub id: u64,
    pub width: u32,
    pub height: u32,
}

/// The source, the SGDB game and the kind of an asset list.
type ListKey = (SourceId, u64, ImageKind);

/// An asset list and when it was read.
type TimedList = (Instant, Arc<[Asset]>);

/// The asset lists in memory.
#[derive(Default)]
struct Lists {
    map: Mutex<HashMap<ListKey, TimedList>>,
}

impl Lists {
    fn get(&self, from: SourceId, sgdb_id: u64, kind: ImageKind) -> Option<Arc<[Asset]>> {
        let map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        map.get(&(from, sgdb_id, kind))
            .filter(|(at, _)| at.elapsed() < LIST_AGE)
            .map(|(_, list)| Arc::clone(list))
    }

    fn put(&self, from: SourceId, sgdb_id: u64, kind: ImageKind, list: Arc<[Asset]>) {
        let mut map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (from, sgdb_id, kind);
        map.remove(&key);
        if map.len() >= MAX_LISTS {
            map.retain(|_, (at, _)| at.elapsed() < LIST_AGE);
        }
        while map.len() >= MAX_LISTS {
            let Some(oldest) = map.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| *k) else {
                break;
            };
            map.remove(&oldest);
        }
        map.insert(key, (Instant::now(), list));
    }
}

/// The client for the user's key: making one reads the platform's certificates.
type KeyClient = (sgdb::ApiKey, Arc<dyn SgdbSource>);

/// What the calls to SteamGridDB share.
pub(super) struct Remote {
    proxy_pace: Pace,
    key_pace: Pace,
    lists: Lists,
    cache: DiskCache,
    previews: Previews,
    choice_calls: Semaphore,
    client: Mutex<Option<KeyClient>>,
    /// A fake SteamGridDB for tests, used instead of a client with the stored key.
    #[cfg(test)]
    fake: Mutex<Option<Arc<dyn SgdbSource>>>,
}

impl Remote {
    /// `data` is the data folder: the disk cache is in it.
    pub(super) fn new(data: PathBuf) -> Self {
        Self {
            proxy_pace: Pace::proxy(),
            key_pace: Pace::key(),
            lists: Lists::default(),
            cache: DiskCache::new(data),
            previews: Previews::default(),
            choice_calls: Semaphore::new(MAX_CHOICE_CALLS),
            client: Mutex::default(),
            #[cfg(test)]
            fake: Mutex::default(),
        }
    }
}

/// The best [`MAX_CHOICES`] assets of a list, best first, by the rules of `sgdb::select`.
fn best_first(mut assets: Vec<Asset>, kind: ImageKind) -> Vec<Asset> {
    let mut sorted = Vec::new();
    while sorted.len() < MAX_CHOICES {
        let best = match kind {
            ImageKind::Icon => sgdb::best_icon(&assets),
            ImageKind::Hero => sgdb::best_hero(&assets),
        };
        let Some(id) = best.map(|asset| asset.id) else {
            break;
        };
        let Some(at) = assets.iter().position(|asset| asset.id == id) else {
            break;
        };
        sorted.push(assets.swap_remove(at));
        // An ID that comes twice names one image.
        assets.retain(|asset| asset.id != id);
    }
    sorted
}

fn check_id(id: u64) -> CoreResult<()> {
    if id == 0 || id > protocol::MAX_SGDB_ID {
        return Err(CoreError::Sgdb(SgdbError::InvalidInput {
            reason: "The SteamGridDB ID is not valid",
        }));
    }
    Ok(())
}

const fn rate_limited(retry_after: Option<Duration>) -> CoreError {
    CoreError::Sgdb(SgdbError::RateLimited { retry_after })
}

/// What a refresh says about a kind that got no image.
const fn failure(error: &CoreError) -> ImageOutcome {
    if matches!(error, CoreError::Sgdb(SgdbError::NotFound)) {
        ImageOutcome::NotFound
    } else {
        ImageOutcome::Failed
    }
}

fn ready(picture: &Picture) -> SgdbPreview {
    let data = base64::engine::general_purpose::STANDARD.encode(&picture.png);
    SgdbPreview::Ready {
        url: format!("data:image/png;base64,{data}"),
        width: picture.width,
        height: picture.height,
    }
}

/// How an image is made from the bytes of an asset.
type Render = fn(&[u8], &[Format], ImageKind) -> CoreResult<Picture>;

// The sources.
impl Assets {
    /// Uses `source` instead of SteamGridDB itself. The API key is still required, as in
    /// production.
    #[cfg(test)]
    pub(crate) fn use_fake_sgdb(&self, source: Arc<dyn SgdbSource>) {
        *self
            .inner
            .remote
            .fake
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(source);
        self.forget_sgdb();
    }

    /// Forgets the asset lists in memory and the pauses, as 10 minutes without a call do.
    #[cfg(test)]
    pub(crate) fn forget_sgdb(&self) {
        let remote = &self.inner.remote;
        remote
            .lists
            .map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        remote.proxy_pace.reset();
        remote.key_pace.reset();
    }

    /// Which SGDB sources there are (`assets_sgdb_available`): a stored API key, and the cloud
    /// proxy (an `active` account whose server has it on; the flag may cost one `server-info`
    /// call, then it is cached). A key that cannot be read counts as none.
    pub async fn sgdb_available(&self) -> SgdbAvailable {
        SgdbAvailable {
            key: self.has_key().await,
            proxy: self.proxy_on().await,
        }
    }

    async fn has_key(&self) -> bool {
        matches!(self.inner.secrets.sgdb_api_key().await, Ok(Some(_)))
    }

    async fn proxy_on(&self) -> bool {
        self.inner.cloud.sgdb_proxy_on().await
    }

    /// A SteamGridDB client with the user's key. SGDB is never asked without a key.
    async fn key_client(&self) -> CoreResult<Arc<dyn SgdbSource>> {
        let remote = &self.inner.remote;
        let client = || remote.client.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(key) = self.inner.secrets.sgdb_api_key().await? else {
            *client() = None;
            return Err(CoreError::SgdbKeyMissing);
        };
        #[cfg(test)]
        if let Some(fake) = remote
            .fake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Ok(fake);
        }
        let key = sgdb::ApiKey::new(key.expose())?;
        if let Some((known, made)) = &*client()
            && *known == key
        {
            return Ok(Arc::clone(made));
        }
        let (key, made) = blocking(move || {
            let made = sgdb::SgdbClient::new(&key, sgdb::Limits::default())?;
            Ok((key, Arc::new(made) as Arc<dyn SgdbSource>))
        })
        .await?;
        *client() = Some((key, Arc::clone(&made)));
        // Another key has a limit of its own.
        remote.key_pace.reset();
        Ok(made)
    }

    /// The address of the proxy and its ID. The pairing is read first: when the account changes in
    /// between, the ID is one that no later caller has, and nothing is kept too long.
    async fn proxy_server(&self) -> CoreResult<(SourceId, ServerUrl)> {
        let cloud = &self.inner.cloud;
        let pairing = cloud.pairings();
        let server = cloud.sgdb_server().await.ok_or(SgdbError::Network)?;
        let owner = Owner::proxy(server.as_str());
        Ok((SourceId { owner, pairing }, server))
    }

    /// Which source `via` is now. Makes no client.
    async fn source_id(&self, via: Via) -> CoreResult<SourceId> {
        match via {
            Via::Proxy => self.proxy_server().await.map(|(id, _)| id),
            Via::Key => Ok(SourceId::KEY),
        }
    }

    async fn source(&self, via: Via) -> CoreResult<Source> {
        Ok(match via {
            Via::Proxy => {
                let (id, server) = self.proxy_server().await?;
                let client = Arc::new(CloudSgdb::new(self.inner.cloud.clone(), server));
                Source { id, client }
            }
            Via::Key => Source {
                id: SourceId::KEY,
                client: self.key_client().await?,
            },
        })
    }

    /// The source, when its pace gives this caller a call. For everything but the previews.
    ///
    /// # Errors
    ///
    /// `sgdb.no_key` without a key; `sgdb.rate_limited` when the source refused calls for longer
    /// than the caller waits. It was not asked then.
    async fn turn(&self, via: Via) -> CoreResult<Source> {
        let source = self.source(via).await?;
        let pace = self.pace(via);
        if !pace.try_take() {
            let most = if via == Via::Proxy && self.has_key().await {
                LONG_PAUSE
            } else {
                WAIT
            };
            pace.take(most)
                .await
                .map_err(|wait| rate_limited(Some(wait)))?;
        }
        Ok(source)
    }

    /// The result of a call; a refusal pauses the source, if it is still asked.
    fn noted<T>(&self, from: SourceId, result: Result<T, SgdbError>) -> CoreResult<T> {
        if let Err(SgdbError::RateLimited { retry_after }) = &result {
            let via = from.via();
            tracing::info!(?via, ?retry_after, "SteamGridDB calls pause");
            self.pace(via).pause_of(from.pairing, *retry_after);
        }
        Ok(result?)
    }

    /// What to do after the cloud proxy failed: `Ok` falls back to the user's own key, `Err` is
    /// the answer. A proxy that fails for a reason the key may not have (no answer, a server
    /// error, busy, off) falls back when there is a key ([ADR 0046]).
    ///
    /// [ADR 0046]: ../../../../docs/decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
    async fn after_proxy_error(&self, error: CoreError) -> CoreResult<()> {
        let CoreError::Sgdb(sgdb) = &error else {
            return Err(error);
        };
        if matches!(sgdb, SgdbError::NotFound | SgdbError::InvalidInput { .. })
            || !self.has_key().await
        {
            return Err(error);
        }
        tracing::info!(
            code = sgdb.code(),
            "the cloud SGDB proxy failed; using the own key"
        );
        Ok(())
    }
}

// Search and lookup.
impl Assets {
    /// Searches SteamGridDB by name (`assets_sgdb_search`), for the user to pick the game's
    /// identity. At most [`MAX_SGDB_CANDIDATES`] results, in SGDB's order. The search goes
    /// through the cloud proxy first, then the user's key ([ADR 0046]).
    ///
    /// # Errors
    ///
    /// `sgdb.no_key` without a proxy and without an API key; `sgdb.invalid_input` for an empty
    /// term, one over 100 characters or one with control characters; any other `sgdb.*` code.
    ///
    /// [ADR 0046]: ../../../../docs/decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
    pub async fn sgdb_search(&self, query: &str) -> CoreResult<Vec<SgdbCandidate>> {
        let games = if self.proxy_on().await {
            match self.search_via(Via::Proxy, query).await {
                Ok(games) => games,
                Err(error) => {
                    self.after_proxy_error(error).await?;
                    self.search_via(Via::Key, query).await?
                }
            }
        } else {
            self.search_via(Via::Key, query).await?
        };
        Ok(games
            .into_iter()
            .take(MAX_SGDB_CANDIDATES)
            .map(candidate)
            .collect())
    }

    async fn search_via(&self, via: Via, term: &str) -> CoreResult<Vec<sgdb::Game>> {
        let source = self.turn(via).await?;
        self.noted(source.id, source.client.search(term).await)
    }

    /// Looks up a game by its SGDB ID, in the order of [`sgdb_search`](Self::sgdb_search): the
    /// cloud proxy, then the user's own key, then none.
    ///
    /// # Errors
    ///
    /// As [`sgdb_search`](Self::sgdb_search); `sgdb.not_found` for an ID that SGDB does not know.
    pub async fn sgdb_game(&self, id: u64) -> CoreResult<SgdbCandidate> {
        let game = if self.proxy_on().await {
            match self.game_via(Via::Proxy, id).await {
                Ok(game) => game,
                Err(error) => {
                    self.after_proxy_error(error).await?;
                    self.game_via(Via::Key, id).await?
                }
            }
        } else {
            self.game_via(Via::Key, id).await?
        };
        Ok(candidate(game))
    }

    async fn game_via(&self, via: Via, id: u64) -> CoreResult<sgdb::Game> {
        let source = self.turn(via).await?;
        self.noted(source.id, source.client.game(id).await)
    }
}

// Lists and images.
impl Assets {
    /// Keeps the answer of an asset list. A game that SGDB does not know has an empty list.
    fn keep_list(
        &self,
        from: SourceId,
        sgdb_id: u64,
        kind: ImageKind,
        found: Result<Vec<Asset>, SgdbError>,
    ) -> CoreResult<AssetList> {
        let list = match found {
            Err(SgdbError::NotFound) => Vec::new(),
            found => best_first(self.noted(from, found)?, kind),
        };
        let assets: Arc<[Asset]> = list.into();
        self.inner
            .remote
            .lists
            .put(from, sgdb_id, kind, Arc::clone(&assets));
        Ok(AssetList { from, assets })
    }

    /// The assets of an SGDB game from one source, best first.
    async fn list(&self, via: Via, sgdb_id: u64, kind: ImageKind) -> CoreResult<AssetList> {
        let from = self.source_id(via).await?;
        if let Some(assets) = self.inner.remote.lists.get(from, sgdb_id, kind) {
            return Ok(AssetList { from, assets });
        }
        let source = self.turn(via).await?;
        let found = source.client.assets(sgdb_id, kind.sgdb()).await;
        self.keep_list(source.id, sgdb_id, kind, found)
    }

    /// The picture of an asset that `from` listed, from the disk cache. A file that does not
    /// decode is deleted.
    async fn cached(&self, from: SourceId, asset: &Asset, render: Render) -> Option<Picture> {
        let cache = self.inner.remote.cache.clone();
        let (owner, kind, id) = (from.owner, ImageKind::from(asset.kind), asset.id);
        // Two steps: an image that is not in the cache does not wait for a decode.
        let reader = cache.clone();
        let bytes = blocking(move || Ok(reader.read(owner, kind, id)))
            .await
            .ok()??;
        self.decoding(move || {
            render(&bytes, &from.via().formats(kind), kind).inspect_err(|error| {
                tracing::debug!(code = %error.code(), "a cached image is not usable");
                cache.remove(owner, kind, id);
            })
        })
        .await
        .ok()
    }

    /// The picture of downloaded bytes. Bytes that decode go to the disk cache.
    async fn downloaded(
        &self,
        from: SourceId,
        asset: &Asset,
        bytes: Vec<u8>,
        render: Render,
    ) -> CoreResult<Picture> {
        let cache = self.inner.remote.cache.clone();
        let (owner, kind, id) = (from.owner, ImageKind::from(asset.kind), asset.id);
        self.decoding(move || {
            let picture = render(&bytes, &from.via().formats(kind), kind)?;
            // Here and not in a step of its own, so that a preview that is cancelled during the
            // decode still leaves its download in the cache.
            cache.write(owner, kind, id, &bytes);
            Ok(picture)
        })
        .await
    }

    /// The image of an asset as a game stores it: from the disk cache, else downloaded. Call it
    /// with a place of [`storing`](Self::storing).
    async fn asset_png(&self, from: SourceId, asset: &Asset) -> CoreResult<Vec<u8>> {
        if let Some(picture) = self.cached(from, asset, decode::stored).await {
            return Ok(picture.png);
        }
        let source = self.turn(from.via()).await?;
        if source.id != from {
            // The account changed meanwhile: the asset is one of the old server's list.
            return Err(SgdbError::Network.into());
        }
        let image = self.noted(from, source.client.download(asset).await)?;
        self.downloaded(from, asset, image.bytes, decode::stored)
            .await
            .map(|picture| picture.png)
    }
}

// The images of a game.
impl Assets {
    /// The best SGDB images of `kinds` for the game, from the cloud proxy first, then the user's
    /// key, then none ([ADR 0090] § SGDB images through the proxy). A kind whose image the user
    /// picked is kept. Call it with the game's lock held.
    ///
    /// # Errors
    ///
    /// The first error, when no kind got its image. "Not found" next to a kept kind is no error.
    ///
    /// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
    pub(super) async fn sgdb_images(
        &self,
        game_id: GameId,
        kinds: &[ImageKind],
    ) -> CoreResult<RefreshOutcome> {
        let row = self.game_row(game_id).await?;
        let mut outcome = RefreshOutcome::default();
        let mut open = Vec::new();
        for &kind in kinds {
            if self.keeps(game_id, &row, kind).await {
                outcome.set(kind, ImageOutcome::Kept);
            } else {
                open.push(kind);
            }
        }
        if open.is_empty() {
            return Ok(outcome);
        }
        let error = self.best_images(game_id, &row, &open, &mut outcome).await;
        match error {
            Some(error)
                if !open.iter().any(|kind| outcome.shows(*kind))
                    && (open.len() == kinds.len()
                        || open
                            .iter()
                            .any(|kind| outcome.get(*kind) != Some(ImageOutcome::NotFound))) =>
            {
                Err(error)
            }
            _ => Ok(outcome),
        }
    }

    /// The best images of `kinds`, picked or not: `outcome` says what became of each. When the
    /// proxy fails, its first error decides by the rules of
    /// [`after_proxy_error`](Self::after_proxy_error) whether the key is asked for the kinds that
    /// the proxy did not deliver. Returns the first error of the last source.
    async fn best_images(
        &self,
        game_id: GameId,
        row: &GameRow,
        kinds: &[ImageKind],
        outcome: &mut RefreshOutcome,
    ) -> Option<CoreError> {
        let mut kinds = kinds.to_vec();
        if self.proxy_on().await {
            let error = self
                .best_images_via(Via::Proxy, game_id, row, &kinds, outcome)
                .await?;
            if let Err(error) = self.after_proxy_error(error).await {
                return Some(error);
            }
            kinds.retain(|kind| !outcome.shows(*kind));
        }
        self.best_images_via(Via::Key, game_id, row, &kinds, outcome)
            .await
    }

    /// [`best_images`](Self::best_images) from one source. The SGDB game is `game.sgdb_id`, or
    /// the top search result for the game's name, which is used but not stored (ADR 0020). Each
    /// kind is independent: one that fails leaves the other. Only a refusal ends both: another
    /// call would be refused too.
    async fn best_images_via(
        &self,
        via: Via,
        game_id: GameId,
        row: &GameRow,
        kinds: &[ImageKind],
        outcome: &mut RefreshOutcome,
    ) -> Option<CoreError> {
        let sgdb_id = match self.sgdb_game_of(via, row).await {
            Ok(id) => id,
            Err(error) => {
                for &kind in kinds {
                    outcome.set(kind, failure(&error));
                }
                return Some(error);
            }
        };
        let mut first_error = None;
        for &kind in kinds {
            if matches!(
                first_error,
                Some(CoreError::Sgdb(SgdbError::RateLimited { .. }))
            ) {
                outcome.set(kind, ImageOutcome::Failed);
                continue;
            }
            match self.best_image(via, sgdb_id, game_id, row, kind).await {
                Ok(done) => outcome.set(kind, done),
                Err(error) => {
                    tracing::info!(code = %error.code(), kind = kind.as_str(), ?via, "no image from SteamGridDB");
                    outcome.set(kind, failure(&error));
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error
    }

    async fn sgdb_game_of(&self, via: Via, row: &GameRow) -> CoreResult<u64> {
        // Before a list in memory can answer: without a source there is nothing to refresh from.
        self.source(via).await?;
        if let Some(id) = row.sgdb_id() {
            return Ok(id);
        }
        let term: String = row.name.chars().take(sgdb::MAX_TERM_CHARS).collect();
        self.search_via(via, &term)
            .await?
            .first()
            .map(|game| game.id)
            .ok_or_else(sgdb_not_found)
    }

    /// The best `kind` image of the SGDB game, as an image that the user did not pick. When the
    /// game already shows it, nothing is downloaded or written.
    async fn best_image(
        &self,
        via: Via,
        sgdb_id: u64,
        game_id: GameId,
        row: &GameRow,
        kind: ImageKind,
    ) -> CoreResult<ImageOutcome> {
        let list = self.list(via, sgdb_id, kind).await?;
        let best = list.assets.first().ok_or_else(sgdb_not_found)?;
        if self.shows_asset(game_id, row, kind, best.id).await {
            if row.picked(kind) {
                self.set_picked(game_id, kind, false).await?;
            }
            return Ok(ImageOutcome::Unchanged);
        }
        let _place = self.storing().await?;
        let png = self.asset_png(list.from, best).await?;
        self.save(game_id, kind, png, Origin::sgdb(best.id, false))
            .await?;
        Ok(ImageOutcome::Updated)
    }

    /// Gives the game the best-rated image of `kind` and drops the pick (`assets_use_best`,
    /// [ADR 0100] § 4). The image and the pick stay as they are when it fails.
    ///
    /// # Errors
    ///
    /// As [`refresh`](Self::refresh) with [`SgdbFull`](super::RefreshMode::SgdbFull).
    ///
    /// [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md
    pub async fn use_best(&self, game_id: GameId, kind: ImageKind) -> CoreResult<()> {
        let _lock = self.inner.locks.lock(game_id).await;
        let row = self.game_row(game_id).await?;
        let mut outcome = RefreshOutcome::default();
        let error = self.best_images(game_id, &row, &[kind], &mut outcome).await;
        if outcome.shows(kind) {
            Ok(())
        } else {
            Err(error.unwrap_or_else(sgdb_not_found))
        }
    }

    /// Gives the game an image that the user chose among those of its SteamGridDB match
    /// (`assets_sgdb_choose`), and marks it as picked. Only an asset in the core's own list for
    /// the game's `sgdb_id` and `kind` is taken.
    ///
    /// # Errors
    ///
    /// - `game.not_found` if the game does not exist or is deleted
    /// - `validation.invalid` (field `sgdb_id`) for a game without a match
    /// - `sgdb.not_found` for an asset that is not in the list; `sgdb.no_key` and the other
    ///   `sgdb.*` codes; `assets.invalid_image` for an image that cannot be used
    pub async fn sgdb_choose(
        &self,
        game_id: GameId,
        kind: ImageKind,
        asset_id: u64,
    ) -> CoreResult<()> {
        let _lock = self.inner.locks.lock(game_id).await;
        let row = self.game_row(game_id).await?;
        let sgdb_id = row.sgdb_id().ok_or_else(|| {
            CoreError::invalid_field("sgdb_id", "The game has no SteamGridDB match")
        })?;
        // The game's own image was in the list once.
        if self.shows_asset(game_id, &row, kind, asset_id).await {
            return self.set_picked(game_id, kind, true).await;
        }
        if self.proxy_on().await {
            match self
                .choose_via(Via::Proxy, game_id, sgdb_id, kind, asset_id)
                .await
            {
                Ok(()) => return Ok(()),
                // The user can have seen the key's list, from before the proxy was there.
                Err(CoreError::Sgdb(SgdbError::NotFound))
                    if self.key_listed(sgdb_id, kind, asset_id) => {}
                Err(error) => self.after_proxy_error(error).await?,
            }
        }
        self.choose_via(Via::Key, game_id, sgdb_id, kind, asset_id)
            .await
    }

    /// Whether the key's list in memory has the asset.
    fn key_listed(&self, sgdb_id: u64, kind: ImageKind, asset_id: u64) -> bool {
        self.inner
            .remote
            .lists
            .get(SourceId::KEY, sgdb_id, kind)
            .is_some_and(|list| list.iter().any(|asset| asset.id == asset_id))
    }

    pub(super) async fn choose_via(
        &self,
        via: Via,
        game_id: GameId,
        sgdb_id: u64,
        kind: ImageKind,
        asset_id: u64,
    ) -> CoreResult<()> {
        self.source(via).await?;
        let list = self.list(via, sgdb_id, kind).await?;
        let asset = list
            .assets
            .iter()
            .find(|asset| asset.id == asset_id)
            .ok_or_else(sgdb_not_found)?;
        let _place = self.storing().await?;
        let png = self.asset_png(list.from, asset).await?;
        self.save(game_id, kind, png, Origin::sgdb(asset_id, true))
            .await
    }

    /// The images of a kind to choose from (`assets_sgdb_choices`): at most [`MAX_CHOICES`], best
    /// first. Empty when SteamGridDB has none.
    ///
    /// # Errors
    ///
    /// `sgdb.invalid_input` for an ID that is none; `sgdb.no_key` and the other `sgdb.*` codes;
    /// `sgdb.rate_limited` when too many of these calls run.
    pub async fn sgdb_choices(&self, sgdb_id: u64, kind: ImageKind) -> CoreResult<Vec<SgdbChoice>> {
        check_id(sgdb_id)?;
        let _place = self
            .inner
            .remote
            .choice_calls
            .try_acquire()
            .map_err(|_| rate_limited(None))?;
        let list = if self.proxy_on().await {
            match self.list(Via::Proxy, sgdb_id, kind).await {
                Ok(list) => list,
                Err(error) => {
                    self.after_proxy_error(error).await?;
                    self.list(Via::Key, sgdb_id, kind).await?
                }
            }
        } else {
            self.source(Via::Key).await?;
            self.list(Via::Key, sgdb_id, kind).await?
        };
        Ok(list
            .assets
            .iter()
            .map(|asset| SgdbChoice {
                id: asset.id,
                width: asset.width,
                height: asset.height,
            })
            .collect())
    }
}

// The previews.
impl Assets {
    /// The best image of a kind of any SGDB game as a small picture (`assets_sgdb_preview`,
    /// [ADR 0100] § 1). `request` is the page's number for one search or one dialog.
    ///
    /// # Errors
    ///
    /// `sgdb.no_key`, `sgdb.unauthorized` and the other codes of the source;
    /// `assets.invalid_image` for an image that cannot be used. No image is no error.
    ///
    /// [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md
    pub async fn sgdb_preview(
        &self,
        request: u64,
        sgdb_id: u64,
        kind: ImageKind,
    ) -> CoreResult<SgdbPreview> {
        check_id(sgdb_id)?;
        let key = PreviewKey {
            sgdb_id,
            kind,
            asset_id: None,
        };
        previews::ask(self, request, key).await
    }

    /// One of [`sgdb_choices`](Self::sgdb_choices) as a small picture
    /// (`assets_sgdb_choice_preview`). An asset that is not in the core's list has none.
    ///
    /// # Errors
    ///
    /// As [`sgdb_preview`](Self::sgdb_preview).
    pub async fn sgdb_choice_preview(
        &self,
        request: u64,
        sgdb_id: u64,
        asset_id: u64,
        kind: ImageKind,
    ) -> CoreResult<SgdbPreview> {
        check_id(sgdb_id)?;
        let key = PreviewKey {
            sgdb_id,
            kind,
            asset_id: Some(asset_id),
        };
        previews::ask(self, request, key).await
    }

    /// Cancels the previews of a request (`assets_sgdb_previews_cancel`), also those that arrive
    /// in the next minute.
    pub fn sgdb_previews_cancel(&self, request: u64) {
        previews::cancel(self, request);
    }

    /// The source of a new preview: the proxy, unless it refused calls for a while and there is a
    /// key.
    async fn preview_source(&self) -> CoreResult<Via> {
        if self.proxy_on().await
            && (self.pace(Via::Proxy).wait() <= LONG_PAUSE || !self.has_key().await)
        {
            return Ok(Via::Proxy);
        }
        self.source(Via::Key).await.map(|_| Via::Key)
    }

    async fn preview_step(
        &self,
        key: PreviewKey,
        via: Option<Via>,
        call: bool,
    ) -> CoreResult<Step> {
        let via = match via {
            Some(via) => via,
            None => self.preview_source().await?,
        };
        let result = self.preview_from(key, via, call).await;
        match (result, via) {
            (Ok(step), _) => Ok(step),
            (Err(error), Via::Proxy) => match self.after_proxy_error(error).await {
                Ok(()) => Ok(Step::Again(Via::Key)),
                Err(CoreError::Sgdb(SgdbError::RateLimited { .. })) => Ok(Step::Refused(via)),
                Err(error) => Err(error),
            },
            (Err(CoreError::Sgdb(SgdbError::RateLimited { .. })), Via::Key) => {
                Ok(Step::Refused(via))
            }
            (Err(error), Via::Key) => Err(error),
        }
    }

    /// The part of [`preview_step`](Self::preview_step) that one source decides.
    async fn preview_from(&self, key: PreviewKey, via: Via, call: bool) -> CoreResult<Step> {
        let PreviewKey {
            sgdb_id,
            kind,
            asset_id,
        } = key;
        let from = self.source_id(via).await?;
        let Some(list) = self.inner.remote.lists.get(from, sgdb_id, kind) else {
            if !call {
                return Ok(Step::Call(via));
            }
            let source = self.source(via).await?;
            let found = source.client.assets(sgdb_id, kind.sgdb()).await;
            self.keep_list(source.id, sgdb_id, kind, found)?;
            return Ok(Step::Again(via));
        };
        let asset = match asset_id {
            None => list.first(),
            Some(id) => list.iter().find(|asset| asset.id == id),
        };
        let Some(asset) = asset else {
            return Ok(Step::Done(Ok(SgdbPreview::None)));
        };
        if let Some(picture) = self.cached(from, asset, decode::preview).await {
            return Ok(Step::Done(Ok(ready(&picture))));
        }
        if !call {
            return Ok(Step::Call(via));
        }
        let source = self.source(via).await?;
        if source.id != from {
            // The account changed meanwhile: the new server has its own list.
            return Ok(Step::Again(via));
        }
        let image = self.noted(from, source.client.download(asset).await)?;
        let picture = self
            .downloaded(from, asset, image.bytes, decode::preview)
            .await?;
        Ok(Step::Done(Ok(ready(&picture))))
    }
}

impl Loader for Assets {
    fn previews(&self) -> &Previews {
        &self.inner.remote.previews
    }

    fn pace(&self, via: Via) -> &Pace {
        match via {
            Via::Proxy => {
                let pace = &self.inner.remote.proxy_pace;
                // Every use of the pace comes through here, so no event has to tell it.
                pace.follow(self.inner.cloud.pairings());
                pace
            }
            Via::Key => &self.inner.remote.key_pace,
        }
    }

    async fn step(&self, key: PreviewKey, via: Option<Via>, call: bool) -> Step {
        match self.preview_step(key, via, call).await {
            Ok(step) => step,
            Err(CoreError::Sgdb(SgdbError::NotFound)) => Step::Done(Ok(SgdbPreview::None)),
            Err(error) => Step::Done(Err(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn asset_lists_last_ten_minutes_and_are_bounded() {
        let lists = Lists::default();
        let of = |address, pairing| SourceId {
            owner: Owner::proxy(address),
            pairing,
        };
        let proxy = of("https://a.example", 1);
        let list = || Arc::from(Vec::new());
        lists.put(proxy, 1, ImageKind::Icon, list());
        assert!(lists.get(proxy, 1, ImageKind::Icon).is_some());
        // Another source or kind has its own list.
        assert!(lists.get(SourceId::KEY, 1, ImageKind::Icon).is_none());
        assert!(lists.get(proxy, 1, ImageKind::Hero).is_none());
        // So has another server, and the same one after another pairing.
        for other in [of("https://b.example", 1), of("https://a.example", 2)] {
            assert!(lists.get(other, 1, ImageKind::Icon).is_none());
        }
        tokio::time::advance(LIST_AGE - Duration::from_secs(1)).await;
        assert!(lists.get(proxy, 1, ImageKind::Icon).is_some());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(lists.get(proxy, 1, ImageKind::Icon).is_none());
        for id in 1..=1000 {
            tokio::time::advance(Duration::from_millis(1)).await;
            lists.put(proxy, id, ImageKind::Icon, list());
        }
        assert_eq!(lists.map.lock().expect("map").len(), MAX_LISTS);
        assert!(lists.get(proxy, 1000, ImageKind::Icon).is_some());
        assert!(lists.get(proxy, 801, ImageKind::Icon).is_some());
        assert!(lists.get(proxy, 800, ImageKind::Icon).is_none());
    }
}
