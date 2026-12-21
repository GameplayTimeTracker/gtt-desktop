//! The privacy state, the private session toggle and the privacy step of a sync run ([ADR 0089]
//! § 3, [ADR 0090] § Privacy and the session's visibility).
//!
//! **The state** is what the account stores: the last settings that the desktop read or wrote
//! (`privacy_*` columns, [`accounts::store_privacy`]). A session that starts at `t` is private by
//! [`accounts::is_private_at`]: the settings at `t` (a timed private session counts until its end
//! plus [`accounts::PRIVATE_UNTIL_MARGIN_MS`]), or `t` at or before `privacy_private_until`, the
//! moment the desktop learned that it is public again. Without an account, without `social`, or
//! before the first read it is public. [`Cloud::privacy`] gives it to the tray and the UI as a
//! [`PrivacyState`].
//!
//! **The toggle** ([`Cloud::set_private_session`]) sends `PATCH /api/v1/me/privacy` with
//! `{ "private_session": { "mode": "on" } }` or `{ "mode": "off" }` at once and stores the answer.
//! When the server cannot be reached (no answer, `429`, `503` or another `5xx`), the desktop stores
//! the requested state locally at once and writes a `privacy.update` row whose payload a newer
//! toggle replaces ([`outbox::enqueue_replacing`]). The payload ([`PrivacyRow`]) holds the
//! `PrivacyUpdate` to send and its **base**: the server's private session mode that the desktop
//! last read before the first offline toggle (a newer offline toggle keeps the base).
//!
//! **The step of a run** (only with `social`). A due `privacy.update` row is a compare-and-set: the
//! step reads `GET /api/v1/me/privacy` first. When the server's private session mode is not the
//! row's base (the web UI changed it meanwhile, or the desktop never read it), a row that turns
//! the private session off is dropped (logged; no rejection) and the server's state is stored. A
//! row that turns it on is always sent: it can only make the user more private. Otherwise the step sends the `PATCH`,
//! stores its answer, and the row goes. A `PATCH` refused with a `4xx` other than `401` and `429`
//! drops the row into `sync_rejection`, and the server's state from the `GET` is stored. Other
//! failures follow [`ApiError::classify`]: no answer, `401` after a refresh, `429` and `503` stop
//! the run; any other answer to the `PATCH` fails the row with backoff (a failed `GET` leaves the
//! row as it is). While a row waits in its backoff, the step never reads: the row is newer than
//! any read. Without a row it reads `GET /api/v1/me/privacy` and stores the answer.
//!
//! **Presence** reads the settings before the first `PUT` of a run
//! ([`Cloud::read_privacy_for_presence`]): under the same lock, a `GET` (or the stored state while a
//! row waits), stored as a run's read is.
//!
//! The toggle, the step and the presence read hold one lock for their exchange, so that an older
//! change never reaches the server after a newer one, and a read never overwrites a change made
//! meanwhile.
//!
//! **`privacy-changed`** is emitted with the new [`PrivacyState`] when the toggle, a run or the
//! presence read changed it (also when only `available` or `pending` changed), while the lock is
//! still held, so that two quick toggles deliver their events in order.
//!
//! [ADR 0089]: ../../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
//! [ADR 0090]: ../../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use protocol::{PrivacySettings, PrivacyUpdate, PrivateSession, PrivateSessionRequest};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{ApiError, RunContext, RunError, fail_rows};
use crate::cloud::accounts::{self, AccountStatus, CloudAccount, PrivateSessionMode};
use crate::cloud::http::{HttpError, Request};
use crate::cloud::outbox::{self, OutboxKind};
use crate::cloud::{Cloud, rejections};
use crate::db;
use crate::error::{CloudFailure, CoreError, CoreResult};
use crate::ids::CloudAccountId;
use crate::model::{Timestamp, Visibility};

/// The privacy route.
const PRIVACY_PATH: &str = "/api/v1/me/privacy";

/// The body cap of a privacy answer: a few fields.
const PRIVACY_MAX_ANSWER: usize = 16 * 1024;

/// The code of a rejection for a `privacy.update` row whose payload cannot be read.
const INVALID_PAYLOAD: &str = "outbox.invalid_payload";

/// The payload of a `privacy.update` row: the change to send and the base of its
/// compare-and-set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PrivacyRow {
    /// The `PATCH /api/v1/me/privacy` body.
    pub(crate) update: PrivacyUpdate,
    /// The server's private session mode that the desktop last read before the first offline
    /// toggle; `None` when it had never read it. The row is sent only while the server still has
    /// this mode.
    pub(crate) base: Option<PrivateSessionMode>,
}

/// The mode of a private session from the server.
const fn mode_of(session: PrivateSession) -> PrivateSessionMode {
    match session {
        PrivateSession::Off => PrivateSessionMode::Off,
        PrivateSession::On => PrivateSessionMode::On,
        PrivateSession::Until { .. } => PrivateSessionMode::Until,
    }
}

/// The payload of the account's `privacy.update` row, due or not; `None` without a row, or with
/// a payload that cannot be read.
async fn row_payload(
    conn: &mut SqliteConnection,
    account: CloudAccountId,
) -> CoreResult<Option<PrivacyRow>> {
    let payload: Option<Option<String>> = sqlx::query_scalar(
        "SELECT payload FROM sync_outbox WHERE cloud_account_id = ?1 AND kind = ?2 LIMIT 1",
    )
    .bind(account)
    .bind(OutboxKind::PrivacyUpdate)
    .fetch_optional(conn)
    .await?;
    Ok(payload
        .flatten()
        .and_then(|payload| serde_json::from_str(&payload).ok()))
}

/// Whether presence may send for `account` at `now` by the stored settings: they were read at
/// least once, and they do not make the desktop private now.
fn presence_public(account: &CloudAccount, now: Timestamp) -> bool {
    account.privacy_read_at.is_some() && !accounts::settings_private_at(account, now)
}

/// The privacy state for the tray and the UI (`cloud_privacy`, `privacy-changed`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PrivacyState {
    /// The account is `active` and its server has the social core (`server-info.social`): the
    /// tray shows **Private session**, and the toggle works.
    pub available: bool,
    /// The desktop is private now ([`accounts::settings_private_at`] with the wall clock): a
    /// session that starts now is `private`.
    pub private_now: bool,
    /// A private session is on: `on`, or `until` an end in the future. The tray's check mark.
    pub private_session_on: bool,
    /// The stored default visibility; `None` before the first read (or without an account).
    pub default_visibility: Option<Visibility>,
    /// The end of a timed private session (from the web UI); `None` otherwise.
    pub until: Option<Timestamp>,
    /// A `privacy.update` row waits for the server.
    pub pending: bool,
}

impl PrivacyState {
    /// The state of `account` at `now`.
    pub(crate) fn of(account: Option<&CloudAccount>, pending: bool, now: Timestamp) -> Self {
        let Some(account) = account else {
            return Self::default();
        };
        let session_on = account.social
            && account.privacy_default.is_some()
            && match account.privacy_session {
                Some(PrivateSessionMode::On) => true,
                Some(PrivateSessionMode::Until) => account
                    .privacy_session_until
                    .is_some_and(|until| until > now),
                Some(PrivateSessionMode::Off) | None => false,
            };
        Self {
            available: account.status == AccountStatus::Active && account.social,
            private_now: accounts::settings_private_at(account, now),
            private_session_on: session_on,
            default_visibility: account.privacy_default,
            until: account.privacy_session_until,
            pending,
        }
    }
}

/// Whether a `privacy.update` row of the account exists, due or not.
async fn has_row(conn: &mut SqliteConnection, account: CloudAccountId) -> CoreResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sync_outbox WHERE cloud_account_id = ?1 AND kind = ?2)",
    )
    .bind(account)
    .bind(OutboxKind::PrivacyUpdate)
    .fetch_one(conn)
    .await?)
}

/// Deletes the account's `privacy.update` rows. Returns whether there was one.
async fn delete_rows(conn: &mut SqliteConnection, account: CloudAccountId) -> CoreResult<bool> {
    let deleted = sqlx::query("DELETE FROM sync_outbox WHERE cloud_account_id = ?1 AND kind = ?2")
        .bind(account)
        .bind(OutboxKind::PrivacyUpdate)
        .execute(conn)
        .await?
        .rows_affected();
    Ok(deleted > 0)
}

/// The state of the current account at `now`.
async fn read_state(conn: &mut SqliteConnection, now: Timestamp) -> CoreResult<PrivacyState> {
    let account = accounts::current(&mut *conn).await?;
    let pending = match &account {
        Some(account) => has_row(conn, account.id).await?,
        None => false,
    };
    Ok(PrivacyState::of(account.as_ref(), pending, now))
}

/// The settings that the toggle applies locally while the server cannot be reached: the stored
/// default visibility (`public` before the first read), and the private session on or off.
fn local_settings(account: &CloudAccount, on: bool) -> PrivacySettings {
    let default_visibility = match account.privacy_default {
        Some(Visibility::Private) => protocol::Visibility::Private,
        Some(Visibility::Public) | None => protocol::Visibility::Public,
    };
    let private = on || default_visibility == protocol::Visibility::Private;
    PrivacySettings {
        default_visibility,
        private_session: if on {
            PrivateSession::On
        } else {
            PrivateSession::Off
        },
        effective_visibility: if private {
            protocol::Visibility::Private
        } else {
            protocol::Visibility::Public
        },
    }
}

/// Whether the toggle counts the failure as "the server cannot be reached": no answer, `429`, or
/// a `5xx`; also a refresh that got no answer.
fn unreachable(error: &ApiError) -> bool {
    match error {
        ApiError::Http(HttpError::Network) => true,
        ApiError::Http(HttpError::Status { status, .. }) => {
            *status == 429 || (500..600).contains(status)
        }
        ApiError::Http(HttpError::BadResponse) => false,
        ApiError::Core(CoreError::Cloud { failure, .. }) => {
            matches!(
                failure,
                CloudFailure::Unreachable | CloudFailure::RateLimited
            )
        }
        ApiError::Core(_) => false,
    }
}

fn patch_request() -> Request<'static> {
    Request {
        method: Method::PATCH,
        path: PRIVACY_PATH,
        query: &[],
        max_body: Some(PRIVACY_MAX_ANSWER),
    }
}

impl Cloud {
    /// The privacy state now, for the tray and Settings → Cloud. Without an account it is the
    /// default: not available, public, nothing pending.
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub async fn privacy(&self) -> CoreResult<PrivacyState> {
        let mut conn = self.pool().acquire().await?;
        read_state(&mut conn, db::now()).await
    }

    /// The visibility of a session that starts (or, for a manual session, is added) at `t`:
    /// `private` when the stored settings make the desktop private at `t`, or `t` is at or before
    /// the moment the desktop learned that it is public again ([`accounts::is_private_at`]), else
    /// `public`. Public without an account, without `social`, or before the first read ([ADR 0090]
    /// § Privacy and the session's visibility).
    ///
    /// # Errors
    ///
    /// `internal.database`.
    ///
    /// [ADR 0090]: ../../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
    pub async fn visibility_at(&self, t: Timestamp) -> CoreResult<Visibility> {
        let account = self.current_account().await?;
        Ok(
            if account
                .as_ref()
                .is_some_and(|account| accounts::is_private_at(account, t))
            {
                Visibility::Private
            } else {
                Visibility::Public
            },
        )
    }

    /// Whether the stored settings make the desktop private now
    /// ([`accounts::settings_private_at`]): presence's local check before each `PUT`. `false`
    /// without an account.
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub(crate) async fn private_now(&self) -> CoreResult<bool> {
        Ok(self
            .current_account()
            .await?
            .is_some_and(|account| accounts::settings_private_at(&account, db::now())))
    }

    /// Presence's read before the first `PUT` of a run ([ADR 0089] § 4): under the privacy lock,
    /// `GET /api/v1/me/privacy`, stored (with `privacy-changed` when the state changed). While a
    /// `privacy.update` row waits, the stored state is the newest, and nothing is read. Returns
    /// whether presence may send: the settings were read at least once and do not make the
    /// desktop private now. `None` when it cannot decide: no `active` account with `social`, or
    /// the read failed (no answer, an error answer): then no `PUT` goes, and the next heartbeat
    /// asks again.
    ///
    /// [ADR 0089]: ../../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
    pub(crate) async fn read_privacy_for_presence(&self) -> Option<bool> {
        let _lock = self.sync_shared().privacy_lock.lock().await;
        let result = async {
            let Some(account) = self.current_account().await? else {
                return Ok(None);
            };
            if account.status != AccountStatus::Active || !account.social {
                return Ok(None);
            }
            let before = {
                let mut conn = self.pool().acquire().await?;
                if has_row(&mut conn, account.id).await? {
                    // The waiting change is newer than any read.
                    return Ok(Some(presence_public(&account, db::now())));
                }
                read_state(&mut conn, db::now()).await?
            };
            let settings = match self.read_privacy().await {
                Ok(settings) => settings,
                Err(error) => {
                    tracing::debug!(?error, "presence cannot read the privacy settings");
                    return Ok(None);
                }
            };
            let now = db::now();
            crate::games::write_tx(self.pool(), async |conn| {
                accounts::store_privacy(conn, account.id, &settings, now).await
            })
            .await?;
            let mut conn = self.pool().acquire().await?;
            let after = read_state(&mut conn, now).await?;
            if after != before {
                self.events().emit(after);
            }
            let Some(account) = accounts::get(&mut conn, account.id).await? else {
                return Ok(None);
            };
            Ok::<_, CoreError>(Some(presence_public(&account, db::now())))
        };
        match result.await {
            Ok(decision) => decision,
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the privacy state for presence");
                None
            }
        }
    }

    /// The **Private session** toggle ([ADR 0089] § 3): `PATCH /api/v1/me/privacy` with the
    /// private session `on` or `off`, at once. The answer is stored, and a waiting
    /// `privacy.update` row goes (this change is newer). When the server cannot be reached (no
    /// answer, `429`, `503` or another `5xx`), the requested state is stored locally at once (the
    /// stored default visibility stays, `public` before the first read; no end time;
    /// `privacy_read_at` is now, the time the desktop last stored the settings), a
    /// `privacy.update` row with this change replaces any waiting one (it keeps the waiting row's
    /// base, else the stored mode is the base: [`PrivacyRow`]), the worker is woken, and the result
    /// has `pending: true`. Emits `privacy-changed` when the state changed, before the lock goes.
    ///
    /// # Errors
    ///
    /// - `cloud.no_account`; `cloud.needs_reauth` or `cloud.not_connected` when the account is
    ///   not `active`; `cloud.not_connected` too when its server has no social core
    ///   (`server-info.social` is `false`): the toggle is not available then.
    /// - Any other error answer: `cloud.server_error` (with `status` and `code`),
    ///   `cloud.bad_response`, `cloud.needs_reauth` after a refused refresh. Nothing is stored.
    ///
    /// [ADR 0089]: ../../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
    pub async fn set_private_session(&self, on: bool) -> CoreResult<PrivacyState> {
        // Before the account is read: its stored default is what an offline change keeps.
        let lock = self.sync_shared().privacy_lock.lock().await;
        let account = self
            .current_account()
            .await?
            .ok_or_else(|| CoreError::from(CloudFailure::NoAccount))?;
        match account.status {
            AccountStatus::Active => {}
            AccountStatus::NeedsReauth => return Err(CloudFailure::NeedsReauth.into()),
            AccountStatus::Disconnected => return Err(CloudFailure::NotConnected.into()),
        }
        if !account.social {
            return Err(CloudFailure::NotConnected.into());
        }
        let update = PrivacyUpdate {
            default_visibility: None,
            private_session: Some(if on {
                PrivateSessionRequest::On {}
            } else {
                PrivateSessionRequest::Off {}
            }),
        };
        let now = db::now();
        let before = {
            let mut conn = self.pool().acquire().await?;
            read_state(&mut conn, now).await?
        };
        match self
            .api::<PrivacySettings, _>(&patch_request(), Some(&update))
            .await
        {
            Ok(settings) => {
                let dropped = crate::games::write_tx(self.pool(), async |conn| {
                    accounts::store_privacy(conn, account.id, &settings, db::now()).await?;
                    delete_rows(conn, account.id).await
                })
                .await?;
                tracing::info!(on, "the private session changed on the server");
                if dropped {
                    self.emit_changed().await;
                }
            }
            Err(error) if unreachable(&error) => {
                let settings = local_settings(&account, on);
                crate::games::write_tx(self.pool(), async |conn| {
                    // A waiting row's base stays: the stored state is the local one since then.
                    let base = match row_payload(conn, account.id).await? {
                        Some(row) => row.base,
                        None if has_row(conn, account.id).await? => None,
                        None => account.privacy_session,
                    };
                    let payload =
                        serde_json::to_string(&PrivacyRow { update, base }).map_err(|error| {
                            CoreError::Internal {
                                detail: format!("cannot write the privacy change: {error}"),
                            }
                        })?;
                    accounts::store_privacy(conn, account.id, &settings, now).await?;
                    outbox::enqueue_replacing(
                        conn,
                        account.id,
                        OutboxKind::PrivacyUpdate,
                        account.id.as_uuid(),
                        &payload,
                        now,
                    )
                    .await
                })
                .await?;
                tracing::info!(
                    on,
                    "the server cannot be reached; the private session changed locally and waits"
                );
                self.events().outbox_written();
            }
            Err(ApiError::Http(error)) => return Err(error.into()),
            Err(ApiError::Core(error)) => return Err(error),
        }
        let after = {
            let mut conn = self.pool().acquire().await?;
            read_state(&mut conn, now).await?
        };
        if after != before {
            self.events().emit(after);
        }
        drop(lock);
        Ok(after)
    }

    /// The privacy step of a run (see the module documentation). `account` is the account as the
    /// run read it before `server-info`: a change of `social` there changes the state too.
    pub(super) async fn privacy_step(
        &self,
        account: &CloudAccount,
        context: &mut RunContext,
    ) -> Result<(), RunError> {
        let now = db::now();
        let before = {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            PrivacyState::of(Some(account), has_row(&mut conn, account.id).await?, now)
        };
        let one_at_a_time = self.sync_shared().privacy_lock.lock().await;
        let result = self.privacy_exchange(context).await;
        let after = async {
            let mut conn = self.pool().acquire().await?;
            read_state(&mut conn, now).await
        };
        match after.await {
            Ok(after) if after != before => self.events().emit(after),
            Ok(_) => {}
            Err(error) => tracing::warn!(code = %error.code(), "cannot read the privacy state"),
        }
        drop(one_at_a_time);
        result
    }

    /// `GET /api/v1/me/privacy`.
    async fn read_privacy(&self) -> Result<PrivacySettings, ApiError> {
        let request = Request {
            method: Method::GET,
            path: PRIVACY_PATH,
            query: &[],
            max_body: Some(PRIVACY_MAX_ANSWER),
        };
        self.api::<PrivacySettings, _>(&request, None::<&()>).await
    }

    /// Stores the settings that the server answered.
    async fn store_answer(
        &self,
        account: CloudAccountId,
        settings: &PrivacySettings,
    ) -> CoreResult<()> {
        let now = db::now();
        crate::games::write_tx(self.pool(), async |conn| {
            accounts::store_privacy(conn, account, settings, now).await
        })
        .await?;
        Ok(())
    }

    /// The exchange of the step; the caller holds the privacy lock.
    async fn privacy_exchange(&self, context: &mut RunContext) -> Result<(), RunError> {
        // Read again: `server-info` may have changed `social`, and the toggle may have run.
        let Some(account) = self.current_account().await? else {
            return Ok(());
        };
        if account.status != AccountStatus::Active || !account.social {
            return Ok(());
        }
        let row = {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            outbox::due(
                &mut conn,
                account.id,
                OutboxKind::PrivacyUpdate,
                db::now(),
                1,
            )
            .await?
            .into_iter()
            .next()
        };
        if let Some(row) = row {
            // The compare-and-set: the server's state first.
            let server = match self.read_privacy().await {
                Ok(settings) => settings,
                Err(error) => {
                    let text = error.classify()?;
                    tracing::warn!(error = %text, "cannot read the privacy settings before the waiting change");
                    context.error = Some(text);
                    return Ok(());
                }
            };
            let payload = row
                .payload
                .as_deref()
                .and_then(|payload| serde_json::from_str::<PrivacyRow>(payload).ok());
            let rejected = match payload {
                None => Some(INVALID_PAYLOAD.to_owned()),
                Some(payload)
                    if !turns_on(&payload.update)
                        && payload.base != Some(mode_of(server.private_session)) =>
                {
                    // The server's mode changed since the desktop last read it (the web UI), or
                    // the desktop never read it: the change is older than the server's state. Only
                    // a change that makes the user less private is dropped; a waiting `on` is
                    // always sent, because it can only hide more.
                    tracing::info!(
                        base = ?payload.base,
                        server = ?mode_of(server.private_session),
                        "the server's private session changed meanwhile; the waiting change is dropped"
                    );
                    let now = db::now();
                    crate::games::write_tx(self.pool(), async |conn| {
                        accounts::store_privacy(conn, account.id, &server, now).await?;
                        outbox::delete(conn, &[row.id]).await
                    })
                    .await?;
                    return Ok(());
                }
                Some(payload) => match self
                    .api::<PrivacySettings, _>(&patch_request(), Some(&payload.update))
                    .await
                {
                    Ok(settings) => {
                        let now = db::now();
                        crate::games::write_tx(self.pool(), async |conn| {
                            accounts::store_privacy(conn, account.id, &settings, now).await?;
                            outbox::delete(conn, &[row.id]).await
                        })
                        .await?;
                        tracing::info!("the waiting privacy change reached the server");
                        return Ok(());
                    }
                    Err(ApiError::Http(HttpError::Status { status, code, .. }))
                        if (400..500).contains(&status) && status != 401 && status != 429 =>
                    {
                        Some(code.unwrap_or_else(|| format!("http.{status}")))
                    }
                    Err(error) => {
                        let text = error.classify()?;
                        tracing::warn!(error = %text, "the privacy change failed");
                        fail_rows(self, &[row.id], &text).await?;
                        context.error = Some(text);
                        return Ok(());
                    }
                },
            };
            if let Some(code) = rejected {
                tracing::warn!(code = %code, "the server refused the privacy change");
                let now = db::now();
                crate::games::write_tx(self.pool(), async |conn| {
                    rejections::insert(
                        conn,
                        account.id,
                        OutboxKind::PrivacyUpdate,
                        row.entity_id,
                        &code,
                        None,
                        now,
                    )
                    .await?;
                    outbox::delete(conn, &[row.id]).await?;
                    // The server's state, read before the PATCH, which changed nothing.
                    accounts::store_privacy(conn, account.id, &server, now).await
                })
                .await?;
            }
            return Ok(());
        }
        {
            let mut conn = self.pool().acquire().await.map_err(CoreError::from)?;
            if has_row(&mut conn, account.id).await? {
                // A row in its backoff is newer than any read.
                return Ok(());
            }
        }
        match self.read_privacy().await {
            Ok(settings) => self.store_answer(account.id, &settings).await?,
            Err(error) => {
                let text = error.classify()?;
                tracing::warn!(error = %text, "cannot read the privacy settings");
                context.error = Some(text);
            }
        }
        Ok(())
    }
}

/// Whether the change turns the private session on: such a waiting change is sent whatever the
/// server's state, because it can only make the user more private.
fn turns_on(update: &PrivacyUpdate) -> bool {
    matches!(update.private_session, Some(PrivateSessionRequest::On {}))
}
