//! Whether the account's server can be reached ([ADR 0097] § 3): the dot next to "Connected".
//!
//! **One place.** Every call of the desktop to a server goes through [`CloudClient`], and the
//! client reports each finished call here ([`Cloud::record_call`]): sync runs, uploads, restores,
//! presence, pictures, the SGDB proxy, the token refresh and `server-info`. No caller has to think
//! of it. A call to an address other than the account's (the check of a new server, a pairing
//! with it) does not count, and neither does one that began before the account was paired or
//! forgotten.
//!
//! **"The server answered"** is an answer in the API's own form: a success, or an error with the
//! API's error body. No connection, a timeout, a TLS error, a redirect and any other body (a
//! proxy's error page, the sign-in page of a public network) are "no answer".
//!
//! **The newest check decides.** Calls overlap, so a failure counts only when the server gave no
//! answer since the failed call began: a call that waits 10 s for its timeout says nothing about
//! a server that answered another call meanwhile.
//!
//! The state is in memory and belongs to one account and one address. Only the time of the last
//! answer is stored, at most once a minute, so that it survives a restart.
//!
//! [`CloudClient`]: super::http::CloudClient
//! [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use super::accounts::{self, AccountStatus, CloudAccount};
use super::service::{Cloud, CloudStatus};
use super::url::ServerUrl;
use crate::db;
use crate::error::CoreResult;
use crate::ids::CloudAccountId;
use crate::model::Timestamp;

/// The times of the reachability check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReachTiming {
    /// A check that is younger than this is not repeated ([`Cloud::check_connection`]).
    pub(crate) fresh: Duration,
    /// The least time between two writes of `last_answer_at`.
    pub(crate) store_every: Duration,
}

impl Default for ReachTiming {
    fn default() -> Self {
        Self {
            fresh: Duration::from_secs(30),
            store_every: Duration::from_secs(60),
        }
    }
}

/// When a call began, for [`Cloud::record_call`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallStart {
    at: Instant,
    pairing: u64,
}

/// What the calls to one account's address said.
#[derive(Debug, Clone)]
struct Known {
    account: CloudAccountId,
    server_url: String,
    reachable: bool,
    /// When the newest check ended, by both clocks: the monotonic one may stand still while the
    /// PC sleeps, and the wall clock may be set.
    checked: (Instant, Timestamp),
    /// The last answer of this run.
    answered: Option<(Instant, Timestamp)>,
    /// The last write of `last_answer_at` that this run began.
    stored: Option<Instant>,
}

/// The state that all clones of [`Cloud`] share.
#[derive(Debug, Default)]
pub(crate) struct Reachability {
    known: Mutex<Option<Known>>,
    /// Counts the pairings and the forgotten accounts: a call that began before the last one was
    /// a call of another account.
    pairing: AtomicU64,
    /// One check at a time.
    check_lock: tokio::sync::Mutex<()>,
}

impl Reachability {
    fn known(&self) -> MutexGuard<'_, Option<Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account was paired, replaced or forgotten: calls that already run do not count.
    pub(super) fn pairing_changed(&self) {
        self.pairing.fetch_add(1, Ordering::SeqCst);
    }

    /// How often the account was paired, replaced, moved or forgotten in this run.
    pub(super) fn pairings(&self) -> u64 {
        self.pairing.load(Ordering::SeqCst)
    }

    pub(super) fn call_start(&self) -> CallStart {
        CallStart {
            at: Instant::now(),
            pairing: self.pairings(),
        }
    }

    /// `reachable` and `last_answer_at` for the status of `account`.
    pub(super) fn status_of(&self, account: &CloudAccount) -> (Option<bool>, Option<Timestamp>) {
        let known = self.known();
        let known = known.as_ref().filter(|known| known.is_of(account));
        (
            known.map(|known| known.reachable),
            known
                .and_then(|known| known.answered)
                .map(|(_, at)| at)
                .or(account.last_answer_at),
        )
    }

    /// Whether the newest check of `account` is younger than `fresh`.
    fn is_fresh(&self, account: &CloudAccount, fresh: Duration) -> bool {
        let fresh_ms = i64::try_from(fresh.as_millis()).unwrap_or(i64::MAX);
        self.known()
            .as_ref()
            .filter(|known| known.is_of(account))
            .is_some_and(|known| {
                let (instant, time) = known.checked;
                instant.elapsed() < fresh && db::now().saturating_sub(time) < fresh_ms
            })
    }

    /// Takes the result of a call of `account`: whether `reachable` changed, and the time to
    /// store, if it is due.
    fn take(
        &self,
        account: &CloudAccount,
        call: CallStart,
        answered: bool,
        store_every: Duration,
    ) -> (bool, Option<Timestamp>) {
        let (now, time) = (Instant::now(), db::now());
        let mut slot = self.known();
        let before = slot.take_if(|known| known.is_of(account));
        if !answered
            && let Some(known) = &before
            && known.answered.is_some_and(|(at, _)| at >= call.at)
        {
            *slot = before;
            return (false, None);
        }
        let changed = before.as_ref().map(|known| known.reachable) != Some(answered);
        let mut known = Known {
            account: account.id,
            server_url: account.server_url.clone(),
            reachable: answered,
            checked: (now, time),
            answered: before.as_ref().and_then(|known| known.answered),
            stored: before.as_ref().and_then(|known| known.stored),
        };
        let mut store = None;
        if answered {
            known.answered = Some((now, time));
            let every_ms = i64::try_from(store_every.as_millis()).unwrap_or(i64::MAX);
            // The stored time holds the limit across a restart. One in the future is a clock
            // that was set back: it is replaced.
            let due = known.stored.is_none_or(|at| at.elapsed() >= store_every)
                && account
                    .last_answer_at
                    .is_none_or(|at| at > time || time.saturating_sub(at) >= every_ms);
            if due {
                known.stored = Some(now);
                store = Some(time);
            }
        }
        *slot = Some(known);
        (changed, store)
    }
}

impl Known {
    fn is_of(&self, account: &CloudAccount) -> bool {
        self.account == account.id && self.server_url == account.server_url
    }
}

impl Cloud {
    /// Records the end of a call to `server` (see the module documentation). `answered`: the
    /// server answered in the API's form. Stores the time of the answer when that is due, and
    /// emits `cloud-sync-changed` when `reachable` changed. Failures are logged: the call itself
    /// is not affected.
    pub(super) async fn record_call(&self, call: CallStart, server: &ServerUrl, answered: bool) {
        let cloud = self.clone();
        let server = server.clone();
        // A task of its own: the caller may drop its call (a time limit, a closed page) between
        // the change of the state and its event.
        let recorded = tokio::spawn(async move {
            if let Err(error) = cloud.record(call, &server, answered).await {
                tracing::warn!(code = %error.code(), "cannot record whether the server answered");
            }
        });
        // It ends before the caller goes on, so that the caller's own events come after it.
        let _ = recorded.await;
    }

    async fn record(&self, call: CallStart, server: &ServerUrl, answered: bool) -> CoreResult<()> {
        let Some(account) = self.current_account().await? else {
            return Ok(());
        };
        let shared = self.reachability();
        if account.server_url != server.as_str() || shared.pairings() != call.pairing {
            return Ok(());
        }
        let (changed, store) =
            shared.take(&account, call, answered, self.timing().reach.store_every);
        let stored = match store {
            Some(at) => self.store_last_answer(account.id, at).await,
            None => Ok(()),
        };
        if changed {
            tracing::info!(reachable = answered, "the server's reachability changed");
            self.emit_changed().await;
        }
        stored
    }

    async fn store_last_answer(&self, account: CloudAccountId, at: Timestamp) -> CoreResult<()> {
        let mut conn = self.pool().acquire().await?;
        accounts::set_last_answer(&mut conn, account, at)
            .await
            .map(drop)
    }

    /// `cloud_check`: when the newest check of the account's server is older than 30 s, reads
    /// `server-info` once. Returns the status after it, `None` without an account. One check runs
    /// at a time: a caller that waited for another uses its result. Only an `active` account is
    /// checked; the desktop does not contact the server of one that the user disconnected.
    ///
    /// A server that does not answer is no error: `reachable` is `false` then.
    ///
    /// # Errors
    ///
    /// `internal.database`.
    pub async fn check_connection(&self) -> CoreResult<Option<CloudStatus>> {
        {
            let _one_at_a_time = self.reachability().check_lock.lock().await;
            if let Some(account) = self.current_account().await?
                && account.status == AccountStatus::Active
                && !self
                    .reachability()
                    .is_fresh(&account, self.timing().reach.fresh)
            {
                let server = ServerUrl::from_stored(&account.server_url)?;
                // The client records the result.
                if let Err(error) = self.client().server_info(&server).await {
                    tracing::debug!(?error, "the server did not answer the check");
                }
            }
        }
        self.status().await
    }
}
