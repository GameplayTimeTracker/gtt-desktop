//! The server's SGDB proxy as an [`SgdbSource`] ([ADR 0046] § The desktop, [ADR 0090] § SGDB
//! images through the proxy):
//!
//! - search and game lookup: `GET /api/v1/sgdb/search?term=` and `GET /api/v1/sgdb/games/{id}`;
//! - the asset list of a kind: `GET /api/v1/sgdb/games/{id}/assets?kind=icon|hero`;
//! - one asset's image: `GET /api/v1/sgdb/games/{id}/assets/{asset_id}/image`.
//!
//! The caller picks the best asset of the list with `sgdb::select`, as with the user's own key.
//! The server's best-image route is not used.
//!
//! The server's answer is untrusted like SGDB's own: names lose control characters and are cut
//! to 256 characters, a search keeps at most 50 games, an asset list at most 500 assets (each a
//! PNG, JPEG or WebP of the asked kind, with an ID and a size), and an image download has the
//! limits of an SGDB download (20 MiB, 60 s), a `Content-Type` of PNG, JPEG or WebP, and a magic
//! number that agrees with it.
//!
//! **Formats.** The proxy serves no ICO, and its icons can be PNG, JPEG or WebP (SGDB's own
//! icon list with a key asks for PNG and ICO only). The desktop decodes all three, so an icon
//! from the proxy may be any of [`PROXY_FORMATS`]; see [`proxy_formats`].
//!
//! [ADR 0046]: ../../../../docs/decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use std::time::Duration;

use protocol::{SgdbAsset, SgdbAssetKind, SgdbAssets, SgdbGame};
use reqwest::Method;
use sgdb::{
    Asset, AssetKind, DownloadedImage, Game, ImageFormat, SgdbError, SgdbFuture, SgdbSource,
};

use super::Cloud;
use super::http::{Exchange, HttpError, Payload, Request};
use super::sync::ApiError;
use super::url::ServerUrl;

/// The most games of a search answer that are kept.
const MAX_RESULTS: usize = 50;

/// The longest name kept, as the `sgdb` crate keeps.
const MAX_NAME_CHARS: usize = 256;

/// The most assets of a list that are kept (as the `sgdb` crate keeps).
const MAX_ASSETS: usize = 500;

/// The largest asset list that is read.
const MAX_ASSETS_BODY: usize = 1024 * 1024;

/// The largest image that is read: the cap of an SGDB download (`sgdb::Limits`).
pub(crate) const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

/// The time limit of one image download: the limit of an SGDB download (`sgdb::Limits`).
const IMAGE_TIMEOUT: Duration = Duration::from_secs(60);

/// The image formats of the proxy: PNG, JPEG and WebP, never ICO.
pub(crate) const PROXY_FORMATS: &[ImageFormat] =
    &[ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp];

/// The formats an image of `kind` from the proxy may have: [`PROXY_FORMATS`] for both kinds. A
/// hero has exactly the formats of SGDB's own list. An icon also takes JPEG and WebP (and no ICO):
/// the proxy lists every PNG, JPEG and WebP icon, and the desktop decodes all three.
#[must_use]
pub(crate) const fn proxy_formats(kind: AssetKind) -> &'static [ImageFormat] {
    match kind {
        AssetKind::Icon | AssetKind::Hero => PROXY_FORMATS,
    }
}

/// The cloud proxy of one server. Cheap to clone.
#[derive(Debug, Clone)]
pub struct CloudSgdb {
    cloud: Cloud,
    /// The account's address when this was made. After a change every call fails with
    /// `sgdb.network` and none is sent, so an answer is always this server's: the caller keeps
    /// lists and images as its word ([ADR 0100] § 2).
    ///
    /// [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md
    server: ServerUrl,
}

impl CloudSgdb {
    pub(crate) fn new(cloud: Cloud, server: ServerUrl) -> Self {
        Self { cloud, server }
    }

    fn error(&self, error: ApiError) -> SgdbError {
        match error {
            ApiError::Core(error) => {
                tracing::info!(code = %error.code(), "the cloud SGDB proxy is not usable");
                SgdbError::Network
            }
            ApiError::Http(HttpError::Network) => SgdbError::Network,
            ApiError::Http(HttpError::BadResponse) => SgdbError::BadResponse {
                reason: "the cloud proxy's answer",
            },
            ApiError::Http(HttpError::Status {
                status,
                code,
                retry_after,
                ..
            }) => match (status, code.as_deref()) {
                (404, Some(protocol::codes::SGDB_DISABLED)) => {
                    self.cloud.sgdb_proxy_gone();
                    SgdbError::Unsupported
                }
                (404, _) => SgdbError::NotFound,
                (429 | 503, _) => SgdbError::RateLimited { retry_after },
                (400 | 422, _) => SgdbError::InvalidInput {
                    reason: "The server refused the search term",
                },
                (status @ 500..=599, _) => SgdbError::Server { status },
                _ => SgdbError::BadResponse {
                    reason: "the cloud proxy refused the request",
                },
            },
        }
    }
}

/// The term as the server takes it: trimmed, 1 to 100 characters, no control characters.
fn check_term(term: &str) -> Result<&str, SgdbError> {
    let term = term.trim();
    if term.is_empty() {
        return Err(SgdbError::InvalidInput {
            reason: "The search term is empty",
        });
    }
    if term.chars().count() > protocol::SGDB_TERM_MAX_CHARS {
        return Err(SgdbError::InvalidInput {
            reason: "The search term is longer than 100 characters",
        });
    }
    if term.chars().any(char::is_control) {
        return Err(SgdbError::InvalidInput {
            reason: "The search term contains control characters",
        });
    }
    Ok(term)
}

/// Unix seconds of 1 January of `year`, 00:00 UTC (the proxy sends only the year).
fn year_start(year: i32) -> i64 {
    // Days from 1970-01-01 to `year`-01-01 (the civil-from-days inverse, for 1 January).
    let y = i64::from(year) - 1;
    let days = 365 * (y - 1969) + (y.div_euclid(4) - 1969_i64.div_euclid(4))
        - (y.div_euclid(100) - 1969_i64.div_euclid(100))
        + (y.div_euclid(400) - 1969_i64.div_euclid(400));
    days * 86_400
}

fn to_game(game: SgdbGame) -> Option<Game> {
    if game.id == 0 || game.id > protocol::MAX_SGDB_ID {
        return None;
    }
    let name: String = game
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    Some(Game {
        id: game.id,
        name,
        verified: game.verified,
        release_date: game
            .release_year
            .filter(|y| (1900..=9999).contains(y))
            .map(year_start),
    })
}

fn wire_kind(kind: AssetKind) -> SgdbAssetKind {
    match kind {
        AssetKind::Icon => SgdbAssetKind::Icon,
        AssetKind::Hero => SgdbAssetKind::Hero,
    }
}

/// A PNG, JPEG or WebP format of a MIME type; ICO and anything else are `None`.
fn proxy_format(mime: &str) -> Option<ImageFormat> {
    ImageFormat::from_mime(mime).filter(|format| PROXY_FORMATS.contains(format))
}

/// An asset of the list as the `sgdb` crate's [`Asset`], or `None` for one that is dropped: an ID
/// of 0 or above `MAX_SGDB_ID`, another kind than asked, a width or height of 0, or a MIME type
/// other than PNG, JPEG or WebP. It has no URL and a score of 0.
fn to_asset(asset: SgdbAsset, game_id: u64, kind: AssetKind) -> Option<Asset> {
    if asset.id == 0 || asset.id > protocol::MAX_SGDB_ID {
        return None;
    }
    if asset.kind != wire_kind(kind) || asset.width == 0 || asset.height == 0 {
        return None;
    }
    let format = proxy_format(&asset.mime)?;
    Some(Asset {
        id: asset.id,
        game_id,
        kind,
        width: asset.width,
        height: asset.height,
        format,
        score: 0,
        url: String::new(),
    })
}

fn check_id(id: u64) -> Result<u64, SgdbError> {
    if id == 0 || id > protocol::MAX_SGDB_ID {
        return Err(SgdbError::InvalidInput {
            reason: "The SteamGridDB ID is not valid",
        });
    }
    Ok(id)
}

/// The checked image of a download: the `Content-Type` and the magic number must both be one of
/// `allowed`, and the same format.
fn check_image(
    content_type: Option<&str>,
    bytes: Vec<u8>,
    allowed: &[ImageFormat],
) -> Result<DownloadedImage, SgdbError> {
    let declared = content_type
        .and_then(proxy_format)
        .filter(|format| allowed.contains(format))
        .ok_or(SgdbError::BadResponse {
            reason: "the cloud proxy's image type",
        })?;
    match ImageFormat::sniff(&bytes) {
        Some(format) if format == declared => Ok(DownloadedImage { format, bytes }),
        _ => Err(SgdbError::BadResponse {
            reason: "the cloud proxy's image is not the declared type",
        }),
    }
}

impl SgdbSource for CloudSgdb {
    fn search<'a>(&'a self, term: &'a str) -> SgdbFuture<'a, Vec<Game>> {
        Box::pin(async move {
            let term = check_term(term)?;
            let query = [("term", term)];
            let request = Request {
                method: Method::GET,
                path: "/api/v1/sgdb/search",
                query: &query,
                max_body: Some(256 * 1024),
            };
            let games: Vec<SgdbGame> = self
                .cloud
                .api_at(Some(&self.server), &request, None::<&()>)
                .await
                .map_err(|e| self.error(e))?;
            Ok(games
                .into_iter()
                .take(MAX_RESULTS)
                .filter_map(to_game)
                .collect())
        })
    }

    fn game(&self, id: u64) -> SgdbFuture<'_, Game> {
        Box::pin(async move {
            let id = check_id(id)?;
            let path = format!("/api/v1/sgdb/games/{id}");
            let request = Request {
                method: Method::GET,
                path: &path,
                query: &[],
                max_body: None,
            };
            let game: SgdbGame = self
                .cloud
                .api_at(Some(&self.server), &request, None::<&()>)
                .await
                .map_err(|e| self.error(e))?;
            if game.id != id {
                return Err(SgdbError::BadResponse {
                    reason: "the cloud proxy answered for another game",
                });
            }
            to_game(game).ok_or(SgdbError::BadResponse {
                reason: "the cloud proxy's game",
            })
        })
    }

    fn assets(&self, game_id: u64, kind: AssetKind) -> SgdbFuture<'_, Vec<Asset>> {
        Box::pin(async move {
            let game_id = check_id(game_id)?;
            let path = format!("/api/v1/sgdb/games/{game_id}/assets");
            let query = [("kind", wire_kind(kind).as_str())];
            let request = Request {
                method: Method::GET,
                path: &path,
                query: &query,
                max_body: Some(MAX_ASSETS_BODY),
            };
            let list: SgdbAssets = self
                .cloud
                .api_at(Some(&self.server), &request, None::<&()>)
                .await
                .map_err(|e| self.error(e))?;
            Ok(list
                .assets
                .into_iter()
                .take(MAX_ASSETS)
                .filter_map(|asset| to_asset(asset, game_id, kind))
                .collect())
        })
    }

    fn download<'a>(&'a self, asset: &'a Asset) -> SgdbFuture<'a, DownloadedImage> {
        Box::pin(async move {
            let game_id = check_id(asset.game_id)?;
            let asset_id = check_id(asset.id)?;
            let path = format!("/api/v1/sgdb/games/{game_id}/assets/{asset_id}/image");
            let exchange = Exchange {
                method: Method::GET,
                path: &path,
                query: &[],
                headers: &[],
                body: Payload::Empty,
                max_body: Some(MAX_IMAGE_BYTES),
                timeout: Some(IMAGE_TIMEOUT),
            };
            // A `Content-Length` above the cap fails before the body; a redirect is refused.
            let answer = self
                .cloud
                .exchange_at(Some(&self.server), &exchange)
                .await
                .map_err(|e| self.error(e))?;
            check_image(
                answer.content_type.as_deref(),
                answer.body,
                proxy_formats(asset.kind),
            )
        })
    }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod fake_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(id: u64, kind: SgdbAssetKind, width: u32, height: u32, mime: &str) -> SgdbAsset {
        SgdbAsset {
            id,
            kind,
            width,
            height,
            mime: mime.to_owned(),
        }
    }

    #[test]
    fn assets_of_another_kind_or_format_are_dropped() {
        let icon = to_asset(
            wire(3, SgdbAssetKind::Icon, 8, 9, "image/png"),
            7,
            AssetKind::Icon,
        )
        .expect("icon");
        assert_eq!(
            icon,
            Asset {
                id: 3,
                game_id: 7,
                kind: AssetKind::Icon,
                width: 8,
                height: 9,
                format: ImageFormat::Png,
                score: 0,
                url: String::new(),
            }
        );
        let dropped = [
            wire(3, SgdbAssetKind::Hero, 8, 8, "image/png"),
            wire(3, SgdbAssetKind::Icon, 8, 8, "image/x-icon"),
            wire(3, SgdbAssetKind::Icon, 8, 8, "image/svg+xml"),
            wire(3, SgdbAssetKind::Icon, 8, 8, ""),
            wire(3, SgdbAssetKind::Icon, 0, 8, "image/png"),
            wire(3, SgdbAssetKind::Icon, 8, 0, "image/png"),
            wire(0, SgdbAssetKind::Icon, 8, 8, "image/png"),
            wire(
                protocol::MAX_SGDB_ID + 1,
                SgdbAssetKind::Icon,
                8,
                8,
                "image/png",
            ),
        ];
        for asset in dropped {
            assert!(
                to_asset(asset.clone(), 7, AssetKind::Icon).is_none(),
                "{asset:?}"
            );
        }
    }

    #[test]
    fn an_image_must_match_its_type_and_the_kind() {
        let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0];
        let image = check_image(Some("image/png"), png.clone(), PROXY_FORMATS).expect("png");
        assert_eq!(image.format, ImageFormat::Png);
        assert!(check_image(None, png.clone(), PROXY_FORMATS).is_err());
        assert!(check_image(Some("image/jpeg"), png.clone(), PROXY_FORMATS).is_err());
        assert!(check_image(Some("image/png"), png, &[ImageFormat::Jpeg]).is_err());
        assert_eq!(proxy_formats(AssetKind::Icon), PROXY_FORMATS);
        assert_eq!(proxy_formats(AssetKind::Hero), PROXY_FORMATS);
    }

    #[test]
    fn years_become_the_first_of_january() {
        for year in [1970, 1971, 1999, 2000, 2020, 2024, 2100, 1950] {
            let seconds = year_start(year);
            let date = jiff::tz::TimeZone::UTC
                .to_datetime(jiff::Timestamp::from_second(seconds).expect("in range"));
            assert_eq!(
                (date.year(), date.month(), date.day(), date.hour()),
                (i16::try_from(year).expect("year"), 1, 1, 0),
                "{year}"
            );
        }
    }

    #[test]
    fn names_from_the_server_are_cleaned() {
        let game = to_game(SgdbGame {
            id: 7,
            name: format!("Ha\u{0007}des{}", "x".repeat(300)),
            release_year: Some(2020),
            verified: true,
        })
        .expect("game");
        assert!(game.name.starts_with("Hades"));
        assert_eq!(game.name.chars().count(), MAX_NAME_CHARS);
        assert!(
            to_game(SgdbGame {
                id: 0,
                name: "x".to_owned(),
                release_year: None,
                verified: false,
            })
            .is_none()
        );
        assert!(check_term("  ").is_err());
        assert!(check_term(&"x".repeat(101)).is_err());
        assert_eq!(check_term(" Hades ").expect("term"), "Hades");
    }
}
