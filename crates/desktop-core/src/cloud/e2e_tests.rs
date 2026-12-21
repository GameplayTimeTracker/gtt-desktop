//! The end-to-end test of save sync ([ADR 0067] § The end-to-end test): the desktop core against
//! the real `gtt-server`, not the fake one.
//!
//! It is ignored: it needs a running server, which `scripts/e2e-save-sync.sh` starts with Docker
//! and tears down again ([docs/guides/e2e-save-sync.md]). It is not part of CI. Run it by hand
//! against another server with:
//!
//! ```text
//! GTT_E2E_SERVER_URL=http://127.0.0.1:<port> GTT_E2E_EMAIL=<email> GTT_E2E_PASSWORD=<password> \
//!   cargo test -p desktop-core e2e_save_sync -- --ignored --nocapture
//! ```
//!
//! The account must exist and own no user game yet (the script uses a new server). The test plays
//! the browser of the pairing: it logs in on the web route (cookie session, CSRF headers), calls
//! the consent decision (`POST /api/v1/oauth/authorize`) that the consent page calls, and opens the
//! `redirect_to` address on the desktop's loopback listener. The device token that the desktop
//! gets is a real one, issued by `POST /oauth/token`.
//!
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
//! [docs/guides/e2e-save-sync.md]: ../../../../docs/guides/e2e-save-sync.md

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::saves::StorageUsage;
use protocol::{AuthorizeDecision, AuthorizeRequest, AuthorizeResponse, CLIENT_ID, UserGame};
use reqwest::header::{CONTENT_TYPE, COOKIE, ORIGIN, SET_COOKIE};

use super::backups_tests::known;
use super::fake_server::ApproveAll;
use super::service::{BrowserOpen, ConnectUi, Timing};
use super::{BackfillChoice, Cloud, ConnectOutcome, ExistingSnapshotsChoice, MapChoice, outbox};
use crate::Core;
use crate::backups::{BackupConfirmRequest, BackupConfirmer, RestoreOutcome};
use crate::db::testing::insert_game;
use crate::launcher::Confirmation;

/// The loopback listener of the desktop, and the real server's web routes, played by a script.
/// The D2 test ([`super::e2e_social_tests`]) also uses it as the second, logged-in web client.
pub(super) struct RealBrowser {
    server: String,
    email: String,
    password: String,
    http: reqwest::Client,
    /// What the pairing did, for the assertions.
    log: Mutex<Vec<String>>,
    /// The `Cookie` header value of the web session, after the first login.
    cookie: Mutex<Option<String>>,
}

impl RealBrowser {
    pub(super) fn new(server: &str, email: &str, password: &str) -> Self {
        Self {
            server: server.trim_end_matches('/').to_owned(),
            email: email.to_owned(),
            password: password.to_owned(),
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()
                .expect("client"),
            log: Mutex::default(),
            cookie: Mutex::default(),
        }
    }

    /// The web login. Returns the `Cookie` header value of the session.
    async fn login(&self) -> String {
        let response = self
            .http
            .post(format!("{}/api/v1/auth/login", self.server))
            .header(ORIGIN, &self.server)
            .header("X-GTT-CSRF", "1")
            .header(CONTENT_TYPE, "application/json")
            .body(serde_json::json!({ "email": self.email, "password": self.password }).to_string())
            .send()
            .await
            .expect("login request");
        let status = response.status();
        let cookies: Vec<String> = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .map(str::to_owned)
            .collect();
        assert!(
            status.is_success(),
            "login failed: {status} {}",
            response.text().await.unwrap_or_default()
        );
        assert!(!cookies.is_empty(), "the login set no cookie");
        cookies.join("; ")
    }

    /// The `Cookie` header value of the web session: one login, kept for the later calls.
    async fn cookie(&self) -> String {
        if let Some(cookie) = self.cookie.lock().expect("lock").clone() {
            return cookie;
        }
        let cookie = self.login().await;
        *self.cookie.lock().expect("lock") = Some(cookie.clone());
        cookie
    }

    /// A call with the session cookie and the CSRF headers that the web UI sends (`Origin` and
    /// `X-GTT-CSRF`), with an optional body and its `Content-Type`. Returns the status, the
    /// headers and the body.
    pub(super) async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<(&str, Vec<u8>)>,
    ) -> (reqwest::StatusCode, reqwest::header::HeaderMap, Vec<u8>) {
        let cookie = self.cookie().await;
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.server))
            .header(COOKIE, cookie)
            .header(ORIGIN, &self.server)
            .header("X-GTT-CSRF", "1");
        if let Some((content_type, bytes)) = body {
            request = request.header(CONTENT_TYPE, content_type).body(bytes);
        }
        let response = request.send().await.expect("request");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.bytes().await.expect("body").to_vec();
        (status, headers, bytes)
    }

    /// A call with a JSON body (or none) that must succeed; its answer as JSON.
    pub(super) async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> T {
        let body = body.map(|body| ("application/json", body.to_string().into_bytes()));
        let (status, _, bytes) = self.call(method.clone(), path, body).await;
        let text = String::from_utf8_lossy(&bytes);
        assert!(status.is_success(), "{method} {path}: {status} {text}");
        serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{method} {path}: {e}: {text}"))
    }

    /// A `GET` with the session cookie, as JSON.
    pub(super) async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> T {
        self.json(reqwest::Method::GET, path, None).await
    }

    /// What the consent page does for an approval, then what the browser does with `redirect_to`.
    async fn approve(&self, authorize_url: &str) {
        // The browser first loads the consent page (the SPA).
        let page = self
            .http
            .get(authorize_url)
            .send()
            .await
            .expect("consent page");
        assert!(
            page.status().is_success(),
            "consent page: {}",
            page.status()
        );

        let parsed = url::Url::parse(authorize_url).expect("authorize address");
        let query: std::collections::HashMap<String, String> =
            parsed.query_pairs().into_owned().collect();
        let body = AuthorizeRequest {
            client_id: query["client_id"].clone(),
            redirect_uri: query["redirect_uri"].clone(),
            code_challenge: query["code_challenge"].clone(),
            code_challenge_method: query["code_challenge_method"].clone(),
            state: query["state"].clone(),
            device_name: query["device_name"].clone(),
            decision: AuthorizeDecision::Approve,
        };
        assert_eq!(body.client_id, CLIENT_ID);
        let cookie = self.cookie().await;
        let response = self
            .http
            .post(format!("{}/api/v1/oauth/authorize", self.server))
            .header(COOKIE, cookie)
            .header(ORIGIN, &self.server)
            .header("X-GTT-CSRF", "1")
            .header(CONTENT_TYPE, "application/json")
            .body(serde_json::to_string(&body).expect("json"))
            .send()
            .await
            .expect("authorize");
        let status = response.status();
        let text = response.text().await.expect("body");
        assert!(status.is_success(), "authorize: {status} {text}");
        let decision: AuthorizeResponse = serde_json::from_str(&text).expect("authorize answer");

        // The browser follows `redirect_to`: the desktop's loopback listener.
        self.log
            .lock()
            .expect("lock")
            .push("consent approved".to_owned());
        let landed = self
            .http
            .get(&decision.redirect_to)
            .send()
            .await
            .expect("loopback");
        assert!(
            landed.status().is_success(),
            "the loopback answered {}",
            landed.status()
        );
    }
}

/// The shell: it approves the native dialog and plays the browser.
pub(super) struct Shell {
    pub(super) browser: Arc<RealBrowser>,
    pub(super) opened: Mutex<Vec<String>>,
}

impl ConnectUi for Shell {
    async fn confirm(&self, _request: &BackupConfirmRequest) -> Confirmation {
        Confirmation::Approved
    }

    fn confirmation_done(&self) {}

    async fn open_browser(&self, url: &str) -> BrowserOpen {
        self.opened.lock().expect("lock").push(url.to_owned());
        let browser = Arc::clone(&self.browser);
        let url = url.to_owned();
        tokio::spawn(async move { browser.approve(&url).await });
        BrowserOpen::Opened
    }
}

/// The native dialog of the local restore, approved.
struct Approve;

impl BackupConfirmer for Approve {
    async fn confirm(&self, _request: &BackupConfirmRequest) -> Confirmation {
        Confirmation::Approved
    }
}

/// Deterministic bytes that do not compress and do not repeat: no two blobs share a block.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[3]
        })
        .collect()
}

fn write(folder: &Path, path: &str, bytes: &[u8]) {
    let path = folder.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folders");
    std::fs::write(path, bytes).expect("write");
}

/// Every file under `folder`, by `/`-separated relative path.
fn read_all(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, folder: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(folder).expect("read_dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                let name = path
                    .strip_prefix(root)
                    .expect("prefix")
                    .to_string_lossy()
                    .replace('\\', "/");
                found.insert(name, std::fs::read(&path).expect("read"));
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(folder, folder, &mut found);
    found
}

pub(super) fn env(name: &str) -> String {
    std::env::var(name)
        .unwrap_or_else(|_| panic!("{name} is not set; run scripts/e2e-save-sync.sh"))
}

/// Runs the sync until the outbox has no row that waits, at most `rounds` times.
async fn drain(core: &Core, cloud: &Cloud, rounds: usize) {
    for round in 1..=rounds {
        cloud.sync_now().await.expect("sync_now");
        let account = super::backups_tests::current(core).await;
        let mut conn = core.pool().acquire().await.expect("acquire");
        let pending = outbox::count_pending(&mut conn, account.id)
            .await
            .expect("count");
        println!("sync round {round}: {pending} rows waiting");
        if pending == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the outbox is not empty after {rounds} runs");
}

#[tokio::test]
#[ignore = "needs the real server: run scripts/e2e-save-sync.sh"]
async fn e2e_save_sync_pairs_uploads_lists_and_restores_against_the_real_server() {
    let server = env("GTT_E2E_SERVER_URL");
    let browser = Arc::new(RealBrowser::new(
        &server,
        &env("GTT_E2E_EMAIL"),
        &env("GTT_E2E_PASSWORD"),
    ));

    // A save folder: one file over 4 MiB (the server's chunk size, so several chunks), one in a
    // subfolder, one empty, one small.
    let folder = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let big = noise(1, 5 * 1024 * 1024 + 123);
    write(folder.path(), "big.sav", &big);
    write(folder.path(), "slot1/profile.json", br#"{"level":7}"#);
    write(folder.path(), "empty.dat", b"");
    write(folder.path(), "small.sav", &noise(2, 300));
    let original = read_all(folder.path());
    assert_eq!(original.len(), 4);

    // The desktop: a temporary core, a game with a save path and a snapshot made while offline.
    let core = Core::open_temporary().await.expect("core");
    let cloud = Cloud::new(
        core.pool().clone(),
        core.local_user_id(),
        core.events().clone(),
        core.secrets().clone(),
        Timing::default(),
        core.backups().data_folder().to_path_buf(),
    );
    let game = insert_game(&core, "E2E Game").await;
    sqlx::query("UPDATE game SET sgdb_id = 424242 WHERE id = ?1")
        .bind(game)
        .execute(core.pool())
        .await
        .expect("sgdb id");
    core.backups()
        .set_save_path_picked_with(game, folder.path(), known())
        .await
        .expect("save path");
    let first = core
        .backups()
        .snapshot_create(game, Some("e2e first".to_owned()))
        .await
        .expect("first snapshot");
    assert_eq!(first.snapshot.file_count, 4, "{:?}", first.skipped);

    // Pairing: the real OAuth/PKCE routes. The server must answer `server-info` with save storage.
    let shell = Shell {
        browser: Arc::clone(&browser),
        opened: Mutex::default(),
    };
    let outcome = cloud
        .connect_begin(&server, "E2E desktop", &shell)
        .await
        .expect("connect");
    assert!(matches!(outcome, ConnectOutcome::Connected), "{outcome:?}");
    assert_eq!(shell.opened.lock().expect("lock").len(), 1);
    let status = cloud.status().await.expect("status").expect("an account");
    println!("connected: {status:?}");
    let devices: serde_json::Value = browser.get("/api/v1/devices").await;
    assert!(
        devices
            .as_array()
            .expect("devices")
            .iter()
            .any(|d| d["name"] == "E2E desktop" && d["revoked_at"].is_null()),
        "the device is not on the server: {devices}"
    );

    // The first-connect questions: the backfill, then the cloud backups modal.
    cloud
        .backfill(BackfillChoice::FromNow)
        .await
        .expect("backfill");
    // The first run reads `save_storage` and turns the switch on; it also maps the game.
    cloud.sync_now().await.expect("first sync");
    let account = super::backups_tests::current(&core).await;
    assert!(account.save_storage, "the server reports no save storage");
    assert!(account.cloud_backups_since.is_some());
    let existing = cloud.existing_snapshots().await.expect("existing");
    assert!(existing.waits);
    assert_eq!(existing.games, 1);
    assert_eq!(existing.total_size, big.len() as u64 + 11 + 300);
    let queued = cloud
        .answer_existing_snapshots(ExistingSnapshotsChoice::Upload)
        .await
        .expect("answer");
    assert_eq!(queued, 1);

    // Identify the game: the real `games:resolve` mapped it by its SGDB ID during the first run;
    // `:map` with the same SGDB ID must agree.
    let mapped = cloud
        .game_map(game, MapChoice::Sgdb { sgdb_id: 424_242 }, &ApproveAll)
        .await
        .expect("map")
        .user_game();
    assert_eq!(mapped.sgdb_id, Some(424_242));

    // The upload worker: chunked upload, `blobs:check`, commit.
    drain(&core, &cloud, 10).await;
    let synced: Option<i64> =
        sqlx::query_scalar("SELECT cloud_synced_at FROM backup_snapshot WHERE id = ?1")
            .bind(first.snapshot.id)
            .fetch_one(core.pool())
            .await
            .expect("synced");
    assert!(
        synced.is_some(),
        "the first snapshot has no cloud_synced_at"
    );

    // A change, and a second snapshot: a new snapshot uploads on its own, sharing the big blob.
    write(folder.path(), "slot1/profile.json", br#"{"level":8}"#);
    write(folder.path(), "new.sav", &noise(3, 1000));
    let second = core
        .backups()
        .snapshot_create(game, Some("e2e second".to_owned()))
        .await
        .expect("second snapshot");
    drain(&core, &cloud, 10).await;
    let synced: Option<i64> =
        sqlx::query_scalar("SELECT cloud_synced_at FROM backup_snapshot WHERE id = ?1")
            .bind(second.snapshot.id)
            .fetch_one(core.pool())
            .await
            .expect("synced");
    assert!(
        synced.is_some(),
        "the second snapshot has no cloud_synced_at"
    );

    // The server's view.
    let games: Vec<UserGame> = browser.get("/api/v1/user-games").await;
    assert_eq!(games.len(), 1, "{games:?}");
    assert_eq!(games[0].snapshot_count, 2);
    assert!(games[0].latest_snapshot_at.is_some());
    let storage: StorageUsage = browser.get("/api/v1/me/storage").await;
    // The big blob is stored once, although two snapshots hold it.
    let big_len = big.len() as u64;
    assert!(
        storage.used_bytes >= big_len && storage.used_bytes < 2 * big_len,
        "used {} for a blob of {big_len}",
        storage.used_bytes
    );
    assert_eq!(storage.reserved_bytes, 0);
    println!(
        "server: {} snapshots, {} bytes used",
        games[0].snapshot_count, storage.used_bytes
    );

    // The list through the core.
    let page = cloud.cloud_snapshots(game, None).await.expect("list");
    assert_eq!(page.snapshots.len(), 2, "{page:?}");
    assert!(page.next_before.is_none());
    assert_eq!(page.snapshots[0].file_count, 5);
    assert_eq!(page.snapshots[1].file_count, 4);
    assert_eq!(
        page.snapshots[1].device_name.as_deref(),
        Some("E2E desktop")
    );
    let oldest = page.snapshots[1].id;

    // Break the folder: change a file, delete a file, add a file.
    write(folder.path(), "big.sav", b"corrupted");
    std::fs::remove_file(folder.path().join("small.sav")).expect("remove");
    write(folder.path(), "slot1/profile.json", b"{}");
    write(folder.path(), "stray.txt", b"not in the snapshot");
    assert_ne!(read_all(folder.path()), original);

    // Cloud restore of the first snapshot: download, a `cloud_restore` snapshot, the local restore.
    let restored = cloud
        .cloud_restore(core.backups(), game, oldest, true, &Approve)
        .await
        .expect("cloud restore");
    let RestoreOutcome::Restored(summary) = &restored.restore else {
        panic!("the restore was declined");
    };
    println!("restored: {summary:?}");
    assert!(summary.pre_restore_snapshot_id.is_some());
    assert_eq!(
        read_all(folder.path()),
        original,
        "the files differ after the restore"
    );
    let local = core.backups().snapshots_list(game).await.expect("list");
    assert!(
        local.iter().any(|s| s.id == restored.snapshot_id
            && s.trigger == crate::backups::SnapshotTrigger::CloudRestore),
        "no cloud_restore snapshot: {local:?}"
    );
    println!("e2e save sync: ok");
}
