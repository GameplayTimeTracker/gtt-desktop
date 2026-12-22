//! Picked images, the refresh that downloads only what is missing, and "use the best-rated
//! image" ([ADR 0100] §§ 3 and 4).
//!
//! [ADR 0100]: ../../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

use super::*;
use crate::games::ImageOrigin;

const ICON: ImageKind = ImageKind::Icon;
const HERO: ImageKind = ImageKind::Hero;

const NONE: ImageOrigin = ImageOrigin {
    picked: false,
    sgdb_asset_id: None,
};

const fn sgdb_image(asset: i64, picked: bool) -> ImageOrigin {
    ImageOrigin {
        picked,
        sgdb_asset_id: Some(asset),
    }
}

const PICKED_LOCAL: ImageOrigin = ImageOrigin {
    picked: true,
    sgdb_asset_id: None,
};

const fn outcome(icon: ImageOutcome, hero: ImageOutcome) -> RefreshOutcome {
    RefreshOutcome {
        icon: Some(icon),
        hero: Some(hero),
    }
}

/// SGDB game 42 with two icons (10 is the best) and two heroes (20 is the best).
fn two_of_each() -> FakeSgdb {
    let mut fake = sgdb_fake_with_images(42);
    fake.icons.push(sgdb_asset(11, 42, AssetKind::Icon, 64, 64));
    fake.heroes
        .push(sgdb_asset(21, 42, AssetKind::Hero, 960, 310));
    fake.downloads.insert(11, download(png(64, 64)));
    fake.downloads.insert(21, download(png(960, 310)));
    fake
}

impl Fixture {
    async fn origins(&self, id: GameId) -> (ImageOrigin, ImageOrigin) {
        let game = self.get(id).await;
        (game.icon_origin, game.hero_origin)
    }

    async fn refresh(&self, id: GameId, mode: RefreshMode) -> CoreResult<RefreshOutcome> {
        self.core.assets().refresh(id, mode).await
    }

    /// A game matched to SGDB game 42, with a key and [`two_of_each`].
    async fn matched_game(&self) -> (GameId, Arc<FakeSgdb>) {
        self.set_key().await;
        let game = self.game_with_exe("Hades", 24).await.id;
        self.core
            .assets()
            .set_sgdb_id(game, Some(42))
            .await
            .expect("match");
        (game, self.use_fake(two_of_each()))
    }

    /// Everything about the game's images, to show that nothing changed.
    async fn images(&self, id: GameId) -> (GameDetail, Vec<String>) {
        (self.get(id).await, self.files_of(id))
    }
}

/// Every row of the table of ADR 0100 § 4.
#[tokio::test]
async fn how_an_image_came_decides_whether_it_is_picked() {
    let f = fixture().await;
    let (game, _) = f.matched_game().await;
    let assets = f.core.assets();
    assert_eq!(f.origins(game).await, (NONE, NONE));

    // The automatic choice for a new game, from SteamGridDB and from this computer.
    assets.populate_new_game(game, None).await.expect("new");
    assert_eq!(
        f.origins(game).await,
        (sgdb_image(10, false), sgdb_image(20, false))
    );
    let local = f.game_with_exe("Local", 24).await.id;
    f.core
        .settings()
        .set("assets.prefer_sgdb", serde_json::json!(false))
        .await
        .expect("setting");
    let made = assets.populate_new_game(local, None).await.expect("new");
    assert_eq!(made, BOTH_UPDATED);
    assert_eq!(f.origins(local).await, (NONE, NONE));

    // A SteamGridDB refresh.
    for kind in ImageKind::BOTH {
        assets.clear(game, kind).await.expect("clear");
    }
    f.refresh(game, RefreshMode::SgdbFull)
        .await
        .expect("refresh");
    assert_eq!(
        f.origins(game).await,
        (sgdb_image(10, false), sgdb_image(20, false))
    );

    // A choice among the images of SteamGridDB.
    assets.sgdb_choose(game, ICON, 11).await.expect("icon");
    assets.sgdb_choose(game, HERO, 21).await.expect("hero");
    assert_eq!(
        f.origins(game).await,
        (sgdb_image(11, true), sgdb_image(21, true))
    );
    let shown = f.get(game).await;
    assert_eq!(image_size(&shown.icon_file.expect("icon")), (64, 64));
    assert_eq!(image_size(&shown.hero_file.expect("hero")), (960, 310));

    // A file from the picker.
    let file = f.write("mine.png", &png(40, 40));
    for kind in ImageKind::BOTH {
        assets
            .set_custom_from_file(game, kind, &file)
            .await
            .expect("custom");
    }
    assert_eq!(f.origins(game).await, (PICKED_LOCAL, PICKED_LOCAL));

    // Remove takes the pick away.
    for kind in ImageKind::BOTH {
        assets.clear(game, kind).await.expect("clear");
    }
    assert_eq!(f.origins(game).await, (NONE, NONE));

    // "Icon from the program" and "Hero image from the icon".
    let done = f
        .refresh(game, RefreshMode::IconFromExe)
        .await
        .expect("exe");
    assert_eq!(done.icon, Some(ImageOutcome::Updated));
    assert_eq!(f.origins(game).await, (PICKED_LOCAL, NONE));
    f.refresh(game, RefreshMode::HeroFromIcon)
        .await
        .expect("hero");
    assert_eq!(f.origins(game).await, (PICKED_LOCAL, PICKED_LOCAL));
}

#[tokio::test]
async fn a_refresh_keeps_picked_images_and_says_so() {
    let f = fixture().await;
    let (game, fake) = f.matched_game().await;
    let file = f.write("mine.png", &png(40, 40));
    let assets = f.core.assets();
    assets
        .set_custom_from_file(game, ICON, &file)
        .await
        .expect("custom");
    let before = f.get(game).await.icon_file;
    let done = f.refresh(game, RefreshMode::SgdbFull).await.expect("one");
    assert_eq!(done, outcome(ImageOutcome::Kept, ImageOutcome::Updated));
    assert_eq!(f.get(game).await.icon_file, before);
    assert_eq!(fake.calls(), ["assets 42 Hero", "download 20"]);

    // Both picked: no call at all, also without a source.
    assets
        .set_custom_from_file(game, HERO, &file)
        .await
        .expect("custom");
    let before = f.images(game).await;
    f.core.secrets().clear_sgdb_api_key().await.expect("no key");
    let done = f.refresh(game, RefreshMode::SgdbFull).await.expect("none");
    assert_eq!(done, outcome(ImageOutcome::Kept, ImageOutcome::Kept));
    assert_eq!(fake.calls().len(), 2);
    assert_eq!(f.images(game).await, before);

    // "Icon from the program" replaces a picked image: the user asked for exactly that.
    f.refresh(game, RefreshMode::IconFromExe)
        .await
        .expect("exe");
    assert_ne!(f.get(game).await.icon_file, before.0.icon_file);

    // Remove, and the next refresh fills the place.
    f.set_key().await;
    assets.clear(game, HERO).await.expect("clear");
    let done = f.refresh(game, RefreshMode::SgdbFull).await.expect("fill");
    assert_eq!(done, outcome(ImageOutcome::Kept, ImageOutcome::Updated));
}

#[tokio::test]
async fn a_kept_image_next_to_a_missing_or_failed_one() {
    let f = fixture().await;
    let (game, _) = f.matched_game().await;
    let file = f.write("mine.png", &png(40, 40));
    f.core
        .assets()
        .set_custom_from_file(game, ICON, &file)
        .await
        .expect("custom");
    f.use_fake(FakeSgdb {
        heroes: Vec::new(),
        ..two_of_each()
    });
    let done = f.refresh(game, RefreshMode::SgdbFull).await.expect("kept");
    assert_eq!(done, outcome(ImageOutcome::Kept, ImageOutcome::NotFound));
    // A failure that is not "not found" is the answer.
    f.use_fake(FakeSgdb {
        fail: Some(SgdbError::Network),
        ..two_of_each()
    });
    let error = f
        .refresh(game, RefreshMode::SgdbFull)
        .await
        .expect_err("no network");
    assert_eq!(error.code(), "sgdb.network");
}

#[tokio::test]
async fn a_new_game_never_loses_an_image_that_the_user_picked_first() {
    let f = fixture().await;
    let (game, fake) = f.matched_game().await;
    let file = f.write("mine.png", &png(40, 40));
    let assets = f.core.assets();
    assets
        .set_custom_from_file(game, ICON, &file)
        .await
        .expect("custom");
    let before = f.get(game).await.icon_file;
    let done = assets.populate_new_game(game, None).await.expect("new");
    assert_eq!(done, outcome(ImageOutcome::Kept, ImageOutcome::Updated));
    assert_eq!(f.get(game).await.icon_file, before);
    assert!(!fake.calls().iter().any(|call| call.contains("Icon")));
}

#[tokio::test]
async fn an_unchanged_refresh_downloads_and_writes_nothing() {
    let f = fixture().await;
    let (game, fake) = f.matched_game().await;
    assert_eq!(
        f.refresh(game, RefreshMode::SgdbFull).await.expect("first"),
        BOTH_UPDATED
    );
    let before = f.images(game).await;
    let updated_at = async || -> Option<i64> {
        sqlx::query_scalar("SELECT updated_at FROM game WHERE id = ?1")
            .bind(game)
            .fetch_one(f.core.pool())
            .await
            .expect("time")
    };
    let changed = updated_at().await;
    let calls = fake.calls().len();
    // The disk cache must not be what saves the download.
    let cache = f.core.backups().data_folder().join("cache");
    std::fs::remove_dir_all(&cache).expect("empty the cache");
    f.core.assets().forget_sgdb();
    let mut events = f.core.events().subscribe();
    assert_eq!(
        f.refresh(game, RefreshMode::SgdbFull).await.expect("again"),
        outcome(ImageOutcome::Unchanged, ImageOutcome::Unchanged)
    );
    assert_eq!(
        fake.calls()[calls..],
        ["assets 42 Icon", "assets 42 Hero"],
        "the lists only"
    );
    assert_eq!(f.images(game).await, before);
    assert_eq!(updated_at().await, changed);
    assert!(asset_events(&mut events).is_empty());
    assert!(!cache.exists());

    // A file that is gone comes back, and another best image replaces the old one.
    std::fs::remove_file(before.0.icon_file.as_deref().expect("icon")).expect("remove");
    let mut newer = two_of_each();
    newer
        .heroes
        .push(sgdb_asset(5, 42, AssetKind::Hero, 1920, 620));
    newer.downloads.insert(5, download(png(1920, 621)));
    let fake = f.use_fake(newer);
    assert_eq!(
        f.refresh(game, RefreshMode::SgdbFull).await.expect("newer"),
        BOTH_UPDATED
    );
    assert!(fake.calls().contains(&"download 5".to_owned()));
    assert_eq!(
        f.origins(game).await,
        (sgdb_image(10, false), sgdb_image(5, false))
    );
}

/// A pick protects an image, not an empty place.
#[tokio::test]
async fn a_picked_image_whose_file_is_gone_is_fetched_again() {
    let f = fixture().await;
    let (game, _) = f.matched_game().await;
    let file = f.write("mine.png", &png(40, 40));
    f.core
        .assets()
        .set_custom_from_file(game, ICON, &file)
        .await
        .expect("custom");
    let icon = f.get(game).await.icon_file.expect("icon");
    std::fs::remove_file(icon).expect("remove");
    let done = f.refresh(game, RefreshMode::SgdbFull).await.expect("fill");
    assert_eq!(done, BOTH_UPDATED);
    assert_eq!(f.origins(game).await.0, sgdb_image(10, false));
}

#[tokio::test]
async fn only_an_asset_of_the_match_and_the_kind_can_be_chosen() {
    let f = fixture().await;
    let (game, fake) = f.matched_game().await;
    let assets = f.core.assets();
    f.refresh(game, RefreshMode::SgdbFull).await.expect("first");
    let before = f.images(game).await;
    // A hero is no icon, and an unknown ID is nothing.
    for asset in [20, 999, 0, u64::MAX] {
        let error = assets
            .sgdb_choose(game, ICON, asset)
            .await
            .expect_err("not in the list");
        assert_eq!(error.code(), "sgdb.not_found", "{asset}");
    }
    assert_eq!(f.images(game).await, before);
    assert!(!fake.calls().contains(&"download 999".to_owned()));

    // The image that the game shows already is only marked: no download.
    let calls = fake.calls().len();
    assets.sgdb_choose(game, ICON, 10).await.expect("mark");
    assert_eq!(f.origins(game).await.0, sgdb_image(10, true));
    assert_eq!(fake.calls().len(), calls);

    // One that cannot be used changes nothing.
    let mut broken = two_of_each();
    broken.downloads.insert(11, download(b"<html>".to_vec()));
    f.use_fake(broken);
    let before = f.images(game).await;
    let error = assets
        .sgdb_choose(game, ICON, 11)
        .await
        .expect_err("damaged");
    assert_eq!(error.code(), "assets.invalid_image");
    assert_eq!(f.images(game).await, before);

    // Without a match there is no list to choose from.
    assets.set_sgdb_id(game, None).await.expect("no match");
    let error = assets.sgdb_choose(game, ICON, 10).await.expect_err("none");
    assert_eq!(error.code(), "validation.invalid");
    let error = assets
        .sgdb_choose(GameId::generate(), ICON, 10)
        .await
        .expect_err("no game");
    assert_eq!(error.code(), "game.not_found");
}

#[tokio::test]
async fn use_best_drops_the_pick_and_keeps_everything_when_it_fails() {
    let f = fixture().await;
    let (game, _) = f.matched_game().await;
    let assets = f.core.assets();
    assets.sgdb_choose(game, ICON, 11).await.expect("choose");
    assets.sgdb_choose(game, HERO, 21).await.expect("choose");
    let before = f.images(game).await;

    let mut broken = two_of_each();
    broken
        .downloads
        .insert(10, download(bomb_png(100_000, 100_000)));
    let failing = [
        (
            FakeSgdb {
                fail: Some(SgdbError::Network),
                ..two_of_each()
            },
            "sgdb.network",
        ),
        (
            FakeSgdb {
                icons: Vec::new(),
                ..two_of_each()
            },
            "sgdb.not_found",
        ),
        (broken, "assets.invalid_image"),
    ];
    for (fake, code) in failing {
        f.use_fake(fake);
        let error = assets.use_best(game, ICON).await.expect_err(code);
        assert_eq!(error.code(), code);
        assert_eq!(f.images(game).await, before, "{code}");
    }

    f.use_fake(two_of_each());
    assets.use_best(game, ICON).await.expect("best");
    assert_eq!(
        f.origins(game).await,
        (sgdb_image(10, false), sgdb_image(21, true)),
        "only the icon"
    );
    // The best one that was picked only loses its mark.
    assets.sgdb_choose(game, ICON, 10).await.expect("pick");
    let fake = f.use_fake(two_of_each());
    assets.use_best(game, ICON).await.expect("best");
    assert_eq!(f.origins(game).await.0, sgdb_image(10, false));
    assert_eq!(fake.calls(), ["assets 42 Icon"]);
    // Without a match, by the name, as a refresh.
    assets.set_sgdb_id(game, None).await.expect("no match");
    assets.use_best(game, HERO).await.expect("best");
    assert_eq!(f.origins(game).await.1, sgdb_image(20, false));
}

/// The rows of a deleted game keep their images and picks, so a restore brings them back.
#[tokio::test]
async fn delete_and_restore_keep_the_pick() {
    let f = fixture().await;
    let (game, _) = f.matched_game().await;
    f.core
        .assets()
        .sgdb_choose(game, ICON, 11)
        .await
        .expect("choose");
    f.core.games().delete(game).await.expect("delete");
    let error = f
        .core
        .assets()
        .use_best(game, ICON)
        .await
        .expect_err("deleted");
    assert_eq!(error.code(), "game.not_found");
    let restored = f.core.games().restore(game).await.expect("restore");
    assert_eq!(restored.icon_origin, sgdb_image(11, true));
    assert!(restored.icon_file.is_some());
}

#[tokio::test]
async fn the_database_refuses_a_pick_without_an_image() {
    let f = fixture().await;
    let (game, _) = f.matched_game().await;
    for bad in [
        "icon_picked = 1",
        "hero_picked = 1",
        "icon_sgdb_asset_id = 5",
        "hero_sgdb_asset_id = 5",
        "icon_path = 'x', icon_picked = 2",
        "icon_path = 'x', icon_sgdb_asset_id = 0",
        "icon_picked = NULL",
    ] {
        let sql = format!("UPDATE game SET {bad} WHERE id = ?1");
        let result = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(game)
            .execute(f.core.pool())
            .await;
        assert!(result.is_err(), "{bad}");
    }
    sqlx::query(
        "UPDATE game SET icon_path = 'x', icon_picked = 1, icon_sgdb_asset_id = 5 WHERE id = ?1",
    )
    .bind(game)
    .execute(f.core.pool())
    .await
    .expect("with an image");
}
