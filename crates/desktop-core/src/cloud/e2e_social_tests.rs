//! The end-to-end test of D2 ([ADR 0090] § Tests): presence, the private session and the profile
//! picture of the desktop core against the real `gtt-server`, with a second, logged-in web client
//! that reads what the web UI reads.
//!
//! It is ignored: it needs a running server, which `scripts/e2e-save-sync.sh` starts with Docker
//! and tears down again ([docs/guides/e2e-save-sync.md]). It is not part of CI. Run it by hand
//! against another server with:
//!
//! ```text
//! GTT_E2E_SERVER_URL=http://127.0.0.1:<port> GTT_E2E_EMAIL=<email> GTT_E2E_PASSWORD=<password> \
//!   cargo test -p desktop-core --lib e2e_social -- --ignored --nocapture
//! ```
//!
//! The account must have no profile picture and no live session yet.
//!
//! **No call for a private run.** The real server keeps no log of the calls. The desktop is
//! therefore paired through a small recording proxy in the test ([`WireLog`]): every request of
//! the desktop goes through it, and the test asserts that no presence request went out while the
//! private run played. The public run checks that the proxy sees presence calls, so the check
//! cannot pass on an empty log. With `GTT_E2E_COMPOSE_FILE` (the script sets it), the test also
//! reads `live_sessions` in the server's database through `docker compose exec db psql`.
//!
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
//! [docs/guides/e2e-save-sync.md]: ../../../../docs/guides/e2e-save-sync.md

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use image::{GenericImageView, ImageFormat, Rgb, RgbImage};
use protocol::{
    PictureCrop, PresenceFeed, PrivacySettings, PrivateSession, ProfilePictures, SessionListPage,
    UserGame, WireTime,
};
use reqwest::Method;
use reqwest::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, TRANSFER_ENCODING};
use uuid::Uuid;

use super::e2e_tests::{RealBrowser, Shell, env};
use super::presence::PresenceTiming;
use super::service::Timing;
use super::{BackfillChoice, Cloud, ConnectOutcome};
use crate::Core;
use crate::db::testing::insert_game;
use crate::ids::{GameId, SessionId};
use crate::model::Visibility;
use crate::sessions::Session;

/// The presence heartbeat of the test.
const BEAT: Duration = Duration::from_secs(1);

/// The SGDB ID of the test's game (D1's test uses another one).
const SGDB_ID: i64 = 515_151;

/// The desktop's name of the game: an unverified game shows under it in the feed.
const GAME_NAME: &str = "E2E Social Game";

/// One request that the desktop sent.
#[derive(Debug, Clone)]
struct Call {
    method: String,
    path: String,
}

/// What the recording proxy saw.
#[derive(Default)]
struct WireLog(Mutex<Vec<Call>>);

impl WireLog {
    fn len(&self) -> usize {
        self.0.lock().expect("lock").len()
    }

    /// The presence calls (`PUT` and `DELETE /api/v1/presence/...`) from position `from` on.
    fn presence_since(&self, from: usize) -> Vec<Call> {
        self.0.lock().expect("lock")[from..]
            .iter()
            .filter(|call| call.path.starts_with("/api/v1/presence"))
            .cloned()
            .collect()
    }
}

struct Proxy {
    upstream: String,
    http: reqwest::Client,
    log: Arc<WireLog>,
}

/// Forwards one request to the server as it is, and records its method and path.
async fn forward(State(proxy): State<Arc<Proxy>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    proxy.log.0.lock().expect("lock").push(Call {
        method: parts.method.to_string(),
        path: parts.uri.path().to_owned(),
    });
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let target = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), |p| p.as_str().to_owned());
    let mut headers = parts.headers;
    for name in [HOST, CONTENT_LENGTH, CONNECTION, TRANSFER_ENCODING] {
        headers.remove(name);
    }
    let answer = proxy
        .http
        .request(parts.method, format!("{}{target}", proxy.upstream))
        .headers(headers)
        .body(bytes.to_vec())
        .send()
        .await;
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => return (StatusCode::BAD_GATEWAY, error.to_string()).into_response(),
    };
    let status = answer.status();
    let mut headers = answer.headers().clone();
    for name in [CONTENT_LENGTH, CONNECTION, TRANSFER_ENCODING] {
        headers.remove(name);
    }
    let Ok(body) = answer.bytes().await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// Starts the recording proxy on 127.0.0.1 in front of `upstream`. Returns its address.
async fn start_proxy(upstream: &str, log: Arc<WireLog>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let proxy = Arc::new(Proxy {
        upstream: upstream.trim_end_matches('/').to_owned(),
        http: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(90))
            .build()
            .expect("client"),
        log,
    });
    let app = axum::Router::new()
        .fallback(forward)
        .with_state(proxy)
        .layer(DefaultBodyLimit::disable());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

/// One number from the server's database (`docker compose exec db psql`), when the script gave
/// the compose file; `None` otherwise.
fn db_number(sql: &str) -> Option<i64> {
    let file = std::env::var("GTT_E2E_COMPOSE_FILE").ok()?;
    let output = std::process::Command::new("docker")
        .args(["compose", "-f", &file, "exec", "-T", "db"])
        .args(["psql", "-U", "gtt_e2e", "-d", "gtt_e2e", "-tAc", sql])
        .output()
        .expect("docker compose exec");
    assert!(
        output.status.success(),
        "psql: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.trim()
            .parse()
            .unwrap_or_else(|e| panic!("psql answered {text:?}: {e}")),
    )
}

/// The live sessions on the server, by visibility, when the database can be read.
fn live_rows(visibility: Option<&str>) -> Option<i64> {
    match visibility {
        Some(v) => db_number(&format!(
            "SELECT count(*) FROM live_sessions WHERE visibility = '{v}'"
        )),
        None => db_number("SELECT count(*) FROM live_sessions"),
    }
}

/// Starts a tracked session of `game` one second ago, with the visibility of the privacy state at
/// its start (as the tracker writes it), and emits `session-started`.
async fn start(core: &Core, cloud: &Cloud, game: GameId) -> Session {
    let started_at = crate::db::now() - 1000;
    let visibility = cloud.visibility_at(started_at).await.expect("visibility");
    let session = core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            game,
            started_at,
            started_at,
            visibility,
        )
        .await
        .expect("start");
    core.events().emit(session.started_event());
    session
}

/// Ends the session and emits `session-ended`.
async fn end(core: &Core, session: &Session) {
    let closed = core
        .sessions()
        .close(session.id, crate::db::now())
        .await
        .expect("close");
    core.events().emit(closed.ended_event().expect("ended"));
}

/// The feed entries of this user, as the web UI reads them.
async fn my_entries(browser: &RealBrowser, user: Uuid) -> Vec<protocol::LivePresence> {
    let feed: PresenceFeed = browser.get("/api/v1/presence").await;
    feed.entries
        .into_iter()
        .filter(|entry| entry.user.id == user)
        .collect()
}

/// Polls `check` every 200 ms until it holds, at most `limit`.
async fn until<F, Fut>(what: &str, limit: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + limit;
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A 300×200 PNG: red left of x = 50, blue from x = 250, and between them green above y = 100
/// and white below. The crop `{x: 50, y: 0, size: 200}` keeps the green and white square.
fn test_png() -> Vec<u8> {
    let image = RgbImage::from_fn(300, 200, |x, y| match (x, y) {
        (0..50, _) => Rgb([255, 0, 0]),
        (250.., _) => Rgb([0, 0, 255]),
        (_, 0..100) => Rgb([0, 255, 0]),
        _ => Rgb([255, 255, 255]),
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).expect("png");
    out.into_inner()
}

/// A plain 256×256 PNG of one color.
fn plain_png(color: [u8; 3]) -> Vec<u8> {
    let image = RgbImage::from_pixel(256, 256, Rgb(color));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).expect("png");
    out.into_inner()
}

/// The pixel is within `tolerance` of `color` on every channel (WebP is lossy).
fn near(pixel: [u8; 4], color: [u8; 3], tolerance: u8) -> bool {
    pixel[..3]
        .iter()
        .zip(color)
        .all(|(have, want)| have.abs_diff(want) <= tolerance)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the real server: run scripts/e2e-save-sync.sh"]
async fn e2e_social_presence_privacy_and_pictures_against_the_real_server() {
    let server = env("GTT_E2E_SERVER_URL");
    let browser = Arc::new(RealBrowser::new(
        &server,
        &env("GTT_E2E_EMAIL"),
        &env("GTT_E2E_PASSWORD"),
    ));
    let wire = Arc::new(WireLog::default());
    let proxy = start_proxy(&server, Arc::clone(&wire)).await;
    let with_db = live_rows(None).is_some();
    println!("proxy {proxy} in front of {server}; database checks: {with_db}");

    // The desktop: a temporary core, a short heartbeat, a game with an SGDB ID.
    let core = Core::open_temporary().await.expect("core");
    let cloud = Cloud::new(
        core.pool().clone(),
        core.local_user_id(),
        core.events().clone(),
        core.secrets().clone(),
        Timing {
            presence: PresenceTiming {
                heartbeat: BEAT,
                ..PresenceTiming::default()
            },
            ..Timing::default()
        },
        core.backups().data_folder().to_path_buf(),
    );
    let game = insert_game(&core, GAME_NAME).await;
    sqlx::query("UPDATE game SET sgdb_id = ?2 WHERE id = ?1")
        .bind(game)
        .bind(SGDB_ID)
        .execute(core.pool())
        .await
        .expect("sgdb id");

    // Pairing through the proxy, as D1's test does; the first run maps the game by its SGDB ID.
    let shell = Shell {
        browser: Arc::clone(&browser),
        opened: Mutex::default(),
    };
    let outcome = cloud
        .connect_begin(&proxy, "E2E social desktop", &shell)
        .await
        .expect("connect");
    assert!(matches!(outcome, ConnectOutcome::Connected), "{outcome:?}");
    cloud
        .backfill(BackfillChoice::FromNow)
        .await
        .expect("backfill");
    cloud.sync_now().await.expect("first sync");
    let account = super::backups_tests::current(&core).await;
    assert!(account.social, "the server reports no social core");
    assert!(account.pictures, "the server reports no pictures");
    let privacy = cloud.privacy().await.expect("privacy");
    assert!(privacy.available && !privacy.private_now, "{privacy:?}");

    // The game is identified: a user game with a catalog game (unverified without an SGDB key).
    let games: Vec<UserGame> = browser.get("/api/v1/user-games").await;
    let user_game = games
        .iter()
        .find(|g| g.sgdb_id == Some(SGDB_ID.unsigned_abs()))
        .unwrap_or_else(|| panic!("the game is not mapped: {games:?}"))
        .clone();
    let catalog_game = user_game.game_id.expect("the user game is not identified");
    assert_eq!(user_game.display_name, GAME_NAME);
    let me: serde_json::Value = browser.get("/api/v1/me").await;
    let user: Uuid = serde_json::from_value(me["id"].clone()).expect("the user's id");
    assert!(my_entries(&browser, user).await.is_empty());

    // 1. Presence of a public session.
    cloud.start_presence();
    let mark = wire.len();
    let public = start(&core, &cloud, game).await;
    assert_eq!(public.visibility, Visibility::Public);
    until("the entry in the feed", Duration::from_secs(10), || async {
        !my_entries(&browser, user).await.is_empty()
    })
    .await;
    let entries = my_entries(&browser, user).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    let entry = &entries[0];
    assert_eq!(entry.game.game_id, catalog_game);
    assert_eq!(entry.game.name, GAME_NAME);
    assert!(!entry.game.verified);
    assert_eq!(
        entry.started_at,
        WireTime::from_unix_ms(public.started_at).expect("time")
    );
    if with_db {
        assert_eq!(live_rows(Some("public")), Some(1));
    }
    // The heartbeat: a second `PUT`.
    until("a heartbeat", Duration::from_secs(10), || async {
        wire.presence_since(mark).len() >= 2
    })
    .await;
    end(&core, &public).await;
    until("the end in the feed", Duration::from_secs(10), || async {
        my_entries(&browser, user).await.is_empty()
    })
    .await;
    let calls = wire.presence_since(mark);
    let game_path = format!("/api/v1/presence/{}", game.as_uuid());
    assert!(calls.iter().all(|c| c.path == game_path), "{calls:?}");
    assert!(calls[..calls.len() - 1].iter().all(|c| c.method == "PUT"));
    assert_eq!(calls.last().map(|c| c.method.as_str()), Some("DELETE"));
    println!("public run: {} presence calls", calls.len());
    if with_db {
        assert_eq!(live_rows(None), Some(0));
    }

    // 2. A private session: no presence call at all.
    let state = cloud.set_private_session(true).await.expect("private");
    assert!(state.private_now && state.private_session_on, "{state:?}");
    let mark = wire.len();
    let private = start(&core, &cloud, game).await;
    assert_eq!(private.visibility, Visibility::Private);
    tokio::time::sleep(BEAT * 3).await;
    assert!(my_entries(&browser, user).await.is_empty());
    assert_eq!(wire.presence_since(mark).len(), 0, "a presence call");
    if with_db {
        assert_eq!(live_rows(None), Some(0));
    }
    end(&core, &private).await;
    tokio::time::sleep(BEAT * 2).await;
    assert!(my_entries(&browser, user).await.is_empty());
    assert_eq!(wire.presence_since(mark).len(), 0, "a presence call");
    if with_db {
        assert_eq!(live_rows(None), Some(0));
    }
    println!(
        "private run: {} desktop requests, no presence call",
        wire.len() - mark
    );

    // The synced sessions: the private one is stored private, the public one public.
    cloud.sync_now().await.expect("sync");
    let page: SessionListPage = browser
        .get(&format!("/api/v1/sessions?user_game_id={}", user_game.id))
        .await;
    let visibility_of = |session: &Session| {
        let started = WireTime::from_unix_ms(session.started_at).expect("time");
        page.sessions
            .iter()
            .find(|s| s.started_at == started)
            .unwrap_or_else(|| panic!("the session is not on the server: {page:?}"))
            .visibility
    };
    assert_eq!(visibility_of(&private), protocol::Visibility::Private);
    assert_eq!(visibility_of(&public), protocol::Visibility::Public);

    // 3. The tray toggle's round trip.
    cloud.set_private_session(true).await.expect("private");
    let settings: PrivacySettings = browser.get("/api/v1/me/privacy").await;
    assert_eq!(settings.private_session, PrivateSession::On);
    assert_eq!(settings.effective_visibility, protocol::Visibility::Private);
    let settings: PrivacySettings = browser
        .json(
            Method::PATCH,
            "/api/v1/me/privacy",
            Some(serde_json::json!({ "private_session": { "mode": "off" } })),
        )
        .await;
    assert_eq!(settings.private_session, PrivateSession::Off);
    cloud.sync_now().await.expect("sync");
    let state = cloud.privacy().await.expect("privacy");
    assert!(!state.private_session_on && !state.private_now, "{state:?}");
    let settings: PrivacySettings = browser
        .json(
            Method::PATCH,
            "/api/v1/me/privacy",
            Some(serde_json::json!({ "private_session": { "mode": "for", "hours": 1 } })),
        )
        .await;
    assert!(
        matches!(settings.private_session, PrivateSession::Until { .. }),
        "{settings:?}"
    );
    cloud.sync_now().await.expect("sync");
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.private_session_on && state.private_now, "{state:?}");
    let left = state.until.expect("an end") - crate::db::now();
    assert!(
        (3_500_000..=3_660_000).contains(&left),
        "the private session ends in {left} ms"
    );
    // Back to public, from the desktop.
    let state = cloud.set_private_session(false).await.expect("public");
    assert!(!state.private_session_on, "{state:?}");
    let settings: PrivacySettings = browser.get("/api/v1/me/privacy").await;
    assert_eq!(settings.private_session, PrivateSession::Off);

    // 4. A picture changed on the desktop, read as the web UI reads it.
    let folder = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let path = folder.path().join("picked.png");
    std::fs::write(&path, test_png()).expect("write");
    let choice = cloud.pictures_choose(path).await.expect("choose");
    assert_eq!((choice.width, choice.height), (300, 200));
    cloud
        .pictures_upload(
            &choice.token,
            PictureCrop {
                x: 50,
                y: 0,
                size: 200,
            },
        )
        .await
        .expect("upload");
    let status = cloud.pictures_status().await.expect("status");
    assert!(
        status.picture_file.is_some() && !status.pending,
        "{status:?}"
    );
    let pictures: ProfilePictures = browser.get("/api/v1/me/pictures").await;
    let current = pictures.current.expect("a current picture");
    let updated_at = pictures.updated_at.expect("updated_at");
    assert_eq!(pictures.pictures.len(), 1, "{pictures:?}");
    assert_eq!(pictures.pictures[0].id, current);
    assert_eq!(
        status.updated_at.and_then(WireTime::from_unix_ms),
        Some(updated_at)
    );
    let (code, headers, bytes) = browser
        .call(
            Method::GET,
            &format!("/api/v1/pictures/{current}/512"),
            None,
        )
        .await;
    assert_eq!(code, reqwest::StatusCode::OK);
    assert_eq!(
        headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("image/webp")
    );
    assert!(
        bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        "no WebP magic"
    );
    let image = image::load_from_memory_with_format(&bytes, ImageFormat::WebP).expect("decode");
    assert_eq!(image.dimensions(), (512, 512));
    // The crop: green above, white below; no red or blue from outside it.
    for (x, y, color) in [
        (256, 128, [0, 255, 0]),
        (256, 384, [255, 255, 255]),
        (16, 128, [0, 255, 0]),
        (496, 128, [0, 255, 0]),
        (16, 384, [255, 255, 255]),
        (496, 384, [255, 255, 255]),
    ] {
        let pixel = image.get_pixel(x, y).0;
        assert!(near(pixel, color, 40), "({x}, {y}) is {pixel:?}");
    }
    println!("picture {current}: 512×512 WebP, {} bytes", bytes.len());

    // The removal from the desktop.
    cloud.pictures_remove().await.expect("remove");
    let pictures: ProfilePictures = browser.get("/api/v1/me/pictures").await;
    assert_eq!(pictures.current, None, "{pictures:?}");
    let status = cloud.pictures_status().await.expect("status");
    assert_eq!(status.picture_file, None);

    // A web upload reaches the desktop at its next run.
    let (code, _, bytes) = browser
        .call(
            Method::POST,
            "/api/v1/me/pictures",
            Some(("image/png", plain_png([0, 0, 255]))),
        )
        .await;
    assert_eq!(
        code,
        reqwest::StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let uploaded: ProfilePictures = serde_json::from_slice(&bytes).expect("answer");
    let web_picture = uploaded.current.expect("a current picture");
    assert_ne!(web_picture, current);
    cloud.sync_now().await.expect("sync");
    let status = cloud.pictures_status().await.expect("status");
    let file = status.picture_file.expect("the web picture on the desktop");
    assert_eq!(
        status.updated_at.and_then(WireTime::from_unix_ms),
        uploaded.updated_at
    );
    let local = image::open(&file).expect("the local picture");
    assert_eq!(local.dimensions(), (512, 512));
    assert!(near(local.get_pixel(256, 256).0, [0, 0, 255], 40));
    println!("the web picture {web_picture} is on the desktop");

    cloud.stop_presence().await;
    println!("e2e social: ok");
}
