//! The picture service and the picture step of a sync run, against the fake server.

use image::ImageEncoder;
use protocol::{PictureCrop, WireTime};
use uuid::Uuid;

use super::store;
use crate::Core;
use crate::cloud::fake_server::{ApproveAll, FakeServer, png_bytes, webp_bytes};
use crate::cloud::sync::RunOutcome;
use crate::cloud::sync_tests::{account, connect, run, setup};
use crate::cloud::{Cloud, OutboxKind, PictureChoice, rejections};
use crate::events::CoreEvent;

/// A paired cloud whose server has `social` and `pictures`.
async fn paired() -> (Core, Cloud, FakeServer) {
    let (core, cloud, server) = setup().await;
    server.set_social_flags(true, true);
    connect(&cloud, &server).await;
    (core, cloud, server)
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let raw = vec![90u8; (width * height * 3) as usize];
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&raw, width, height, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

async fn choose(cloud: &Cloud, bytes: &[u8]) -> PictureChoice {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("picked");
    std::fs::write(&path, bytes).unwrap();
    cloud.pictures_choose(path).await.expect("choose")
}

/// `(avatar_path, avatar_updated_at)`.
async fn local(core: &Core) -> (Option<String>, Option<i64>) {
    sqlx::query_as("SELECT avatar_path, avatar_updated_at FROM local_users WHERE id = ?1")
        .bind(core.local_user_id())
        .fetch_one(core.pool())
        .await
        .unwrap()
}

/// The payload of the `profile.update` row, if there is one.
async fn row(core: &Core) -> Option<serde_json::Value> {
    let payload: Option<Option<String>> =
        sqlx::query_scalar("SELECT payload FROM sync_outbox WHERE kind = ?1")
            .bind(OutboxKind::ProfileUpdate)
            .fetch_optional(core.pool())
            .await
            .unwrap();
    payload.map(|p| serde_json::from_str(&p.expect("a payload")).unwrap())
}

fn pending(core: &Core) -> bool {
    store::pending_path(core.backups().data_folder()).exists()
}

/// The absolute path of the local picture, which must exist.
fn picture_file(cloud: &Cloud, relative: &str) -> std::path::PathBuf {
    let path = store::resolve(&cloud.picture_root(), relative).expect("the stored shape");
    assert!(path.is_file(), "the local picture exists");
    path
}

fn server_time(server: &FakeServer) -> Option<i64> {
    server.with(|s| s.social.pictures_updated_at.map(WireTime::unix_ms))
}

fn writes(server: &FakeServer) -> usize {
    server.with(|s| {
        s.count("pictures-upload") + s.count("pictures-pick") + s.count("pictures-remove")
    })
}

fn crop(x: u32, y: u32, size: u32) -> PictureCrop {
    PictureCrop { x, y, size }
}

#[tokio::test]
async fn an_upload_goes_to_the_server_with_its_type_and_crop() {
    let (core, cloud, server) = paired().await;
    let mut events = core.events().subscribe();
    let bytes = png(300, 200);
    let choice = choose(&cloud, &bytes).await;
    assert_eq!((choice.width, choice.height), (300, 200));
    // Past the edge: clamped as the web UI does.
    cloud
        .pictures_upload(&choice.token, crop(250, 10, 100))
        .await
        .expect("upload");
    let upload = server.with(|s| s.social.picture_uploads.last().cloned().unwrap());
    assert_eq!(upload.content_type, "image/png");
    assert_eq!(upload.bytes, bytes);
    assert_eq!(upload.crop, Some(crop(200, 10, 100)));
    let (path, updated_at) = local(&core).await;
    let file = picture_file(&cloud, &path.unwrap());
    let stored = image::open(&file).unwrap();
    assert_eq!((stored.width(), stored.height()), (512, 512));
    assert_eq!(updated_at, server_time(&server));
    assert_eq!(
        account(&core).await.picture_id,
        server.with(|s| s.social.current_picture)
    );
    assert_eq!(row(&core).await, None);
    let status = cloud.pictures_status().await.unwrap();
    assert!(status.available && !status.pending);
    assert_eq!(status.picture_file.as_deref(), file.to_str());
    let mut changed = false;
    while let Ok(event) = events.try_recv() {
        changed |= matches!(event, CoreEvent::ProfileChanged(_));
    }
    assert!(changed, "profile-changed");
    // The token is used up.
    let again = cloud.pictures_upload(&choice.token, crop(0, 0, 10)).await;
    assert_eq!(again.unwrap_err().code(), "pictures.choice_expired");
}

#[tokio::test]
async fn a_refused_upload_changes_nothing() {
    let (core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(64, 64)).await;
    server.with(|s| s.set_permissions(false, true));
    let error = cloud
        .pictures_upload(&choice.token, crop(0, 0, 64))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "pictures.upload_not_allowed");
    assert_eq!(local(&core).await, (None, None));
    assert_eq!(row(&core).await, None);
    assert!(!pending(&core));
    // The token is used once: the user picks the file again.
    server.with(|s| s.set_permissions(true, true));
    assert_eq!(
        cloud
            .pictures_upload(&choice.token, crop(0, 0, 64))
            .await
            .unwrap_err()
            .code(),
        "pictures.choice_expired"
    );
    let again = choose(&cloud, &png(64, 64)).await;
    cloud
        .pictures_upload(&again.token, crop(0, 0, 64))
        .await
        .expect("upload");
}

#[tokio::test]
async fn a_pick_token_is_used_once_and_another_token_leaves_it_kept() {
    let (_core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(64, 64)).await;
    // Another token takes nothing.
    assert_eq!(
        cloud
            .pictures_upload(&Uuid::new_v4().to_string(), crop(0, 0, 1))
            .await
            .unwrap_err()
            .code(),
        "pictures.choice_expired"
    );
    // A failed upload uses the token too.
    server.with(|s| s.fail("pictures-upload", 422, "validation.failed", None));
    assert_eq!(
        cloud
            .pictures_upload(&choice.token, crop(0, 0, 64))
            .await
            .unwrap_err()
            .code(),
        "pictures.invalid"
    );
    assert_eq!(
        cloud
            .pictures_upload(&choice.token, crop(0, 0, 64))
            .await
            .unwrap_err()
            .code(),
        "pictures.choice_expired"
    );
    assert_eq!(writes(&server), 1, "one upload reached the server");
}

#[tokio::test]
async fn a_second_render_while_one_runs_is_busy_and_keeps_the_pick() {
    let (_core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(64, 64)).await;
    let shared = cloud.pictures_shared();
    let slot = shared.render_slot().expect("free");
    assert_eq!(
        cloud
            .pictures_upload(&choice.token, crop(0, 0, 64))
            .await
            .unwrap_err()
            .code(),
        "pictures.busy"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("picked");
    std::fs::write(&path, png(8, 8)).unwrap();
    assert_eq!(
        cloud.pictures_choose(path).await.unwrap_err().code(),
        "pictures.busy"
    );
    drop(slot);
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 64))
        .await
        .expect("the pick was kept");
    assert_eq!(writes(&server), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_fifo_is_refused_without_blocking() {
    let (_core, cloud, _server) = paired().await;
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("picked");
    store::tests::mkfifo(&fifo);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        cloud.pictures_choose(fifo.clone()),
    )
    .await
    .expect("no block");
    assert_eq!(result.unwrap_err().code(), "pictures.unsupported_type");
    // The open with `O_NONBLOCK` does not block on a FIFO either.
    assert_eq!(
        super::read_picked(&fifo).unwrap_err().code(),
        "pictures.unsupported_type"
    );
}

#[tokio::test]
async fn an_upload_waits_while_the_server_fails_and_the_next_run_sends_it() {
    let (core, cloud, server) = paired().await;
    // The server's clock runs an hour ahead of this PC's.
    let ahead = crate::db::now() + 3_600_000;
    server.with(|s| {
        s.set_picture_clock(WireTime::from_unix_ms(ahead).unwrap());
        s.seed_picture(true);
    });
    assert!(matches!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    ));
    assert_eq!(local(&core).await.1, Some(ahead));

    let bytes = png(100, 80);
    let choice = choose(&cloud, &bytes).await;
    server.with(|s| s.fail("pictures-upload", 503, "pictures.busy", Some(5)));
    cloud
        .pictures_upload(&choice.token, crop(10, 5, 60))
        .await
        .expect("applied locally");
    let (path, updated_at) = local(&core).await;
    picture_file(&cloud, path.as_deref().unwrap());
    assert_eq!(
        updated_at,
        Some(ahead + 1),
        "the last server time plus 1 ms"
    );
    assert_eq!(account(&core).await.picture_id, None);
    assert_eq!(
        row(&core).await,
        Some(serde_json::json!({
            "action": "upload",
            "content_type": "image/png",
            "crop": { "x": 10, "y": 5, "size": 60 },
        }))
    );
    assert!(pending(&core));
    assert_eq!(
        std::fs::read(store::pending_path(core.backups().data_folder())).unwrap(),
        bytes
    );
    assert!(cloud.pictures_status().await.unwrap().pending);

    assert!(matches!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    ));
    let upload = server.with(|s| s.social.picture_uploads.last().cloned().unwrap());
    assert_eq!(upload.bytes, bytes);
    assert_eq!(upload.crop, Some(crop(10, 5, 60)));
    assert_eq!(row(&core).await, None);
    assert!(!pending(&core));
    assert_eq!(local(&core).await.1, server_time(&server));
    assert_eq!(local(&core).await.0, path, "the local picture stays");
    assert_eq!(
        account(&core).await.picture_id,
        server.with(|s| s.social.current_picture)
    );
}

#[tokio::test]
async fn an_offline_change_with_a_slow_server_clock_takes_now() {
    let (core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(40, 40)).await;
    server.with(|s| s.fail("pictures-upload", 500, "internal", None));
    let before = crate::db::now();
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 40))
        .await
        .expect("applied locally");
    let updated_at = local(&core).await.1.unwrap();
    assert!(updated_at >= before && updated_at <= crate::db::now());
}

#[tokio::test]
async fn a_refused_row_is_rejected_and_the_server_wins_in_the_same_run() {
    let (core, cloud, server) = paired().await;
    let seeded = server.with(|s| s.seed_picture(true));
    let choice = choose(&cloud, &png(50, 50)).await;
    server.with(|s| s.fail("pictures-upload", 503, "pictures.busy", None));
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 50))
        .await
        .expect("applied locally");
    let offline_path = local(&core).await.0;

    server.with(|s| s.set_permissions(false, true));
    let report = run(&cloud).await;
    assert!(
        matches!(report.outcome, RunOutcome::Done { .. }),
        "{report:?}"
    );
    let mut conn = core.pool().acquire().await.unwrap();
    let rejected = rejections::list(&mut conn, account(&core).await.id)
        .await
        .unwrap();
    drop(conn);
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].kind, OutboxKind::ProfileUpdate);
    assert_eq!(rejected[0].code, "devices.upload_not_allowed");
    assert_eq!(row(&core).await, None);
    assert!(!pending(&core));
    // The server's picture replaced the local one.
    let (path, updated_at) = local(&core).await;
    assert_ne!(path, offline_path);
    picture_file(&cloud, path.as_deref().unwrap());
    assert_eq!(updated_at, server_time(&server));
    assert_eq!(account(&core).await.picture_id, Some(seeded));
}

#[tokio::test]
async fn a_newer_server_picture_is_downloaded_and_equal_times_change_nothing() {
    let (core, cloud, server) = paired().await;
    let id = server.with(|s| s.seed_picture(true));
    run(&cloud).await;
    let (path, updated_at) = local(&core).await;
    let file = picture_file(&cloud, path.as_deref().unwrap());
    let stored = image::open(&file).unwrap().into_rgba8();
    assert_eq!(stored.dimensions(), (512, 512));
    assert_eq!(updated_at, server_time(&server));
    assert_eq!(account(&core).await.picture_id, Some(id));
    let downloads = server.with(|s| s.count("picture-image"));
    assert_eq!(downloads, 1);

    run(&cloud).await;
    assert_eq!(writes(&server), 0, "equal times: no write call");
    assert_eq!(server.with(|s| s.count("picture-image")), downloads);
    assert_eq!(local(&core).await, (path, updated_at));
}

#[tokio::test]
async fn a_removal_on_the_server_clears_the_local_picture() {
    let (core, cloud, server) = paired().await;
    server.with(|s| s.seed_picture(true));
    run(&cloud).await;
    let (path, _) = local(&core).await;
    let file = picture_file(&cloud, path.as_deref().unwrap());
    let later = server_time(&server).unwrap() + 5000;
    server.with(|s| {
        s.social.current_picture = None;
        s.social.pictures_updated_at = Some(WireTime::from_unix_ms(later).unwrap());
    });
    run(&cloud).await;
    assert_eq!(local(&core).await, (None, Some(later)));
    assert!(!file.exists());
    assert_eq!(account(&core).await.picture_id, None);
}

#[tokio::test]
async fn a_newer_local_picture_without_a_row_is_uploaded_without_a_crop() {
    let (core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(70, 90)).await;
    server.with(|s| s.fail("pictures-upload", 503, "pictures.busy", None));
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 70))
        .await
        .expect("applied locally");
    // The row was refused or belongs to an older pairing: only the time says the PC is newer.
    sqlx::query("DELETE FROM sync_outbox WHERE kind = ?1")
        .bind(OutboxKind::ProfileUpdate)
        .execute(core.pool())
        .await
        .unwrap();
    let (path, _) = local(&core).await;
    let local_png = std::fs::read(picture_file(&cloud, path.as_deref().unwrap())).unwrap();
    run(&cloud).await;
    let upload = server.with(|s| s.social.picture_uploads.last().cloned().unwrap());
    assert_eq!(upload.content_type, "image/png");
    assert_eq!(upload.crop, None);
    assert_eq!(upload.bytes, local_png);
    assert_eq!(local(&core).await.1, server_time(&server));
    assert_eq!(local(&core).await.0, path);
}

#[tokio::test]
async fn hostile_downloads_are_bad_responses_and_store_nothing() {
    let (core, cloud, server) = paired().await;
    server.with(|s| s.seed_picture(true));
    let mut big = webp_bytes(16, [1, 2, 3]);
    big.resize(2 * 1024 * 1024 + 1, 0);
    for (content_type, bytes) in [
        ("image/png", webp_bytes(512, [1, 2, 3])),
        ("image/webp", png_bytes()),
        ("image/webp", big),
        ("image/webp", webp_bytes(4096, [1, 2, 3])),
    ] {
        server.with(|s| s.set_picture_image(content_type, bytes.clone()));
        let error = cloud.pictures_history().await.unwrap_err();
        assert_eq!(error.code(), "cloud.bad_response", "{content_type}");
        let report = run(&cloud).await;
        assert_eq!(
            report.outcome,
            RunOutcome::Done { errors: true },
            "{content_type}"
        );
        assert_eq!(local(&core).await, (None, None), "{content_type}");
        assert!(
            !cloud.picture_root().join("profile").exists() || {
                std::fs::read_dir(cloud.picture_root().join("profile"))
                    .unwrap()
                    .next()
                    .is_none()
            }
        );
    }
}

#[tokio::test]
async fn a_pick_online_and_offline() {
    let (core, cloud, server) = paired().await;
    let older = server.with(|s| s.seed_picture(false));
    let newer = server.with(|s| s.seed_picture(true));
    let history = cloud.pictures_history().await.expect("history");
    assert_eq!(
        history
            .iter()
            .map(|h| (h.id, h.current))
            .collect::<Vec<_>>(),
        vec![(newer, true), (older, false)]
    );
    assert!(history[0].preview.starts_with("data:image/png;base64,"));
    let downloads = server.with(|s| s.count("picture-image"));

    cloud.pictures_pick(older).await.expect("pick");
    assert_eq!(server.with(|s| s.social.current_picture), Some(older));
    assert_eq!(account(&core).await.picture_id, Some(older));
    let (path, updated_at) = local(&core).await;
    picture_file(&cloud, path.as_deref().unwrap());
    assert_eq!(updated_at, server_time(&server));
    assert_eq!(
        server.with(|s| s.count("picture-image")),
        downloads,
        "from the history's cache"
    );

    // Offline: applied from the cache, and queued.
    server.with(|s| s.fail("pictures-pick", 503, "busy", None));
    cloud.pictures_pick(newer).await.expect("applied locally");
    assert_eq!(account(&core).await.picture_id, Some(newer));
    assert_eq!(
        row(&core).await,
        Some(serde_json::json!({ "action": "pick", "picture_id": newer }))
    );
    assert_ne!(local(&core).await.0, path);
    assert!(
        local(&core).await.1 > updated_at,
        "later than the last server time"
    );
    run(&cloud).await;
    assert_eq!(server.with(|s| s.social.current_picture), Some(newer));
    assert_eq!(row(&core).await, None);
    assert_eq!(local(&core).await.1, server_time(&server));

    // Offline without the picture in the cache: nothing to apply.
    server.with(|s| s.fail("pictures-pick", 503, "busy", None));
    let error = cloud.pictures_pick(Uuid::new_v4()).await.unwrap_err();
    assert_eq!(error.code(), "cloud.unreachable");
    // A picture the server does not have.
    let error = cloud.pictures_pick(Uuid::new_v4()).await.unwrap_err();
    assert_eq!(error.code(), "pictures.not_found");
}

#[tokio::test]
async fn a_removal_online_and_offline() {
    let (core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(64, 64)).await;
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 64))
        .await
        .unwrap();
    let file = picture_file(&cloud, local(&core).await.0.as_deref().unwrap());
    cloud.pictures_remove().await.expect("remove");
    assert_eq!(server.with(|s| s.social.current_picture), None);
    assert_eq!(local(&core).await, (None, server_time(&server)));
    assert!(!file.exists());

    let choice = choose(&cloud, &png(64, 64)).await;
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 64))
        .await
        .unwrap();
    server.with(|s| s.fail("pictures-remove", 503, "busy", None));
    cloud.pictures_remove().await.expect("applied locally");
    assert_eq!(local(&core).await.0, None);
    assert_eq!(
        row(&core).await,
        Some(serde_json::json!({ "action": "remove" }))
    );
    assert!(server.with(|s| s.social.current_picture.is_some()));
    run(&cloud).await;
    assert_eq!(server.with(|s| s.social.current_picture), None);
    assert_eq!(row(&core).await, None);
    assert_eq!(local(&core).await, (None, server_time(&server)));
}

#[tokio::test]
async fn forget_server_clears_the_picture_and_disconnect_keeps_it() {
    let (core, cloud, server) = paired().await;
    let choice = choose(&cloud, &png(64, 64)).await;
    server.with(|s| s.fail("pictures-upload", 503, "busy", None));
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 64))
        .await
        .unwrap();
    let file = picture_file(&cloud, local(&core).await.0.as_deref().unwrap());
    assert!(pending(&core));
    cloud.disconnect().await.expect("disconnect");
    assert!(file.exists(), "a disconnect keeps the picture");
    assert!(!cloud.pictures_status().await.unwrap().available);
    assert_eq!(
        cloud.pictures_remove().await.unwrap_err().code(),
        "pictures.unavailable"
    );
    cloud.forget(&ApproveAll).await.expect("forget");
    assert_eq!(local(&core).await, (None, None));
    assert!(!file.exists());
    assert!(!pending(&core));
}

#[tokio::test]
async fn without_the_pictures_flag_there_is_no_picture_call() {
    let (core, cloud, server) = setup().await;
    server.set_social_flags(true, false);
    connect(&cloud, &server).await;
    server.with(|s| s.seed_picture(true));
    run(&cloud).await;
    let calls = server.with(|s| {
        s.data_calls()
            .into_iter()
            .filter(|c| c.starts_with("picture"))
            .count()
    });
    assert_eq!(calls, 0);
    assert_eq!(local(&core).await, (None, None));
    let status = cloud.pictures_status().await.unwrap();
    assert!(!status.available);
    let choice = choose(&cloud, &png(10, 10)).await;
    assert_eq!(
        cloud
            .pictures_upload(&choice.token, crop(0, 0, 10))
            .await
            .unwrap_err()
            .code(),
        "pictures.unavailable"
    );
}

#[tokio::test]
async fn a_svg_choice_has_a_png_preview_and_uploads_as_svg() {
    let (_core, cloud, server) = paired().await;
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><circle cx="10" cy="10" r="8" fill="red"/></svg>"#;
    let choice = choose(&cloud, svg).await;
    assert_eq!((choice.width, choice.height), (40, 20));
    assert!(choice.preview.starts_with("data:image/png;base64,"));
    assert!(!choice.preview.contains("svg"));
    cloud
        .pictures_upload(&choice.token, crop(0, 0, 20))
        .await
        .unwrap();
    let upload = server.with(|s| s.social.picture_uploads.last().cloned().unwrap());
    assert_eq!(upload.content_type, "image/svg+xml");
    assert_eq!(upload.bytes, svg.to_vec());
}
