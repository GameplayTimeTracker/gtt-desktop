//! A fake cloud server and a fake browser for the tests of the [`Cloud`](super::Cloud) service.
//!
//! The server answers `server-info`, `/oauth/token` (both grants, with PKCE, refresh rotation and
//! the retry grace), `GET` and `DELETE /api/v1/devices/me`, and records what it was sent. The
//! browser ([`FakeUi`]) plays the shell: it answers the native dialog, and on "open" it reads the
//! authorize address, has the server issue a code, and calls the loopback listener as a browser
//! would after the consent page.
//!
//! For the sync worker it also answers the data routes of M6: `games:resolve`, `:map`,
//! `user-games`, `sessions:batch`, `sessions:delete` and the SGDB proxy. It keeps user games,
//! mappings and stored sessions as the server would, records every call in order
//! ([`FakeState::calls`]), and can be told to fail a route ([`FakeState::fail`]), to answer
//! `401 auth.token_expired` ([`FakeState::expire_next`]), or to answer slowly
//! ([`FakeState::data_delay`]).
//!
//! It also answers the save storage routes of S1 (uploads, `blobs:check`, snapshot commit, list
//! and manifest, blob download with `Range`, `me/storage`), from the state in [`Saves`]
//! ([`FakeState::saves`]). The hooks: [`FakeState::fail`] with the route names `blobs-check`,
//! `upload-create`, `upload-patch`, `upload-head`, `upload-complete`, `snapshot-commit`,
//! `snapshot-list`, `snapshot-get`, `blob-get` and `storage`, and [`FakeState::fail_after`] for a
//! later call; the fields and setters of [`Saves`] (permissions, chunk size, size limit, quota, a
//! corrupted, longer, cut or slow blob download, a `PATCH` answered late, kept only in part or
//! rewound to 0, commits that miss their blobs); [`FakeState::seed_snapshot`]; and the read-back of what was stored.
//!
//! The D2 routes come from the state in [`Social`] ([`FakeState::social`]). `privacy-get` and
//! `privacy-patch` (`/me/privacy`; [`FakeState::set_privacy`] changes it "from the web UI", the
//! bodies of the `PATCH`es are in `privacy_patches`). `presence-put` and `presence-delete`
//! (`409 games.not_mapped` without a mapping from `:map`/`resolve`; a sticky private entry; every
//! call in `presence_calls`; [`FakeState::limit_presence`] answers `429` with `Retry-After`).
//! `pictures-get`, `pictures-upload`, `pictures-pick`, `pictures-remove` (the upload follows the
//! `can_upload` permission of [`Saves`], keeps its bytes, type and crop in `picture_uploads`, and
//! stamps `updated_at` from a strictly increasing server clock: [`FakeState::set_picture_clock`])
//! and `picture-image` (real WebP, or the bytes of [`FakeState::set_picture_image`]);
//! [`FakeState::seed_picture`] adds a picture "from the web UI". `sgdb-assets` and
//! `sgdb-asset-image`, from [`FakeState::seed_sgdb_asset`] and
//! [`FakeState::set_sgdb_asset_image`]; both follow `info.sgdb_proxy`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use protocol::saves::{
    BlobsCheckRequest, BlobsCheckResponse, InvalidManifestDetails, ManifestProblem,
    MissingBlobsDetails, OffsetMismatchDetails, QuotaExceededDetails, Sha256, Snapshot,
    SnapshotCommitRequest, SnapshotListPage, SnapshotManifest, SnapshotManifestFile,
    SnapshotTrigger, StorageUsage, UploadCompleteResponse, UploadCreateRequest,
    UploadCreateResponse, UploadNotOpenDetails, UploadStatus,
};
use protocol::{
    Device, MapRequest, MapResponse, MapTarget, RegistrationMode, ResolveRequest, ResolveResponse,
    ResolveResult, SecretToken, ServerInfo, SessionResult, SessionUpsert, SessionsBatchRequest,
    SessionsBatchResponse, SgdbGame, TokenRequest, TokenResponse, TokenUser, TombstonesRequest,
    TombstonesResponse, UserGame, WireTime,
};
use protocol::{
    PICTURE_HISTORY_MAX, PICTURE_MAX_BYTES, PICTURE_MIME_TYPES, PictureCrop, PictureCropQuery,
    PictureSelect, PictureSize, PresenceAck, PresenceUpdate, PrivacySettings, PrivacyUpdate,
    PrivateSession, PrivateSessionRequest, ProfilePicture, ProfilePictures, SgdbAsset,
    SgdbAssetKind, SgdbAssets, Visibility,
};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::pkce::challenge;
use super::service::{BrowserOpen, ConnectUi};
use crate::backups::{BackupConfirmRequest, BackupConfirmer};
use crate::launcher::Confirmation;

/// How the server answers a refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshMode {
    Normal,
    /// The first refresh rotates, then waits this long before it answers: the answer is lost.
    StallFirst(Duration),
    /// Every refresh waits this long before it answers (for concurrent callers).
    Slow(Duration),
    /// `401 oauth.invalid_grant`.
    Reject,
}

/// A broken `server-info` answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InfoReply {
    /// A JSON body over 64 KiB.
    Huge,
    /// `302` to another address.
    Redirect,
    /// `200` with HTML.
    NotJson,
    /// `502` with the HTML error page of a proxy.
    BadGateway,
    /// `503` with JSON that is not the API's error body.
    ForeignJson,
}

/// What the server knows and saw.
pub(crate) struct FakeState {
    pub(crate) info: ServerInfo,
    pub(crate) info_reply: Option<InfoReply>,
    pub(crate) user: TokenUser,
    /// Issued codes: code → (challenge, device name).
    codes: HashMap<String, (String, String)>,
    pub(crate) device: Option<Uuid>,
    /// The device `devices/me` names; `None` means the current one.
    pub(crate) devices_me_override: Option<Uuid>,
    access: Option<String>,
    refresh: Option<String>,
    /// The refresh token the last rotation replaced, and the pair it gave.
    previous: Option<(String, TokenResponse)>,
    pub(crate) refresh_mode: RefreshMode,
    /// Holds the answer to every refresh until it has a permit. The server has rotated by then.
    pub(crate) refresh_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Every `/oauth/token` body, as JSON.
    pub(crate) token_requests: Vec<serde_json::Value>,
    pub(crate) refresh_calls: usize,
    pub(crate) deletes: usize,
    pub(crate) devices_me_calls: usize,
    counter: u64,
    // The data routes.
    /// The user's user games.
    pub(crate) user_games: Vec<UserGame>,
    /// This device's mappings: local game → user game.
    pub(crate) mappings: HashMap<Uuid, Uuid>,
    /// SGDB IDs that SGDB does not know.
    pub(crate) sgdb_unknown: HashSet<u64>,
    /// Stored sessions by `local_session_id`.
    pub(crate) stored: HashMap<Uuid, SessionUpsert>,
    /// Sessions the server refuses, with the code.
    pub(crate) refuse_sessions: HashMap<Uuid, String>,
    /// Every tombstone received.
    pub(crate) tombstones: Vec<Uuid>,
    /// Every data call and `server-info`, in order: `server-info`, `resolve`, `map`,
    /// `user-games`, `batch`, `delete`, `sgdb-search`, `sgdb-game`.
    pub(crate) calls: Vec<&'static str>,
    pub(crate) resolve_requests: Vec<ResolveRequest>,
    pub(crate) batch_requests: Vec<SessionsBatchRequest>,
    pub(crate) map_requests: Vec<(String, MapRequest)>,
    /// Failures to answer, first match first: (route, status, code, `Retry-After`).
    pub(crate) failures: VecDeque<(&'static str, u16, &'static str, Option<u64>)>,
    /// Failures after this many calls of the route ([`FakeState::fail_after`]): (route, calls to
    /// let through, status, code).
    later_failures: Vec<(&'static str, usize, u16, &'static str)>,
    /// The next this many authenticated data calls answer `401 auth.token_expired`.
    pub(crate) expire_next: usize,
    /// How long `resolve`, `batch` and `delete` take.
    pub(crate) data_delay: Duration,
    in_flight: usize,
    /// The most data calls that ran at once.
    pub(crate) max_in_flight: usize,
    /// The SGDB proxy's games (only with `info.sgdb_proxy`).
    pub(crate) sgdb_games: Vec<SgdbGame>,
    /// Every token the server issued.
    pub(crate) issued: Vec<String>,
    /// Every request on this server's state: its path and its `Authorization` header.
    pub(crate) seen: Vec<(String, Option<String>)>,
    /// The save storage: blobs, uploads, snapshots and their hooks.
    pub(crate) saves: Saves,
    /// The privacy, presence, picture and SGDB asset routes of D2.
    pub(crate) social: Social,
}

impl FakeState {
    fn next(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}{}.secret{}", self.counter, Uuid::new_v4().simple())
    }

    fn pair(&mut self) -> TokenResponse {
        let device = self.device.expect("a device");
        let access = self.next("a");
        let refresh = self.next("r");
        self.access = Some(access.clone());
        self.refresh = Some(refresh.clone());
        self.issued.push(access.clone());
        self.issued.push(refresh.clone());
        TokenResponse {
            access_token: SecretToken::new(access),
            token_type: "Bearer".to_owned(),
            expires_in: 900,
            refresh_token: SecretToken::new(refresh),
            device_id: device,
            user: self.user.clone(),
        }
    }

    /// The refresh token the server would accept now.
    pub(crate) fn current_refresh(&self) -> Option<String> {
        self.refresh.clone()
    }

    pub(crate) fn current_access(&self) -> Option<String> {
        self.access.clone()
    }

    /// Makes the next call of `route` fail with `status` and `code`.
    pub(crate) fn fail(
        &mut self,
        route: &'static str,
        status: u16,
        code: &'static str,
        retry_after: Option<u64>,
    ) {
        self.failures.push_back((route, status, code, retry_after));
    }

    /// Makes the call of `route` after the next `skip` ones fail with `status` and `code`.
    pub(crate) fn fail_after(
        &mut self,
        route: &'static str,
        skip: usize,
        status: u16,
        code: &'static str,
    ) {
        self.later_failures.push((route, skip, status, code));
    }

    /// The calls of one route.
    pub(crate) fn count(&self, route: &str) -> usize {
        self.calls.iter().filter(|c| **c == route).count()
    }

    /// The calls other than `server-info`.
    pub(crate) fn data_calls(&self) -> Vec<&'static str> {
        self.calls
            .iter()
            .copied()
            .filter(|c| *c != "server-info")
            .collect()
    }

    /// Adds a user game.
    pub(crate) fn add_user_game(&mut self, name: &str, sgdb_id: Option<u64>) -> UserGame {
        let game = UserGame {
            id: Uuid::new_v4(),
            display_name: name.to_owned(),
            game_id: sgdb_id.map(|_| Uuid::new_v4()),
            sgdb_id,
            verified: sgdb_id.is_some(),
            created_at: WireTime::UNIX_EPOCH,
            snapshot_count: 0,
            latest_snapshot_at: None,
        };
        self.user_games.push(game.clone());
        game
    }

    /// The user game for `sgdb_id`, found or made.
    fn user_game_for(&mut self, sgdb_id: u64, name: &str) -> UserGame {
        if let Some(game) = self.user_games.iter().find(|g| g.sgdb_id == Some(sgdb_id)) {
            return self.counted(game.clone());
        }
        self.add_user_game(name, Some(sgdb_id))
    }

    fn user_game(&self, id: Uuid) -> Option<UserGame> {
        self.user_games
            .iter()
            .find(|g| g.id == id)
            .map(|g| self.counted(g.clone()))
    }

    /// `game` with `snapshot_count` and `latest_snapshot_at` from the stored live snapshots.
    fn counted(&self, mut game: UserGame) -> UserGame {
        let live = self
            .saves
            .snapshots
            .iter()
            .filter(|s| s.snapshot.user_game_id == game.id && s.snapshot.deleted_at.is_none());
        let mut count = 0;
        let mut latest = None;
        for stored in live {
            count += 1;
            latest = latest.max(Some(stored.snapshot.created_at));
        }
        game.snapshot_count = count;
        game.latest_snapshot_at = latest;
        game
    }

    /// The call, recorded; an injected failure or a refused token as the answer.
    fn enter(&mut self, route: &'static str, headers: Option<&HeaderMap>) -> Result<(), Response> {
        self.calls.push(route);
        if let Some(at) = self.failures.iter().position(|f| f.0 == route) {
            let (_, status, code, retry_after) = self.failures.remove(at).expect("failure");
            let mut response = error(StatusCode::from_u16(status).expect("status"), code);
            if let Some(after) = retry_after {
                response
                    .headers_mut()
                    .insert("retry-after", after.to_string().parse().expect("header"));
            }
            return Err(response);
        }
        if let Some(at) = self.later_failures.iter().position(|f| f.0 == route) {
            if self.later_failures[at].1 == 0 {
                let (_, _, status, code) = self.later_failures.remove(at);
                return Err(error(StatusCode::from_u16(status).expect("status"), code));
            }
            self.later_failures[at].1 -= 1;
        }
        if let Some(headers) = headers {
            if bearer(headers).is_none() || bearer(headers) != self.access {
                return Err(error(StatusCode::UNAUTHORIZED, "auth.unauthenticated"));
            }
            if self.expire_next > 0 {
                self.expire_next -= 1;
                return Err(error(StatusCode::UNAUTHORIZED, "auth.token_expired"));
            }
        }
        Ok(())
    }
}

/// The server, running on a loopback port until it drops.
#[derive(Clone)]
pub(crate) struct FakeServer {
    pub(crate) state: Arc<Mutex<FakeState>>,
    pub(crate) url: String,
    task: Arc<tokio::task::JoinHandle<()>>,
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        if Arc::strong_count(&self.task) == 1 {
            self.task.abort();
        }
    }
}

pub(crate) fn server_info() -> ServerInfo {
    ServerInfo {
        version: "3.0.0".to_owned(),
        min_desktop_version: protocol::MIN_DESKTOP_VERSION.to_owned(),
        registration_mode: RegistrationMode::Closed,
        tls: false,
        sgdb_proxy: false,
        setup_required: false,
        api_version: protocol::API_VERSION,
        save_storage: false,
        social: false,
        pictures: false,
    }
}

pub(crate) fn user(name: &str) -> TokenUser {
    TokenUser {
        id: Uuid::new_v4(),
        username: name.to_owned(),
        display_name: Some(format!("{name} Lovelace")),
    }
}

impl FakeServer {
    pub(crate) async fn start() -> Self {
        let state = Arc::new(Mutex::new(FakeState {
            info: server_info(),
            info_reply: None,
            user: user("ada"),
            codes: HashMap::new(),
            device: None,
            devices_me_override: None,
            access: None,
            refresh: None,
            previous: None,
            refresh_mode: RefreshMode::Normal,
            refresh_gate: None,
            token_requests: Vec::new(),
            refresh_calls: 0,
            deletes: 0,
            devices_me_calls: 0,
            counter: 0,
            user_games: Vec::new(),
            mappings: HashMap::new(),
            sgdb_unknown: HashSet::new(),
            stored: HashMap::new(),
            refuse_sessions: HashMap::new(),
            tombstones: Vec::new(),
            calls: Vec::new(),
            resolve_requests: Vec::new(),
            batch_requests: Vec::new(),
            map_requests: Vec::new(),
            failures: VecDeque::new(),
            later_failures: Vec::new(),
            expire_next: 0,
            data_delay: Duration::ZERO,
            in_flight: 0,
            max_in_flight: 0,
            sgdb_games: Vec::new(),
            issued: Vec::new(),
            seen: Vec::new(),
            saves: Saves::default(),
            social: Social::default(),
        }));
        let app = router(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("addr").port()
        );
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            state,
            url,
            task: Arc::new(task),
        }
    }

    pub(crate) fn with<T>(&self, f: impl FnOnce(&mut FakeState) -> T) -> T {
        f(&mut self.state.lock().expect("lock"))
    }

    /// Sets `save_storage` of the `server-info` answer.
    pub(crate) fn set_save_storage(&self, on: bool) {
        self.with(|s| s.info.save_storage = on);
    }

    /// Sets `social` and `pictures` of the `server-info` answer.
    pub(crate) fn set_social_flags(&self, social: bool, pictures: bool) {
        self.with(|s| {
            s.info.social = social;
            s.info.pictures = pictures;
        });
    }

    /// What the consent page's approval does: a code for this challenge.
    fn issue_code(&self, challenge: &str, device_name: &str) -> String {
        self.with(|s| {
            let code = s.next("code");
            s.codes
                .insert(code.clone(), (challenge.to_owned(), device_name.to_owned()));
            code
        })
    }
}

type Shared = State<Arc<Mutex<FakeState>>>;

fn router(state: Arc<Mutex<FakeState>>) -> axum::Router {
    axum::Router::new()
        .route("/api/v1/server-info", get(info))
        .route("/oauth/token", post(token))
        .route("/api/v1/devices/me", get(devices_me).delete(delete_me))
        .route("/api/v1/devices/me/games:resolve", post(resolve))
        .route("/api/v1/devices/me/games/{tail}", post(map))
        .route("/api/v1/user-games", get(user_games))
        .route("/api/v1/sessions:batch", post(batch))
        .route("/api/v1/sessions:delete", post(tombstones))
        .route("/api/v1/sgdb/search", get(sgdb_search))
        .route("/api/v1/sgdb/games/{id}", get(sgdb_game))
        .route("/api/v1/blobs:check", post(blobs_check))
        .route("/api/v1/uploads", post(upload_create))
        .route(
            "/api/v1/uploads/{id}",
            axum::routing::patch(upload_patch).head(upload_head),
        )
        .route("/api/v1/uploads/{id}/complete", post(upload_complete))
        .route(
            "/api/v1/user-games/{id}/snapshots",
            get(snapshot_list).post(snapshot_commit),
        )
        .route("/api/v1/snapshots/{id}", get(snapshot_get))
        .route("/api/v1/blobs/{id}", get(blob_get))
        .route("/api/v1/me/storage", get(storage))
        .route("/api/v1/me/privacy", get(privacy_get).patch(privacy_patch))
        .route(
            "/api/v1/presence/{local_game_id}",
            axum::routing::put(presence_put).delete(presence_delete),
        )
        .route(
            "/api/v1/me/pictures",
            get(pictures_get).post(pictures_upload),
        )
        .route(
            "/api/v1/me/pictures/current",
            axum::routing::put(pictures_pick).delete(pictures_remove),
        )
        .route("/api/v1/pictures/{id}/{size}", get(picture_image))
        .route("/api/v1/sgdb/games/{id}/assets", get(sgdb_assets))
        .route(
            "/api/v1/sgdb/games/{id}/assets/{asset_id}/image",
            get(sgdb_asset_image),
        )
        .layer(DefaultBodyLimit::disable())
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state),
            record,
        ))
        .with_state(state)
}

/// Records every request's path and `Authorization` header in [`FakeState::seen`].
async fn record(
    State(state): Shared,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    state
        .lock()
        .expect("lock")
        .seen
        .push((request.uri().path().to_owned(), authorization));
    next.run(request).await
}

fn error(status: StatusCode, code: &str) -> Response {
    (
        status,
        Json(serde_json::json!({ "code": code, "message": "fake" })),
    )
        .into_response()
}

async fn info(State(state): Shared) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("server-info", None) {
        return response;
    }
    match s.info_reply {
        None => Json(s.info.clone()).into_response(),
        Some(InfoReply::Huge) => {
            let mut value = serde_json::to_value(&s.info).expect("json");
            value["padding"] = serde_json::Value::from("x".repeat(70 * 1024));
            Json(value).into_response()
        }
        Some(InfoReply::Redirect) => (
            StatusCode::FOUND,
            [("location", "https://elsewhere.example/api/v1/server-info")],
        )
            .into_response(),
        Some(InfoReply::NotJson) => "<html>hello</html>".into_response(),
        Some(InfoReply::BadGateway) => {
            (StatusCode::BAD_GATEWAY, "<html>502 Bad Gateway</html>").into_response()
        }
        Some(InfoReply::ForeignJson) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "no backend" })),
        )
            .into_response(),
    }
}

async fn token(State(state): Shared, Json(body): Json<serde_json::Value>) -> Response {
    let request: TokenRequest = match serde_json::from_value(body.clone()) {
        Ok(request) => request,
        Err(_) => return error(StatusCode::UNPROCESSABLE_ENTITY, "validation.failed"),
    };
    match request {
        TokenRequest::AuthorizationCode {
            code,
            code_verifier,
            ..
        } => {
            let mut s = state.lock().expect("lock");
            s.token_requests.push(body);
            let Some((expected, _name)) = s.codes.remove(code.expose()) else {
                return error(StatusCode::BAD_REQUEST, "oauth.invalid_grant");
            };
            if challenge(code_verifier.expose()) != expected {
                return error(StatusCode::BAD_REQUEST, "oauth.invalid_grant");
            }
            s.device = Some(Uuid::new_v4());
            s.previous = None;
            Json(s.pair()).into_response()
        }
        TokenRequest::RefreshToken { refresh_token, .. } => {
            let (mode, first) = {
                let mut s = state.lock().expect("lock");
                s.token_requests.push(body);
                s.refresh_calls += 1;
                (s.refresh_mode, s.refresh_calls == 1)
            };
            if mode == RefreshMode::Reject {
                return error(StatusCode::UNAUTHORIZED, "oauth.invalid_grant");
            }
            let answer = {
                let mut s = state.lock().expect("lock");
                let presented = refresh_token.expose();
                if s.refresh.as_deref() == Some(presented) {
                    let pair = s.pair();
                    s.previous = Some((presented.to_owned(), pair.clone()));
                    Some(pair)
                } else {
                    s.previous
                        .as_ref()
                        .filter(|(old, _)| old == presented)
                        .map(|(_, pair)| pair.clone())
                }
            };
            match mode {
                RefreshMode::StallFirst(wait) if first => tokio::time::sleep(wait).await,
                RefreshMode::Slow(wait) => tokio::time::sleep(wait).await,
                _ => {}
            }
            let gate = state.lock().expect("lock").refresh_gate.clone();
            if let Some(gate) = gate {
                let _permit = gate.acquire().await;
            }
            match answer {
                Some(pair) => Json(pair).into_response(),
                None => error(StatusCode::UNAUTHORIZED, "oauth.invalid_grant"),
            }
        }
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::to_owned)
}

async fn devices_me(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    s.devices_me_calls += 1;
    if bearer(&headers).is_none() || bearer(&headers) != s.access {
        return error(StatusCode::UNAUTHORIZED, "auth.unauthenticated");
    }
    let id = s.devices_me_override.or(s.device).expect("a device");
    Json(Device {
        id,
        name: "PC".to_owned(),
        platform: None,
        client_version: None,
        can_upload: s.saves.can_upload,
        can_download: s.saves.can_download,
        last_seen: None,
        revoked_at: None,
        created_at: "2026-12-18T10:00:00Z".parse().expect("time"),
    })
    .into_response()
}

async fn delete_me(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if bearer(&headers).is_none() || bearer(&headers) != s.access {
        return error(StatusCode::UNAUTHORIZED, "auth.unauthenticated");
    }
    s.deletes += 1;
    s.access = None;
    s.refresh = None;
    s.previous = None;
    StatusCode::NO_CONTENT.into_response()
}

/// What the fake browser does with the authorize address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Browser {
    /// Approve on the consent page; first a stray request (a favicon) hits the listener.
    Approve,
    /// Deny on the consent page.
    Deny,
    /// Nobody does anything.
    Ignore,
    RateLimited,
    Fail,
}

/// The shell's part: the dialog and the browser.
pub(crate) struct FakeUi {
    pub(crate) approve_dialog: bool,
    pub(crate) browser: Browser,
    pub(crate) server: FakeServer,
    pub(crate) asked: Mutex<Vec<BackupConfirmRequest>>,
    pub(crate) opened: Mutex<Vec<String>>,
    pub(crate) done: AtomicUsize,
}

impl FakeUi {
    pub(crate) fn new(server: &FakeServer, approve_dialog: bool, browser: Browser) -> Self {
        Self {
            approve_dialog,
            browser,
            server: server.clone(),
            asked: Mutex::new(Vec::new()),
            opened: Mutex::new(Vec::new()),
            done: AtomicUsize::new(0),
        }
    }

    pub(crate) fn asked(&self) -> Vec<BackupConfirmRequest> {
        self.asked.lock().expect("lock").clone()
    }

    pub(crate) fn opened(&self) -> Vec<String> {
        self.opened.lock().expect("lock").clone()
    }
}

impl FakeUi {
    fn answer(&self, request: &BackupConfirmRequest) -> Confirmation {
        self.asked.lock().expect("lock").push(request.clone());
        if self.approve_dialog {
            Confirmation::Approved
        } else {
            Confirmation::Declined
        }
    }
}

/// A native dialog that approves every question, for tests that are not about it.
pub(crate) struct ApproveAll;

impl BackupConfirmer for ApproveAll {
    async fn confirm(&self, _request: &BackupConfirmRequest) -> Confirmation {
        Confirmation::Approved
    }
}

/// The dialogs of Forget server and of `connect_replace(true)`.
impl BackupConfirmer for FakeUi {
    async fn confirm(&self, request: &BackupConfirmRequest) -> Confirmation {
        self.answer(request)
    }
}

impl ConnectUi for FakeUi {
    async fn confirm(&self, request: &BackupConfirmRequest) -> Confirmation {
        self.answer(request)
    }

    fn confirmation_done(&self) {
        self.done.fetch_add(1, Ordering::SeqCst);
    }

    async fn open_browser(&self, url: &str) -> BrowserOpen {
        self.opened.lock().expect("lock").push(url.to_owned());
        let parsed = url::Url::parse(url).expect("authorize address");
        let query: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        let redirect = url::Url::parse(&query["redirect_uri"]).expect("redirect_uri");
        let port = redirect.port().expect("port");
        let state = query["state"].clone();
        let target = match self.browser {
            Browser::Approve => {
                let code = self
                    .server
                    .issue_code(&query["code_challenge"], &query["device_name"]);
                format!("/cb?code={code}&state={state}")
            }
            Browser::Deny => format!("/cb?error=access_denied&state={state}"),
            Browser::Ignore => return BrowserOpen::Opened,
            Browser::RateLimited => return BrowserOpen::RateLimited,
            Browser::Fail => return BrowserOpen::Failed,
        };
        tokio::spawn(async move {
            hit(port, "/favicon.ico").await;
            hit(port, &target).await;
        });
        BrowserOpen::Opened
    }
}

/// A browser's `GET` on the loopback listener.
async fn hit(port: u16, target: &str) {
    let Ok(mut stream) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else {
        return;
    };
    let request = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    let _ = stream.write_all(request.as_bytes()).await;
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
}

// The data routes.

/// Runs `answer` as one data call: counted in flight, after the configured delay.
async fn timed<T>(state: &Arc<Mutex<FakeState>>, answer: impl FnOnce(&mut FakeState) -> T) -> T {
    let delay = {
        let mut s = state.lock().expect("lock");
        s.in_flight += 1;
        s.max_in_flight = s.max_in_flight.max(s.in_flight);
        s.data_delay
    };
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    let mut s = state.lock().expect("lock");
    s.in_flight -= 1;
    answer(&mut s)
}

async fn resolve(
    State(state): Shared,
    headers: HeaderMap,
    Json(request): Json<ResolveRequest>,
) -> Response {
    if let Err(response) = state.lock().expect("lock").enter("resolve", Some(&headers)) {
        return response;
    }
    timed(&state, |s| {
        s.resolve_requests.push(request.clone());
        let mut results = Vec::new();
        for item in &request.games {
            let id = item.local_game_id;
            if let Some(sgdb) = item.sgdb_id
                && s.sgdb_unknown.contains(&sgdb)
            {
                results.push(ResolveResult::Rejected {
                    local_game_id: id,
                    code: protocol::codes::GAMES_SGDB_UNKNOWN.to_owned(),
                });
                continue;
            }
            let mapped = s.mappings.get(&id).and_then(|ug| s.user_game(*ug));
            match (mapped, item.sgdb_id) {
                (Some(game), None) => results.push(ResolveResult::Mapped {
                    local_game_id: id,
                    user_game: game,
                }),
                (Some(game), Some(sgdb)) if game.sgdb_id == Some(sgdb) => {
                    results.push(ResolveResult::Mapped {
                        local_game_id: id,
                        user_game: game,
                    });
                }
                (_, Some(sgdb)) => {
                    let game = s.user_game_for(sgdb, &item.name);
                    s.mappings.insert(id, game.id);
                    results.push(ResolveResult::Mapped {
                        local_game_id: id,
                        user_game: game,
                    });
                }
                (None, None) => results.push(ResolveResult::NeedsDecision {
                    local_game_id: id,
                    candidates: s
                        .user_games
                        .iter()
                        .take(10)
                        .map(|g| s.counted(g.clone()))
                        .collect(),
                }),
            }
        }
        Json(ResolveResponse { results }).into_response()
    })
    .await
}

async fn map(
    State(state): Shared,
    headers: HeaderMap,
    axum::extract::Path(tail): axum::extract::Path<String>,
    Json(request): Json<MapRequest>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("map", Some(&headers)) {
        return response;
    }
    let Some(local) = tail
        .strip_suffix(":map")
        .and_then(|id| Uuid::parse_str(id).ok())
    else {
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    s.map_requests.push((tail.clone(), request.clone()));
    let game = match request.target {
        MapTarget::UserGameId(id) => match s.user_game(id) {
            Some(game) => game,
            None => return error(StatusCode::NOT_FOUND, "not_found"),
        },
        MapTarget::SgdbId(sgdb) if s.sgdb_unknown.contains(&sgdb) => {
            return error(
                StatusCode::UNPROCESSABLE_ENTITY,
                protocol::codes::GAMES_SGDB_UNKNOWN,
            );
        }
        MapTarget::SgdbId(sgdb) => s.user_game_for(sgdb, &request.name),
        MapTarget::Unidentified => s.add_user_game(&request.name, None),
    };
    s.mappings.insert(local, game.id);
    Json(MapResponse {
        local_game_id: local,
        user_game: game,
    })
    .into_response()
}

async fn user_games(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("user-games", Some(&headers)) {
        return response;
    }
    let games: Vec<UserGame> = s.user_games.iter().map(|g| s.counted(g.clone())).collect();
    Json(games).into_response()
}

async fn batch(
    State(state): Shared,
    headers: HeaderMap,
    Json(request): Json<SessionsBatchRequest>,
) -> Response {
    if let Err(response) = state.lock().expect("lock").enter("batch", Some(&headers)) {
        return response;
    }
    timed(&state, |s| {
        s.batch_requests.push(request.clone());
        let now = WireTime::now();
        let results = request
            .sessions
            .iter()
            .map(|session| {
                let id = session.local_session_id;
                if let Some(code) = s.refuse_sessions.get(&id) {
                    return SessionResult::Rejected {
                        local_session_id: id,
                        code: code.clone(),
                    };
                }
                if !s.mappings.contains_key(&session.local_game_id) {
                    return SessionResult::NotMapped {
                        local_session_id: id,
                    };
                }
                if let Err(code) = session.check(now) {
                    return SessionResult::Rejected {
                        local_session_id: id,
                        code: code.to_owned(),
                    };
                }
                if s.stored.contains_key(&id) {
                    return SessionResult::Duplicate {
                        local_session_id: id,
                    };
                }
                s.stored.insert(id, session.clone());
                SessionResult::Stored {
                    local_session_id: id,
                }
            })
            .collect();
        Json(SessionsBatchResponse { results }).into_response()
    })
    .await
}

async fn tombstones(
    State(state): Shared,
    headers: HeaderMap,
    Json(request): Json<TombstonesRequest>,
) -> Response {
    if let Err(response) = state.lock().expect("lock").enter("delete", Some(&headers)) {
        return response;
    }
    timed(&state, |s| {
        let mut deleted = 0;
        for id in &request.local_session_ids {
            s.tombstones.push(*id);
            if s.stored.remove(id).is_some() {
                deleted += 1;
            }
        }
        Json(TombstonesResponse { deleted }).into_response()
    })
    .await
}

async fn sgdb_search(
    State(state): Shared,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("sgdb-search", Some(&headers)) {
        return response;
    }
    if !s.info.sgdb_proxy {
        return error(StatusCode::NOT_FOUND, protocol::codes::SGDB_DISABLED);
    }
    let term = query
        .get("term")
        .cloned()
        .unwrap_or_default()
        .to_lowercase();
    let games: Vec<SgdbGame> = s
        .sgdb_games
        .iter()
        .filter(|g| g.name.to_lowercase().contains(&term))
        .cloned()
        .collect();
    Json(games).into_response()
}

async fn sgdb_game(
    State(state): Shared,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<u64>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("sgdb-game", Some(&headers)) {
        return response;
    }
    if !s.info.sgdb_proxy {
        return error(StatusCode::NOT_FOUND, protocol::codes::SGDB_DISABLED);
    }
    match s.sgdb_games.iter().find(|g| g.id == id) {
        Some(game) => Json(game.clone()).into_response(),
        None => error(StatusCode::NOT_FOUND, "not_found"),
    }
}

// Save storage (S1).

/// What the server costs the quota for each entry of a snapshot.
const ENTRY_COST: u64 = 256;
/// The `Tus-Resumable` version.
const TUS: &str = "1.0.0";
const OFFSET_TYPE: &str = "application/offset+octet-stream";

/// One stored blob (the fake has one user, so the set is per user).
pub(crate) struct StoredBlob {
    pub(crate) id: Uuid,
    pub(crate) bytes: Vec<u8>,
}

/// An upload and the bytes it has received.
pub(crate) struct StoredUpload {
    pub(crate) id: Uuid,
    pub(crate) sha256: Sha256,
    pub(crate) size: u64,
    pub(crate) data: Vec<u8>,
    pub(crate) status: UploadStatus,
    pub(crate) expires_at: WireTime,
}

/// One `PATCH` the server received, after its headers were valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatchRecord {
    pub(crate) upload: Uuid,
    /// The `Upload-Offset` the client sent.
    pub(crate) offset: u64,
    /// The length of the body.
    pub(crate) len: usize,
    /// The status that the server answered.
    pub(crate) status: u16,
}

/// A stored snapshot and its manifest.
#[derive(Clone)]
pub(crate) struct StoredSnapshot {
    pub(crate) snapshot: Snapshot,
    pub(crate) files: Vec<SnapshotManifestFile>,
    /// The commit's idempotency key: (device, `client_snapshot_id`). `None` for a seeded one.
    pub(crate) key: Option<(Option<Uuid>, Uuid)>,
}

/// The save storage and its hooks. The fields are the hooks; read them back after a test.
pub(crate) struct Saves {
    /// `false`: the upload routes answer `403 devices.upload_not_allowed`.
    pub(crate) can_upload: bool,
    /// `false`: the snapshot reads and the blob download answer `403 devices.download_not_allowed`.
    pub(crate) can_download: bool,
    /// The `chunk_size` of a created upload, and the most bytes of one `PATCH`.
    pub(crate) chunk_size: u64,
    /// A larger declared size is `422 uploads.blob_too_large`.
    pub(crate) max_blob_bytes: u64,
    /// The quota; `None` is unlimited.
    pub(crate) quota_bytes: Option<u64>,
    /// The user's blobs by hash.
    pub(crate) blobs: HashMap<Sha256, StoredBlob>,
    pub(crate) uploads: Vec<StoredUpload>,
    /// Every `PATCH`, in order.
    pub(crate) patches: Vec<PatchRecord>,
    /// Every snapshot, the deleted ones too.
    pub(crate) snapshots: Vec<StoredSnapshot>,
    /// The `Range` header (if any) of every blob download.
    pub(crate) blob_ranges: Vec<Option<String>>,
    /// A blob download answers bytes with the first byte changed.
    pub(crate) corrupt_blob_download: bool,
    /// A blob download answers this many bytes more than the blob has.
    pub(crate) extra_blob_bytes: usize,
    /// The next blob download sends this many bytes of its body, then the connection drops.
    pub(crate) drop_blob_download_after: Option<usize>,
    /// The next `PATCH` requests are applied at once and answered after these delays: an answer
    /// that the client may never see.
    pub(crate) patch_answer_delays: VecDeque<Duration>,
    /// The next this many commits answer `422 snapshots.missing_blobs` with every hash of their
    /// manifest, as if GC had taken the blobs.
    pub(crate) commit_misses: usize,
    /// A `PATCH` keeps only this many bytes of its body and answers the offset after them: a
    /// server that never lets a blob finish.
    pub(crate) patch_keep: Option<usize>,
    /// The next this many `PATCH`es at an offset above 0 drop the upload's bytes and answer
    /// `409 uploads.offset_mismatch` with offset 0.
    pub(crate) patch_rewinds: usize,
    /// A blob download sends its body in pieces of this many bytes, with this pause before each.
    pub(crate) drip_blob_download: Option<(usize, Duration)>,
}

impl Default for Saves {
    fn default() -> Self {
        Self {
            can_upload: true,
            can_download: true,
            chunk_size: protocol::saves::UPLOAD_CHUNK_SIZE,
            max_blob_bytes: 4 * 1024 * 1024 * 1024,
            quota_bytes: None,
            blobs: HashMap::new(),
            uploads: Vec::new(),
            patches: Vec::new(),
            snapshots: Vec::new(),
            blob_ranges: Vec::new(),
            corrupt_blob_download: false,
            extra_blob_bytes: 0,
            drop_blob_download_after: None,
            patch_answer_delays: VecDeque::new(),
            commit_misses: 0,
            patch_keep: None,
            patch_rewinds: 0,
            drip_blob_download: None,
        }
    }
}

/// The SHA-256 of `bytes`.
pub(crate) fn sha256_of(bytes: &[u8]) -> Sha256 {
    Sha256::from_bytes(sha2::Sha256::digest(bytes).into())
}

impl Saves {
    /// The blobs plus 256 bytes for each entry of each snapshot (the trash too).
    pub(crate) fn used_bytes(&self) -> u64 {
        let blobs: u64 = self.blobs.values().map(|b| b.bytes.len() as u64).sum();
        let entries: u64 = self.snapshots.iter().map(|s| s.files.len() as u64).sum();
        blobs + entries * ENTRY_COST
    }

    /// The declared sizes of the open uploads.
    pub(crate) fn reserved_bytes(&self) -> u64 {
        self.uploads
            .iter()
            .filter(|u| u.status == UploadStatus::Open)
            .map(|u| u.size)
            .sum()
    }

    pub(crate) fn usage(&self) -> StorageUsage {
        StorageUsage {
            used_bytes: self.used_bytes(),
            reserved_bytes: self.reserved_bytes(),
            quota_bytes: self.quota_bytes,
        }
    }

    /// `403 storage.quota_exceeded` if `extra` bytes on top of `used` and `reserved` go over.
    fn over_quota(&self, extra: u64, reserved: u64) -> Option<Response> {
        let quota = self.quota_bytes?;
        let used = self.used_bytes();
        if used + reserved + extra <= quota {
            return None;
        }
        Some(error_with(
            StatusCode::FORBIDDEN,
            protocol::codes::STORAGE_QUOTA_EXCEEDED,
            &QuotaExceededDetails {
                quota_bytes: quota,
                used_bytes: used,
                reserved_bytes: reserved,
            },
        ))
    }

    fn open_uploads(&self) -> usize {
        self.uploads
            .iter()
            .filter(|u| u.status == UploadStatus::Open)
            .count()
    }

    fn blob_id(&self, hash: &Sha256) -> Option<Uuid> {
        self.blobs.get(hash).map(|b| b.id)
    }

    /// Stores `bytes` as a blob (the blob that exists stays).
    fn put_blob(&mut self, hash: Sha256, bytes: Vec<u8>) -> Uuid {
        self.blobs
            .entry(hash)
            .or_insert_with(|| StoredBlob {
                id: Uuid::new_v4(),
                bytes,
            })
            .id
    }

    /// Completes upload `at` that has all its bytes: the hash check, the quota check, the blob.
    fn finish_upload(&mut self, at: usize) -> Result<Uuid, Response> {
        let (hash, size) = (self.uploads[at].sha256.clone(), self.uploads[at].size);
        if sha256_of(&self.uploads[at].data) != hash {
            self.uploads[at].status = UploadStatus::Failed;
            self.uploads[at].data.clear();
            return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                protocol::codes::UPLOADS_HASH_MISMATCH,
            ));
        }
        let others = self.reserved_bytes() - size;
        let extra = if self.blobs.contains_key(&hash) {
            0
        } else {
            size
        };
        if let Some(response) = self.over_quota(extra, others) {
            self.uploads[at].status = UploadStatus::Failed;
            self.uploads[at].data.clear();
            return Err(response);
        }
        let data = std::mem::take(&mut self.uploads[at].data);
        let id = self.put_blob(hash, data);
        self.uploads[at].status = UploadStatus::Completed;
        Ok(id)
    }

    fn stored_snapshot(&self, id: Uuid) -> Option<&StoredSnapshot> {
        self.snapshots.iter().find(|s| s.snapshot.id == id)
    }
}

/// A snapshot made by [`FakeState::seed_snapshot`].
pub(crate) type SeededSnapshot = SnapshotManifest;

#[allow(
    dead_code,
    reason = "hooks for the tests of the upload worker and the restore"
)]
impl FakeState {
    /// Makes the fake accept a bearer token without the pairing: a device and an access token.
    /// Returns the token.
    pub(crate) fn authorize(&mut self) -> String {
        self.device.get_or_insert_with(Uuid::new_v4);
        let token = self.next("a");
        self.access = Some(token.clone());
        token
    }

    /// Sets the device's `can_upload` and `can_download`.
    pub(crate) fn set_permissions(&mut self, can_upload: bool, can_download: bool) {
        self.saves.can_upload = can_upload;
        self.saves.can_download = can_download;
    }

    /// Sets the quota (`None` is unlimited). Nothing stored is deleted.
    pub(crate) fn set_quota(&mut self, quota_bytes: Option<u64>) {
        self.saves.quota_bytes = quota_bytes;
    }

    /// Sets the `chunk_size` of the uploads created from now on.
    pub(crate) fn set_chunk_size(&mut self, chunk_size: u64) {
        self.saves.chunk_size = chunk_size;
    }

    /// Sets the largest blob a create accepts.
    pub(crate) fn set_max_blob_bytes(&mut self, max: u64) {
        self.saves.max_blob_bytes = max;
    }

    /// Stores `bytes` as a blob of the user; returns its hash and ID.
    pub(crate) fn store_blob(&mut self, bytes: &[u8]) -> (Sha256, Uuid) {
        let hash = sha256_of(bytes);
        let id = self.saves.put_blob(hash.clone(), bytes.to_vec());
        (hash, id)
    }

    /// Stores the blobs and a live snapshot of `user_game` with these files (path, bytes),
    /// as if another device had committed it. Returns its manifest, with the blob IDs.
    pub(crate) fn seed_snapshot(
        &mut self,
        user_game: Uuid,
        trigger: SnapshotTrigger,
        created_at: WireTime,
        files: &[(&str, &[u8])],
    ) -> SeededSnapshot {
        let mut entries: Vec<SnapshotManifestFile> = files
            .iter()
            .map(|(path, bytes)| {
                let (sha256, blob_id) = self.store_blob(bytes);
                SnapshotManifestFile {
                    path: (*path).to_owned(),
                    sha256,
                    size: bytes.len() as u64,
                    mtime: created_at,
                    blob_id,
                }
            })
            .collect();
        entries.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        let snapshot = Snapshot {
            id: Uuid::new_v4(),
            user_game_id: user_game,
            device_id: Some(Uuid::new_v4()),
            device_name: Some("Laptop".to_owned()),
            trigger,
            file_count: entries.len() as u32,
            total_size: entries.iter().map(|f| f.size).sum(),
            created_at,
            uploaded_at: WireTime::now(),
            deleted_at: None,
            kept: false,
        };
        self.saves.snapshots.push(StoredSnapshot {
            snapshot: snapshot.clone(),
            files: entries.clone(),
            key: None,
        });
        SnapshotManifest {
            snapshot,
            files: entries,
        }
    }

    /// Moves a snapshot to the trash: reads answer `404`, its blobs stay.
    pub(crate) fn trash_snapshot(&mut self, id: Uuid) {
        if let Some(stored) = self
            .saves
            .snapshots
            .iter_mut()
            .find(|s| s.snapshot.id == id)
        {
            stored.snapshot.deleted_at = Some(WireTime::now());
        }
    }

    /// Marks an upload `expired`: its routes answer `409`.
    pub(crate) fn expire_upload(&mut self, id: Uuid) {
        if let Some(upload) = self.saves.uploads.iter_mut().find(|u| u.id == id) {
            upload.status = UploadStatus::Expired;
        }
    }

    /// The bytes of the blob with this hash.
    pub(crate) fn blob_bytes(&self, hash: &Sha256) -> Option<Vec<u8>> {
        self.saves.blobs.get(hash).map(|b| b.bytes.clone())
    }

    /// The IDs of the open uploads.
    pub(crate) fn open_upload_ids(&self) -> Vec<Uuid> {
        self.saves
            .uploads
            .iter()
            .filter(|u| u.status == UploadStatus::Open)
            .map(|u| u.id)
            .collect()
    }

    /// The live and trashed snapshots of one user game, oldest first.
    pub(crate) fn snapshots_of(&self, user_game: Uuid) -> Vec<StoredSnapshot> {
        self.saves
            .snapshots
            .iter()
            .filter(|s| s.snapshot.user_game_id == user_game)
            .cloned()
            .collect()
    }

    /// Makes the next blob download send `bytes` bytes of its body and cut the connection.
    pub(crate) fn drop_next_blob_download_after(&mut self, bytes: usize) {
        self.saves.drop_blob_download_after = Some(bytes);
    }

    /// Makes every blob download serve a changed first byte (or the blob again, with `false`).
    pub(crate) fn corrupt_blob_downloads(&mut self, on: bool) {
        self.saves.corrupt_blob_download = on;
    }

    /// Makes every blob download serve this many bytes more than the blob has.
    pub(crate) fn extend_blob_downloads(&mut self, extra: usize) {
        self.saves.extra_blob_bytes = extra;
    }
}

fn error_with(status: StatusCode, code: &str, details: &impl serde::Serialize) -> Response {
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": "fake",
            "details": serde_json::to_value(details).expect("details"),
        })),
    )
        .into_response()
}

/// `404 not_found`.
fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "not_found")
}

fn parse_id(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text).ok()
}

/// The permission check of an upload route.
fn upload_allowed(s: &FakeState) -> Result<(), Response> {
    if s.saves.can_upload {
        Ok(())
    } else {
        Err(error(
            StatusCode::FORBIDDEN,
            protocol::codes::DEVICES_UPLOAD_NOT_ALLOWED,
        ))
    }
}

/// The permission check of a download route.
fn download_allowed(s: &FakeState) -> Result<(), Response> {
    if s.saves.can_download {
        Ok(())
    } else {
        Err(error(
            StatusCode::FORBIDDEN,
            protocol::codes::DEVICES_DOWNLOAD_NOT_ALLOWED,
        ))
    }
}

/// `412` for a `Tus-Resumable` header of another version.
fn tus_check(headers: &HeaderMap) -> Result<(), Response> {
    match headers.get("tus-resumable").map(|v| v.to_str()) {
        None | Some(Ok(TUS)) => Ok(()),
        Some(_) => Err(error(
            StatusCode::PRECONDITION_FAILED,
            protocol::codes::UPLOADS_TUS_VERSION,
        )),
    }
}

/// An upload route's answer, with `Tus-Resumable`.
fn tus(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert("tus-resumable", TUS.parse().expect("header"));
    response
}

fn with_offset(mut response: Response, offset: u64) -> Response {
    response
        .headers_mut()
        .insert("upload-offset", offset.to_string().parse().expect("header"));
    response
}

async fn blobs_check(
    State(state): Shared,
    headers: HeaderMap,
    Json(request): Json<BlobsCheckRequest>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("blobs-check", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s) {
        return response;
    }
    if request.hashes.len() > protocol::saves::BLOBS_CHECK_MAX_HASHES {
        return error_with(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation.failed",
            &serde_json::json!({ "hashes": "validation.out_of_range" }),
        );
    }
    let mut missing: Vec<Sha256> = Vec::new();
    for hash in request.hashes {
        if !s.saves.blobs.contains_key(&hash) && !missing.contains(&hash) {
            missing.push(hash);
        }
    }
    Json(BlobsCheckResponse { missing }).into_response()
}

async fn upload_create(
    State(state): Shared,
    headers: HeaderMap,
    Json(request): Json<UploadCreateRequest>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("upload-create", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s).and_then(|()| tus_check(&headers)) {
        return response;
    }
    tus(create_upload(&mut s.saves, request))
}

fn create_upload(saves: &mut Saves, request: UploadCreateRequest) -> Response {
    let UploadCreateRequest { sha256, size } = request;
    if size > saves.max_blob_bytes {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            protocol::codes::UPLOADS_BLOB_TOO_LARGE,
        );
    }
    if size == 0 {
        if sha256 != sha256_of(&[]) {
            return error(
                StatusCode::UNPROCESSABLE_ENTITY,
                protocol::codes::UPLOADS_HASH_MISMATCH,
            );
        }
        let blob_id = saves.put_blob(sha256, Vec::new());
        return Json(UploadCreateResponse::Exists { blob_id }).into_response();
    }
    if let Some(blob_id) = saves.blob_id(&sha256) {
        return Json(UploadCreateResponse::Exists { blob_id }).into_response();
    }
    let open = saves
        .uploads
        .iter()
        .find(|u| u.status == UploadStatus::Open && u.sha256 == sha256 && u.size == size);
    if let Some(upload) = open {
        return created(upload, saves.chunk_size);
    }
    if saves.open_uploads() >= protocol::saves::MAX_OPEN_UPLOADS as usize {
        return error(StatusCode::CONFLICT, protocol::codes::UPLOADS_TOO_MANY_OPEN);
    }
    if let Some(response) = saves.over_quota(size, saves.reserved_bytes()) {
        return response;
    }
    let expires_at =
        WireTime::from_unix_ms(WireTime::now().unix_ms() + 24 * 3600 * 1000).expect("expiry");
    saves.uploads.push(StoredUpload {
        id: Uuid::new_v4(),
        sha256,
        size,
        data: Vec::new(),
        status: UploadStatus::Open,
        expires_at,
    });
    created(saves.uploads.last().expect("upload"), saves.chunk_size)
}

fn created(upload: &StoredUpload, chunk_size: u64) -> Response {
    (
        StatusCode::CREATED,
        Json(UploadCreateResponse::Created {
            upload_id: upload.id,
            offset: upload.data.len() as u64,
            chunk_size,
            expires_at: upload.expires_at,
        }),
    )
        .into_response()
}

async fn upload_patch(
    State(state): Shared,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    {
        let mut s = state.lock().expect("lock");
        if let Err(response) = s.enter("upload-patch", Some(&headers)) {
            return response;
        }
        if let Err(response) = upload_allowed(&s).and_then(|()| tus_check(&headers)) {
            return response;
        }
    }
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if content_type != OFFSET_TYPE {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            protocol::codes::UPLOADS_CONTENT_TYPE,
        );
    }
    let Some(offset) = headers
        .get("upload-offset")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "validation.failed");
    };
    let Some(id) = parse_id(&id) else {
        return not_found();
    };
    let (response, delay) = timed(&state, |s| {
        let response = patch(&mut s.saves, id, offset, &body);
        (response, s.saves.patch_answer_delays.pop_front())
    })
    .await;
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    tus(response)
}

fn patch(saves: &mut Saves, id: Uuid, offset: u64, body: &[u8]) -> Response {
    let response = patch_answer(saves, id, offset, body);
    if saves.uploads.iter().any(|u| u.id == id) {
        saves.patches.push(PatchRecord {
            upload: id,
            offset,
            len: body.len(),
            status: response.status().as_u16(),
        });
    }
    response
}

fn patch_answer(saves: &mut Saves, id: Uuid, offset: u64, body: &[u8]) -> Response {
    let Some(at) = saves.uploads.iter().position(|u| u.id == id) else {
        return not_found();
    };
    let upload = &saves.uploads[at];
    if upload.status != UploadStatus::Open {
        return error_with(
            StatusCode::CONFLICT,
            protocol::codes::UPLOADS_NOT_OPEN,
            &UploadNotOpenDetails {
                status: upload.status,
            },
        );
    }
    let current = upload.data.len() as u64;
    if offset > 0 && offset == current && saves.patch_rewinds > 0 {
        saves.patch_rewinds -= 1;
        saves.uploads[at].data.clear();
        return with_offset(
            error_with(
                StatusCode::CONFLICT,
                protocol::codes::UPLOADS_OFFSET_MISMATCH,
                &OffsetMismatchDetails { offset: 0 },
            ),
            0,
        );
    }
    if offset != current {
        return with_offset(
            error_with(
                StatusCode::CONFLICT,
                protocol::codes::UPLOADS_OFFSET_MISMATCH,
                &OffsetMismatchDetails { offset: current },
            ),
            current,
        );
    }
    if body.len() as u64 > saves.chunk_size {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "request.too_large");
    }
    if current + body.len() as u64 > upload.size {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            protocol::codes::UPLOADS_SIZE_EXCEEDED,
        );
    }
    let body = match saves.patch_keep {
        Some(keep) => &body[..keep.min(body.len())],
        None => body,
    };
    saves.uploads[at].data.extend_from_slice(body);
    let new = saves.uploads[at].data.len() as u64;
    if new == saves.uploads[at].size
        && let Err(response) = saves.finish_upload(at)
    {
        return response;
    }
    with_offset(StatusCode::NO_CONTENT.into_response(), new)
}

async fn upload_head(State(state): Shared, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("upload-head", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s).and_then(|()| tus_check(&headers)) {
        return response;
    }
    let Some(upload) = parse_id(&id).and_then(|id| s.saves.uploads.iter().find(|u| u.id == id))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if matches!(upload.status, UploadStatus::Failed | UploadStatus::Expired) {
        return tus(StatusCode::CONFLICT.into_response());
    }
    // A completed upload has dropped its bytes: its offset is its size.
    let offset = if upload.status == UploadStatus::Completed {
        upload.size
    } else {
        upload.data.len() as u64
    };
    let mut response = with_offset(StatusCode::OK.into_response(), offset);
    response
        .headers_mut()
        .insert("upload-length", upload.size.to_string().parse().expect("h"));
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().expect("header"));
    tus(response)
}

async fn upload_complete(
    State(state): Shared,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("upload-complete", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s).and_then(|()| tus_check(&headers)) {
        return response;
    }
    let Some(at) = parse_id(&id).and_then(|id| s.saves.uploads.iter().position(|u| u.id == id))
    else {
        return not_found();
    };
    let upload = &s.saves.uploads[at];
    match upload.status {
        UploadStatus::Completed => {
            let blob_id = s.saves.blob_id(&upload.sha256).expect("blob");
            tus(Json(UploadCompleteResponse { blob_id }).into_response())
        }
        UploadStatus::Open => {
            // An open upload has fewer bytes than its size: the last chunk completes it.
            let offset = upload.data.len() as u64;
            tus(with_offset(
                error_with(
                    StatusCode::CONFLICT,
                    protocol::codes::UPLOADS_OFFSET_MISMATCH,
                    &OffsetMismatchDetails { offset },
                ),
                offset,
            ))
        }
        status => tus(error_with(
            StatusCode::CONFLICT,
            protocol::codes::UPLOADS_NOT_OPEN,
            &UploadNotOpenDetails { status },
        )),
    }
}

async fn snapshot_commit(
    State(state): Shared,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(request): Json<SnapshotCommitRequest>,
) -> Response {
    if let Err(response) = {
        let mut s = state.lock().expect("lock");
        s.enter("snapshot-commit", Some(&headers))
            .and_then(|()| upload_allowed(&s))
    } {
        return response;
    }
    timed(&state, |s| commit(s, &id, request)).await
}

fn commit(s: &mut FakeState, game: &str, request: SnapshotCommitRequest) -> Response {
    let Some(game) = parse_id(game).and_then(|id| s.user_game(id)) else {
        return not_found();
    };
    let key = (s.device, request.client_snapshot_id);
    if let Some(stored) = s.saves.snapshots.iter().find(|x| x.key == Some(key)) {
        return Json(stored.snapshot.clone()).into_response();
    }
    let invalid = |reason, index| {
        error_with(
            StatusCode::UNPROCESSABLE_ENTITY,
            protocol::codes::SNAPSHOTS_INVALID_MANIFEST,
            &InvalidManifestDetails { reason, index },
        )
    };
    if let Err(details) =
        protocol::saves::check_manifest(request.created_at, &request.files, WireTime::now())
    {
        return invalid(details.reason, details.index);
    }
    let mut missing: Vec<Sha256> = Vec::new();
    let gone = s.saves.commit_misses > 0;
    if gone {
        s.saves.commit_misses -= 1;
    }
    for file in &request.files {
        if (gone || !s.saves.blobs.contains_key(&file.sha256)) && !missing.contains(&file.sha256) {
            missing.push(file.sha256.clone());
        }
    }
    if !missing.is_empty() {
        return error_with(
            StatusCode::UNPROCESSABLE_ENTITY,
            protocol::codes::SNAPSHOTS_MISSING_BLOBS,
            &MissingBlobsDetails { missing },
        );
    }
    for (index, file) in request.files.iter().enumerate() {
        if s.saves.blobs[&file.sha256].bytes.len() as u64 != file.size {
            return invalid(ManifestProblem::SizeMismatch, Some(index as u32));
        }
    }
    let entries = request.files.len() as u64 * ENTRY_COST;
    if let Some(response) = s.saves.over_quota(entries, s.saves.reserved_bytes()) {
        return response;
    }
    let mut files: Vec<SnapshotManifestFile> = request
        .files
        .iter()
        .map(|f| SnapshotManifestFile {
            path: f.path.clone(),
            sha256: f.sha256.clone(),
            size: f.size,
            mtime: f.mtime,
            blob_id: s.saves.blobs[&f.sha256].id,
        })
        .collect();
    files.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let snapshot = Snapshot {
        id: Uuid::new_v4(),
        user_game_id: game.id,
        device_id: s.device,
        device_name: Some("PC".to_owned()),
        trigger: request.trigger,
        file_count: files.len() as u32,
        total_size: files.iter().map(|f| f.size).sum(),
        created_at: request.created_at,
        uploaded_at: WireTime::now(),
        deleted_at: None,
        kept: false,
    };
    s.saves.snapshots.push(StoredSnapshot {
        snapshot: snapshot.clone(),
        files,
        key: Some(key),
    });
    (StatusCode::CREATED, Json(snapshot)).into_response()
}

/// The paging cursor of a snapshot: its time and ID.
fn cursor(snapshot: &Snapshot) -> String {
    format!("{}.{}", snapshot.created_at.unix_ms(), snapshot.id)
}

fn parse_cursor(text: &str) -> Option<(i64, Uuid)> {
    let (ms, id) = text.split_once('.')?;
    Some((ms.parse().ok()?, parse_id(id)?))
}

async fn snapshot_list(
    State(state): Shared,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("snapshot-list", Some(&headers)) {
        return response;
    }
    if let Err(response) = download_allowed(&s) {
        return response;
    }
    let Some(game) = parse_id(&id).and_then(|id| s.user_game(id)) else {
        return not_found();
    };
    let limit = match query.get("limit") {
        None => protocol::saves::SNAPSHOT_LIST_DEFAULT_LIMIT,
        Some(text) => match text.parse::<u32>() {
            Ok(n) if (1..=protocol::saves::SNAPSHOT_LIST_MAX_LIMIT).contains(&n) => n,
            _ => {
                return error_with(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "validation.failed",
                    &serde_json::json!({ "limit": "validation.out_of_range" }),
                );
            }
        },
    } as usize;
    let before = match query.get("before").map(|t| parse_cursor(t)) {
        None => None,
        Some(Some(cursor)) => Some(cursor),
        Some(None) => {
            return error_with(
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation.failed",
                &serde_json::json!({ "before": "validation.failed" }),
            );
        }
    };
    let mut live: Vec<&Snapshot> = s
        .saves
        .snapshots
        .iter()
        .map(|x| &x.snapshot)
        .filter(|x| x.user_game_id == game.id && x.deleted_at.is_none())
        .filter(|x| before.is_none_or(|b| (x.created_at.unix_ms(), x.id) < b))
        .collect();
    live.sort_by_key(|x| std::cmp::Reverse((x.created_at.unix_ms(), x.id)));
    let more = live.len() > limit;
    live.truncate(limit);
    let next_before = more.then(|| cursor(live.last().expect("a snapshot")));
    Json(SnapshotListPage {
        snapshots: live.into_iter().cloned().collect(),
        next_before,
    })
    .into_response()
}

async fn snapshot_get(
    State(state): Shared,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("snapshot-get", Some(&headers)) {
        return response;
    }
    if let Err(response) = download_allowed(&s) {
        return response;
    }
    let stored = parse_id(&id)
        .and_then(|id| s.saves.stored_snapshot(id))
        .filter(|x| x.snapshot.deleted_at.is_none());
    match stored {
        Some(stored) => Json(SnapshotManifest {
            snapshot: stored.snapshot.clone(),
            files: stored.files.clone(),
        })
        .into_response(),
        None => not_found(),
    }
}

/// The part of a blob of `size` bytes that `Range` asks for: `Ok(None)` for the whole blob,
/// `Err(())` for a range that cannot be satisfied.
fn range_of(header: Option<&str>, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.strip_prefix("bytes=")) else {
        return Ok(None);
    };
    if spec.contains(',') {
        return Ok(None);
    }
    let Some((first, last)) = spec.split_once('-') else {
        return Ok(None);
    };
    let (start, end) = match (first.parse::<u64>(), last.parse::<u64>()) {
        (Ok(a), Ok(b)) if a <= b => (a, b),
        (Ok(a), Err(_)) if last.is_empty() => (a, u64::MAX),
        (Err(_), Ok(n)) if first.is_empty() => {
            if n == 0 || size == 0 {
                return Err(());
            }
            (size.saturating_sub(n), size - 1)
        }
        _ => return Ok(None),
    };
    if start >= size {
        return Err(());
    }
    Ok(Some((start, end.min(size - 1))))
}

async fn blob_get(State(state): Shared, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("blob-get", Some(&headers)) {
        return response;
    }
    if let Err(response) = download_allowed(&s) {
        return response;
    }
    let range = headers.get("range").and_then(|v| v.to_str().ok());
    s.saves.blob_ranges.push(range.map(str::to_owned));
    let Some((hash, blob)) = parse_id(&id)
        .and_then(|id| s.saves.blobs.iter().find(|(_, b)| b.id == id))
        .map(|(hash, blob)| (hash.clone(), blob.bytes.clone()))
    else {
        return not_found();
    };
    let mut content = blob;
    if s.saves.corrupt_blob_download
        && let Some(first) = content.first_mut()
    {
        *first ^= 0xff;
    }
    content.extend(std::iter::repeat_n(b'x', s.saves.extra_blob_bytes));
    let size = content.len() as u64;
    let (status, start, end) = match range_of(range, size) {
        Err(()) => {
            let mut response = error(
                StatusCode::RANGE_NOT_SATISFIABLE,
                protocol::codes::REQUEST_RANGE_NOT_SATISFIABLE,
            );
            response.headers_mut().insert(
                "content-range",
                format!("bytes */{size}").parse().expect("header"),
            );
            return response;
        }
        Ok(None) => (StatusCode::OK, 0, size.saturating_sub(1)),
        Ok(Some((a, b))) => (StatusCode::PARTIAL_CONTENT, a, b),
    };
    let part = if size == 0 {
        Vec::new()
    } else {
        content[start as usize..=end as usize].to_vec()
    };
    let length = part.len();
    let body = match s.saves.drop_blob_download_after.take() {
        Some(k) if k < length => {
            // The stream ends in an error before `Content-Length` is reached: the connection
            // drops, after the head and the first bytes went out.
            use futures_util::StreamExt;
            let first = Bytes::from(part[..k].to_vec());
            let cut = futures_util::stream::once(async { Ok::<_, std::io::Error>(first) }).chain(
                futures_util::stream::once(async {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Err(std::io::Error::other("connection dropped"))
                }),
            );
            Body::from_stream(cut)
        }
        _ => match s.saves.drip_blob_download {
            Some((piece, pause)) if piece > 0 => {
                use futures_util::StreamExt;
                let pieces: Vec<Bytes> = part
                    .chunks(piece)
                    .map(|c| Bytes::from(c.to_vec()))
                    .collect();
                let slow = futures_util::stream::iter(pieces).then(move |bytes| async move {
                    tokio::time::sleep(pause).await;
                    Ok::<_, std::io::Error>(bytes)
                });
                Body::from_stream(slow)
            }
            _ => Body::from(part),
        },
    };
    let mut response = Response::builder()
        .status(status)
        .header("content-type", "application/octet-stream")
        .header("content-length", length)
        .header("accept-ranges", "bytes")
        .header("etag", format!("\"{hash}\""));
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header("content-range", format!("bytes {start}-{end}/{size}"));
    }
    response.body(body).expect("response")
}

async fn storage(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("storage", Some(&headers)) {
        return response;
    }
    Json(s.saves.usage()).into_response()
}

// Privacy, presence, profile pictures and SGDB assets (D2).

/// One `presence-put` or `presence-delete` the server received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PresenceCall {
    pub(crate) local_game_id: Uuid,
    /// `"PUT"` or `"DELETE"`.
    pub(crate) method: &'static str,
    /// The body of a `PUT` that parsed.
    pub(crate) body: Option<PresenceUpdate>,
}

/// A live presence entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiveEntry {
    pub(crate) started_at: protocol::WireTime,
    pub(crate) visibility: Visibility,
}

/// One picture upload: what the server was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PictureUpload {
    pub(crate) content_type: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) crop: Option<PictureCrop>,
}

/// A picture of the history; its WebP files are one colour.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StoredPicture {
    pub(crate) id: Uuid,
    pub(crate) created_at: protocol::WireTime,
    pub(crate) color: [u8; 3],
}

/// One SGDB asset with the bytes of its image.
#[derive(Debug, Clone)]
pub(crate) struct StoredAsset {
    pub(crate) asset: SgdbAsset,
    pub(crate) content_type: String,
    pub(crate) bytes: Vec<u8>,
}

/// The state of the D2 routes and their hooks.
pub(crate) struct Social {
    pub(crate) default_visibility: Visibility,
    pub(crate) private_session: PrivateSession,
    /// The body of every `PATCH /me/privacy` that parsed and passed `check()`.
    pub(crate) privacy_patches: Vec<PrivacyUpdate>,
    /// Every presence call, in order.
    pub(crate) presence_calls: Vec<PresenceCall>,
    /// The live entries by local game.
    pub(crate) presence_live: HashMap<Uuid, LiveEntry>,
    /// The next this many presence calls answer `429` with this `Retry-After`.
    presence_limit: Option<(usize, u64)>,
    /// The history, newest first.
    pub(crate) pictures: Vec<StoredPicture>,
    pub(crate) current_picture: Option<Uuid>,
    pub(crate) pictures_updated_at: Option<protocol::WireTime>,
    /// The next stamp of the picture clock, in Unix milliseconds.
    next_stamp: i64,
    /// Every upload, in order.
    pub(crate) picture_uploads: Vec<PictureUpload>,
    /// Replaces the answer of every `picture-image`: (`Content-Type`, bytes).
    pub(crate) picture_image_override: Option<(String, Vec<u8>)>,
    /// The assets of each SGDB game.
    pub(crate) sgdb_assets: HashMap<u64, Vec<StoredAsset>>,
}

impl Default for Social {
    fn default() -> Self {
        Self {
            default_visibility: Visibility::Public,
            private_session: PrivateSession::Off,
            privacy_patches: Vec::new(),
            presence_calls: Vec::new(),
            presence_live: HashMap::new(),
            presence_limit: None,
            pictures: Vec::new(),
            current_picture: None,
            pictures_updated_at: None,
            next_stamp: protocol::WireTime::now().unix_ms(),
            picture_uploads: Vec::new(),
            picture_image_override: None,
            sgdb_assets: HashMap::new(),
        }
    }
}

fn wire(ms: i64) -> protocol::WireTime {
    protocol::WireTime::from_unix_ms(ms).expect("time in range")
}

impl Social {
    /// The next server time: strictly increasing.
    fn stamp(&mut self) -> protocol::WireTime {
        let at = self.next_stamp;
        self.next_stamp += 1000;
        wire(at)
    }

    /// The private session as the server reports it: an elapsed `until` is `off`.
    fn session_now(&self) -> PrivateSession {
        match self.private_session {
            PrivateSession::Until { until } if until <= protocol::WireTime::now() => {
                PrivateSession::Off
            }
            other => other,
        }
    }

    fn settings(&self) -> PrivacySettings {
        let session = self.session_now();
        let private =
            self.default_visibility == Visibility::Private || session != PrivateSession::Off;
        PrivacySettings {
            default_visibility: self.default_visibility,
            private_session: session,
            effective_visibility: if private {
                Visibility::Private
            } else {
                Visibility::Public
            },
        }
    }

    fn pictures_answer(&self) -> ProfilePictures {
        ProfilePictures {
            current: self.current_picture,
            updated_at: self.pictures_updated_at,
            pictures: self
                .pictures
                .iter()
                .map(|p| ProfilePicture {
                    id: p.id,
                    created_at: p.created_at,
                })
                .collect(),
        }
    }

    fn add_picture(&mut self, color: [u8; 3]) -> Uuid {
        let at = self.stamp();
        let id = Uuid::new_v4();
        self.pictures.insert(
            0,
            StoredPicture {
                id,
                created_at: at,
                color,
            },
        );
        // Over the cap, the oldest picture that is not current goes.
        while self.pictures.len() > PICTURE_HISTORY_MAX as usize {
            let at = self
                .pictures
                .iter()
                .rposition(|p| Some(p.id) != self.current_picture)
                .expect("a picture that is not current");
            self.pictures.remove(at);
        }
        id
    }
}

impl FakeState {
    /// Sets the privacy "from the web UI".
    pub(crate) fn set_privacy(&mut self, default: Visibility, session: PrivateSession) {
        self.social.default_visibility = default;
        self.social.private_session = session;
    }

    /// The next `calls` presence calls answer `429` with `Retry-After: retry_after`.
    pub(crate) fn limit_presence(&mut self, calls: usize, retry_after: u64) {
        self.social.presence_limit = Some((calls, retry_after));
    }

    /// The presence calls for one local game, in order.
    pub(crate) fn presence_calls_for(&self, game: Uuid) -> Vec<PresenceCall> {
        self.social
            .presence_calls
            .iter()
            .filter(|c| c.local_game_id == game)
            .cloned()
            .collect()
    }

    /// The next picture stamp is `at`; the ones after it are a second apart.
    pub(crate) fn set_picture_clock(&mut self, at: protocol::WireTime) {
        self.social.next_stamp = at.unix_ms();
    }

    /// Adds a picture "uploaded from the web UI", with a new `updated_at`. `current` makes it the
    /// current picture. Returns its ID.
    pub(crate) fn seed_picture(&mut self, current: bool) -> Uuid {
        let n = self.social.pictures.len() as u8;
        let id = self.social.add_picture([n.wrapping_mul(40), 90, 200]);
        if current {
            self.social.current_picture = Some(id);
        }
        self.social.pictures_updated_at = Some(self.social.pictures[0].created_at);
        id
    }

    /// Makes every `picture-image` answer this `Content-Type` and these bytes.
    pub(crate) fn set_picture_image(&mut self, content_type: &str, bytes: Vec<u8>) {
        self.social.picture_image_override = Some((content_type.to_owned(), bytes));
    }

    /// Adds an asset of a game (a small PNG as its image). `sgdb_proxy` must be on to read it.
    pub(crate) fn seed_sgdb_asset(
        &mut self,
        game: u64,
        kind: SgdbAssetKind,
        asset_id: u64,
        width: u32,
        height: u32,
    ) {
        self.social
            .sgdb_assets
            .entry(game)
            .or_default()
            .push(StoredAsset {
                asset: SgdbAsset {
                    id: asset_id,
                    kind,
                    width,
                    height,
                    mime: "image/png".to_owned(),
                },
                content_type: "image/png".to_owned(),
                bytes: png_bytes(),
            });
    }

    /// Changes the image answer (`Content-Type` and bytes) of a seeded asset.
    pub(crate) fn set_sgdb_asset_image(
        &mut self,
        game: u64,
        asset_id: u64,
        content_type: &str,
        bytes: Vec<u8>,
    ) {
        let asset = self
            .social
            .sgdb_assets
            .get_mut(&game)
            .and_then(|list| list.iter_mut().find(|a| a.asset.id == asset_id))
            .expect("a seeded asset");
        asset.content_type = content_type.to_owned();
        asset.bytes = bytes;
    }
}

/// A real 16x16 PNG.
pub(crate) fn png_bytes() -> Vec<u8> {
    use image::ImageEncoder;
    let raw = vec![180u8; 16 * 16 * 3];
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&raw, 16, 16, image::ExtendedColorType::Rgb8)
        .expect("png");
    out
}

/// A real lossless WebP of one colour, `px` x `px`.
pub(crate) fn webp_bytes(px: u32, color: [u8; 3]) -> Vec<u8> {
    use image::ImageEncoder;
    let raw: Vec<u8> = color
        .iter()
        .copied()
        .cycle()
        .take(px as usize * px as usize * 3)
        .collect();
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .write_image(&raw, px, px, image::ExtendedColorType::Rgb8)
        .expect("webp");
    out
}

fn validation_failed() -> Response {
    error(
        StatusCode::UNPROCESSABLE_ENTITY,
        protocol::codes::VALIDATION_FAILED,
    )
}

async fn privacy_get(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("privacy-get", Some(&headers)) {
        return response;
    }
    Json(s.social.settings()).into_response()
}

async fn privacy_patch(State(state): Shared, headers: HeaderMap, body: Bytes) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("privacy-patch", Some(&headers)) {
        return response;
    }
    let Ok(update) = serde_json::from_slice::<PrivacyUpdate>(&body) else {
        return validation_failed();
    };
    if let Err((_, code)) = update.check() {
        return error(StatusCode::UNPROCESSABLE_ENTITY, code);
    }
    let social = &mut s.social;
    social.privacy_patches.push(update);
    if let Some(default) = update.default_visibility {
        social.default_visibility = default;
    }
    match update.private_session {
        None => {}
        Some(PrivateSessionRequest::Off {}) => social.private_session = PrivateSession::Off,
        Some(PrivateSessionRequest::On {}) => social.private_session = PrivateSession::On,
        Some(PrivateSessionRequest::For { hours }) => {
            let until = protocol::WireTime::now().unix_ms() + i64::from(hours) * 3_600_000;
            social.private_session = PrivateSession::Until { until: wire(until) };
        }
    }
    Json(social.settings()).into_response()
}

/// The presence call, recorded; the injected `429` as the error.
fn presence_enter(
    s: &mut FakeState,
    route: &'static str,
    headers: &HeaderMap,
    id: &str,
    method: &'static str,
    body: Option<&Bytes>,
) -> Result<Uuid, Response> {
    s.enter(route, Some(headers))?;
    let local = Uuid::try_parse(id).map_err(|_| error(StatusCode::NOT_FOUND, "not_found"))?;
    let parsed = body.and_then(|b| serde_json::from_slice::<PresenceUpdate>(b).ok());
    s.social.presence_calls.push(PresenceCall {
        local_game_id: local,
        method,
        body: parsed,
    });
    if let Some((left, after)) = s.social.presence_limit {
        s.social.presence_limit = (left > 1).then_some((left - 1, after));
        let mut response = error(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
        response
            .headers_mut()
            .insert("retry-after", after.to_string().parse().expect("header"));
        return Err(response);
    }
    Ok(local)
}

async fn presence_put(
    State(state): Shared,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let mut s = state.lock().expect("lock");
    let local = match presence_enter(&mut s, "presence-put", &headers, &id, "PUT", Some(&body)) {
        Ok(local) => local,
        Err(response) => return response,
    };
    let Ok(update) = serde_json::from_slice::<PresenceUpdate>(&body) else {
        return validation_failed();
    };
    if let Err((_, code)) = update.check(protocol::WireTime::now()) {
        return error(StatusCode::UNPROCESSABLE_ENTITY, code);
    }
    if !s.mappings.contains_key(&local) {
        return error(StatusCode::CONFLICT, protocol::codes::GAMES_NOT_MAPPED);
    }
    let private_now = s.social.settings().effective_visibility == Visibility::Private;
    let sticky = s
        .social
        .presence_live
        .get(&local)
        .is_some_and(|e| e.visibility == Visibility::Private);
    let visibility = if update.visibility == Visibility::Private || private_now || sticky {
        Visibility::Private
    } else {
        Visibility::Public
    };
    s.social.presence_live.insert(
        local,
        LiveEntry {
            started_at: update.started_at,
            visibility,
        },
    );
    Json(PresenceAck { visibility }).into_response()
}

async fn presence_delete(
    State(state): Shared,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let mut s = state.lock().expect("lock");
    match presence_enter(&mut s, "presence-delete", &headers, &id, "DELETE", None) {
        Ok(local) => {
            s.social.presence_live.remove(&local);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(response) => response,
    }
}

async fn pictures_get(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("pictures-get", Some(&headers)) {
        return response;
    }
    Json(s.social.pictures_answer()).into_response()
}

async fn pictures_upload(
    State(state): Shared,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("pictures-upload", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s) {
        return response;
    }
    let crop = match Query::<PictureCropQuery>::try_from_uri(&uri)
        .map_err(|_| ())
        .and_then(|Query(q)| q.crop().map_err(|_| ()))
    {
        Ok(crop) => crop,
        Err(()) => {
            return error(
                StatusCode::UNPROCESSABLE_ENTITY,
                protocol::codes::VALIDATION_INVALID_BODY,
            );
        }
    };
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !PICTURE_MIME_TYPES.contains(&content_type.as_str()) {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            protocol::codes::PICTURES_UNSUPPORTED_TYPE,
        );
    }
    if body.len() as u64 > PICTURE_MAX_BYTES {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            protocol::codes::REQUEST_TOO_LARGE,
        );
    }
    s.social.picture_uploads.push(PictureUpload {
        content_type,
        bytes: body.to_vec(),
        crop,
    });
    let n = s.social.picture_uploads.len() as u8;
    let id = s.social.add_picture([200, n.wrapping_mul(40), 90]);
    s.social.current_picture = Some(id);
    s.social.pictures_updated_at = Some(s.social.pictures[0].created_at);
    (StatusCode::CREATED, Json(s.social.pictures_answer())).into_response()
}

async fn pictures_pick(State(state): Shared, headers: HeaderMap, body: Bytes) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("pictures-pick", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s) {
        return response;
    }
    let Ok(select) = serde_json::from_slice::<PictureSelect>(&body) else {
        return validation_failed();
    };
    if !s.social.pictures.iter().any(|p| p.id == select.picture_id) {
        return error(StatusCode::NOT_FOUND, "not_found");
    }
    s.social.current_picture = Some(select.picture_id);
    s.social.pictures_updated_at = Some(s.social.stamp());
    Json(s.social.pictures_answer()).into_response()
}

async fn pictures_remove(State(state): Shared, headers: HeaderMap) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("pictures-remove", Some(&headers)) {
        return response;
    }
    if let Err(response) = upload_allowed(&s) {
        return response;
    }
    s.social.current_picture = None;
    s.social.pictures_updated_at = Some(s.social.stamp());
    Json(s.social.pictures_answer()).into_response()
}

async fn picture_image(
    State(state): Shared,
    headers: HeaderMap,
    Path((id, size)): Path<(String, String)>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("picture-image", Some(&headers)) {
        return response;
    }
    let (Ok(id), Some(size)) = (Uuid::try_parse(&id), PictureSize::parse(&size)) else {
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    let Some(picture) = s.social.pictures.iter().find(|p| p.id == id).copied() else {
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    let (content_type, bytes) = match &s.social.picture_image_override {
        Some((content_type, bytes)) => (content_type.clone(), bytes.clone()),
        None => (
            "image/webp".to_owned(),
            webp_bytes(size.as_px(), picture.color),
        ),
    };
    ([("content-type", content_type)], bytes).into_response()
}

async fn sgdb_assets(
    State(state): Shared,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("sgdb-assets", Some(&headers)) {
        return response;
    }
    if !s.info.sgdb_proxy {
        return error(StatusCode::NOT_FOUND, protocol::codes::SGDB_DISABLED);
    }
    let Some(kind) = query.get("kind").and_then(|k| SgdbAssetKind::parse(k)) else {
        return validation_failed();
    };
    let Ok(id) = id.parse::<u64>() else {
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    let known = s.sgdb_games.iter().any(|g| g.id == id) || s.social.sgdb_assets.contains_key(&id);
    if !known || s.sgdb_unknown.contains(&id) {
        return error(StatusCode::NOT_FOUND, "not_found");
    }
    let assets = s
        .social
        .sgdb_assets
        .get(&id)
        .into_iter()
        .flatten()
        .filter(|a| a.asset.kind == kind)
        .map(|a| a.asset.clone())
        .collect();
    Json(SgdbAssets { assets }).into_response()
}

async fn sgdb_asset_image(
    State(state): Shared,
    headers: HeaderMap,
    Path((id, asset_id)): Path<(String, String)>,
) -> Response {
    let mut s = state.lock().expect("lock");
    if let Err(response) = s.enter("sgdb-asset-image", Some(&headers)) {
        return response;
    }
    if !s.info.sgdb_proxy {
        return error(StatusCode::NOT_FOUND, protocol::codes::SGDB_DISABLED);
    }
    let found = id
        .parse::<u64>()
        .ok()
        .zip(asset_id.parse::<u64>().ok())
        .and_then(|(game, asset)| {
            s.social
                .sgdb_assets
                .get(&game)?
                .iter()
                .find(|a| a.asset.id == asset)
        });
    match found {
        Some(a) => ([("content-type", a.content_type.clone())], a.bytes.clone()).into_response(),
        None => error(StatusCode::NOT_FOUND, "not_found"),
    }
}
