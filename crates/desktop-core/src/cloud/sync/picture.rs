//! The picture step of a sync run ([ADR 0090] § Pictures), only while the account's server has
//! `pictures`. It takes the picture service's lock, so no user change runs meanwhile.
//!
//! 1. **A waiting `profile.update` row** is sent: `upload` reads the pending original and sends it
//!    with its type and crop, `pick` and `remove` call their routes. On success the answer is
//!    stored (`picture_id`, `avatar_updated_at = updated_at`), and the row and the pending file
//!    go. A refusal (any `4xx` but `401` and `429`) drops the row into `sync_rejection`, deletes the
//!    pending file and sets `avatar_updated_at` to `NULL`, so the server's picture wins below. A
//!    row without its pending original, or with an action it cannot read, is dropped into
//!    `sync_rejection` with the time kept: the local picture is then compared as any other.
//!    No answer, `429`, `503` and `401` stop the run ([`ApiError::classify`]); another failure
//!    (a `5xx`, a bad answer) waits with the row's backoff.
//! 2. **The comparison**: `GET /api/v1/me/pictures`, its `updated_at` (S) against
//!    `avatar_updated_at` (L).
//!    - S later than L, or L `NULL` and S not: **the server wins**. No current picture clears the
//!      local one; a current one is downloaded (`/512`, under the download rules) when
//!      `picture_id` differs or the local file is gone; L becomes S. A row that still waits lost
//!      by time and goes.
//!    - L later than S (or S `NULL`), and no row waits: **the desktop wins**. A local file is
//!      uploaded as `image/png` with no crop (it is square already); no file removes the server's
//!      picture when it has one. L becomes the answer's `updated_at`. A refusal goes into
//!      `sync_rejection` and the server wins at once.
//!    - Equal, or both `NULL`: nothing.
//!
//! [ADR 0090]: ../../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use protocol::ProfilePictures;

use super::{ApiError, RunContext, RunError};
use crate::cloud::accounts::{self, CloudAccount};
use crate::cloud::http::HttpError;
use crate::cloud::outbox::{self, OutboxEntry, OutboxKind};
use crate::cloud::pictures::{
    self, Apply, FileChange, LocalPicture, PictureAction, PictureFormat, server_time, store,
};
use crate::cloud::{Cloud, rejections};
use crate::db;
use crate::error::{CoreError, CoreResult};

/// What became of a waiting row.
enum RowResult {
    /// The server took it.
    Sent(ProfilePictures),
    /// The server refused it for good: the code.
    Refused(String),
    /// The row cannot be sent at all (no pending original, an action it cannot read): the code.
    Dropped(&'static str),
    /// It failed and waits with its backoff: the text.
    Failed(String),
}

/// A refusal for good: a `4xx` other than `401` and `429`.
fn refused(error: &ApiError) -> Option<String> {
    match error {
        ApiError::Http(HttpError::Status { status, code, .. })
            if (400..500).contains(status) && *status != 401 && *status != 429 =>
        {
            Some(code.clone().unwrap_or_else(|| format!("http.{status}")))
        }
        _ => None,
    }
}

impl Cloud {
    /// The picture step: see the module docs.
    pub(super) async fn picture_step(
        &self,
        account: &CloudAccount,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        // As stored now: `check_versions` of this run may have changed `pictures`.
        let (account, row) = {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            let Some(account) = accounts::get(&mut conn, account.id).await? else {
                return Ok(());
            };
            let row = pictures::row(&mut conn, account.id).await?;
            (account, row)
        };
        if !account.pictures {
            return Ok(());
        }
        let account = &account;
        let _change = self.pictures_shared().change().await;
        if let Some(row) = row.filter(|row| row.next_attempt_at <= db::now()) {
            self.send_row(account, &row, context).await?;
        }
        let server = match self.list_pictures().await {
            Ok(server) => server,
            Err(error) => {
                context.error = Some(error.classify()?);
                return Ok(());
            }
        };
        self.compare_pictures(account, &server, context).await
    }

    /// Step 1: sends a waiting row.
    async fn send_row(
        &self,
        account: &CloudAccount,
        row: &OutboxEntry,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        let result = match self.call_row(row).await {
            Ok(result) => result,
            Err(error) => match refused(&error) {
                Some(code) => RowResult::Refused(code),
                None => RowResult::Failed(error.classify()?),
            },
        };
        match result {
            RowResult::Sent(answer) => {
                tracing::info!("the waiting picture change was sent");
                self.apply_picture(
                    account.id,
                    Apply {
                        file: FileChange::Keep,
                        picture_id: Some(answer.current),
                        updated_at: server_time(&answer),
                        queue: None,
                        drop_row: true,
                    },
                )
                .await?;
            }
            RowResult::Refused(code) => {
                tracing::info!(code = %code, "the server refused the waiting picture change");
                self.reject_row(account, row, &code).await?;
                // The server's picture wins below.
                self.apply_picture(
                    account.id,
                    Apply {
                        file: FileChange::Keep,
                        picture_id: None,
                        updated_at: None,
                        queue: None,
                        drop_row: true,
                    },
                )
                .await?;
            }
            RowResult::Dropped(code) => {
                tracing::warn!(code, "a waiting picture change cannot be sent; dropped");
                self.reject_row(account, row, code).await?;
                let local = self.local_picture().await?;
                self.apply_picture(
                    account.id,
                    Apply {
                        file: FileChange::Keep,
                        picture_id: None,
                        updated_at: local.avatar_updated_at,
                        queue: None,
                        drop_row: true,
                    },
                )
                .await?;
            }
            RowResult::Failed(text) => {
                let now = db::now();
                crate::games::write_tx(self.pool(), async |conn| {
                    outbox::mark_attempt(conn, row.id, &text, now, self.jitter())
                        .await
                        .map(drop)
                })
                .await?;
                context.error = Some(text);
            }
        }
        Ok(())
    }

    /// The call of a waiting row.
    async fn call_row(&self, row: &OutboxEntry) -> Result<RowResult, ApiError> {
        let action = row
            .payload
            .as_deref()
            .and_then(|payload| serde_json::from_str::<PictureAction>(payload).ok());
        let answer = match action {
            None => return Ok(RowResult::Dropped("pictures.invalid_row")),
            Some(PictureAction::Upload { content_type, crop }) => {
                let Some(format) = PictureFormat::from_content_type(&content_type) else {
                    return Ok(RowResult::Dropped("pictures.invalid_row"));
                };
                let data = self.data_folder().to_path_buf();
                let original = tokio::task::spawn_blocking(move || store::read_pending(&data))
                    .await
                    .map_err(|e| {
                        ApiError::Core(CoreError::Internal {
                            detail: format!("the pending picture task failed: {e}"),
                        })
                    })?
                    .map_err(|e| ApiError::Core(e.into()))?;
                let Some(original) = original else {
                    return Ok(RowResult::Dropped("pictures.pending_missing"));
                };
                if PictureFormat::sniff(&original) != Some(format) {
                    return Ok(RowResult::Dropped("pictures.pending_missing"));
                }
                self.upload_picture(format, &original, Some(crop)).await?
            }
            Some(PictureAction::Pick { picture_id }) => self.pick_picture(picture_id).await?,
            Some(PictureAction::Remove) => self.remove_picture().await?,
        };
        Ok(RowResult::Sent(answer))
    }

    /// Drops a row into `sync_rejection`.
    async fn reject_row(
        &self,
        account: &CloudAccount,
        row: &OutboxEntry,
        code: &str,
    ) -> CoreResult<()> {
        let now = db::now();
        crate::games::write_tx(self.pool(), async |conn| {
            rejections::insert(
                conn,
                account.id,
                OutboxKind::ProfileUpdate,
                row.entity_id,
                code,
                None,
                now,
            )
            .await
        })
        .await
    }

    /// Step 2: the comparison.
    async fn compare_pictures(
        &self,
        account: &CloudAccount,
        server: &ProfilePictures,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        let local = self.local_picture().await?;
        let s = server_time(server);
        match (s, local.avatar_updated_at) {
            (Some(s), l) if l.is_none_or(|l| s > l) => {
                self.server_wins(account, server, s, &local, context).await
            }
            (s, Some(l)) if s.is_none_or(|s| l > s) => {
                let waits = {
                    let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
                    pictures::row(&mut conn, account.id).await?.is_some()
                };
                if waits {
                    return Ok(());
                }
                self.desktop_wins(account, server, &local, context).await
            }
            _ => Ok(()),
        }
    }

    /// The server's picture becomes the local one.
    async fn server_wins(
        &self,
        account: &CloudAccount,
        server: &ProfilePictures,
        s: i64,
        local: &LocalPicture,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        let file = match server.current {
            None => FileChange::Clear,
            Some(current) => {
                // The account as stored now: a change of this run may have set `picture_id`.
                let stored = {
                    let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
                    accounts::get(&mut conn, account.id).await?
                };
                let same = stored.is_some_and(|a| a.picture_id == Some(current))
                    && self.local_picture_file(local).await.is_some();
                if same {
                    FileChange::Keep
                } else {
                    match self.download_picture(current).await {
                        Ok(image) => {
                            let png = tokio::task::spawn_blocking(move || {
                                crate::assets::decode::encode_png(&image)
                            })
                            .await
                            .map_err(|e| CoreError::Internal {
                                detail: format!("the picture task failed: {e}"),
                            })??;
                            FileChange::Set(png)
                        }
                        Err(error) => {
                            context.error = Some(error.classify()?);
                            return Ok(());
                        }
                    }
                }
            }
        };
        tracing::info!("the server's picture is newer; it replaces the local one");
        self.apply_picture(
            account.id,
            Apply {
                file,
                picture_id: Some(server.current),
                updated_at: Some(s),
                queue: None,
                drop_row: true,
            },
        )
        .await?;
        Ok(())
    }

    /// The local picture goes to the server.
    async fn desktop_wins(
        &self,
        account: &CloudAccount,
        server: &ProfilePictures,
        local: &LocalPicture,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        let result = match self.local_picture_file(local).await {
            Some(path) => {
                let png = tokio::task::spawn_blocking(move || store::read(&path))
                    .await
                    .map_err(|e| CoreError::Internal {
                        detail: format!("the picture task failed: {e}"),
                    })?
                    .map_err(CoreError::from)?;
                tracing::info!("the local picture is newer; uploading it");
                self.upload_picture(PictureFormat::Png, &png, None).await
            }
            None if server.current.is_some() => {
                tracing::info!("the local picture was removed later; removing the server's");
                self.remove_picture().await
            }
            None => {
                // Nothing on either side: take the server's time.
                self.apply_picture(
                    account.id,
                    Apply {
                        file: FileChange::Keep,
                        picture_id: Some(None),
                        updated_at: server_time(server),
                        queue: None,
                        drop_row: false,
                    },
                )
                .await?;
                return Ok(());
            }
        };
        match result {
            Ok(answer) => {
                self.apply_picture(
                    account.id,
                    Apply {
                        file: FileChange::Keep,
                        picture_id: Some(answer.current),
                        updated_at: server_time(&answer),
                        queue: None,
                        drop_row: false,
                    },
                )
                .await?;
                Ok(())
            }
            Err(error) => match refused(&error) {
                Some(code) => {
                    tracing::info!(code = %code, "the server refused the local picture");
                    let now = db::now();
                    let entity = self.local_user().as_uuid();
                    crate::games::write_tx(self.pool(), async |conn| {
                        rejections::insert(
                            conn,
                            account.id,
                            OutboxKind::ProfileUpdate,
                            entity,
                            &code,
                            None,
                            now,
                        )
                        .await
                    })
                    .await?;
                    match server_time(server) {
                        Some(s) => {
                            let local = LocalPicture {
                                avatar_updated_at: None,
                                ..local.clone()
                            };
                            self.server_wins(account, server, s, &local, context).await
                        }
                        None => {
                            // The server never had a picture: the local one stays, unsynced.
                            self.apply_picture(
                                account.id,
                                Apply {
                                    file: FileChange::Keep,
                                    picture_id: None,
                                    updated_at: None,
                                    queue: None,
                                    drop_row: false,
                                },
                            )
                            .await?;
                            Ok(())
                        }
                    }
                }
                None => {
                    context.error = Some(error.classify()?);
                    Ok(())
                }
            },
        }
    }
}
