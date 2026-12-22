//! The previews and the choices through the whole service: pictures, lists, the disk cache and
//! the errors ([ADR 0100] §§ 1 and 2). The queue has its own tests with a paused clock.
//!
//! [ADR 0100]: ../../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

use base64::Engine;

use super::*;

const ICON: ImageKind = ImageKind::Icon;
const HERO: ImageKind = ImageKind::Hero;

/// The picture of a preview, decoded as the PNG that it must be.
fn picture(preview: SgdbPreview) -> (u32, u32) {
    let SgdbPreview::Ready { url, width, height } = preview else {
        panic!("no picture: {preview:?}");
    };
    let data = url.strip_prefix("data:image/png;base64,").expect("prefix");
    let png = base64::engine::general_purpose::STANDARD
        .decode(data)
        .expect("base64");
    let size = decode::decode(&png, &[Format::Png])
        .expect("a PNG")
        .dimensions();
    assert_eq!(size, (width, height));
    size
}

async fn with_key(fake: FakeSgdb) -> (Fixture, Arc<FakeSgdb>) {
    let f = fixture().await;
    f.set_key().await;
    let fake = f.use_fake(fake);
    (f, fake)
}

fn cached_file(f: &Fixture, name: &str) -> PathBuf {
    f.core
        .backups()
        .data_folder()
        .join("cache")
        .join("sgdb")
        .join(name)
}

#[tokio::test]
async fn a_preview_is_a_small_png_and_costs_two_calls_once() {
    let (f, fake) = with_key(sgdb_fake_with_images(7)).await;
    let assets = f.core.assets();
    let icon = assets.sgdb_preview(1, 7, ICON).await.expect("icon");
    assert_eq!(picture(icon), (96, 96));
    let hero = assets.sgdb_preview(1, 7, HERO).await.expect("hero");
    assert_eq!(picture(hero), (480, 155));
    let calls = [
        "assets 7 Icon",
        "download 10",
        "assets 7 Hero",
        "download 20",
    ];
    assert_eq!(fake.calls(), calls);
    // The second look costs nothing, and neither do the choice and the game.
    assets.sgdb_preview(2, 7, ICON).await.expect("again");
    let choices = assets.sgdb_choices(7, ICON).await.expect("choices");
    assert_eq!(
        choices,
        [SgdbChoice {
            id: 10,
            width: 256,
            height: 256
        }]
    );
    let choice = assets.sgdb_choice_preview(2, 7, 10, ICON).await;
    assert_eq!(picture(choice.expect("choice")), (96, 96));
    let game = f.game_with_exe("Hades", 16).await;
    assets.set_sgdb_id(game.id, Some(7)).await.expect("match");
    assets
        .refresh(game.id, RefreshMode::SgdbFull)
        .await
        .expect("refresh");
    assert_eq!(fake.calls(), calls);
    let icon = f.get(game.id).await.icon_file.expect("icon");
    assert_eq!(image_size(&icon), (256, 256), "the game gets the full size");
}

#[tokio::test]
async fn the_same_preview_at_once_makes_its_calls_once() {
    let (f, fake) = with_key(sgdb_fake_with_images(7)).await;
    let assets = f.core.assets();
    let (a, b, c) = tokio::join!(
        assets.sgdb_preview(1, 7, ICON),
        assets.sgdb_preview(2, 7, ICON),
        assets.sgdb_preview(3, 7, ICON)
    );
    for answer in [a, b, c] {
        assert_eq!(picture(answer.expect("picture")), (96, 96));
    }
    assert_eq!(fake.calls(), ["assets 7 Icon", "download 10"]);
}

#[tokio::test]
async fn no_image_is_no_error_and_a_missing_or_refused_key_is() {
    let f = fixture().await;
    let assets = f.core.assets();
    f.use_fake(sgdb_fake_with_images(7));
    let error = assets.sgdb_preview(1, 7, ICON).await.expect_err("no key");
    assert_eq!(error.code(), "sgdb.no_key");
    let error = assets.sgdb_choices(7, ICON).await.expect_err("no key");
    assert_eq!(error.code(), "sgdb.no_key");
    f.set_key().await;
    f.use_fake(FakeSgdb {
        fail: Some(SgdbError::Unauthorized),
        ..FakeSgdb::default()
    });
    let error = assets.sgdb_preview(1, 7, ICON).await.expect_err("refused");
    assert_eq!(error.code(), "sgdb.unauthorized");
    // SteamGridDB knows no such game, the game has no image, and the asset is not in the list.
    f.use_fake(FakeSgdb {
        fail: Some(SgdbError::NotFound),
        ..FakeSgdb::default()
    });
    let none = assets.sgdb_preview(1, 7, ICON).await.expect("no game");
    assert_eq!(none, SgdbPreview::None);
    assert!(assets.sgdb_choices(7, HERO).await.expect("none").is_empty());
    let fake = f.use_fake(FakeSgdb::default());
    let none = assets.sgdb_preview(1, 7, ICON).await.expect("no image");
    assert_eq!(none, SgdbPreview::None);
    let none = assets.sgdb_choice_preview(1, 7, 5, ICON).await;
    assert_eq!(none.expect("not in the list"), SgdbPreview::None);
    assert_eq!(fake.calls(), ["assets 7 Icon"]);
    for id in [0, u64::MAX] {
        let error = assets.sgdb_preview(1, id, ICON).await.expect_err("no ID");
        assert_eq!(error.code(), "sgdb.invalid_input");
        let error = assets.sgdb_choices(id, ICON).await.expect_err("no ID");
        assert_eq!(error.code(), "sgdb.invalid_input");
    }
}

#[tokio::test]
async fn a_hostile_image_gives_no_preview_and_is_not_kept() {
    let mut hostile = sgdb_fake_with_images(7);
    hostile
        .downloads
        .insert(10, download(bomb_png(100_000, 100_000)));
    let (f, _) = with_key(hostile).await;
    let error = f
        .core
        .assets()
        .sgdb_preview(1, 7, ICON)
        .await
        .expect_err("a bomb");
    assert_eq!(error.code(), "assets.invalid_image");
    assert!(!cached_file(&f, "key-icon-10").exists());
}

#[tokio::test]
async fn a_damaged_cache_file_is_downloaded_again() {
    let (f, fake) = with_key(sgdb_fake_with_images(7)).await;
    let assets = f.core.assets();
    assets.sgdb_preview(1, 7, ICON).await.expect("first");
    let file = cached_file(&f, "key-icon-10");
    let whole = std::fs::read(&file).expect("cached");
    // Cut short, a bomb with the right magic number, and no image at all.
    for damaged in [
        whole[..whole.len() / 2].to_vec(),
        bomb_png(100_000, 100_000),
        b"<html>".to_vec(),
    ] {
        std::fs::write(&file, damaged).expect("damage");
        let before = fake.calls().len();
        let again = assets.sgdb_preview(1, 7, ICON).await.expect("again");
        assert_eq!(picture(again), (96, 96));
        assert_eq!(fake.calls()[before..], ["download 10"]);
        assert_eq!(std::fs::read(&file).expect("cached"), whole);
    }
}

#[tokio::test]
async fn a_cache_that_cannot_be_used_changes_nothing() {
    let (f, fake) = with_key(sgdb_fake_with_images(7)).await;
    std::fs::write(f.core.backups().data_folder().join("cache"), "a file").expect("block");
    let assets = f.core.assets();
    for _ in 0..2 {
        let icon = assets.sgdb_preview(1, 7, ICON).await.expect("icon");
        assert_eq!(picture(icon), (96, 96));
    }
    assert_eq!(
        fake.calls(),
        ["assets 7 Icon", "download 10", "download 10"]
    );
}

#[tokio::test]
async fn the_choices_are_the_best_30_best_first() {
    let icons = (1..=50)
        .map(|id| sgdb_asset(id, 7, AssetKind::Icon, id as u32 * 8, id as u32 * 8))
        .chain([sgdb_asset(60, 7, AssetKind::Icon, 1024, 512)])
        .collect();
    let (f, _) = with_key(FakeSgdb {
        icons,
        ..FakeSgdb::default()
    })
    .await;
    let choices = f.core.assets().sgdb_choices(7, ICON).await.expect("list");
    let ids: Vec<u64> = choices.iter().map(|choice| choice.id).collect();
    assert_eq!(ids, (21..=50).rev().collect::<Vec<_>>());
    assert_eq!(ids.len(), MAX_CHOICES);
}

#[tokio::test]
async fn a_cancelled_request_gets_no_calls() {
    let (f, fake) = with_key(sgdb_fake_with_images(7)).await;
    let assets = f.core.assets();
    assets.sgdb_previews_cancel(5);
    let answer = assets.sgdb_preview(5, 7, ICON).await.expect("answer");
    assert_eq!(answer, SgdbPreview::Cancelled);
    assert!(fake.calls().is_empty());
}

#[test]
fn a_preview_in_json() {
    let json = |preview: &SgdbPreview| serde_json::to_value(preview).expect("json");
    assert_eq!(
        json(&SgdbPreview::Ready {
            url: "data:x".to_owned(),
            width: 1,
            height: 2
        }),
        serde_json::json!({ "outcome": "ready", "url": "data:x", "width": 1, "height": 2 })
    );
    assert_eq!(
        json(&SgdbPreview::None),
        serde_json::json!({ "outcome": "none" })
    );
    assert_eq!(
        json(&SgdbPreview::Cancelled),
        serde_json::json!({ "outcome": "cancelled" })
    );
}
