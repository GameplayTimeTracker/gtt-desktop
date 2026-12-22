//! Exports with images, and what an import does with them (ADR 0101 § 4).

use std::path::Path;
use std::time::Duration;

use super::*;
use crate::assets::ImageKind;
use crate::assets::ImageKind::{Hero, Icon};
use crate::assets::decode::{MAX_HERO_SIDE, MAX_ICON_SIDE};
use crate::transfer::archive::{LIMITS, ZipWriter};
use crate::transfer::check::Source;

struct WithImages {
    core: Core,
    images: tempfile::TempDir,
}

async fn with_images() -> WithImages {
    let images = tempfile::tempdir().expect("tempdir");
    let core = Core::open_temporary_with_images(images.path())
        .await
        .expect("open");
    core.sessions().use_clocks(Arc::new(FakeClocks::new(NOW)));
    WithImages { core, images }
}

/// A PNG of one color, which tells the images of a test apart.
fn png(color: u8) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([color, 0, 0, 255]));
    crate::assets::decode::encode_png(&image).expect("png")
}

/// A PNG whose header names another size. It has no pixels for it, so it only decodes with 8x8.
fn sized_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = png(1);
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    bytes
}

/// The columns of an image: the path, the pick and the asset.
type Columns = (Option<String>, bool, Option<i64>);

impl WithImages {
    async fn put(&self, game: u128, kind: ImageKind, color: u8, picked: bool, asset: Option<i64>) {
        let written = self
            .core
            .assets()
            .import_image(game_id(game), kind, picked, asset, false, move || {
                Ok(png(color))
            })
            .await
            .expect("image");
        assert!(written);
    }

    async fn columns(&self, game: u128, kind: ImageKind) -> Columns {
        let sql = match kind {
            Icon => "SELECT icon_path, icon_picked, icon_sgdb_asset_id FROM game WHERE id = ?1",
            Hero => "SELECT hero_path, hero_picked, hero_sgdb_asset_id FROM game WHERE id = ?1",
        };
        sqlx::query_as(sql)
            .bind(game_id(game))
            .fetch_one(self.core.pool())
            .await
            .expect("game")
    }

    /// The color, the pick and the asset of a game's image, or `None` without an image.
    async fn image(&self, game: u128, kind: ImageKind) -> Option<(u8, bool, Option<i64>)> {
        let (path, picked, asset) = self.columns(game, kind).await;
        let bytes = std::fs::read(self.images.path().join(path?)).expect("the image file");
        let image = image::load_from_memory(&bytes).expect("a png").into_rgba8();
        Some((image.get_pixel(0, 0)[0], picked, asset))
    }

    async fn export(&self) -> (tempfile::TempDir, ExportResult) {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = self
            .core
            .transfer()
            .export_to(&dir.path().join("a.zip"), true)
            .await
            .expect("export");
        (dir, result)
    }

    async fn import(&self, bytes: Vec<u8>, mode: ImportMode) -> ImportSummary {
        match self
            .core
            .transfer()
            .import_bytes(bytes, mode, &Answer::yes())
            .await
            .expect("import")
        {
            ImportOutcome::Imported(summary) => *summary,
            ImportOutcome::Declined => panic!("declined"),
        }
    }
}

fn read(dir: &tempfile::TempDir) -> Vec<u8> {
    std::fs::read(dir.path().join("a.zip")).expect("the export")
}

fn image_field(picked: bool, asset: Option<i64>) -> Value {
    json!({ "picked": picked, "sgdb_asset_id": asset })
}

/// A zip of `file` and `images`.
fn zip(file: &Value, images: &[(u128, ImageKind, Vec<u8>)]) -> Vec<u8> {
    let time = jiff::civil::date(2026, 12, 22).at(0, 0, 0, 0);
    let mut zip = ZipWriter::new(Vec::new(), LIMITS, time);
    for (game, kind, bytes) in images {
        zip.image(game_id(*game), *kind, bytes).expect("image");
    }
    zip.json(&bytes(file)).expect("json");
    zip.finish().expect("zip")
}

/// `(in_file, written, kept, skipped_total)`.
fn counts(images: &ImportedImages) -> (u32, u32, u32, u32) {
    (
        images.in_file,
        images.written,
        images.kept,
        images.skipped_total,
    )
}

#[tokio::test]
async fn an_export_with_images_gives_the_same_images() {
    for mode in [ImportMode::Merge, ImportMode::Replace] {
        let source = with_images().await;
        for n in 1..=4 {
            insert_game(&source.core, game_id(n), &format!("Game {n}")).await;
        }
        source.put(1, Icon, 10, true, Some(77)).await;
        source.put(1, Hero, 11, false, Some(78)).await;
        source.put(2, Hero, 20, true, None).await;
        source.put(3, Icon, 30, true, None).await;
        source
            .core
            .games()
            .delete(game_id(3))
            .await
            .expect("delete");

        let (dir, result) = source.export().await;
        assert_eq!(
            result,
            ExportResult {
                file_name: "a.zip".to_owned(),
                running_sessions_left_out: 0,
                images: 4,
                images_left_out: 0,
            }
        );
        let target = with_images().await;
        let mut events = target.core.events().subscribe();
        let summary = target.import(read(&dir), mode).await;
        assert_eq!(counts(&summary.images), (4, 4, 0, 0));
        assert_eq!(target.image(1, Icon).await, Some((10, true, Some(77))));
        assert_eq!(target.image(1, Hero).await, Some((11, false, Some(78))));
        assert_eq!(target.image(2, Hero).await, Some((20, true, None)));
        // A deleted game has its image when it is restored.
        assert_eq!(target.image(3, Icon).await, Some((30, true, None)));
        assert_eq!(target.image(4, Icon).await, None);
        let changed = drain(&mut events)
            .iter()
            .filter(|e| matches!(e, CoreEvent::AssetsChanged(_)))
            .count();
        assert!(changed >= 4, "{changed}");

        // Into the core that it came from: nothing changes.
        let summary = source.import(read(&dir), ImportMode::Merge).await;
        assert_eq!(counts(&summary.images), (4, 0, 4, 0));
        assert_eq!(source.image(1, Icon).await, Some((10, true, Some(77))));
    }
}

#[tokio::test]
async fn an_export_without_images_names_none_and_imports_none() {
    let source = with_images().await;
    insert_game(&source.core, game_id(1), "Hades").await;
    source.put(1, Icon, 10, true, Some(77)).await;
    let text = export_text(&source.core).await;
    assert!(!text.contains("picked"), "{text}");
    let target = with_images().await;
    let summary = target.import(text.into_bytes(), ImportMode::Merge).await;
    assert_eq!(counts(&summary.images), (0, 0, 0, 0));
    assert_eq!(target.image(1, Icon).await, None);
}

#[tokio::test]
async fn a_merge_keeps_every_image_that_is_there_and_fills_the_gaps() {
    let here = with_images().await;
    for n in 1..=4 {
        insert_game(&here.core, game_id(n), &format!("Game {n}")).await;
    }
    here.put(1, Icon, 1, true, None).await;
    // Not picked: it stays too, although the file's was.
    here.put(2, Icon, 2, false, Some(5)).await;
    // The database names an image whose file is gone: the game shows none.
    here.put(3, Icon, 3, true, None).await;
    std::fs::remove_dir_all(here.images.path().join(uid(3))).expect("remove");

    let mut file = base();
    let mut images = Vec::new();
    for n in 1..=5 {
        let mut entry = game(n, &format!("Game {n}"));
        for kind in [Icon, Hero] {
            entry[kind.as_str()] = image_field(true, Some(900));
            images.push((n, kind, png(100)));
        }
        push(&mut file, "games", entry);
    }
    let summary = here.import(zip(&file, &images), ImportMode::Merge).await;
    assert_eq!(counts(&summary.images), (10, 8, 2, 0));
    assert_eq!(here.image(1, Icon).await, Some((1, true, None)));
    assert_eq!(here.image(2, Icon).await, Some((2, false, Some(5))));
    let from_file = Some((100, true, Some(900)));
    for (n, kind) in [
        (1, Hero),
        (2, Hero),
        (3, Icon),
        (4, Icon),
        (5, Icon),
        (5, Hero),
    ] {
        assert_eq!(here.image(n, kind).await, from_file, "{n} {kind:?}");
    }
}

#[tokio::test]
async fn a_replace_takes_the_images_of_the_file() {
    let here = with_images().await;
    for n in 1..=2 {
        insert_game(&here.core, game_id(n), &format!("Game {n}")).await;
        here.put(n, Icon, 1, true, Some(4)).await;
        here.put(n, Hero, 2, true, Some(4)).await;
    }
    let mut file = base();
    let mut one = game(1, "Game 1");
    one["icon"] = image_field(false, Some(900));
    push(&mut file, "games", one);
    let summary = here
        .import(zip(&file, &[(1, Icon, png(100))]), ImportMode::Replace)
        .await;
    assert_eq!(counts(&summary.images), (1, 1, 0, 0));
    assert_eq!(here.image(1, Icon).await, Some((100, false, Some(900))));
    assert!(!here.images.path().join(uid(2)).exists());

    // The hero that the file does not have: the automatic choice makes one from the icon, and
    // leaves the icon of the file alone although nobody picked it.
    // A debug build under load can take seconds.
    for _ in 0..1500 {
        if here.image(1, Hero).await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (_, picked, asset) = here.image(1, Hero).await.expect("an automatic hero");
    assert_eq!((picked, asset), (false, None));
    assert_eq!(here.image(1, Icon).await, Some((100, false, Some(900))));
}

#[tokio::test]
async fn a_bad_picture_is_skipped_and_listed_and_the_rest_is_imported() {
    let here = with_images().await;
    let huge = sized_png(MAX_ICON_SIDE + 1, 1);
    let jpeg = b"\xff\xd8\xff\xe0 not the format of the export".to_vec();
    let mut cut = png(1);
    cut.truncate(40);
    let mut file = base();
    let mut images = Vec::new();
    for (n, bytes) in [
        (1, b"<svg onload=alert(1)>".to_vec()),
        (2, jpeg),
        (3, huge),
        (4, cut),
        (5, Vec::new()),
        (6, png(60)),
    ] {
        let mut entry = game(n, &format!("Game {n}"));
        entry["icon"] = image_field(true, None);
        push(&mut file, "games", entry);
        images.push((n, Icon, bytes));
    }
    let summary = here.import(zip(&file, &images), ImportMode::Merge).await;
    assert_eq!(summary.games.new, 6);
    assert_eq!(counts(&summary.images), (6, 1, 0, 5));
    assert_eq!(here.image(6, Icon).await, Some((60, true, None)));
    for (n, skipped) in (1..).zip(&summary.images.skipped) {
        assert_eq!(
            *skipped,
            SkippedImage {
                game_id: game_id(n),
                kind: Icon,
                reason: ImageSkipReason::InvalidImage,
            }
        );
        // No pick without its image.
        assert_eq!(here.columns(n, Icon).await, (None, false, None));
    }
}

#[tokio::test]
async fn the_images_of_a_skipped_game_are_skipped_with_it() {
    let here = with_images().await;
    insert_game(&here.core, game_id(1), "Mine").await;
    sqlx::query("UPDATE game SET sgdb_id = 42")
        .execute(here.core.pool())
        .await
        .expect("sgdb id");
    let mut file = base();
    let mut twin = game(2, "The same game");
    twin["sgdb_id"] = json!(42);
    twin["icon"] = image_field(true, None);
    push(&mut file, "games", twin);
    let summary = here
        .import(zip(&file, &[(2, Icon, png(9))]), ImportMode::Merge)
        .await;
    assert_eq!(counts(&summary.images), (1, 0, 0, 1));
    assert_eq!(
        summary.images.skipped[0].reason,
        ImageSkipReason::GameSkipped
    );
    assert!(!here.images.path().join(uid(2)).exists());
}

#[tokio::test]
async fn the_zip_and_its_json_must_name_the_same_images() {
    let here = with_images().await;
    let with_field = |field: &str, value: Value| {
        let mut file = base();
        let mut entry = game(1, "Hades");
        entry[field] = value;
        push(&mut file, "games", entry);
        file
    };
    let both = image_field(true, None);
    for (what, bytes, field) in [
        (
            "an image that is not in the zip",
            zip(&with_field("icon", both.clone()), &[]),
            Some("icon"),
        ),
        (
            "the other kind",
            zip(&with_field("hero", both.clone()), &[(1, Icon, png(1))]),
            Some("hero"),
        ),
        (
            "an image that the game does not name",
            zip(&with_field("icon", json!(null)), &[(1, Icon, png(1))]),
            None,
        ),
        (
            "an image of a game that is not in the file",
            zip(
                &with_field("icon", both.clone()),
                &[(1, Icon, png(1)), (2, Icon, png(1))],
            ),
            None,
        ),
        (
            "an image in a JSON file",
            bytes(&with_field("icon", both.clone())),
            Some("icon"),
        ),
        (
            "an asset ID that is none",
            zip(
                &with_field("icon", image_field(true, Some(0))),
                &[(1, Icon, png(1))],
            ),
            Some("icon"),
        ),
        (
            "a field that is not one",
            zip(
                &with_field(
                    "icon",
                    json!({ "picked": true, "sgdb_asset_id": null, "path": "/x" }),
                ),
                &[(1, Icon, png(1))],
            ),
            Some("icon"),
        ),
    ] {
        let answer = Answer::yes();
        for mode in [ImportMode::Merge, ImportMode::Replace] {
            let error = here
                .core
                .transfer()
                .import_bytes(bytes.clone(), mode, &answer)
                .await
                .expect_err(what);
            assert_eq!(field_of(&error).as_deref(), field, "{what}");
        }
        assert!(answer.asked().is_empty(), "refused before the review");
    }
    assert_eq!(count(&here.core, "game").await, 0);
    assert!(!here.core.db_backups().folder().exists());
}

#[tokio::test]
async fn an_image_that_cannot_be_read_is_left_out_and_counted() {
    let source = with_images().await;
    for n in 1..=5 {
        insert_game(&source.core, game_id(n), &format!("Game {n}")).await;
        source.put(n, Icon, n as u8, true, Some(7)).await;
    }
    let path = async |n| {
        let (path, ..) = source.columns(n, Icon).await;
        source.images.path().join(path.expect("path"))
    };
    // Gone, changed, and a link to a file that is not an image of the store.
    std::fs::remove_file(path(1).await).expect("remove");
    std::fs::write(path(2).await, b"not what the name says").expect("write");
    #[cfg(unix)]
    {
        let secret = source.images.path().join("secret");
        std::fs::write(&secret, b"secret").expect("write");
        let link = path(3).await;
        std::fs::remove_file(&link).expect("remove");
        std::os::unix::fs::symlink(&secret, &link).expect("symlink");
    }
    #[cfg(not(unix))]
    std::fs::remove_file(path(3).await).expect("remove");
    // A row edited by hand.
    sqlx::query("UPDATE game SET icon_path = '../../etc/passwd' WHERE id = ?1")
        .bind(game_id(4))
        .execute(source.core.pool())
        .await
        .expect("edit");

    let (dir, result) = source.export().await;
    assert_eq!((result.images, result.images_left_out), (1, 4));
    let bytes = read(&dir);
    assert!(!bytes.windows(6).any(|w| w == b"secret"));
    let mut file = tempfile::tempfile().expect("file");
    std::io::Write::write_all(&mut file, &bytes).expect("write");
    let Source { json, archive } = check::read_source(file).expect("a valid zip");
    let json: Value = serde_json::from_slice(&json).expect("json");
    let fields: Vec<bool> = json["games"]
        .as_array()
        .expect("games")
        .iter()
        .map(|g| g["icon"].is_null())
        .collect();
    assert_eq!(fields.iter().filter(|null| **null).count(), 4);
    assert_eq!(archive.expect("a zip").images().count(), 1);
    let target = with_images().await;
    let summary = target.import(bytes, ImportMode::Merge).await;
    assert_eq!(counts(&summary.images), (1, 1, 0, 0));
}

#[tokio::test]
async fn an_export_never_overwrites() {
    let source = with_images().await;
    let dir = tempfile::tempdir().expect("tempdir");
    for (kind, chosen, wanted) in [
        (
            false,
            "data.json",
            ["data.json", "data (2).json", "data (3).json"],
        ),
        (
            true,
            "data.zip",
            ["data.zip", "data (2).zip", "data (3).zip"],
        ),
    ] {
        for name in wanted {
            let result = source
                .core
                .transfer()
                .export_to(&dir.path().join(chosen), kind)
                .await
                .expect("export");
            assert_eq!(result.file_name, name);
        }
    }
    assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 6);
    let error = source
        .core
        .transfer()
        .export_to(&dir.path().join("missing/a.json"), false)
        .await
        .expect_err("no folder");
    assert_eq!(error.code(), "internal.io");
}

#[tokio::test]
async fn an_export_that_would_not_import_is_refused_and_leaves_no_file() {
    let source = with_images().await;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= 5000)
         INSERT INTO game (id, name, added_by_id, created_at) SELECT randomblob(16), 'x', ?1, 0
         FROM n",
    )
    .bind(source.core.local_user_id())
    .execute(source.core.pool())
    .await
    .expect("5001 games");
    let dir = tempfile::tempdir().expect("tempdir");
    for include_images in [false, true] {
        let error = source
            .core
            .transfer()
            .export_to(&dir.path().join("a"), include_images)
            .await
            .expect_err("too many");
        assert_eq!(error.code(), "transfer.export_too_large");
        assert!(error.to_string().contains("too many games"));
    }
    assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 0);
}

#[tokio::test]
async fn the_review_says_how_many_images_the_file_has() {
    let here = with_images().await;
    let mut file = base();
    let mut entry = game(1, "Hades");
    entry["icon"] = image_field(true, None);
    entry["hero"] = image_field(true, None);
    push(&mut file, "games", entry);
    let bytes = zip(&file, &[(1, Icon, png(1)), (1, Hero, png(1))]);
    for mode in [ImportMode::Merge, ImportMode::Replace] {
        let answer = Answer::no();
        here.core
            .transfer()
            .import_bytes(bytes.clone(), mode, &answer)
            .await
            .expect("declined");
        let message = &answer.asked()[0].message;
        assert!(message.contains("Images in the file: 2"), "{message}");
        assert_eq!(
            message.contains("already has stays"),
            mode == ImportMode::Merge
        );
        assert!(message.contains("Chart palettes: 0 new"));
    }
    assert!(!here.images.path().join(uid(1)).exists());
}

/// Approves, after it changed the picked file.
struct ChangeTheFile<'a> {
    path: &'a Path,
    bytes: Vec<u8>,
}

impl ImportConfirmer for ChangeTheFile<'_> {
    async fn confirm(&self, _: &ImportConfirmRequest) -> Confirmation {
        // In place, so that the open handle sees it.
        std::fs::write(self.path, &self.bytes).expect("write");
        Confirmation::Approved
    }
}

#[tokio::test]
async fn a_file_that_changes_during_the_review_gives_no_unchecked_data() {
    let zip_of = |name: &str, color: u8| {
        let mut file = base();
        let mut entry = game(1, name);
        entry["icon"] = image_field(true, None);
        push(&mut file, "games", entry);
        zip(&file, &[(1, Icon, png(color))])
    };
    for new in [zip_of("Reviewed?", 200), b"PK".to_vec(), Vec::new()] {
        let here = with_images().await;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.zip");
        std::fs::write(&path, zip_of("Reviewed", 100)).expect("write");
        let confirmer = ChangeTheFile {
            path: &path,
            bytes: new,
        };
        let outcome = here
            .core
            .transfer()
            .import_file(
                here.core.transfer().begin().expect("turn"),
                &path,
                ImportMode::Merge,
                &confirmer,
            )
            .await
            .expect("import");
        let ImportOutcome::Imported(summary) = outcome else {
            panic!("declined");
        };
        // The JSON is the one that was checked and reviewed. The image is not there any more.
        assert_eq!(snapshot(&here.core).await, {
            let same = with_images().await;
            let mut file = base();
            push(&mut file, "games", game(1, "Reviewed"));
            imported(&same.core, &file, ImportMode::Merge).await;
            snapshot(&same.core).await
        });
        assert_eq!(counts(&summary.images), (1, 0, 0, 1));
        assert_eq!(
            summary.images.skipped[0].reason,
            ImageSkipReason::Unreadable
        );
        assert_eq!(here.image(1, Icon).await, None);
    }
}

#[tokio::test]
async fn an_approved_import_goes_on_when_its_page_is_gone() {
    let here = with_images().await;
    let mut file = base();
    let mut images = Vec::new();
    for n in 1..=20 {
        let mut entry = game(n, &format!("Game {n}"));
        entry["icon"] = image_field(true, None);
        push(&mut file, "games", entry);
        images.push((n, Icon, png(n as u8)));
    }
    let transfer = here.core.transfer().clone();
    let bytes = zip(&file, &images);
    let command = tokio::spawn(async move {
        transfer
            .import_bytes(bytes, ImportMode::Merge, &Answer::yes())
            .await
    });
    // The backup is made after the approval.
    while !here.core.db_backups().folder().exists() {
        assert!(!command.is_finished(), "{:?}", command.await);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    command.abort();
    for _ in 0..500 {
        if count(&here.core, "game").await == 20 && here.image(20, Icon).await.is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the import stopped");
}

/// An export never holds a larger image than GTT stores. The header alone decides: these images have
/// no pixels, so one that got past the check would be "damaged".
#[test]
fn an_imported_image_may_be_as_large_as_a_stored_one() {
    use crate::assets::decode::imported;
    for (kind, side) in [(Icon, MAX_ICON_SIDE), (Hero, MAX_HERO_SIDE)] {
        for (width, height) in [(side + 1, 1), (1, side + 1), (8192, 8192)] {
            let error = imported(&sized_png(width, height), kind).expect_err("too large");
            assert_eq!(error.code(), "assets.invalid_image");
            assert!(error.to_string().contains("that GTT stores"), "{error}");
        }
        let full = image::RgbaImage::from_pixel(side, 2, image::Rgba([9, 0, 0, 255]));
        let full = crate::assets::decode::encode_png(&full).expect("png");
        let png = imported(&full, kind).expect("the largest that GTT stores");
        let image = image::load_from_memory(&png).expect("png");
        assert_eq!((image.width(), image.height()), (side, 2));
    }
}

/// The answer to the review ends the question: from then on only the turn is held.
#[tokio::test]
async fn an_import_keeps_other_imports_and_exports_away_until_its_last_image() {
    let here = with_images().await;
    let mut file = base();
    let mut entry = game(1, "Hades");
    entry["icon"] = image_field(true, None);
    push(&mut file, "games", entry);
    let bytes = zip(&file, &[(1, Icon, png(7))]);
    // Somebody else changes the images of the game: the import waits with its image.
    let held = here.core.assets().hold_game(game_id(1)).await;
    let transfer = here.core.transfer().clone();
    let running = tokio::spawn(async move {
        transfer
            .import_bytes(bytes, ImportMode::Merge, &Answer::yes())
            .await
    });
    while count(&here.core, "game").await == 0 {
        assert!(!running.is_finished());
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(here.core.transfer().begin().is_none());
    // An update waits for it.
    let transfer = here.core.transfer().clone();
    let mut idle = tokio::spawn(async move { transfer.wait_for_idle().await });
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut idle)
            .await
            .is_err()
    );
    // The library is usable: a game can be deleted and purged. Its image is then not stored.
    here.core.games().delete(game_id(1)).await.expect("delete");
    here.core
        .games()
        .purge_unconfirmed(game_id(1))
        .await
        .expect("purge");
    drop(held);
    let outcome = running.await.expect("task").expect("import");
    let ImportOutcome::Imported(summary) = outcome else {
        panic!("declined");
    };
    assert_eq!(counts(&summary.images), (1, 0, 0, 1));
    assert_eq!(summary.images.skipped[0].reason, ImageSkipReason::NotStored);
    assert!(!here.images.path().join(uid(1)).exists());
    let turn = idle.await.expect("idle");
    assert!(here.core.transfer().begin().is_none());
    drop(turn);
    assert!(here.core.transfer().begin().is_some());
}
