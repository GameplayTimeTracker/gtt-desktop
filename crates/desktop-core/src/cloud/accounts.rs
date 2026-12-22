//! The `cloud_accounts` rows ([ADR 0044]). No network, no secrets: the refresh token is the secret
//! `cloud_refresh.<cloud_account_id>`, never a column.
//!
//! In M6 at most one row exists: [`insert`] refuses a second one with `cloud.account_exists`.
//!
//! [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md

use protocol::{PrivacySettings, PrivateSession};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::RemoteId;
use crate::error::{CoreError, CoreResult};
use crate::ids::{CloudAccountId, LocalUserId};
use crate::model::{Timestamp, Visibility};

/// The state of an account ([ADR 0044]).
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum AccountStatus {
    /// Paired, with a stored refresh token.
    Active,
    /// The refresh token was refused: the user must pair again. The outbox keeps filling.
    NeedsReauth,
    /// The user disconnected. Only tombstones go into the outbox.
    Disconnected,
}

impl AccountStatus {
    /// Whether changes go into the outbox for this account ([ADR 0047]). Tombstones go in for
    /// every status.
    ///
    /// [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
    #[must_use]
    pub const fn queues_changes(self) -> bool {
        matches!(self, Self::Active | Self::NeedsReauth)
    }
}

/// Whether sessions go into the outbox ([ADR 0047]): the backfill choice **None** and the toggle
/// in Settings → Cloud.
///
/// [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum SessionSync {
    On,
    Off,
}

/// The answer to the backfill question of the first connect ([ADR 0047] § The backfill).
///
/// [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum BackfillChoice {
    /// Every ended session of the games that are not deleted goes into the outbox.
    All,
    /// Nothing now; sessions that end from now on sync.
    FromNow,
    /// Session sync off.
    None,
}

/// The global **Cloud backups** switch ([ADR 0067]).
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum CloudBackups {
    On,
    Off,
}

impl CloudBackups {
    #[must_use]
    pub const fn from_bool(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

/// The answer of the cloud backups modal about the snapshots that existed when the switch first
/// turned on ([ADR 0067] § Existing snapshots).
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum ExistingSnapshotsChoice {
    /// The newest existing snapshot of each game goes into the outbox.
    Upload,
    /// Nothing old uploads; only new snapshots do.
    Skip,
}

/// Why snapshot uploads wait ([ADR 0068] § The failure matrix): the server answered `403` with
/// this code. The other sync steps go on.
///
/// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum UploadsPaused {
    /// `devices.upload_not_allowed`: the device lost `can_upload`.
    UploadNotAllowed,
    /// `storage.quota_exceeded`.
    QuotaExceeded,
}

/// The private session as the account stores it (migration 0011, [ADR 0090]). `Until` keeps its
/// end in `privacy_session_until`.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum PrivateSessionMode {
    Off,
    On,
    Until,
}

/// The columns of [`CloudAccount`], in its field order.
macro_rules! account_columns {
    () => {
        "id, local_user_id, server_url, remote_user_id, remote_device_id, display_name, status,
         plain_http_acknowledged, session_sync, backfill_choice, save_storage, cloud_backups,
         cloud_backups_since, existing_snapshots_choice, uploads_paused, uploads_paused_at,
         last_connected_at, last_synced_at, created_at, updated_at, social, pictures,
         privacy_default, privacy_session, privacy_session_until, privacy_read_at, picture_id,
         privacy_private_until, last_answer_at"
    };
}

/// A row of `cloud_accounts`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct CloudAccount {
    pub id: CloudAccountId,
    pub local_user_id: LocalUserId,
    /// Normalized: scheme, host and port, no path, no trailing slash ([ADR 0044]).
    ///
    /// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
    pub server_url: String,
    pub remote_user_id: RemoteId,
    pub remote_device_id: RemoteId,
    pub display_name: String,
    pub status: AccountStatus,
    pub plain_http_acknowledged: bool,
    pub session_sync: SessionSync,
    /// `None` until the user answers the backfill question (migration 0009).
    pub backfill_choice: Option<BackfillChoice>,
    /// The last `ServerInfo.save_storage` that the desktop read; `false` until then (migration
    /// 0010).
    pub save_storage: bool,
    /// The global Cloud backups switch.
    pub cloud_backups: CloudBackups,
    /// When the switch first turned on; `None` = never. Snapshots made before it are "existing".
    pub cloud_backups_since: Option<Timestamp>,
    /// The answer of the cloud backups modal; `None` = not answered.
    pub existing_snapshots_choice: Option<ExistingSnapshotsChoice>,
    /// Why snapshot uploads wait; `None` = not paused.
    pub uploads_paused: Option<UploadsPaused>,
    pub uploads_paused_at: Option<Timestamp>,
    pub last_connected_at: Option<Timestamp>,
    pub last_synced_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Option<Timestamp>,
    /// The last `ServerInfo.social` that the desktop read; `false` until then (migration 0011,
    /// [ADR 0090]).
    ///
    /// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
    pub social: bool,
    /// The last `ServerInfo.pictures` that the desktop read; `false` until then.
    pub pictures: bool,
    /// The default visibility of the last privacy settings that the desktop read or wrote; `None`
    /// until the first read.
    pub privacy_default: Option<Visibility>,
    /// The private session of those settings; `None` until the first read.
    pub privacy_session: Option<PrivateSessionMode>,
    /// The end of a timed private session; `Some` exactly when `privacy_session` is `until`.
    pub privacy_session_until: Option<Timestamp>,
    /// When the desktop last stored the settings.
    pub privacy_read_at: Option<Timestamp>,
    /// The server's picture that the local file shows; `None` = none, or not known.
    pub picture_id: Option<RemoteId>,
    /// The last time the stored settings went from private to public: the moment the desktop
    /// learned that it is public. A session that started at or before it is private
    /// ([`is_private_at`]). `None` = never.
    pub privacy_private_until: Option<Timestamp>,
    /// When the server last answered in the API's form, at most a minute old while the desktop
    /// talks to it (migration 0012, [ADR 0097] § 3); `None` = never.
    ///
    /// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
    pub last_answer_at: Option<Timestamp>,
}

impl CloudAccount {
    /// Whether the cloud backups modal waits ([ADR 0067]): the server has save storage, the
    /// switch turned on once, the modal is not answered, and the backfill question is (it comes
    /// first). Only for an account that takes changes: a disconnected account asks nothing.
    ///
    /// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
    #[must_use]
    pub fn cloud_backups_prompt(&self) -> bool {
        self.status.queues_changes()
            && self.save_storage
            && self.cloud_backups_since.is_some()
            && self.existing_snapshots_choice.is_none()
            && self.backfill_choice.is_some()
    }
}

/// The margin after the end of a timed private session (`until`, from the server's clock) in
/// which the desktop still counts as private: 5 minutes. The server and the desktop clocks can
/// differ; a session that starts just after the end by the desktop's clock may still fall in the
/// private session by the server's. Private for a little longer is the safe side.
pub const PRIVATE_UNTIL_MARGIN_MS: Timestamp = 5 * 60 * 1000;

/// Whether the stored settings make the desktop private at `t`: the stored default is
/// `private`, or the private session is `on`, or it is `until` an end after `t` minus
/// [`PRIVATE_UNTIL_MARGIN_MS`]. Without `social`, or before the first read of the settings, it is
/// public. This is the server's rule ([ADR 0073]) over the last known settings, without the local
/// boundary of [`is_private_at`].
///
/// [ADR 0073]: ../../../../docs/decisions/0073-effective-visibility-the-private-session-and-private-mode-periods.md
#[must_use]
pub fn settings_private_at(account: &CloudAccount, t: Timestamp) -> bool {
    if !account.social {
        return false;
    }
    let Some(default) = account.privacy_default else {
        return false;
    };
    default == Visibility::Private
        || match account.privacy_session {
            Some(PrivateSessionMode::On) => true,
            Some(PrivateSessionMode::Until) => account
                .privacy_session_until
                .is_some_and(|until| until.saturating_add(PRIVATE_UNTIL_MARGIN_MS) > t),
            Some(PrivateSessionMode::Off) | None => false,
        }
}

/// Whether a session that started at `t` is private ([ADR 0090] § Privacy): the stored settings
/// make the desktop private at `t` ([`settings_private_at`]), or `t` is at or before
/// `privacy_private_until`, the moment the desktop learned that it is public again. The second
/// rule keeps a session private when the private state ended between its start and the time it
/// is written (at `started_at + tracking.min_session_s`). Without `social` it is public.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
#[must_use]
pub fn is_private_at(account: &CloudAccount, t: Timestamp) -> bool {
    if !account.social {
        return false;
    }
    settings_private_at(account, t)
        || account
            .privacy_private_until
            .is_some_and(|boundary| t <= boundary)
}

/// What a pairing tells the desktop about its account ([ADR 0044] § After the callback).
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCloudAccount {
    pub server_url: String,
    pub remote_user_id: RemoteId,
    pub remote_device_id: RemoteId,
    pub display_name: String,
    pub plain_http_acknowledged: bool,
}

/// Inserts the account, `active` with session sync `on`, connected at `now`.
///
/// # Errors
///
/// `cloud.account_exists` if any account row exists (one server in M6, [ADR 0044]).
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
pub async fn insert(
    conn: &mut SqliteConnection,
    local_user_id: LocalUserId,
    account: &NewCloudAccount,
    now: Timestamp,
) -> CoreResult<CloudAccount> {
    let inserted: Option<CloudAccount> = sqlx::query_as(concat!(
        "INSERT INTO cloud_accounts (id, local_user_id, server_url, remote_user_id,
                                     remote_device_id, display_name, status,
                                     plain_http_acknowledged, session_sync, last_connected_at,
                                     created_at, updated_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, 'on', ?8, ?8, ?8
         WHERE NOT EXISTS (SELECT 1 FROM cloud_accounts)
         RETURNING ",
        account_columns!()
    ))
    .bind(CloudAccountId::generate())
    .bind(local_user_id)
    .bind(&account.server_url)
    .bind(account.remote_user_id)
    .bind(account.remote_device_id)
    .bind(&account.display_name)
    .bind(account.plain_http_acknowledged)
    .bind(now)
    .fetch_optional(&mut *conn)
    .await?;
    inserted.ok_or(CoreError::CloudAccountExists)
}

/// Writes a new pairing over an existing account (connecting again to the same server, [ADR
/// 0044]): the new device, name and address, `active`, connected at `now`. Returns `false` if
/// there is no such account. `session_sync`, the mappings and the outbox stay.
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
pub async fn update_pairing(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    account: &NewCloudAccount,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated = sqlx::query(
        "UPDATE cloud_accounts
         SET server_url = ?2, remote_user_id = ?3, remote_device_id = ?4, display_name = ?5,
             plain_http_acknowledged = ?6, status = 'active', last_connected_at = ?7,
             updated_at = ?7
         WHERE id = ?1",
    )
    .bind(id)
    .bind(&account.server_url)
    .bind(account.remote_user_id)
    .bind(account.remote_device_id)
    .bind(&account.display_name)
    .bind(account.plain_http_acknowledged)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(updated > 0)
}

/// Moves the account to a new address, for tests. Returns `false` if there is no such account.
/// The app never moves an account this way: **Change address** is a new pairing that ends in
/// [`update_pairing`] ([ADR 0044]).
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
#[cfg(test)]
pub(crate) async fn set_server_url(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    server_url: &str,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated =
        sqlx::query("UPDATE cloud_accounts SET server_url = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id)
            .bind(server_url)
            .bind(now)
            .execute(conn)
            .await?
            .rows_affected();
    Ok(updated > 0)
}

/// One account, or `None`.
pub async fn get(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
) -> CoreResult<Option<CloudAccount>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        account_columns!(),
        " FROM cloud_accounts WHERE id = ?1"
    ))
    .bind(id)
    .fetch_optional(conn)
    .await?)
}

/// The account of this install (the oldest, should a later version allow more), or `None`.
pub async fn current(conn: &mut SqliteConnection) -> CoreResult<Option<CloudAccount>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        account_columns!(),
        " FROM cloud_accounts ORDER BY created_at, id LIMIT 1"
    ))
    .fetch_optional(conn)
    .await?)
}

/// Every account, oldest first.
pub async fn list(conn: &mut SqliteConnection) -> CoreResult<Vec<CloudAccount>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        account_columns!(),
        " FROM cloud_accounts ORDER BY created_at, id"
    ))
    .fetch_all(conn)
    .await?)
}

/// Sets the status. Returns `false` if there is no such account.
pub async fn set_status(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    status: AccountStatus,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated =
        sqlx::query("UPDATE cloud_accounts SET status = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id)
            .bind(status)
            .bind(now)
            .execute(conn)
            .await?
            .rows_affected();
    Ok(updated > 0)
}

/// Turns session sync on or off. Returns `false` if there is no such account. Turning it off
/// leaves the pending upserts in the outbox; the worker decides what to do with them.
pub async fn set_session_sync(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    session_sync: SessionSync,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated =
        sqlx::query("UPDATE cloud_accounts SET session_sync = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id)
            .bind(session_sync)
            .bind(now)
            .execute(conn)
            .await?
            .rows_affected();
    Ok(updated > 0)
}

/// Records the answer to the backfill question. Returns `false` if there is no such account.
pub async fn set_backfill_choice(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    choice: BackfillChoice,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated = sqlx::query(
        "UPDATE cloud_accounts SET backfill_choice = ?2, updated_at = ?3 WHERE id = ?1",
    )
    .bind(id)
    .bind(choice)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(updated > 0)
}

/// Records `ServerInfo.save_storage` as the desktop read it (a sync run, a pairing). The first
/// time it is `true` while the switch never was on, the global Cloud backups switch turns on and
/// `cloud_backups_since` is set to `now`, in the caller's transaction; never again after that,
/// so a user who turned it off keeps it off ([ADR 0067]). `false` keeps every other column.
/// Returns whether the switch turned on now. `updated_at` stays: this is what the server said,
/// not an edit.
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
pub async fn record_save_storage(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    save_storage: bool,
    now: Timestamp,
) -> CoreResult<bool> {
    sqlx::query("UPDATE cloud_accounts SET save_storage = ?2 WHERE id = ?1")
        .bind(id)
        .bind(save_storage)
        .execute(&mut *conn)
        .await?;
    if !save_storage {
        return Ok(false);
    }
    let turned_on = sqlx::query(
        "UPDATE cloud_accounts SET cloud_backups = 'on', cloud_backups_since = ?2
         WHERE id = ?1 AND cloud_backups_since IS NULL",
    )
    .bind(id)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(turned_on > 0)
}

/// Records `ServerInfo.social` and `ServerInfo.pictures` as the desktop read them (a sync run, a
/// pairing; [ADR 0090] § The pin and the server's flags). Writes only when a value changed, and
/// returns whether it did. `updated_at` stays: this is what the server said, not an edit.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
pub async fn record_server_flags(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    social: bool,
    pictures: bool,
) -> CoreResult<bool> {
    let updated = sqlx::query(
        "UPDATE cloud_accounts SET social = ?2, pictures = ?3
         WHERE id = ?1 AND (social <> ?2 OR pictures <> ?3)",
    )
    .bind(id)
    .bind(social)
    .bind(pictures)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(updated > 0)
}

/// Stores the privacy settings that the server answered, or that the desktop applied locally
/// ([ADR 0090] § Privacy), read at `now`. When the stored settings made the desktop private at
/// `now` and the new ones do not, `privacy_private_until` becomes `now` (never earlier than it
/// was). Returns `false` if there is no such account. `updated_at` stays: this is what the server
/// said, not an edit.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
pub async fn store_privacy(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    settings: &PrivacySettings,
    now: Timestamp,
) -> CoreResult<bool> {
    let Some(before) = get(&mut *conn, id).await? else {
        return Ok(false);
    };
    let default = match settings.default_visibility {
        protocol::Visibility::Public => Visibility::Public,
        protocol::Visibility::Private => Visibility::Private,
    };
    let (session, until) = match settings.private_session {
        PrivateSession::Off => (PrivateSessionMode::Off, None),
        PrivateSession::On => (PrivateSessionMode::On, None),
        PrivateSession::Until { until } => (PrivateSessionMode::Until, Some(until.unix_ms())),
    };
    let after = CloudAccount {
        privacy_default: Some(default),
        privacy_session: Some(session),
        privacy_session_until: until,
        ..before.clone()
    };
    // Private by the settings before, public by the new ones: the desktop learns now that it is
    // public. `social` is left out: it says nothing about the settings.
    let turned_public = {
        let settings_only = |account: &CloudAccount| CloudAccount {
            social: true,
            ..account.clone()
        };
        settings_private_at(&settings_only(&before), now)
            && !settings_private_at(&settings_only(&after), now)
    };
    let private_until = if turned_public {
        Some(before.privacy_private_until.map_or(now, |b| b.max(now)))
    } else {
        before.privacy_private_until
    };
    let updated = sqlx::query(
        "UPDATE cloud_accounts
         SET privacy_default = ?2, privacy_session = ?3, privacy_session_until = ?4,
             privacy_read_at = ?5, privacy_private_until = ?6
         WHERE id = ?1",
    )
    .bind(id)
    .bind(default)
    .bind(session)
    .bind(until)
    .bind(now)
    .bind(private_until)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(updated > 0)
}

/// Sets the server's picture that the local file shows, or `None` ([ADR 0090] § Pictures).
/// Returns `false` if there is no such account. `updated_at` stays.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
pub async fn set_picture_id(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    picture_id: Option<RemoteId>,
) -> CoreResult<bool> {
    let updated = sqlx::query("UPDATE cloud_accounts SET picture_id = ?2 WHERE id = ?1")
        .bind(id)
        .bind(picture_id)
        .execute(conn)
        .await?
        .rows_affected();
    Ok(updated > 0)
}

/// Turns the global Cloud backups switch on or off. Returns the value it had before, or `None`
/// if there is no such account. Turning it on also sets `cloud_backups_since` if it was never
/// set. Turning it off keeps the waiting `snapshot.upload` rows ([ADR 0067]).
///
/// [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
pub async fn set_cloud_backups(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    cloud_backups: CloudBackups,
    now: Timestamp,
) -> CoreResult<Option<CloudBackups>> {
    let before: Option<CloudBackups> =
        sqlx::query_scalar("SELECT cloud_backups FROM cloud_accounts WHERE id = ?1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    if before.is_none() {
        return Ok(None);
    }
    sqlx::query(
        "UPDATE cloud_accounts
         SET cloud_backups = ?2,
             cloud_backups_since = CASE WHEN ?2 = 'on' THEN coalesce(cloud_backups_since, ?3)
                                        ELSE cloud_backups_since END,
             updated_at = ?3
         WHERE id = ?1",
    )
    .bind(id)
    .bind(cloud_backups)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(before)
}

/// Records the answer of the cloud backups modal. Returns `false` if there is no such account.
pub async fn set_existing_snapshots_choice(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    choice: ExistingSnapshotsChoice,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated = sqlx::query(
        "UPDATE cloud_accounts SET existing_snapshots_choice = ?2, updated_at = ?3 WHERE id = ?1",
    )
    .bind(id)
    .bind(choice)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(updated > 0)
}

/// Pauses snapshot uploads with `reason` at `now`, or with `None` ends the pause ([ADR 0068]).
/// `uploads_paused_at` is `now` (the worker tries again an hour after it), or `NULL`. Returns `false` if there is no such account. `updated_at` stays: this is what the server said,
/// not an edit.
///
/// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
pub async fn set_uploads_paused(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    reason: Option<UploadsPaused>,
    now: Timestamp,
) -> CoreResult<bool> {
    let updated = sqlx::query(
        "UPDATE cloud_accounts
         SET uploads_paused = ?2, uploads_paused_at = CASE WHEN ?2 IS NULL THEN NULL ELSE ?3 END
         WHERE id = ?1",
    )
    .bind(id)
    .bind(reason)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(updated > 0)
}

/// Records a finished sync run. Returns `false` if there is no such account. `updated_at` stays:
/// this is bookkeeping, not an edit.
pub async fn set_last_synced(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    at: Timestamp,
) -> CoreResult<bool> {
    let updated = sqlx::query("UPDATE cloud_accounts SET last_synced_at = ?2 WHERE id = ?1")
        .bind(id)
        .bind(at)
        .execute(conn)
        .await?
        .rows_affected();
    Ok(updated > 0)
}

/// Records when the server last answered ([ADR 0097] § 3). Returns `false` if there is no such
/// account. `updated_at` stays: this is bookkeeping, not an edit.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
pub async fn set_last_answer(
    conn: &mut SqliteConnection,
    id: CloudAccountId,
    at: Timestamp,
) -> CoreResult<bool> {
    let updated = sqlx::query("UPDATE cloud_accounts SET last_answer_at = ?2 WHERE id = ?1")
        .bind(id)
        .bind(at)
        .execute(conn)
        .await?
        .rows_affected();
    Ok(updated > 0)
}

/// Deletes the account with its mappings, outbox rows and rejections (by cascade): **Forget
/// server**, or a pairing for another remote user ([ADR 0044]). Returns `false` if there is no
/// such account.
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
pub async fn delete(conn: &mut SqliteConnection, id: CloudAccountId) -> CoreResult<bool> {
    let deleted = sqlx::query("DELETE FROM cloud_accounts WHERE id = ?1")
        .bind(id)
        .execute(conn)
        .await?
        .rows_affected();
    Ok(deleted > 0)
}
