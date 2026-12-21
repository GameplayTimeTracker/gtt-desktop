//! The profile picture on the desktop ([ADR 0089] § 1 and § 2, [ADR 0090] § Pictures,
//! [sync.md § Profile and settings]).
//!
//! The service is a set of [`Cloud`] methods (`pictures_*`), so that it shares the tokens, the
//! client and the outbox with the sync worker; its state ([`PicturesShared`]) lives in the cloud
//! service. Below it:
//!
//! - [`pipeline`]: the format, the limits, the preview, the crop and the 512-pixel picture.
//! - `svg`: the server's SVG checks and the rendering with `resvg`.
//! - [`store`]: `images/profile/avatar.<hash8>.png` and `<data>/cloud/pending-picture`.
//!
//! **Choosing.** The shell opens the native picker and calls [`Cloud::pictures_choose`] with the
//! path ([ADR 0014]); the webview never names a file. The core reads the file, checks it and
//! returns a token, the image's own size and a PNG preview as a `data:` URL. It keeps the bytes of
//! the one latest pick for [`CHOICE_LIFETIME`].
//!
//! **A change tries the server first.** [`Cloud::pictures_upload`] (the picked original with the
//! crop), [`Cloud::pictures_pick`] (a picture of the history) and [`Cloud::pictures_remove`] call
//! the route at once. On success the desktop stores the answer: the local picture (the crop
//! rendered here for an upload, the history's 512 download for a pick), `picture_id` and
//! `avatar_updated_at = updated_at`. When the server cannot be reached (no answer, `429`, `5xx`)
//! the change is applied locally, `avatar_updated_at` becomes the later of now and the stored
//! `avatar_updated_at` plus 1 ms (after a sync it is the server's last `updated_at`, so a slow
//! local clock cannot lose the change), and a `profile.update` row waits with the action; an
//! upload's original waits in the pending file. Any other answer is an error and changes nothing.
//! Every change emits `profile-changed`.
//!
//! **The sync** sends a waiting row first, then compares (`sync/picture.rs`).
//!
//! **One change at a time**: the user's changes and the sync step take [`PicturesShared`]'s lock.
//! The decoding and rendering of a picked file run before it, one at a time (a second one is
//! `pictures.busy`), and a pick's token is used by one upload only.
//!
//! [ADR 0014]: ../../../../../docs/decisions/0014-file-paths-from-native-pickers.md
//! [ADR 0089]: ../../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
//! [ADR 0090]: ../../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
//! [sync.md § Profile and settings]: ../../../../../docs/architecture/sync.md#profile-and-settings

pub mod pipeline;
pub mod store;
mod svg;

#[cfg(test)]
mod pipeline_tests;
#[cfg(test)]
mod service_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use image::RgbaImage;
use protocol::{PictureCrop, PictureSelect, ProfilePictures};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use tokio::time::Instant;
use uuid::Uuid;

pub use self::pipeline::PictureFormat;
use super::accounts::{self, AccountStatus, CloudAccount};
use super::http::{Exchange, HttpError, Payload, Request};
use super::outbox::{OutboxEntry, OutboxKind};
use super::sync::ApiError;
use super::{Cloud, RemoteId};
use crate::db;
use crate::error::{CloudFailure, CoreError, CoreResult, PictureFailure};
use crate::events::ProfileChanged;
use crate::ids::{CloudAccountId, OutboxEntryId};
use crate::model::Timestamp;

/// How long the core keeps a picked file for its upload.
pub const CHOICE_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// The time limit of an upload: the body is up to 10 MiB, and the server converts it.
pub(crate) const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// The largest answer of a picture route.
pub(crate) const ANSWER_CAP: usize = 64 * 1024;

/// The time limit of a picture download, head and body.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// The pictures of the history that are read at most.
const HISTORY_MAX: usize = protocol::PICTURE_HISTORY_MAX as usize;

/// The state of the picture service, in the cloud service.
#[derive(Default)]
pub(crate) struct PicturesShared {
    /// The images root; the data folder's `images` until the core sets it.
    images_root: OnceLock<PathBuf>,
    /// One picture change at a time: the user's and the sync step's.
    change: tokio::sync::Mutex<()>,
    /// The latest pick.
    chosen: Mutex<Option<Chosen>>,
    /// The 512-pixel PNGs of the last history read, by picture.
    history: Mutex<HashMap<Uuid, Arc<Vec<u8>>>>,
    /// A picked file is decoded or rendered now ([`RenderSlot`]): one at a time.
    rendering: Arc<AtomicBool>,
}

/// The one render of a picked file that may run ([`PicturesShared::rendering`]). It moves into
/// the blocking work, so that the slot stays taken until the work ends, also when the caller's
/// future is dropped; dropping it frees the slot.
struct RenderSlot(Arc<AtomicBool>);

impl Drop for RenderSlot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl PicturesShared {
    fn chosen(&self) -> MutexGuard<'_, Option<Chosen>> {
        self.chosen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn history(&self) -> MutexGuard<'_, HashMap<Uuid, Arc<Vec<u8>>>> {
        self.history.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock of a picture change.
    pub(crate) async fn change(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.change.lock().await
    }

    /// The render slot, or `pictures.busy` while another render of a picked file runs.
    fn render_slot(&self) -> CoreResult<RenderSlot> {
        self.rendering
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map(|_| RenderSlot(Arc::clone(&self.rendering)))
            .map_err(|_| PictureFailure::Busy.into())
    }
}

/// A picked file, kept for its upload.
#[derive(Clone)]
struct Chosen {
    token: Uuid,
    bytes: Arc<Vec<u8>>,
    format: PictureFormat,
    width: u32,
    height: u32,
    at: Instant,
}

/// The picture section's state (`pictures_status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PicturesStatus {
    /// The account is connected (`active`) and its server keeps pictures: the section shows.
    pub available: bool,
    /// The absolute path of the local picture, for the asset protocol; `None` without one.
    pub picture_file: Option<String>,
    /// A change waits for the server.
    pub pending: bool,
    /// `local_users.avatar_updated_at`.
    pub updated_at: Option<Timestamp>,
}

/// A picked file, ready for the crop step (`pictures_choose`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PictureChoice {
    /// Names the pick in `pictures_upload`.
    pub token: String,
    /// The image's own width in pixels: after the EXIF orientation, an SVG's intrinsic size. The
    /// crop square is in these pixels.
    pub width: u32,
    pub height: u32,
    /// A PNG of at most 1024 pixels on the longer side, as a `data:image/png;base64,` URL.
    pub preview: String,
    pub format: PictureFormat,
}

/// A picture of the server's history (`pictures_history`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PictureHistoryItem {
    pub id: RemoteId,
    pub created_at: Timestamp,
    /// The server's current picture.
    pub current: bool,
    /// A 128-pixel PNG as a `data:image/png;base64,` URL.
    pub preview: String,
}

/// The action of a `profile.update` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub(crate) enum PictureAction {
    Upload {
        content_type: String,
        crop: PictureCrop,
    },
    Pick {
        picture_id: Uuid,
    },
    Remove,
}

/// What a change does to the local picture file.
pub(crate) enum FileChange {
    /// A new picture (a PNG).
    Set(Vec<u8>),
    /// No picture.
    Clear,
    /// The file stays.
    Keep,
}

/// A local picture change: the file, the account's `picture_id`, `avatar_updated_at`, and the
/// outbox row.
pub(crate) struct Apply {
    pub(crate) file: FileChange,
    /// `None`: `picture_id` stays.
    pub(crate) picture_id: Option<Option<RemoteId>>,
    pub(crate) updated_at: Option<Timestamp>,
    /// Writes (or replaces) the `profile.update` row with this action.
    pub(crate) queue: Option<PictureAction>,
    /// Deletes the `profile.update` row and the pending original.
    pub(crate) drop_row: bool,
}

/// The stored local picture.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct LocalPicture {
    pub(crate) avatar_path: Option<String>,
    pub(crate) avatar_updated_at: Option<Timestamp>,
}

/// `true` when a failed call means "the server cannot be reached": no answer, `429` or a `5xx`,
/// also during the token refresh.
pub(crate) fn unreachable(error: &ApiError) -> bool {
    match error {
        ApiError::Http(HttpError::Network) => true,
        ApiError::Http(HttpError::Status { status, .. }) => *status == 429 || *status >= 500,
        ApiError::Core(CoreError::Cloud { failure, .. }) => {
            matches!(
                failure,
                CloudFailure::Unreachable | CloudFailure::RateLimited
            )
        }
        _ => false,
    }
}

/// The error of a refused change.
fn refusal(error: ApiError) -> CoreError {
    match error {
        ApiError::Http(HttpError::Status { status: 403, .. }) => {
            PictureFailure::UploadNotAllowed.into()
        }
        ApiError::Http(HttpError::Status { status: 404, .. }) => PictureFailure::NotFound.into(),
        ApiError::Http(HttpError::Status { status: 413, .. }) => PictureFailure::TooLarge.into(),
        ApiError::Http(HttpError::Status { status: 415, .. }) => {
            PictureFailure::UnsupportedType.into()
        }
        ApiError::Http(HttpError::Status { status: 422, .. }) => PictureFailure::Invalid.into(),
        ApiError::Http(error) => error.into(),
        ApiError::Core(error) => error,
    }
}

fn into_core(error: ApiError) -> CoreError {
    match error {
        ApiError::Http(error) => error.into(),
        ApiError::Core(error) => error,
    }
}

/// The server's `updated_at` in epoch milliseconds.
pub(crate) fn server_time(pictures: &ProfilePictures) -> Option<Timestamp> {
    pictures.updated_at.map(protocol::WireTime::unix_ms)
}

/// The crop as the query of the upload.
fn crop_query(crop: Option<PictureCrop>) -> Vec<(&'static str, String)> {
    crop.map(|c| {
        vec![
            ("x", c.x.to_string()),
            ("y", c.y.to_string()),
            ("size", c.size.to_string()),
        ]
    })
    .unwrap_or_default()
}

/// Reads a picked file, at most 10 MiB. Blocks.
///
/// Only a regular file is read: the path is checked before it is opened, so that a FIFO or a
/// device never blocks a thread of the blocking pool, and on Unix it is opened with `O_NONBLOCK`
/// (a FIFO put in its place meanwhile does not block the open either) and checked again through
/// the handle.
pub(super) fn read_picked(path: &Path) -> CoreResult<Vec<u8>> {
    use std::io::Read;
    if !std::fs::metadata(path)?.is_file() {
        return Err(PictureFailure::UnsupportedType.into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(PictureFailure::UnsupportedType.into());
    }
    let mut bytes = Vec::new();
    file.take(protocol::PICTURE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > protocol::PICTURE_MAX_BYTES {
        return Err(PictureFailure::TooLarge.into());
    }
    Ok(bytes)
}

/// Runs blocking work on the blocking pool.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CoreResult<T> + Send + 'static,
) -> CoreResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| CoreError::Internal {
            detail: format!("a picture task failed: {error}"),
        })?
}

// The rows.

/// The account's `profile.update` row, due or not.
pub(crate) async fn row(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
) -> CoreResult<Option<OutboxEntry>> {
    Ok(sqlx::query_as(
        "SELECT id, cloud_account_id, kind, entity_id, payload, attempts, next_attempt_at,
                last_error, created_at
         FROM sync_outbox WHERE cloud_account_id = ?1 AND kind = ?2
         ORDER BY created_at, id LIMIT 1",
    )
    .bind(account)
    .bind(OutboxKind::ProfileUpdate)
    .fetch_optional(conn)
    .await?)
}

/// Whether the account has a `profile.update` row that is due at `now`.
pub(crate) async fn has_due_row(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    now: Timestamp,
) -> CoreResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sync_outbox
                        WHERE cloud_account_id = ?1 AND kind = ?2 AND next_attempt_at <= ?3)",
    )
    .bind(account)
    .bind(OutboxKind::ProfileUpdate)
    .bind(now)
    .fetch_one(conn)
    .await?)
}

/// Writes the account's one `profile.update` row, or replaces its action: due now, with no
/// attempts, since it is a new change.
async fn queue(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
    entity: Uuid,
    action: &PictureAction,
    now: Timestamp,
) -> CoreResult<()> {
    let payload = serde_json::to_string(action).map_err(|e| CoreError::Internal {
        detail: format!("cannot write a picture action: {e}"),
    })?;
    // Rows of an older local user cannot exist: the install has one.
    sqlx::query(
        "DELETE FROM sync_outbox WHERE cloud_account_id = ?1 AND kind = ?2 AND entity_id <> ?3",
    )
    .bind(account)
    .bind(OutboxKind::ProfileUpdate)
    .bind(entity)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO sync_outbox (id, cloud_account_id, kind, entity_id, payload, attempts,
                                  next_attempt_at, last_error, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, NULL, ?6)
         ON CONFLICT (cloud_account_id, kind, entity_id) DO UPDATE SET
             payload = excluded.payload, attempts = 0, last_error = NULL,
             next_attempt_at = excluded.next_attempt_at",
    )
    .bind(OutboxEntryId::generate())
    .bind(account)
    .bind(OutboxKind::ProfileUpdate)
    .bind(entity)
    .bind(payload)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes the account's `profile.update` rows. Returns how many there were.
async fn drop_rows(conn: &mut SqliteConnection, account: CloudAccountId) -> CoreResult<u64> {
    Ok(
        sqlx::query("DELETE FROM sync_outbox WHERE cloud_account_id = ?1 AND kind = ?2")
            .bind(account)
            .bind(OutboxKind::ProfileUpdate)
            .execute(conn)
            .await?
            .rows_affected(),
    )
}

impl Cloud {
    // The state.

    /// The images root of the picture: the core's, or the data folder's `images`.
    pub(crate) fn picture_root(&self) -> PathBuf {
        self.pictures_shared()
            .images_root
            .get()
            .cloned()
            .unwrap_or_else(|| self.data_folder().join("images"))
    }

    /// Sets the images root (the core does it once, at its start). A second call is ignored.
    pub(crate) fn set_picture_root(&self, root: PathBuf) {
        let _ = self.pictures_shared().images_root.set(root);
    }

    /// The stored local picture.
    pub(crate) async fn local_picture(&self) -> CoreResult<LocalPicture> {
        let mut conn = self.pool().acquire().await?;
        let local: Option<LocalPicture> =
            sqlx::query_as("SELECT avatar_path, avatar_updated_at FROM local_users WHERE id = ?1")
                .bind(self.local_user())
                .fetch_optional(&mut *conn)
                .await?;
        Ok(local.unwrap_or(LocalPicture {
            avatar_path: None,
            avatar_updated_at: None,
        }))
    }

    /// The absolute path of the stored local picture when the file exists.
    pub(crate) async fn local_picture_file(&self, local: &LocalPicture) -> Option<PathBuf> {
        let path = store::resolve(&self.picture_root(), local.avatar_path.as_deref()?)?;
        tokio::fs::metadata(&path)
            .await
            .is_ok_and(|m| m.is_file())
            .then_some(path)
    }

    /// The account that a picture change needs: `active`, with `pictures`.
    async fn picture_account(&self) -> CoreResult<CloudAccount> {
        match self.current_account().await? {
            Some(account) if account.status == AccountStatus::Active && account.pictures => {
                Ok(account)
            }
            _ => Err(PictureFailure::Unavailable.into()),
        }
    }

    /// The time of a change that waits for the server: the later of now and the stored time plus
    /// 1 ms.
    async fn offline_time(&self) -> CoreResult<Timestamp> {
        let local = self.local_picture().await?;
        let now = db::now();
        Ok(local
            .avatar_updated_at
            .map_or(now, |last| now.max(last.saturating_add(1))))
    }

    /// Applies a local picture change: the file first, then the database in one transaction (the
    /// local user, `picture_id`, the row), then the old file goes. Emits `profile-changed`.
    pub(crate) async fn apply_picture(
        &self,
        account: CloudAccountId,
        change: Apply,
    ) -> CoreResult<()> {
        let root = self.picture_root();
        let new_path = match change.file {
            FileChange::Set(png) => {
                let root = root.clone();
                Some(Some(
                    blocking(move || Ok(store::write(&root, &png)?)).await?,
                ))
            }
            FileChange::Clear => Some(None),
            FileChange::Keep => None,
        };
        let user = self.local_user();
        let entity = user.as_uuid();
        let now = db::now();
        let (kept, rows_changed) = crate::games::write_tx(self.pool(), async |conn| {
            if let Some(path) = &new_path {
                sqlx::query(
                    "UPDATE local_users SET avatar_path = ?2, updated_at = ?3 WHERE id = ?1",
                )
                .bind(user)
                .bind(path)
                .bind(now)
                .execute(&mut *conn)
                .await?;
            }
            sqlx::query("UPDATE local_users SET avatar_updated_at = ?2 WHERE id = ?1")
                .bind(user)
                .bind(change.updated_at)
                .execute(&mut *conn)
                .await?;
            if let Some(picture_id) = change.picture_id {
                accounts::set_picture_id(conn, account, picture_id).await?;
            }
            let mut rows_changed = false;
            if change.drop_row {
                rows_changed |= drop_rows(conn, account).await? > 0;
            }
            if let Some(action) = &change.queue {
                queue(conn, account, entity, action, now).await?;
                rows_changed = true;
            }
            let kept: Option<String> =
                sqlx::query_scalar("SELECT avatar_path FROM local_users WHERE id = ?1")
                    .bind(user)
                    .fetch_optional(&mut *conn)
                    .await?
                    .flatten();
            Ok((kept, rows_changed))
        })
        .await?;
        if change.drop_row {
            let data = self.data_folder().to_path_buf();
            blocking(move || {
                store::remove_pending(&data);
                Ok(())
            })
            .await?;
        }
        if new_path.is_some() {
            let pruned = blocking(move || {
                Ok(store::prune(
                    &root,
                    kept.as_deref().and_then(store::parse_relative),
                )?)
            })
            .await;
            if let Err(error) = pruned {
                tracing::warn!(code = %error.code(), "cannot remove the old profile picture");
            }
        }
        self.events().emit(ProfileChanged {
            updated_at: change.updated_at,
        });
        if rows_changed {
            if change.queue.is_some() {
                self.events().outbox_written();
            }
            self.emit_changed().await;
        }
        Ok(())
    }

    /// Forgets the local picture, its time and the pending original: **Forget server**, or a
    /// pairing that replaces the account with another user's. A failure is logged.
    pub(crate) async fn forget_picture(&self) {
        let user = self.local_user();
        let cleared = sqlx::query(
            "UPDATE local_users SET avatar_path = NULL, avatar_updated_at = NULL WHERE id = ?1",
        )
        .bind(user)
        .execute(self.pool())
        .await;
        if let Err(error) = cleared {
            tracing::warn!(%error, "cannot clear the profile picture");
            return;
        }
        let root = self.picture_root();
        let data = self.data_folder().to_path_buf();
        let removed = blocking(move || {
            store::remove_pending(&data);
            Ok(store::prune(&root, None)?)
        })
        .await;
        if let Err(error) = removed {
            tracing::warn!(code = %error.code(), "cannot remove the profile picture");
        }
        *self.pictures_shared().chosen() = None;
        self.pictures_shared().history().clear();
        self.events().emit(ProfileChanged { updated_at: None });
    }

    // The calls.

    /// `POST /api/v1/me/pictures` with the original and its crop.
    pub(crate) async fn upload_picture(
        &self,
        format: PictureFormat,
        bytes: &[u8],
        crop: Option<PictureCrop>,
    ) -> Result<ProfilePictures, ApiError> {
        let query = crop_query(crop);
        let pairs: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.picture_call(&Exchange {
            method: Method::POST,
            path: "/api/v1/me/pictures",
            query: &pairs,
            headers: &[],
            body: Payload::Bytes {
                content_type: format.content_type(),
                bytes,
            },
            max_body: Some(ANSWER_CAP),
            timeout: Some(UPLOAD_TIMEOUT),
        })
        .await
    }

    /// `PUT /api/v1/me/pictures/current`.
    pub(crate) async fn pick_picture(&self, id: Uuid) -> Result<ProfilePictures, ApiError> {
        let body = serde_json::to_vec(&PictureSelect { picture_id: id })
            .map_err(|_| ApiError::Http(HttpError::BadResponse))?;
        self.picture_call(&Exchange {
            method: Method::PUT,
            path: "/api/v1/me/pictures/current",
            query: &[],
            headers: &[],
            body: Payload::Json(body),
            max_body: Some(ANSWER_CAP),
            timeout: None,
        })
        .await
    }

    /// `DELETE /api/v1/me/pictures/current`.
    pub(crate) async fn remove_picture(&self) -> Result<ProfilePictures, ApiError> {
        self.picture_call(&Exchange {
            method: Method::DELETE,
            path: "/api/v1/me/pictures/current",
            query: &[],
            headers: &[],
            body: Payload::Empty,
            max_body: Some(ANSWER_CAP),
            timeout: None,
        })
        .await
    }

    /// `GET /api/v1/me/pictures`.
    pub(crate) async fn list_pictures(&self) -> Result<ProfilePictures, ApiError> {
        self.api(
            &Request {
                method: Method::GET,
                path: "/api/v1/me/pictures",
                query: &[],
                max_body: Some(ANSWER_CAP),
            },
            None::<&()>,
        )
        .await
    }

    async fn picture_call(&self, exchange: &Exchange<'_>) -> Result<ProfilePictures, ApiError> {
        self.exchange(exchange)
            .await?
            .json()
            .map_err(ApiError::Http)
    }

    /// `GET /api/v1/pictures/{id}/512` under the download rules ([`pipeline::decode_download`]),
    /// with one refresh on `401`. A picture that breaks a rule is [`HttpError::BadResponse`].
    pub(crate) async fn download_picture(&self, id: Uuid) -> Result<RgbaImage, ApiError> {
        let path = format!("/api/v1/pictures/{id}/512");
        let fetch = async {
            let (server, token) = self.access_token().await.map_err(ApiError::Core)?;
            let stall = self.timing().client.timeout;
            let mut download = match self
                .client()
                .download(&server, &path, &[], Some(&token), stall)
                .await
            {
                Err(error) if error.has_status(401) => {
                    drop(token);
                    self.refresh().await.map_err(ApiError::Core)?;
                    let (server, token) = self.access_token().await.map_err(ApiError::Core)?;
                    self.client()
                        .download(&server, &path, &[], Some(&token), stall)
                        .await
                        .map_err(ApiError::Http)?
                }
                other => other.map_err(ApiError::Http)?,
            };
            if download
                .content_length
                .is_some_and(|length| length > pipeline::MAX_DOWNLOAD_BYTES as u64)
            {
                return Err(ApiError::Http(HttpError::BadResponse));
            }
            let mut bytes = Vec::new();
            while download
                .chunk_into(&mut bytes)
                .await
                .map_err(ApiError::Http)?
                .is_some()
            {
                if bytes.len() > pipeline::MAX_DOWNLOAD_BYTES {
                    return Err(ApiError::Http(HttpError::BadResponse));
                }
            }
            Ok((download.content_type.clone(), bytes))
        };
        let (content_type, bytes) = tokio::time::timeout(DOWNLOAD_TIMEOUT, fetch)
            .await
            .map_err(|_| ApiError::Http(HttpError::Network))??;
        blocking(move || pipeline::decode_download(content_type.as_deref(), &bytes))
            .await
            .map_err(|error| {
                if error.code() == CloudFailure::BadResponse.code() {
                    ApiError::Http(HttpError::BadResponse)
                } else {
                    ApiError::Core(error)
                }
            })
    }

    // The service.

    /// The picture section's state.
    ///
    /// # Errors
    ///
    /// Database errors.
    pub async fn pictures_status(&self) -> CoreResult<PicturesStatus> {
        let account = self.current_account().await?;
        let available = account
            .as_ref()
            .is_some_and(|a| a.status == AccountStatus::Active && a.pictures);
        let pending = match &account {
            Some(account) => {
                let mut conn = self.pool().acquire().await?;
                row(&mut conn, account.id).await?.is_some()
            }
            None => false,
        };
        let local = self.local_picture().await?;
        let picture_file = self
            .local_picture_file(&local)
            .await
            .and_then(|path| path.to_str().map(str::to_owned));
        Ok(PicturesStatus {
            available,
            picture_file,
            pending,
            updated_at: local.avatar_updated_at,
        })
    }

    /// Reads and checks a file that the user picked in the native picker ([ADR 0014]), and keeps
    /// it for [`pictures_upload`](Self::pictures_upload) for [`CHOICE_LIFETIME`], in place of an
    /// earlier pick. Never call it with a path from the webview.
    ///
    /// # Errors
    ///
    /// `pictures.too_large`, `pictures.unsupported_type` (also for anything but a regular file),
    /// `pictures.invalid`; `pictures.busy` while another picked file is decoded or rendered;
    /// `internal.io` when the file cannot be read.
    ///
    /// [ADR 0014]: ../../../../../docs/decisions/0014-file-paths-from-native-pickers.md
    pub async fn pictures_choose(&self, path: PathBuf) -> CoreResult<PictureChoice> {
        let slot = self.pictures_shared().render_slot()?;
        let (bytes, prepared) = blocking(move || {
            let _slot = slot;
            let bytes = read_picked(&path)?;
            let prepared = pipeline::prepare(&bytes)?;
            Ok((bytes, prepared))
        })
        .await?;
        let token = Uuid::new_v4();
        *self.pictures_shared().chosen() = Some(Chosen {
            token,
            bytes: Arc::new(bytes),
            format: prepared.format,
            width: prepared.width,
            height: prepared.height,
            at: Instant::now(),
        });
        Ok(PictureChoice {
            token: token.to_string(),
            width: prepared.width,
            height: prepared.height,
            preview: prepared.preview,
            format: prepared.format,
        })
    }

    /// Takes the kept pick of `token`: a token is used once. Another token leaves the pick kept.
    fn take_chosen(&self, token: &str) -> CoreResult<Chosen> {
        let token = Uuid::try_parse(token).map_err(|_| PictureFailure::ChoiceExpired)?;
        let mut chosen = self.pictures_shared().chosen();
        if chosen
            .as_ref()
            .is_some_and(|c| c.at.elapsed() >= CHOICE_LIFETIME)
        {
            *chosen = None;
        }
        if chosen.as_ref().is_some_and(|c| c.token == token) {
            chosen
                .take()
                .ok_or_else(|| PictureFailure::ChoiceExpired.into())
        } else {
            Err(PictureFailure::ChoiceExpired.into())
        }
    }

    /// Uploads the pick of `token` with its crop square (in the image's own pixels; clamped into
    /// the image as the web UI does). See the module docs for what happens when the server cannot
    /// be reached.
    ///
    /// The token is used once: the pick is taken when the upload starts, so after a failed upload
    /// the user picks the file again. The crop is rendered before the change lock is taken (a
    /// slow SVG never holds up the sync's picture step), one render at a time.
    ///
    /// # Errors
    ///
    /// `pictures.unavailable`, `pictures.choice_expired`, `pictures.busy` while another picked
    /// file is decoded or rendered (the pick stays kept); the server's refusals:
    /// `pictures.upload_not_allowed` (`403`), `pictures.too_large` (`413`),
    /// `pictures.unsupported_type` (`415`), `pictures.invalid` (`422`); `cloud.bad_response`,
    /// `cloud.server_error`, `cloud.needs_reauth`.
    pub async fn pictures_upload(&self, token: &str, crop: PictureCrop) -> CoreResult<()> {
        let account = self.picture_account().await?;
        let slot = self.pictures_shared().render_slot()?;
        let chosen = self.take_chosen(token)?;
        let crop = PictureCrop::from(pipeline::clamp_square(crop, chosen.width, chosen.height));
        let bytes = Arc::clone(&chosen.bytes);
        let png = blocking(move || {
            let _slot = slot;
            pipeline::render_crop(&bytes, crop)
        })
        .await?;
        let _change = self.pictures_shared().change().await;
        let change = match self
            .upload_picture(chosen.format, &chosen.bytes, Some(crop))
            .await
        {
            Ok(answer) => Apply {
                file: FileChange::Set(png),
                picture_id: Some(answer.current),
                updated_at: server_time(&answer),
                queue: None,
                drop_row: true,
            },
            Err(error) if unreachable(&error) => {
                tracing::info!("the server cannot take the picture now; it waits");
                let updated_at = self.offline_time().await?;
                let data = self.data_folder().to_path_buf();
                let original = Arc::clone(&chosen.bytes);
                blocking(move || Ok(store::write_pending(&data, &original)?)).await?;
                Apply {
                    file: FileChange::Set(png),
                    picture_id: Some(None),
                    updated_at: Some(updated_at),
                    queue: Some(PictureAction::Upload {
                        content_type: chosen.format.content_type().to_owned(),
                        crop,
                    }),
                    drop_row: false,
                }
            }
            Err(error) => return Err(refusal(error)),
        };
        self.apply_picture(account.id, change).await?;
        Ok(())
    }

    /// Removes the picture. See the module docs for what happens when the server cannot be
    /// reached.
    ///
    /// # Errors
    ///
    /// `pictures.unavailable`; `pictures.upload_not_allowed` and the other refusals as
    /// [`pictures_upload`](Self::pictures_upload).
    pub async fn pictures_remove(&self) -> CoreResult<()> {
        let account = self.picture_account().await?;
        let _change = self.pictures_shared().change().await;
        let change = match self.remove_picture().await {
            Ok(answer) => Apply {
                file: FileChange::Clear,
                picture_id: Some(answer.current),
                updated_at: server_time(&answer),
                queue: None,
                drop_row: true,
            },
            Err(error) if unreachable(&error) => Apply {
                file: FileChange::Clear,
                picture_id: Some(None),
                updated_at: Some(self.offline_time().await?),
                queue: Some(PictureAction::Remove),
                drop_row: false,
            },
            Err(error) => return Err(refusal(error)),
        };
        let offline = change.queue.is_some();
        self.apply_picture(account.id, change).await?;
        if offline {
            self.remove_pending_picture().await;
        }
        Ok(())
    }

    async fn remove_pending_picture(&self) {
        let data = self.data_folder().to_path_buf();
        let _ = blocking(move || {
            store::remove_pending(&data);
            Ok(())
        })
        .await;
    }

    /// The server's history, newest first, at most 5, each with a 128-pixel preview. The 512 ones
    /// stay in memory until the next read, so that [`pictures_pick`](Self::pictures_pick) can
    /// apply one while the server cannot be reached.
    ///
    /// # Errors
    ///
    /// `pictures.unavailable`; `cloud.unreachable`, `cloud.bad_response` (also for a picture that
    /// breaks the download rules), `cloud.server_error`.
    pub async fn pictures_history(&self) -> CoreResult<Vec<PictureHistoryItem>> {
        self.picture_account().await?;
        let list = self.list_pictures().await.map_err(into_core)?;
        let mut items = Vec::new();
        let mut cache = HashMap::new();
        for picture in list.pictures.iter().take(HISTORY_MAX) {
            let image = self.download_picture(picture.id).await.map_err(into_core)?;
            let (png, preview) = blocking(move || {
                let png = crate::assets::decode::encode_png(&image)?;
                let small = pipeline::scale_square(image, pipeline::HISTORY_PREVIEW_SIDE);
                let preview = crate::assets::decode::encode_png(&small)?;
                Ok((png, pipeline::data_url(&preview)))
            })
            .await?;
            cache.insert(picture.id, Arc::new(png));
            items.push(PictureHistoryItem {
                id: picture.id,
                created_at: picture.created_at.unix_ms(),
                current: list.current == Some(picture.id),
                preview,
            });
        }
        *self.pictures_shared().history() = cache;
        Ok(items)
    }

    /// Makes a picture of the history the current one. See the module docs for what happens
    /// when the server cannot be reached: then the picture must be one of the last history read.
    ///
    /// # Errors
    ///
    /// `pictures.unavailable`; `pictures.not_found` (`404`), `pictures.upload_not_allowed`;
    /// `cloud.unreachable` when the server cannot be reached and the picture is not kept from the
    /// last history read; the download errors of a picture that is not kept.
    pub async fn pictures_pick(&self, id: RemoteId) -> CoreResult<()> {
        let account = self.picture_account().await?;
        let _change = self.pictures_shared().change().await;
        let cached = self.pictures_shared().history().get(&id).cloned();
        let change = match self.pick_picture(id).await {
            Ok(answer) => {
                let png = match cached {
                    Some(png) => png.to_vec(),
                    None => {
                        let image = self.download_picture(id).await.map_err(into_core)?;
                        blocking(move || crate::assets::decode::encode_png(&image)).await?
                    }
                };
                Apply {
                    file: FileChange::Set(png),
                    picture_id: Some(answer.current),
                    updated_at: server_time(&answer),
                    queue: None,
                    drop_row: true,
                }
            }
            Err(error) if unreachable(&error) => {
                let png = cached.ok_or_else(|| CoreError::from(CloudFailure::Unreachable))?;
                Apply {
                    file: FileChange::Set(png.to_vec()),
                    picture_id: Some(Some(id)),
                    updated_at: Some(self.offline_time().await?),
                    queue: Some(PictureAction::Pick { picture_id: id }),
                    drop_row: false,
                }
            }
            Err(error) => return Err(refusal(error)),
        };
        let offline = change.queue.is_some();
        self.apply_picture(account.id, change).await?;
        if offline {
            self.remove_pending_picture().await;
        }
        Ok(())
    }
}
