//! The cloud account, game mapping and the session sync outbox (docs/architecture/sync.md,
//! [ADR 0044], [ADR 0045], [ADR 0047]).
//!
//! The [`Cloud`] service ([`service`]) connects to a server and holds the tokens. Below it:
//!
//! - [`url`]: the normalized server address.
//! - [`http`]: the HTTP client, and the `server-info` check.
//! - [`reachability`]: whether the account's server answers ([ADR 0097]).
//! - [`pkce`] and [`loopback`]: the pairing's secrets, the authorize address and the loopback
//!   listener.
//! - [`sync`]: the sync worker, its runs (with the snapshot uploads), the backfill and the session
//!   sync setting; [`sync::privacy`]: the privacy state and the private session toggle.
//! - [`presence`]: the presence task, the live session of a public run ([ADR 0090]).
//! - [`identify`]: the Identify game flow (candidates, user games, `:map`).
//! - [`backups`]: the cloud backups switches and the existing snapshots ([ADR 0067]).
//! - [`restore`]: the server snapshots of a game, and the cloud restore ([ADR 0068]).
//! - [`proxy`]: the server's SGDB proxy as an `SgdbSource`.
//! - [`pictures`]: the profile picture, its image pipeline and its sync ([ADR 0090]).
//!
//! The repositories have no network. Every function takes the caller's connection, so that a
//! change and its outbox row commit in one transaction:
//!
//! - [`accounts`]: the `cloud_accounts` rows. One row at most in M6 ([ADR 0044]).
//! - [`mapping`]: `game_cloud_mapping`, a local game's remote `user_game` per account.
//! - [`outbox`]: `sync_outbox`, the queue the sync worker drains, with its backoff, and the hooks
//!   that the session and game writes call in their own transaction.
//! - [`rejections`]: `sync_rejection`, what the server refused, the newest 200 per account.
//!
//! [ADR 0044]: ../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
//! [ADR 0045]: ../../../docs/decisions/0045-game-identity-and-mapping.md
//! [ADR 0047]: ../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
//! [ADR 0090]: ../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
//! [ADR 0068]: ../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
//! [ADR 0090]: ../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
//! [ADR 0067]: ../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
//! [ADR 0097]: ../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md

pub mod accounts;
pub mod backups;
pub(crate) mod http;
pub mod identify;
pub(crate) mod loopback;
pub mod mapping;
pub mod outbox;
pub mod pictures;
pub(crate) mod pkce;
pub(crate) mod presence;
pub mod proxy;
pub(crate) mod reachability;
pub mod rejections;
pub mod restore;
pub mod service;
pub mod sync;
pub mod url;

#[cfg(test)]
mod backups_tests;
#[cfg(test)]
mod e2e_social_tests;
#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod fake_server;
#[cfg(test)]
mod fake_server_tests;
#[cfg(test)]
mod presence_tests;
#[cfg(test)]
mod privacy_tests;
#[cfg(test)]
mod reachability_tests;
#[cfg(test)]
mod restore_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod token_tests;
#[cfg(test)]
mod upload_tests;

pub use self::accounts::{
    AccountStatus, BackfillChoice, CloudAccount, CloudBackups, ExistingSnapshotsChoice,
    NewCloudAccount, PrivateSessionMode, SessionSync, UploadsPaused,
};
pub use self::backups::ExistingSnapshots;
pub use self::identify::{GameCandidates, MapChoice, MapOutcome, UnidentifiedGame};
pub use self::mapping::GameMapping;
pub use self::outbox::{Jitter, OutboxEntry, OutboxKind, SystemJitter};
pub use self::pictures::{PictureChoice, PictureFormat, PictureHistoryItem, PicturesStatus};
pub use self::proxy::CloudSgdb;
pub use self::rejections::{MAX_REJECTIONS_PER_ACCOUNT, Rejection};
pub use self::restore::{CLOUD_SNAPSHOTS_PAGE, CloudRestored, CloudSnapshot, CloudSnapshotPage};
pub use self::service::{
    BrowserOpen, Cloud, CloudStatus, ConnectOutcome, ConnectUi, ForgetOutcome, GameCloudMapping,
    default_device_name,
};
pub use self::sync::CloudRejection;
pub use self::sync::privacy::PrivacyState;
pub use self::url::{ServerUrl, normalize};
/// The crop square of a picture upload, in the image's own pixels.
pub use protocol::PictureCrop;
/// One of the user's games on the server, as the identify commands return it.
pub use protocol::UserGame;

/// A UUID of the server (a remote user, device or user game), stored as `BLOB(16)`. It is no local
/// row, so it has no typed ID of [`crate::ids`].
pub type RemoteId = uuid::Uuid;

/// A string of the server for the UI or a dialog ([ADR 0069] § Hardening): without control
/// characters, Unicode format characters (`Cf`, the bidi controls among them) and line or
/// paragraph separators, trimmed, and cut at `max_chars` characters. `None` when nothing is left.
///
/// [ADR 0069]: ../../../docs/decisions/0069-d1-security-review-and-implementation-details.md
pub(crate) fn clean_server_text(text: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = text
        .chars()
        .filter(|c| !crate::games::validate::is_hidden(*c))
        .take(max_chars)
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}
