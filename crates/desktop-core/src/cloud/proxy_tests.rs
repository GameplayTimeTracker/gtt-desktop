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
    let address = core.cloud().sgdb_server().await.expect("address");
    let proxy = CloudSgdb::new(core.cloud().clone(), address);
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
    use crate::assets::{ImageKind, ImageOutcome, RefreshMode, RefreshOutcome, SgdbPreview};
    use crate::cloud::ConnectOutcome;
    use crate::cloud::fake_server::{ApproveAll, Browser, FakeUi};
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

    /// A PNG of `side` pixels, which tells the sources of a test apart.
    fn square(side: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(side, side, image::Rgba([1, 2, 3, 255]));
        crate::assets::decode::encode_png(&image).expect("png")
    }

    /// Another server with the proxy on and one icon of [`GAME`], `asset`, of `side` pixels. It
    /// names the same user as `like`.
    async fn another_server(like: &FakeServer, asset: u64, side: u32) -> FakeServer {
        let server = FakeServer::start().await;
        let user = like.with(|s| s.user.clone());
        server.with(|s| {
            s.user = user;
            s.info.sgdb_proxy = true;
            s.seed_sgdb_asset(GAME, SgdbAssetKind::Icon, asset, 256, 256);
            s.set_sgdb_asset_image(GAME, asset, "image/png", square(side));
        });
        server
    }

    async fn move_to(core: &Core, server: &FakeServer) {
        let ui = FakeUi::new(server, true, Browser::Approve);
        let url = crate::cloud::normalize(&server.url).expect("url");
        let outcome = core
            .cloud()
            .change_url_checked(url, &ui)
            .await
            .expect("change");
        assert_eq!(outcome, ConnectOutcome::Connected);
    }

    async fn disconnect_and_forget(core: &Core) {
        core.cloud().disconnect().await.expect("disconnect");
        core.cloud().forget(&ApproveAll).await.expect("forget");
    }

    /// The width of the best icon's preview: which source's picture it is.
    async fn icon_width(core: &Core, request: u64) -> u32 {
        let preview = core
            .assets()
            .sgdb_preview(request, GAME, ImageKind::Icon)
            .await
            .expect("preview");
        match preview {
            SgdbPreview::Ready { width, .. } => width,
            other => panic!("no picture: {other:?}"),
        }
    }

    fn cache_files(core: &Core) -> Vec<String> {
        let folder = core.backups().data_folder().join("cache").join("sgdb");
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .expect("cache")
            .map(|e| e.expect("entry").file_name().into_string().expect("utf-8"))
            .collect();
        names.sort();
        names
    }

    /// Every source has an icon with the ID 77: the first server a wrong one.
    #[tokio::test]
    async fn a_picture_of_one_server_is_not_used_for_another_one_nor_for_the_key() {
        let f = fixture(false).await;
        let a = another_server(&f.server, 77, 40).await;
        let b = another_server(&f.server, 77, 50).await;
        move_to(&f.core, &a).await;
        assert_eq!(icon_width(&f.core, 1).await, 40);
        assert_eq!(cache_files(&f.core).len(), 1);

        move_to(&f.core, &b).await;
        assert_eq!(icon_width(&f.core, 2).await, 50);
        assert_eq!(b.with(|s| s.count("sgdb-asset-image")), 1);
        // A game gets the picture of the server that is asked, too.
        let game = f.game().await;
        f.core
            .assets()
            .sgdb_choose(game, ImageKind::Icon, 77)
            .await
            .expect("choose");
        let stored = f.core.games().get(game).await.expect("game").icon_file;
        let bytes = std::fs::read(stored.expect("icon")).expect("file");
        assert_eq!(bytes, square(50));

        disconnect_and_forget(&f.core).await;
        f.set_key().await;
        assert_eq!(icon_width(&f.core, 3).await, 16);
        assert_eq!(f.key.calls(), 2);
        let files = cache_files(&f.core);
        assert_eq!(files.len(), 3, "{files:?}");
        assert_eq!(files[0], "key-icon-77");
        assert!(files[1..].iter().all(|n| n.starts_with('p')), "{files:?}");

        // Back at the first server, its own files serve again, but not its old lists.
        let ui = FakeUi::new(&a, true, Browser::Approve);
        f.core
            .cloud()
            .connect_begin(&a.url, "PC", &ui)
            .await
            .expect("connect");
        assert_eq!(icon_width(&f.core, 4).await, 40);
        assert_eq!(a.with(|s| s.count("sgdb-assets")), 2);
        assert_eq!(a.with(|s| s.count("sgdb-asset-image")), 1);
    }

    #[tokio::test]
    async fn a_list_and_a_pause_of_one_server_do_not_reach_another_one() {
        let f = fixture(false).await;
        let a = another_server(&f.server, 5, 40).await;
        let b = another_server(&f.server, 6, 50).await;
        move_to(&f.core, &a).await;
        let assets = f.core.assets();
        let ids = async |kind| -> Result<Vec<u64>, String> {
            assets
                .sgdb_choices(GAME, kind)
                .await
                .map(|list| list.iter().map(|choice| choice.id).collect())
                .map_err(|error| error.code().to_string())
        };
        assert_eq!(ids(ImageKind::Icon).await, Ok(vec![5]));
        a.with(|s| s.fail("sgdb-assets", 429, "rate_limited", Some(3600)));
        let refused = Err("sgdb.rate_limited".to_owned());
        assert_eq!(ids(ImageKind::Hero).await, refused);
        assert_eq!(ids(ImageKind::Hero).await, refused);
        assert_eq!(a.with(|s| s.count("sgdb-assets")), 2, "it pauses");

        move_to(&f.core, &b).await;
        assert_eq!(ids(ImageKind::Icon).await, Ok(vec![6]));
        assert_eq!(ids(ImageKind::Hero).await, Ok(vec![]));

        // A pause ends with a forgotten account too, also at the same address.
        b.with(|s| s.fail("sgdb-assets", 429, "rate_limited", Some(3600)));
        let error = assets.sgdb_choices(GAME + 1, ImageKind::Icon).await;
        assert_eq!(error.expect_err("refused").code(), "sgdb.rate_limited");
        disconnect_and_forget(&f.core).await;
        connect(f.core.cloud(), &b).await;
        assert_eq!(ids(ImageKind::Icon).await, Ok(vec![6]));
        assert_eq!(b.with(|s| s.count("sgdb-assets")), 4, "asked again");
    }

    /// A call that began for one server is not sent to the next one, which has other assets.
    #[tokio::test]
    async fn a_proxy_of_the_old_address_calls_nobody() {
        let f = fixture(true).await;
        let address = f.core.cloud().sgdb_server().await.expect("address");
        let old = CloudSgdb::new(f.core.cloud().clone(), address);
        old.assets(GAME, AssetKind::Icon).await.expect("before");
        let b = another_server(&f.server, 1, 50).await;
        move_to(&f.core, &b).await;
        let seen = f.proxy_calls();
        let list = old.assets(GAME, AssetKind::Icon).await;
        assert_eq!(list.expect_err("list").code(), "sgdb.network");
        let image = old.download(&icon(1)).await;
        assert_eq!(image.expect_err("image").code(), "sgdb.network");
        assert_eq!(f.proxy_calls(), seen);
        assert_eq!(b.with(|s| s.count("sgdb-assets")), 0);
        assert_eq!(b.with(|s| s.count("sgdb-asset-image")), 0);
    }

    const BOTH: RefreshOutcome = RefreshOutcome {
        icon: Some(ImageOutcome::Updated),
        hero: Some(ImageOutcome::Updated),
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

        // A server error on both: everything through the key. The lists are not in memory any
        // more, and the images are new ones.
        f.core.assets().forget_sgdb();
        sqlx::query("UPDATE game SET icon_sgdb_asset_id = NULL, hero_sgdb_asset_id = NULL")
            .execute(f.core.pool())
            .await
            .expect("other images");
        std::fs::remove_dir_all(f.core.backups().data_folder().join("cache")).expect("no cache");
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

    // The previews and the choices (ADR 0100).

    fn is_ready(preview: &crate::assets::SgdbPreview) -> bool {
        matches!(preview, crate::assets::SgdbPreview::Ready { .. })
    }

    #[tokio::test]
    async fn previews_come_through_the_proxy_and_serve_the_game_too() {
        use crate::assets::ImageKind::{Hero, Icon};
        let f = fixture(true).await;
        let assets = f.core.assets();
        assert!(is_ready(
            &assets.sgdb_preview(1, GAME, Icon).await.expect("icon")
        ));
        assert!(is_ready(
            &assets.sgdb_preview(1, GAME, Hero).await.expect("hero")
        ));
        assert_eq!(f.proxy_calls(), (2, 2));
        let game = f.game().await;
        assets.sgdb_choose(game, Icon, 1).await.expect("choose");
        assets
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(
            f.proxy_calls(),
            (2, 2),
            "no call for the choice and the game"
        );
        // An asset ID that is not in the list never reaches the server.
        assert_eq!(
            assets
                .sgdb_choose(game, Icon, 777)
                .await
                .expect_err("unknown")
                .code(),
            "sgdb.not_found"
        );
        assert_eq!(f.proxy_calls(), (2, 2));
    }

    #[tokio::test]
    async fn a_refused_preview_waits_for_retry_after_without_a_key() {
        let f = fixture(true).await;
        f.server
            .with(|s| s.fail("sgdb-assets", 429, "rate_limited", Some(2)));
        let start = std::time::Instant::now();
        let icon = f
            .core
            .assets()
            .sgdb_preview(1, GAME, crate::assets::ImageKind::Icon)
            .await
            .expect("after the pause");
        assert!(is_ready(&icon));
        assert!(start.elapsed() >= std::time::Duration::from_millis(1900));
        assert_eq!(f.proxy_calls(), (2, 1));
    }

    #[tokio::test]
    async fn with_a_key_a_refused_preview_and_the_next_ones_take_the_key() {
        use crate::assets::ImageKind::{Hero, Icon};
        let f = fixture(true).await;
        f.set_key().await;
        f.server
            .with(|s| s.fail("sgdb-assets", 429, "rate_limited", Some(600)));
        let assets = f.core.assets();
        assert!(is_ready(
            &assets.sgdb_preview(1, GAME, Icon).await.expect("icon")
        ));
        assert!(is_ready(
            &assets.sgdb_preview(1, GAME, Hero).await.expect("hero")
        ));
        assert_eq!(f.proxy_calls(), (1, 0));
        assert_eq!(f.key.calls(), 4);
        // Previews that already waited for the proxy when it refused go to the key too.
        assets.forget_sgdb();
        f.server.with(|s| {
            for _ in 0..4 {
                s.fail("sgdb-assets", 429, "rate_limited", Some(600));
            }
        });
        let mut many = tokio::task::JoinSet::new();
        for n in 1..=10 {
            let assets = assets.clone();
            many.spawn(async move { assets.sgdb_preview(2, GAME + n, Icon).await });
        }
        let all = tokio::time::timeout(std::time::Duration::from_secs(30), many.join_all())
            .await
            .expect("no preview waits 10 minutes");
        for answer in all {
            assert!(is_ready(&answer.expect("through the key")));
        }
        assert!(f.proxy_calls().0 <= 5, "{:?}", f.proxy_calls());
        let (proxy_calls, key_calls) = (f.proxy_calls(), f.key.calls());
        // A refresh does not wait 10 minutes either, and does not ask the server.
        let game = f.game().await;
        let outcome = assets
            .refresh(game, RefreshMode::SgdbFull)
            .await
            .expect("refresh");
        assert_eq!(outcome, BOTH);
        assert_eq!(f.proxy_calls(), proxy_calls);
        assert_eq!(
            f.key.calls() - key_calls,
            2,
            "the lists; the images are cached"
        );
    }

    #[tokio::test]
    async fn a_refused_refresh_fails_at_once_and_says_when_to_try_again() {
        let f = fixture(true).await;
        let game = f.game().await;
        f.server
            .with(|s| s.fail("sgdb-assets", 429, "rate_limited", Some(600)));
        let assets = f.core.assets();
        for _ in 0..2 {
            let error = assets
                .refresh(game, RefreshMode::SgdbFull)
                .await
                .expect_err("refused");
            assert_eq!(error.code(), "sgdb.rate_limited");
            assert!(crate::error::ErrorPayload::from(&error).details.is_some());
        }
        assert_eq!(f.proxy_calls(), (1, 0), "one refused call, not four");
    }
}
