//! The turns of the decodes ([`Assets::decoding`]): one at a time over the whole pipeline, also
//! when the caller is gone, without a deadlock and without a thread for the callers that wait.

use std::time::Duration;

use super::*;
use crate::assets::remote::Via;

const ICON: ImageKind = ImageKind::Icon;
const HERO: ImageKind = ImageKind::Hero;

/// Longer than any test here needs, shorter than the gate's own limit.
const LIMIT: Duration = Duration::from_secs(25);

async fn soon<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, work)
        .await
        .unwrap_or_else(|_| panic!("{what} hangs"))
}

/// SteamGridDB with one small icon and one small hero for all games.
fn small_images() -> FakeSgdb {
    FakeSgdb {
        search: vec![sgdb_game(7, "Hades")],
        icons: vec![sgdb_asset(10, 7, AssetKind::Icon, 32, 32)],
        heroes: vec![sgdb_asset(20, 7, AssetKind::Hero, 96, 31)],
        downloads: HashMap::from([(10, download(png(32, 32))), (20, download(png(96, 31)))]),
        ..FakeSgdb::default()
    }
}

#[tokio::test]
async fn cancelled_previews_do_not_pile_up_decodes() {
    let f = fixture().await;
    f.set_key().await;
    let fake = f.use_fake(small_images());
    let gate = f.core.assets().inner.gate.clone();
    gate.close();
    let ask = |request: u64, kind| {
        let assets = f.core.assets().clone();
        tokio::spawn(async move { assets.sgdb_preview(request, 7, kind).await })
    };
    let first = ask(1, ICON);
    gate.wait_started(1).await;
    f.core.assets().sgdb_previews_cancel(1);
    let answer = first.await.expect("task").expect("answer");
    assert_eq!(answer, SgdbPreview::Cancelled);
    // The decode of the cancelled preview goes on. Whatever the page asks and cancels now waits
    // for it; the calls and the look into the disk cache do not.
    for request in 2..=30 {
        let previews = [ask(request, ICON), ask(request, HERO)];
        tokio::time::sleep(Duration::from_millis(3)).await;
        f.core.assets().sgdb_previews_cancel(request);
        for preview in previews {
            let answer = soon("a cancelled preview", preview).await.expect("task");
            assert_eq!(answer.expect("answer"), SgdbPreview::Cancelled);
        }
    }
    let last = [ask(31, ICON), ask(31, HERO)];
    soon("the download", async {
        while !fake.calls().contains(&"download 20".to_owned()) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await;
    assert_eq!((gate.started(), gate.most()), (1, 1));
    gate.open();
    for preview in last {
        let answer = soon("the last preview", preview).await.expect("task");
        assert!(matches!(answer, Ok(SgdbPreview::Ready { .. })));
    }
    assert_eq!(gate.most(), 1);
}

#[tokio::test]
async fn every_image_takes_a_turn() {
    let f = fixture().await;
    f.set_key().await;
    f.use_fake(small_images());
    let assets = f.core.assets();
    let gate = &assets.inner.gate;
    let game = f.game_with_exe("Hades", 16).await.id;
    assets.set_sgdb_id(game, Some(7)).await.expect("match");
    let mut before = gate.started();
    let turns = |before: &mut usize| {
        let now = gate.started();
        now - std::mem::replace(before, now)
    };
    let file = f.write("custom.png", &png(8, 8));
    assets
        .set_custom_from_file(game, ICON, &file)
        .await
        .expect("custom");
    assert_eq!(turns(&mut before), 1, "a file of the user");
    assets
        .refresh(game, RefreshMode::IconFromExe)
        .await
        .expect("program");
    assert_eq!(turns(&mut before), 1, "the icon from the program");
    assets
        .refresh(game, RefreshMode::HeroFromIcon)
        .await
        .expect("hero");
    assert_eq!(turns(&mut before), 1, "the hero from the icon");
    assets
        .import_image(game, ICON, true, None, false, || Ok(png(9, 9)))
        .await
        .expect("import");
    assert_eq!(turns(&mut before), 1, "an image of an import");
    assets.sgdb_choose(game, ICON, 10).await.expect("choose");
    assert_eq!(turns(&mut before), 1, "a choice, downloaded");
    assets.use_best(game, HERO).await.expect("best");
    assert_eq!(turns(&mut before), 1, "the best image, downloaded");
    for kind in ImageKind::BOTH {
        assets.clear(game, kind).await.expect("clear");
    }
    assets
        .refresh(game, RefreshMode::SgdbFull)
        .await
        .expect("refresh");
    assert_eq!(turns(&mut before), 2, "a refresh from the disk cache");
    assets.sgdb_preview(1, 7, ICON).await.expect("preview");
    assert_eq!(turns(&mut before), 1, "a preview from the disk cache");
    assert_eq!(gate.most(), 1);
}

#[test]
fn many_games_at_once_neither_deadlock_nor_take_the_threads_of_others() {
    // Two threads for all blocking work: callers that held one while they wait would take both.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let f = fixture().await;
        f.set_key().await;
        f.use_fake(small_images());
        let assets = f.core.assets();
        let file = f.write("custom.png", &png(8, 8));
        let mut games = Vec::new();
        for n in 0..30 {
            let name = format!("Game {n}");
            games.push(crate::db::testing::insert_game(&f.core, &name).await);
        }
        let gate = assets.inner.gate.clone();
        gate.close();
        let mut tasks = tokio::task::JoinSet::new();
        for (n, game) in games.iter().copied().enumerate() {
            // Two for each game, so that some wait for a game's lock and some for the decode.
            for action in [n % 4, (n + 1) % 4] {
                let (assets, file) = (assets.clone(), file.clone());
                tasks.spawn(async move {
                    match action {
                        0 => assets
                            .refresh(game, RefreshMode::SgdbFull)
                            .await
                            .map(|_| ()),
                        1 => assets.set_custom_from_file(game, ICON, &file).await,
                        2 => assets
                            .import_image(game, HERO, false, None, false, || Ok(png(9, 9)))
                            .await
                            .map(|_| ()),
                        _ => assets.sgdb_preview(n as u64, 7, HERO).await.map(|_| ()),
                    }
                });
            }
        }
        gate.wait_started(1).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        for _ in 0..20 {
            soon("other blocking work", tokio::task::spawn_blocking(|| ()))
                .await
                .expect("other work");
        }
        assert_eq!(gate.started(), 1);
        gate.open();
        soon("the games", async {
            while let Some(done) = tasks.join_next().await {
                done.expect("task").expect("image");
            }
        })
        .await;
        assert_eq!(gate.most(), 1);
        assert_eq!(assets.inner.decodes.available_permits(), MAX_DECODES);
        assert_eq!(assets.inner.stores.available_permits(), MAX_STORES);
    });
}

#[tokio::test]
async fn a_decode_that_panics_or_fails_gives_its_turn_back() {
    let f = fixture().await;
    let assets = f.core.assets();
    let error = assets
        .decoding(|| -> CoreResult<()> { panic!("a decoder that panics") })
        .await
        .expect_err("panicked");
    assert_eq!(error.code(), "internal.unexpected");
    let bomb = f.write("bomb.png", &bomb_png(100_000, 100_000));
    let game = crate::db::testing::insert_game(&f.core, "Hades").await;
    let error = assets
        .set_custom_from_file(game, ICON, &bomb)
        .await
        .expect_err("a bomb");
    assert_eq!(error.code(), "assets.invalid_image");
    soon("the next decode", assets.decoding(|| Ok(())))
        .await
        .expect("free again");
}

#[tokio::test]
async fn few_downloads_wait_for_the_decode_however_many_games_are_refreshed() {
    let f = fixture().await;
    f.set_key().await;
    // Every game has a hero of its own, so that no download comes from the disk cache.
    const GAMES: u64 = 24;
    let id = |n: u64| 100 + n;
    let fake = f.use_fake(FakeSgdb {
        icons: vec![sgdb_asset(10, 7, AssetKind::Icon, 32, 32)],
        heroes: (0..GAMES)
            .map(|n| sgdb_asset(id(n), 7, AssetKind::Hero, 96, 31))
            .collect(),
        downloads: (0..GAMES)
            .map(|n| (id(n), download(png(96, 31))))
            .chain([(10, download(png(32, 32)))])
            .collect(),
        ..FakeSgdb::default()
    });
    let assets = f.core.assets();
    let gate = assets.inner.gate.clone();
    let mut games = Vec::new();
    for n in 0..GAMES {
        let game = crate::db::testing::insert_game(&f.core, &format!("Game {n}")).await;
        games.push(game);
    }
    gate.close();
    let mut tasks = tokio::task::JoinSet::new();
    for (n, game) in (0..GAMES).zip(games.iter().copied()) {
        let assets = assets.clone();
        tasks.spawn(async move {
            // `sgdb_choose` without the match: two games cannot have the same one.
            let _lock = assets.hold_game(game).await;
            assets.choose_via(Via::Key, game, 7, HERO, id(n)).await
        });
    }
    gate.wait_started(1).await;
    let downloads = || {
        let calls = fake.calls();
        calls.iter().filter(|c| c.starts_with("download")).count()
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(downloads(), MAX_STORES);
    // An import does not wait behind them for a place, only for the decode.
    let import = {
        let (assets, game) = (
            assets.clone(),
            crate::db::testing::insert_game(&f.core, "X").await,
        );
        tokio::spawn(async move {
            assets
                .import_image(game, HERO, false, None, false, || Ok(png(9, 9)))
                .await
        })
    };
    gate.open();
    soon("the games", async {
        while let Some(done) = tasks.join_next().await {
            done.expect("task").expect("image");
        }
        import.await.expect("task").expect("import");
    })
    .await;
    assert_eq!(downloads(), GAMES as usize);
    assert_eq!(assets.inner.stores.available_permits(), MAX_STORES);
}

#[tokio::test]
async fn an_action_that_fails_or_is_dropped_gives_its_place_back() {
    let f = fixture().await;
    f.set_key().await;
    f.use_fake(FakeSgdb {
        downloads: HashMap::from([(10, download(b"no image".to_vec()))]),
        heroes: Vec::new(),
        ..small_images()
    });
    let assets = f.core.assets();
    let game = crate::db::testing::insert_game(&f.core, "Hades").await;
    assets.set_sgdb_id(game, Some(7)).await.expect("match");
    for _ in 0..=MAX_STORES {
        soon("the choice", assets.sgdb_choose(game, ICON, 10))
            .await
            .expect_err("no image");
    }
    let gate = &assets.inner.gate;
    gate.close();
    let before = gate.started();
    let dropped = {
        let assets = assets.clone();
        tokio::spawn(async move { assets.sgdb_choose(game, ICON, 10).await })
    };
    gate.wait_started(before + 1).await;
    assert_eq!(assets.inner.stores.available_permits(), MAX_STORES - 1);
    dropped.abort();
    assert!(dropped.await.expect_err("dropped").is_cancelled());
    assert_eq!(assets.inner.stores.available_permits(), MAX_STORES);
    gate.open();
}
