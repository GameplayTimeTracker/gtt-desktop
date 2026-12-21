//! The SGDB proxy's images against the fake server ([ADR 0090] § SGDB images through the proxy).
//!
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use protocol::{SgdbAsset, SgdbAssetKind};
use sgdb::{Asset, AssetKind, ImageFormat, SgdbSource};

use super::super::fake_server::{FakeServer, StoredAsset, png_bytes};
use super::super::sync_tests::connect;
use super::{CloudSgdb, MAX_IMAGE_BYTES};
use crate::Core;

const GAME: u64 = 5_255_016;

async fn proxy_on() -> (Core, FakeServer, CloudSgdb) {
    let core = Core::open_temporary().await.expect("core");
    let server = FakeServer::start().await;
    server.with(|s| s.info.sgdb_proxy = true);
    connect(core.cloud(), &server).await;
    core.cloud().forget_sgdb_proxy_flag();
    let proxy = CloudSgdb::new(core.cloud().clone());
    (core, server, proxy)
}

fn stored(id: u64, kind: SgdbAssetKind, width: u32, height: u32, mime: &str) -> StoredAsset {
    StoredAsset {
        asset: SgdbAsset {
            id,
            kind,
            width,
            height,
            mime: mime.to_owned(),
        },
        content_type: "image/png".to_owned(),
        bytes: png_bytes(),
    }
}

fn icon(id: u64) -> Asset {
    Asset {
        id,
        game_id: GAME,
        kind: AssetKind::Icon,
        width: 256,
        height: 256,
        format: ImageFormat::Png,
        score: 0,
        url: String::new(),
    }
}

fn jpeg() -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend_from_slice(&[0; 60]);
    bytes
}

fn webp() -> Vec<u8> {
    let mut bytes = b"RIFF\x20\0\0\0WEBPVP8 ".to_vec();
    bytes.extend_from_slice(&[0; 60]);
    bytes
}

#[tokio::test]
async fn the_asset_list_is_mapped_and_filtered() {
    let (_core, server, proxy) = proxy_on().await;
    server.with(|s| {
        s.social.sgdb_assets.insert(
            GAME,
            vec![
                stored(1, SgdbAssetKind::Icon, 256, 256, "image/png"),
                stored(2, SgdbAssetKind::Icon, 128, 128, "image/jpeg"),
                stored(3, SgdbAssetKind::Icon, 64, 64, "image/webp"),
                stored(4, SgdbAssetKind::Icon, 256, 256, "image/vnd.microsoft.icon"),
                stored(5, SgdbAssetKind::Icon, 256, 256, "image/gif"),
                stored(6, SgdbAssetKind::Icon, 0, 256, "image/png"),
                stored(7, SgdbAssetKind::Icon, 256, 0, "image/png"),
                stored(0, SgdbAssetKind::Icon, 256, 256, "image/png"),
                stored(
                    protocol::MAX_SGDB_ID + 1,
                    SgdbAssetKind::Icon,
                    9,
                    9,
                    "image/png",
                ),
                stored(8, SgdbAssetKind::Hero, 1920, 620, "image/png"),
            ],
        );
    });
    let icons = proxy.assets(GAME, AssetKind::Icon).await.expect("icons");
    let ids: Vec<u64> = icons.iter().map(|a| a.id).collect();
    assert_eq!(ids, vec![1, 2, 3]);
    assert_eq!(
        icons.iter().map(|a| a.format).collect::<Vec<_>>(),
        vec![ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp]
    );
    assert!(icons.iter().all(|a| a.game_id == GAME
        && a.kind == AssetKind::Icon
        && a.score == 0
        && a.url.is_empty()));
    assert_eq!((icons[1].width, icons[1].height), (128, 128));
    let heroes = proxy.assets(GAME, AssetKind::Hero).await.expect("heroes");
    assert_eq!(heroes.iter().map(|a| a.id).collect::<Vec<_>>(), vec![8]);
    assert_eq!(server.with(|s| s.count("sgdb-assets")), 2);

    // An ID that is not one is not asked.
    for id in [0, protocol::MAX_SGDB_ID + 1] {
        assert_eq!(
            proxy
                .assets(id, AssetKind::Icon)
                .await
                .expect_err("bad id")
                .code(),
            "sgdb.invalid_input"
        );
    }
    assert_eq!(server.with(|s| s.count("sgdb-assets")), 2);
    // An unknown game.
    assert_eq!(
        proxy
            .assets(42, AssetKind::Icon)
            .await
            .expect_err("unknown")
            .code(),
        "sgdb.not_found"
    );
}

#[tokio::test]
async fn at_most_500_assets_are_kept() {
    let (_core, server, proxy) = proxy_on().await;
    server.with(|s| {
        let list = (1..=600)
            .map(|id| stored(id, SgdbAssetKind::Hero, 1920, 620, "image/png"))
            .collect();
        s.social.sgdb_assets.insert(GAME, list);
    });
    let heroes = proxy.assets(GAME, AssetKind::Hero).await.expect("heroes");
    assert_eq!(heroes.len(), 500);
    assert_eq!(heroes.last().map(|a| a.id), Some(500));
}

#[tokio::test]
async fn a_disabled_proxy_turns_the_flag_off() {
    let (core, server, proxy) = proxy_on().await;
    server.with(|s| s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 1, 256, 256));
    assert!(core.cloud().sgdb_proxy_on().await);
    server.with(|s| s.fail("sgdb-assets", 404, protocol::codes::SGDB_DISABLED, None));
    assert_eq!(
        proxy
            .assets(GAME, AssetKind::Icon)
            .await
            .expect_err("disabled")
            .code(),
        "sgdb.unsupported"
    );
    assert!(!core.cloud().sgdb_proxy_on().await);

    core.cloud().forget_sgdb_proxy_flag();
    server.with(|s| {
        s.fail(
            "sgdb-asset-image",
            404,
            protocol::codes::SGDB_DISABLED,
            None,
        )
    });
    assert_eq!(
        proxy.download(&icon(1)).await.expect_err("disabled").code(),
        "sgdb.unsupported"
    );
    assert!(!core.cloud().sgdb_proxy_on().await);
}

#[tokio::test]
async fn png_jpeg_and_webp_images_download() {
    let (_core, server, proxy) = proxy_on().await;
    server.with(|s| {
        s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 1, 256, 256);
        s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 2, 256, 256);
        s.seed_sgdb_asset(GAME, SgdbAssetKind::Hero, 3, 1920, 620);
        s.set_sgdb_asset_image(GAME, 2, "image/jpeg", jpeg());
        s.set_sgdb_asset_image(GAME, 3, "image/webp; charset=binary", webp());
    });
    let png = proxy.download(&icon(1)).await.expect("png");
    assert_eq!(png.format, ImageFormat::Png);
    assert_eq!(png.bytes, png_bytes());
    // An icon from the proxy may be a JPEG: the desktop decodes it.
    let jpeg_icon = proxy.download(&icon(2)).await.expect("jpeg");
    assert_eq!(jpeg_icon.format, ImageFormat::Jpeg);
    let hero = Asset {
        id: 3,
        kind: AssetKind::Hero,
        width: 1920,
        height: 620,
        ..icon(3)
    };
    let webp_hero = proxy.download(&hero).await.expect("webp");
    assert_eq!(webp_hero.format, ImageFormat::Webp);
    assert_eq!(server.with(|s| s.count("sgdb-asset-image")), 3);
}

#[tokio::test]
async fn a_bad_image_is_refused() {
    let (_core, server, proxy) = proxy_on().await;
    server.with(|s| s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 1, 256, 256));
    let cases: Vec<(&str, Vec<u8>)> = vec![
        // A type that is not an allowed image.
        ("image/gif", png_bytes()),
        ("text/html", png_bytes()),
        ("image/vnd.microsoft.icon", vec![0, 0, 1, 0, 1, 0, 16, 16]),
        // A type that disagrees with the magic number.
        ("image/jpeg", png_bytes()),
        ("image/png", webp()),
        // Not an image at all.
        ("image/png", b"<html>hello</html>".to_vec()),
        ("image/png", Vec::new()),
    ];
    for (content_type, bytes) in cases {
        server.with(|s| s.set_sgdb_asset_image(GAME, 1, content_type, bytes));
        let error = proxy.download(&icon(1)).await.expect_err(content_type);
        assert_eq!(error.code(), "sgdb.bad_response", "{content_type}");
    }
}

#[tokio::test]
async fn an_image_over_20_mib_is_refused() {
    let (_core, server, proxy) = proxy_on().await;
    let mut big = png_bytes();
    big.resize(MAX_IMAGE_BYTES + 1, 0);
    server.with(|s| {
        s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 1, 256, 256);
        s.set_sgdb_asset_image(GAME, 1, "image/png", big);
    });
    assert_eq!(
        proxy.download(&icon(1)).await.expect_err("too big").code(),
        "sgdb.bad_response"
    );
    // Exactly the cap is read.
    let mut most = png_bytes();
    most.resize(MAX_IMAGE_BYTES, 0);
    server.with(|s| s.set_sgdb_asset_image(GAME, 1, "image/png", most));
    let image = proxy.download(&icon(1)).await.expect("at the cap");
    assert_eq!(image.bytes.len(), MAX_IMAGE_BYTES);
}

#[tokio::test]
async fn a_missing_image_is_not_found() {
    let (_core, server, proxy) = proxy_on().await;
    server.with(|s| s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 1, 256, 256));
    assert_eq!(
        proxy.download(&icon(99)).await.expect_err("missing").code(),
        "sgdb.not_found"
    );
    server.with(|s| s.fail("sgdb-asset-image", 503, "sgdb.busy", Some(5)));
    assert_eq!(
        proxy.download(&icon(1)).await.expect_err("busy").code(),
        "sgdb.rate_limited"
    );
    // An asset with an ID that is not one is not asked.
    assert_eq!(
        proxy.download(&icon(0)).await.expect_err("bad id").code(),
        "sgdb.invalid_input"
    );
    assert_eq!(server.with(|s| s.count("sgdb-asset-image")), 2);
}

// The asset pipeline with the proxy (assets::sgdb_images).

mod pipeline {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sgdb::{DownloadedImage, Game, SgdbError, SgdbFuture};
    use tempfile::TempDir;

    use super::*;
    use crate::assets::{RefreshMode, RefreshOutcome};
    use crate::db::testing::insert_game;
    use crate::ids::GameId;
    use crate::secrets::SecretInput;

    /// SteamGridDB through the user's key: one icon and one hero for every game.
    #[derive(Default)]
    struct KeyImages {
        calls: AtomicUsize,
    }

    impl KeyImages {
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl SgdbSource for KeyImages {
        fn search<'a>(&'a self, _term: &'a str) -> SgdbFuture<'a, Vec<Game>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Ok(vec![Game {
                    id: GAME,
                    name: "Hades".to_owned(),
                    verified: true,
                    release_date: None,
                }])
            })
        }
        fn game(&self, _id: u64) -> SgdbFuture<'_, Game> {
            Box::pin(async { Err(SgdbError::NotFound) })
        }
        fn assets(&self, game_id: u64, kind: AssetKind) -> SgdbFuture<'_, Vec<Asset>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Ok(vec![Asset {
                    id: 77,
                    game_id,
                    kind,
                    width: 256,
                    height: 256,
                    format: ImageFormat::Png,
                    score: 1,
                    url: "https://cdn2.steamgriddb.com/x.png".to_owned(),
                }])
            })
        }
        fn download<'a>(&'a self, _asset: &'a Asset) -> SgdbFuture<'a, DownloadedImage> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Ok(DownloadedImage {
                    format: ImageFormat::Png,
                    bytes: png_bytes(),
                })
            })
        }
    }

    struct Fixture {
        core: Core,
        server: FakeServer,
        key: Arc<KeyImages>,
        _images: TempDir,
    }

    /// A core with an images folder, paired with a fake server whose proxy is `proxy`, and the
    /// fake key source (used only once a key is stored). The server has an icon and a hero of
    /// [`GAME`].
    async fn fixture(proxy: bool) -> Fixture {
        let images = tempfile::tempdir().expect("images");
        let core = Core::open_temporary_with_images(images.path())
            .await
            .expect("core");
        let server = FakeServer::start().await;
        server.with(|s| {
            s.info.sgdb_proxy = proxy;
            s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, 1, 256, 256);
            s.seed_sgdb_asset(GAME, SgdbAssetKind::Hero, 2, 1920, 620);
        });
        connect(core.cloud(), &server).await;
        core.cloud().forget_sgdb_proxy_flag();
        let key = Arc::new(KeyImages::default());
        core.assets().use_fake_sgdb(key.clone());
        Fixture {
            core,
            server,
            key,
            _images: images,
        }
    }

    impl Fixture {
        async fn set_key(&self) {
            self.core
                .secrets()
                .set_sgdb_api_key(SecretInput::new("abcdef0123456789".into()))
                .await
                .expect("key");
        }

        /// A game whose SGDB ID is [`GAME`].
        async fn game(&self) -> GameId {
            let id = insert_game(&self.core, "Hades").await;
            sqlx::query("UPDATE game SET sgdb_id = ?2 WHERE id = ?1")
                .bind(id)
                .bind(i64::try_from(GAME).expect("id"))
                .execute(self.core.pool())
                .await
                .expect("sgdb id");
            id
        }

        async fn paths(&self, id: GameId) -> (Option<String>, Option<String>) {
            sqlx::query_as("SELECT icon_path, hero_path FROM game WHERE id = ?1")
                .bind(id)
                .fetch_one(self.core.pool())
                .await
                .expect("paths")
        }

        fn proxy_calls(&self) -> (usize, usize) {
            self.server
                .with(|s| (s.count("sgdb-assets"), s.count("sgdb-asset-image")))
        }
    }

    const BOTH: RefreshOutcome = RefreshOutcome {
        icon_updated: true,
        hero_updated: true,
    };

    #[tokio::test]
    async fn the_proxy_alone_gives_an_icon_and_a_hero() {
        let f = fixture(true).await;
        let available = f.core.assets().sgdb_available().await;
        assert!(!available.key && available.proxy);
        let game = f.game().await;
        let outcome = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(outcome, BOTH);
        let (icon, hero) = f.paths(game).await;
        assert!(icon.is_some() && hero.is_some());
        assert_eq!(f.proxy_calls(), (2, 2));
        assert_eq!(f.key.calls(), 0);
    }

    #[tokio::test]
    async fn a_game_without_an_sgdb_id_is_searched_through_the_proxy() {
        let f = fixture(true).await;
        f.server.with(|s| {
            s.sgdb_games = vec![protocol::SgdbGame {
                id: GAME,
                name: "Hades".to_owned(),
                release_year: None,
                verified: true,
            }];
        });
        let game = insert_game(&f.core, "Hades").await;
        let outcome = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(outcome, BOTH);
        assert_eq!(f.server.with(|s| s.count("sgdb-search")), 1);
        assert_eq!(f.key.calls(), 0);
    }

    #[tokio::test]
    async fn the_proxy_comes_before_the_key() {
        let f = fixture(true).await;
        f.set_key().await;
        let game = f.game().await;
        let outcome = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(outcome, BOTH);
        assert_eq!(f.proxy_calls(), (2, 2));
        assert_eq!(f.key.calls(), 0);
    }

    #[tokio::test]
    async fn a_failing_proxy_falls_back_to_the_key() {
        let f = fixture(true).await;
        f.set_key().await;
        let game = f.game().await;
        // The hero's list fails: the icon comes from the proxy, the hero through the key.
        f.server
            .with(|s| s.fail_after("sgdb-assets", 1, 503, "sgdb.busy"));
        let outcome = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(outcome, BOTH);
        assert_eq!(f.proxy_calls(), (2, 1));
        // The key: the hero's list and its download.
        assert_eq!(f.key.calls(), 2);

        // A server error on both: everything through the key.
        f.server.with(|s| {
            s.fail("sgdb-assets", 500, "internal", None);
            s.fail("sgdb-assets", 500, "internal", None);
        });
        let before = f.key.calls();
        f.core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(f.key.calls() - before, 4);
    }

    #[tokio::test]
    async fn not_found_on_the_proxy_does_not_fall_back() {
        let f = fixture(true).await;
        f.set_key().await;
        // The proxy does not know the game.
        let game = f.game().await;
        f.server.with(|s| {
            s.sgdb_unknown.insert(GAME);
        });
        let error = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect_err("not found");
        assert_eq!(error.code(), "sgdb.not_found");
        assert_eq!(f.key.calls(), 0);
    }

    #[tokio::test]
    async fn a_failing_proxy_without_a_key_is_the_error() {
        let f = fixture(true).await;
        let game = f.game().await;
        f.server.with(|s| {
            s.fail("sgdb-assets", 503, "sgdb.busy", Some(3));
            s.fail("sgdb-assets", 503, "sgdb.busy", Some(3));
        });
        let error = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect_err("busy");
        assert_eq!(error.code(), "sgdb.rate_limited");
        assert_eq!(f.key.calls(), 0);
    }

    #[tokio::test]
    async fn without_a_proxy_or_a_key_there_is_no_source() {
        let f = fixture(false).await;
        let available = f.core.assets().sgdb_available().await;
        assert!(!available.key && !available.proxy);
        let game = f.game().await;
        let error = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect_err("no source");
        assert_eq!(error.code(), "sgdb.no_key");
        assert_eq!(f.proxy_calls(), (0, 0));

        // A key alone: the key.
        f.set_key().await;
        assert!(f.core.assets().sgdb_available().await.key);
        let outcome = f
            .core
            .assets()
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(outcome, BOTH);
        assert_eq!(f.proxy_calls(), (0, 0));
        assert_eq!(f.key.calls(), 4);
    }

    #[tokio::test]
    async fn a_new_game_gets_its_images_from_the_proxy_without_a_key() {
        let f = fixture(true).await;
        let game = f.game().await;
        let outcome = f
            .core
            .assets()
            .populate_new_game(game, None)
            .await
            .expect("populate");
        assert_eq!(outcome, BOTH);
        assert_eq!(f.proxy_calls(), (2, 2));
        assert_eq!(f.key.calls(), 0);

        // Without the proxy and a key, SGDB is not asked.
        let f = fixture(false).await;
        let game = f.game().await;
        let outcome = f
            .core
            .assets()
            .populate_new_game(game, None)
            .await
            .expect("populate");
        assert_eq!(outcome, RefreshOutcome::default());
        assert_eq!(f.proxy_calls(), (0, 0));
        assert_eq!(f.key.calls(), 0);
    }
}
