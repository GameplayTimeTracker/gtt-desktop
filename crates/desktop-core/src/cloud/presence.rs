//! Presence: the live session that the server shows in the "now playing" feed ([ADR 0089] § 4,
//! [ADR 0090] § Presence, cloud.md § Presence and public stats).
//!
//! **One task** ([`Cloud::start_presence`], started by [`Core::open`] next to the sync worker)
//! follows the event bus from the core's start to its shutdown ([`Cloud::stop_presence`]). It
//! keeps, per running game, the session, its start, whether a `PUT` was sent, whether the run is
//! **silenced** (no more calls, ever), and its next heartbeat. The tracker and the sync worker
//! never wait for it: it is a side effect of their events, and it never takes the run lock.
//!
//! **A run sends presence** only when, at `session-started`, the account is `active`, `social`
//! is `true`, session sync is `on` (with session sync off the user chose not to share play), the
//! session's stored visibility is `public`, and the stored settings are not private now
//! ([`Cloud::private_now`]). Otherwise the run is silenced from the start: no `PUT`, no
//! `DELETE`, also after the private session ends. A public run sends
//! `PUT /api/v1/presence/{local_game_id}` with `{ started_at, visibility: "public" }` at once and
//! then every [`PresenceTiming::heartbeat`] (60 s), and one `DELETE` at `session-ended` when a
//! `PUT` was sent for it. A `PUT` counts as sent once it was attempted, also when no answer came:
//! the server may have stored it, and a `DELETE` is harmless (`204`, also when nothing is live).
//! A game without a mapping on the account sends nothing; its next heartbeat looks again.
//!
//! **Before the first `PUT` of a run** the task reads the privacy settings from the server
//! ([`Cloud::read_privacy_for_presence`], under the privacy lock; the stored state while a
//! `privacy.update` row waits). The stored settings can be up to one sync interval old, or never
//! read. Settings that were never read count as "no presence". A read that fails sends no `PUT`:
//! the next heartbeat reads again; a read that says private turns the runs private. One read
//! serves the first `PUT`s of the runs due in the same heartbeat pass.
//!
//! **Right before each `PUT`**, after the token bucket, the task checks the stored settings again
//! (local, cheap): when they are private now, it turns private instead of sending.
//!
//! **Turning private** (`privacy-changed` with `private_now`, a `PresenceAck` with `private`, a
//! heartbeat or a resync after missed events that finds the desktop private now, or session sync
//! turned off): every run that sent a `PUT` gets one `DELETE` at once and is silenced; a run that
//! sent nothing is silenced without a call.
//!
//! **`game_session.presence_sent`** is `1` from the first `PUT` attempt of a run until its last
//! `DELETE` was sent (at its end or when it turned private), so that crash recovery knows which
//! sessions may have a live entry on the server.
//!
//! **Answers.** `409 games.not_mapped` clears the game's mapping and queues `game.resolve`, as the
//! session upsert does; the run stays and tries at its next heartbeat. `422`, `404`, `403` and
//! any other `4xx` silence the run (no `DELETE`). No answer, a `5xx`, or a `401` after the
//! refresh of [`Cloud::api`] skip the call; the next heartbeat sends the full state again.
//! `429` stops every presence call until `Retry-After` (5 s without one, at most 1 hour): a
//! heartbeat in the wait is skipped, and a `DELETE` waits for its end (a `DELETE` older than the
//! server's stale limit, 3 minutes, is dropped: the server has removed the entry by then). A
//! `DELETE` that gets no answer is not repeated.
//!
//! **Limits.** A token bucket per device, below the server's limit ([ADR 0079]):
//! [`PresenceTiming::burst`] (30) calls at once, then one every [`PresenceTiming::refill`] (2 s).
//! A call that finds no token waits for the next one; the task sends one call at a time, so the
//! wait is at most one refill. Nothing goes to the outbox.
//!
//! **The account.** Every call first reads the account: when it is gone, not `active` (Disconnect,
//! `needs_reauth`), without `social`, or another account than the run's, every run is silenced and
//! the waiting `DELETE`s are dropped. Session sync off turns the runs private (their `DELETE`s
//! still go). A disconnected device has no token to send them with, and the
//! server removes its entries after 3 minutes without a heartbeat.
//!
//! **Restarts.** At its start, the task takes what crash recovery closed or discarded
//! ([`Cloud::take_recovery`]) and sends one `DELETE` per game of a recovered session with
//! `presence_sent = 1`, when the account is `active` and `social`. At shutdown ([`Cloud::stop_presence`], after the tracker
//! has stopped) it sends the `DELETE`s of its runs that sent a `PUT` and are not silenced, at the
//! same time, with [`PresenceTiming::shutdown`] (2 s) for all of them, before the pool closes.
//!
//! **Missed events.** A lagged receiver reads the running sessions from the database: a run whose
//! session no longer runs is ended, and a running session without a run is started. Then it
//! checks the stored settings, and turns private when they are private now (a missed
//! `privacy-changed`).
//!
//! [ADR 0079]: ../../../../docs/decisions/0079-s2-security-review-and-implementation-details.md
//! [ADR 0089]: ../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
//! [`Core::open`]: crate::Core::open

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError, Weak};
use std::time::Duration;

use protocol::{PresenceAck, PresenceUpdate, WireTime, codes};
use reqwest::Method;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use super::accounts::{self, AccountStatus, CloudAccount, SessionSync};
use super::http::{HttpError, MAX_RETRY_AFTER, Request};
use super::outbox::{self, OutboxKind};
use super::sync::ApiError;
use super::{Cloud, mapping};
use crate::db;
use crate::error::{CloudFailure, CoreError, CoreResult};
use crate::events::CoreEvent;
use crate::ids::{CloudAccountId, GameId, SessionId};
use crate::model::{Timestamp, Visibility};
use crate::sessions::Recovery;

/// The body cap of a `PresenceAck`.
const ACK_MAX_ANSWER: usize = 4 * 1024;

/// The time limits of the presence task. [`PresenceTiming::default`] holds the values of
/// [ADR 0090]; tests use short ones.
///
/// [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PresenceTiming {
    /// A `PUT` of a running public game this often ([`protocol::PRESENCE_HEARTBEAT_SECONDS`]).
    pub(crate) heartbeat: Duration,
    /// The calls the token bucket allows at once.
    pub(crate) burst: u32,
    /// One more call this often.
    pub(crate) refill: Duration,
    /// The wait after a `429` without `Retry-After`.
    pub(crate) default_retry: Duration,
    /// A `DELETE` that waits longer (behind a `429`) is dropped: the server has removed the
    /// entry by then ([`protocol::PRESENCE_STALE_SECONDS`]).
    pub(crate) stale: Duration,
    /// The time for all `DELETE`s at shutdown.
    pub(crate) shutdown: Duration,
}

impl Default for PresenceTiming {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(u64::from(protocol::PRESENCE_HEARTBEAT_SECONDS)),
            burst: 30,
            refill: Duration::from_secs(2),
            default_retry: Duration::from_secs(5),
            stale: Duration::from_secs(u64::from(protocol::PRESENCE_STALE_SECONDS)),
            shutdown: Duration::from_secs(2),
        }
    }
}

/// The presence task's handle in the service.
#[derive(Default)]
pub(crate) struct PresenceShared {
    task: Mutex<Option<(JoinHandle<()>, oneshot::Sender<()>)>>,
}

impl Cloud {
    /// Starts the presence task on the current tokio runtime. A second call does nothing. It takes
    /// the crash recovery's result ([`Cloud::take_recovery`]) at its start.
    pub(crate) fn start_presence(&self) {
        let mut task = self
            .presence_shared()
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if task.is_some() {
            return;
        }
        let events = self.events().subscribe();
        // Taken here, so that it is gone once the task is started.
        let recovery = self.take_recovery();
        let (stop, stopped) = oneshot::channel();
        let handle = tokio::spawn(presence_loop(
            self.downgrade(),
            events,
            stopped,
            recovery,
            self.timing().presence,
        ));
        *task = Some((handle, stop));
        tracing::debug!("the presence task started");
    }

    /// Stops the presence task (the core shuts down, after the tracker has stopped): it sends the
    /// `DELETE`s of its runs that sent a `PUT`, with [`PresenceTiming::shutdown`] for all of them,
    /// and ends. Call it before the pool closes. Does nothing when the task does not run.
    pub(crate) async fn stop_presence(&self) {
        let task = self
            .presence_shared()
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((mut handle, stop)) = task else {
            return;
        };
        let _ = stop.send(());
        // The task bounds its own `DELETE`s; the margin covers the reads before them.
        let limit = self.timing().presence.shutdown + Duration::from_secs(1);
        if tokio::time::timeout(limit, &mut handle).await.is_err() {
            tracing::warn!("the presence task did not stop in time");
            handle.abort();
        }
        tracing::debug!("the presence task stopped");
    }
}

/// One running game.
#[derive(Debug, Clone, Copy)]
struct Run {
    session_id: SessionId,
    /// The account at the start; another account later silences the run.
    account: CloudAccountId,
    started_at: Timestamp,
    /// A `PUT` was attempted.
    sent: bool,
    /// No more calls for this run.
    silenced: bool,
    next_beat: Instant,
}

/// A `DELETE` that waits to be sent.
#[derive(Debug, Clone, Copy)]
struct Delete {
    game: GameId,
    account: CloudAccountId,
    /// The session whose `presence_sent` goes back to `0` once the `DELETE` was sent.
    session: SessionId,
    since: Instant,
}

/// The token bucket: `burst` calls at once, one more every `refill`.
#[derive(Debug)]
struct Bucket {
    tokens: f64,
    burst: f64,
    refill: Duration,
    last: Instant,
}

impl Bucket {
    fn new(timing: &PresenceTiming) -> Self {
        let burst = f64::from(timing.burst.max(1));
        Self {
            tokens: burst,
            burst,
            refill: timing.refill,
            last: Instant::now(),
        }
    }

    fn fill(&mut self) {
        let now = Instant::now();
        let gained = (now - self.last).as_secs_f64() / self.refill.as_secs_f64().max(1e-6);
        self.tokens = (self.tokens + gained).min(self.burst);
        self.last = now;
    }

    /// Takes a token if there is one.
    fn try_take(&mut self) -> bool {
        self.fill();
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Takes a token, waiting for the next one when there is none (at most one refill).
    async fn take(&mut self) {
        loop {
            if self.try_take() {
                return;
            }
            let missing = 1.0 - self.tokens;
            tokio::time::sleep(self.refill.mul_f64(missing.clamp(0.0, 1.0))).await;
        }
    }
}

/// What the loop does next.
enum Step {
    Event(CoreEvent),
    Resync,
    Tick,
}

/// The outcome of one call.
enum Answer {
    /// `2xx`.
    Done,
    /// `429`: wait this long.
    Limited(Duration),
    /// `409 games.not_mapped`.
    NotMapped,
    /// Another `4xx` (`401` after the refresh aside).
    Refused(u16),
    /// No answer, a `5xx`, a `401` after the refresh, a bad answer, or a local failure.
    Skipped,
    /// The account cannot send any more.
    AccountGone,
}

fn answer<T>(result: Result<T, ApiError>, default_retry: Duration) -> (Answer, Option<T>) {
    match result {
        Ok(value) => (Answer::Done, Some(value)),
        Err(ApiError::Http(HttpError::Status {
            status: 429,
            retry_after,
            ..
        })) => (
            Answer::Limited(retry_after.unwrap_or(default_retry).min(MAX_RETRY_AFTER)),
            None,
        ),
        Err(ApiError::Http(HttpError::Status {
            status: 409, code, ..
        })) if code.as_deref() == Some(codes::GAMES_NOT_MAPPED) => (Answer::NotMapped, None),
        Err(ApiError::Http(HttpError::Status { status, .. }))
            if (400..500).contains(&status) && status != 401 =>
        {
            (Answer::Refused(status), None)
        }
        Err(ApiError::Core(CoreError::Cloud {
            failure:
                CloudFailure::NeedsReauth | CloudFailure::NotConnected | CloudFailure::NoAccount,
            ..
        })) => (Answer::AccountGone, None),
        Err(_) => (Answer::Skipped, None),
    }
}

fn presence_path(game: GameId) -> String {
    format!("/api/v1/presence/{}", game.as_uuid())
}

/// The account, when it can send presence calls: `active` and `social`. A `PUT` also needs
/// session sync on ([`shares_play`]); a `DELETE` does not.
async fn sending_account(cloud: &Cloud) -> CoreResult<Option<CloudAccount>> {
    Ok(cloud
        .current_account()
        .await?
        .filter(|account| account.status == AccountStatus::Active && account.social))
}

/// Whether the user shares play: session sync is on. With session sync off, presence sends no
/// `PUT` (the user chose not to share play), as without `social`.
fn shares_play(account: &CloudAccount) -> bool {
    account.session_sync == SessionSync::On
}

/// Sets `game_session.presence_sent` of `session`. A failure is logged: at worst crash recovery
/// sends one `DELETE` too many, or one too few for an entry that the server drops after 3 minutes.
async fn set_presence_sent(pool: &sqlx::SqlitePool, session: SessionId, sent: bool) {
    let result = sqlx::query("UPDATE game_session SET presence_sent = ?2 WHERE id = ?1")
        .bind(session)
        .bind(sent)
        .execute(pool)
        .await;
    if let Err(error) = result {
        tracing::warn!(code = %CoreError::from(error).code(), "cannot record the presence of a session");
    }
}

/// The state of the task.
struct Presence {
    timing: PresenceTiming,
    runs: HashMap<GameId, Run>,
    deletes: Vec<Delete>,
    /// No call before this (`429`).
    wait_until: Option<Instant>,
    bucket: Bucket,
    /// The privacy read of the current heartbeat pass, for the first `PUT`s in it: `None` = not
    /// read yet in this pass.
    pass_read: Option<Option<bool>>,
}

impl Presence {
    fn new(timing: PresenceTiming) -> Self {
        Self {
            timing,
            runs: HashMap::new(),
            deletes: Vec::new(),
            wait_until: None,
            bucket: Bucket::new(&timing),
            pass_read: None,
        }
    }

    fn waiting(&self) -> bool {
        self.wait_until.is_some_and(|until| until > Instant::now())
    }

    /// When the loop must look again: the next heartbeat, or the end of a `429` wait that a
    /// `DELETE` waits for.
    fn next_wake(&self) -> Option<Instant> {
        let beat = self
            .runs
            .values()
            .filter(|run| !run.silenced)
            .map(|run| run.next_beat)
            .min();
        // Only while the wait runs: a `DELETE` that could not go for another reason waits for
        // the next event or heartbeat.
        let wait = self
            .wait_until
            .filter(|until| *until > Instant::now() && !self.deletes.is_empty());
        match (beat, wait) {
            (Some(beat), Some(wait)) => Some(beat.min(wait)),
            (beat, wait) => beat.or(wait),
        }
    }

    /// Silences every run and drops the waiting `DELETE`s: the account cannot send any more.
    fn drop_account(&mut self) {
        if self.runs.values().any(|run| !run.silenced) || !self.deletes.is_empty() {
            tracing::info!("the cloud account cannot send presence; every run is silenced");
        }
        for run in self.runs.values_mut() {
            run.silenced = true;
        }
        self.deletes.clear();
    }

    /// The account, when `account` can still send: the current account is it, `active` and
    /// `social`. Silences everything when not.
    async fn account_ok(&mut self, cloud: &Cloud, account: CloudAccountId) -> Option<CloudAccount> {
        match sending_account(cloud).await {
            Ok(Some(current)) if current.id == account => Some(current),
            Ok(_) => {
                self.drop_account();
                None
            }
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the cloud account for presence");
                None
            }
        }
    }

    /// The task's start: a `DELETE` per game of a session that crash recovery closed or discarded
    /// and for which a `PUT` was attempted (`presence_sent`).
    async fn recover(&mut self, cloud: &Cloud, recovery: Recovery) {
        let account = match sending_account(cloud).await {
            Ok(Some(account)) => account,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the cloud account for presence");
                return;
            }
        };
        let mut games = HashSet::new();
        let since = Instant::now();
        for session in recovery.closed.iter().chain(&recovery.discarded) {
            if session.presence_sent && games.insert(session.game_id) {
                self.deletes.push(Delete {
                    game: session.game_id,
                    account: account.id,
                    session: session.session_id,
                    since,
                });
            }
        }
        if !self.deletes.is_empty() {
            tracing::debug!(
                games = self.deletes.len(),
                "ending the presence of the sessions that a crash left"
            );
        }
        self.flush_deletes(cloud).await;
    }

    async fn handle(&mut self, cloud: &Cloud, step: Step) {
        match step {
            Step::Event(CoreEvent::SessionStarted(started)) => {
                self.started(
                    cloud,
                    started.session_id,
                    started.game_id,
                    started.started_at,
                )
                .await;
            }
            Step::Event(CoreEvent::SessionEnded(ended)) => {
                self.ended(ended.session_id, ended.game_id);
            }
            Step::Event(CoreEvent::PrivacyChanged(state)) => {
                if !state.available {
                    // The account is gone, not active, or without `social`: no call any more.
                    self.drop_account();
                } else if state.private_now {
                    self.turn_private("the privacy state became private");
                }
            }
            Step::Event(CoreEvent::CloudSyncChanged(changed)) => {
                if changed.status != Some(AccountStatus::Active) {
                    self.drop_account();
                }
            }
            Step::Event(_) => return,
            Step::Resync => self.resync(cloud).await,
            Step::Tick => {}
        }
        self.beats(cloud).await;
        self.flush_deletes(cloud).await;
    }

    /// `session-started`: decides once whether the run sends presence.
    async fn started(
        &mut self,
        cloud: &Cloud,
        session_id: SessionId,
        game: GameId,
        started_at: Timestamp,
    ) {
        if self
            .runs
            .get(&game)
            .is_some_and(|run| run.session_id == session_id)
        {
            // A repeated event for a known session.
            return;
        }
        let decision = async {
            let Some(account) = sending_account(cloud).await? else {
                return Ok::<_, CoreError>((None, false));
            };
            let stored: Option<Visibility> =
                sqlx::query_scalar("SELECT visibility FROM game_session WHERE id = ?1")
                    .bind(session_id)
                    .fetch_optional(cloud.pool())
                    .await?;
            // Settings that were never read do not silence the run: the read before its first
            // `PUT` decides then.
            let public = shares_play(&account)
                && stored == Some(Visibility::Public)
                && !cloud.private_now().await?;
            Ok((Some(account.id), public))
        };
        let (account, public) = match decision.await {
            Ok(decision) => decision,
            Err(error) => {
                tracing::warn!(code = %error.code(), %game, "cannot read the presence state of a run; it sends none");
                (None, false)
            }
        };
        let run = Run {
            session_id,
            // A silenced run never calls, so its account does not matter.
            account: account.unwrap_or_else(|| CloudAccountId::from_uuid(uuid::Uuid::nil())),
            started_at,
            sent: false,
            silenced: !public,
            next_beat: Instant::now(),
        };
        if run.silenced {
            tracing::debug!(%game, "a run without presence");
        }
        self.runs.insert(game, run);
    }

    /// `session-ended`: one `DELETE` when a `PUT` was sent, then the run is forgotten.
    fn ended(&mut self, session_id: SessionId, game: GameId) {
        if !self
            .runs
            .get(&game)
            .is_some_and(|run| run.session_id == session_id)
        {
            return;
        }
        if let Some(run) = self.runs.remove(&game)
            && run.sent
            && !run.silenced
        {
            self.deletes.push(Delete {
                game,
                account: run.account,
                session: run.session_id,
                since: Instant::now(),
            });
        }
    }

    /// Every run that sent a `PUT` gets one `DELETE`, and every run is silenced.
    fn turn_private(&mut self, why: &str) {
        let now = Instant::now();
        let mut changed = false;
        for (game, run) in &mut self.runs {
            if run.silenced {
                continue;
            }
            changed = true;
            run.silenced = true;
            if run.sent {
                self.deletes.push(Delete {
                    game: *game,
                    account: run.account,
                    session: run.session_id,
                    since: now,
                });
            }
        }
        if changed {
            tracing::info!(reason = why, "presence stops for the running games");
        }
    }

    /// Missed events: the running sessions from the database.
    async fn resync(&mut self, cloud: &Cloud) {
        let running: Vec<(SessionId, GameId, Timestamp)> = match sqlx::query_as(
            "SELECT id, game_id, started_at FROM game_session WHERE ended_at IS NULL",
        )
        .fetch_all(cloud.pool())
        .await
        {
            Ok(running) => running,
            Err(error) => {
                tracing::warn!(code = %CoreError::from(error).code(), "cannot read the running sessions for presence");
                return;
            }
        };
        let gone: Vec<(SessionId, GameId)> = self
            .runs
            .iter()
            .filter(|(game, run)| {
                !running
                    .iter()
                    .any(|(id, g, _)| id == &run.session_id && g == *game)
            })
            .map(|(game, run)| (run.session_id, *game))
            .collect();
        for (session, game) in gone {
            self.ended(session, game);
        }
        for (session, game, started_at) in running {
            self.started(cloud, session, game, started_at).await;
        }
        // A missed `privacy-changed`: the stored settings say it.
        match cloud.private_now().await {
            Ok(true) => self.turn_private("the desktop is private now (missed events)"),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the privacy state for presence");
            }
        }
    }

    /// Moves the next heartbeat of `games` one heartbeat on: nothing was sent now.
    fn postpone(&mut self, games: &[(GameId, Instant)]) {
        let next = Instant::now() + self.timing.heartbeat;
        for (game, _) in games {
            if let Some(run) = self.runs.get_mut(game) {
                run.next_beat = next;
            }
        }
    }

    /// The `PUT` of every run whose heartbeat is due.
    async fn beats(&mut self, cloud: &Cloud) {
        let now = Instant::now();
        let mut due: Vec<(GameId, Instant)> = self
            .runs
            .iter()
            .filter(|(_, run)| !run.silenced && run.next_beat <= now)
            .map(|(game, run)| (*game, run.next_beat))
            .collect();
        if due.is_empty() {
            return;
        }
        due.sort_by_key(|(_, at)| *at);
        // A heartbeat that finds the desktop private now turns the runs private (a missed event).
        match cloud.private_now().await {
            Ok(true) => {
                self.turn_private("the desktop is private now");
                return;
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the privacy state for presence");
                self.postpone(&due);
                return;
            }
        }
        self.pass_read = None;
        for (game, _) in due {
            self.beat(cloud, game).await;
        }
        self.pass_read = None;
    }

    /// The privacy read before the first `PUT` of a run: one per heartbeat pass. `Some(true)`:
    /// the server's settings are public; `Some(false)`: private (or never read); `None`: no
    /// answer.
    async fn first_put_read(&mut self, cloud: &Cloud) -> Option<bool> {
        if let Some(read) = self.pass_read {
            return read;
        }
        let read = cloud.read_privacy_for_presence().await;
        self.pass_read = Some(read);
        read
    }

    /// One heartbeat of `game`.
    async fn beat(&mut self, cloud: &Cloud, game: GameId) {
        let heartbeat = self.timing.heartbeat;
        let Some(run) = self.runs.get_mut(&game) else {
            return;
        };
        if run.silenced {
            return;
        }
        run.next_beat = Instant::now() + heartbeat;
        let run = *run;
        if self.waiting() {
            return;
        }
        let Some(account) = self.account_ok(cloud, run.account).await else {
            return;
        };
        if !shares_play(&account) {
            self.turn_private("session sync is off");
            return;
        }
        let mapped = async {
            let mut conn = cloud.pool().acquire().await?;
            mapping::get(&mut conn, run.account, game).await
        };
        match mapped.await {
            Ok(Some(_)) => {}
            Ok(None) => {
                tracing::debug!(%game, "no presence for a game without a mapping yet");
                return;
            }
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the game's mapping for presence");
                return;
            }
        }
        let Some(started_at) = WireTime::from_unix_ms(run.started_at) else {
            self.silence(game, "the session start cannot be sent");
            return;
        };
        let body = PresenceUpdate {
            started_at,
            visibility: protocol::Visibility::Public,
        };
        let path = presence_path(game);
        let request = Request {
            method: Method::PUT,
            path: &path,
            query: &[],
            max_body: Some(ACK_MAX_ANSWER),
        };
        if !run.sent {
            // The first `PUT` of the run: the server's settings decide, not the stored ones.
            match self.first_put_read(cloud).await {
                Some(true) => {}
                Some(false) => {
                    self.turn_private("the server's privacy settings are private");
                    return;
                }
                None => {
                    tracing::debug!(%game, "no presence before the privacy settings are read");
                    return;
                }
            }
        }
        self.bucket.take().await;
        // The bucket may have waited: a change of the stored settings meanwhile counts.
        match cloud.private_now().await {
            Ok(false) => {}
            Ok(true) => {
                self.turn_private("the desktop is private now");
                return;
            }
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot read the privacy state for presence");
                return;
            }
        }
        let Some(current) = self.runs.get_mut(&game) else {
            return;
        };
        if current.silenced {
            return;
        }
        if !current.sent {
            current.sent = true;
            set_presence_sent(cloud.pool(), run.session_id, true).await;
        }
        let result = cloud.api::<PresenceAck, _>(&request, Some(&body)).await;
        let (outcome, ack) = answer(result, self.timing.default_retry);
        match outcome {
            Answer::Done => {
                if ack.is_some_and(|ack| ack.visibility == protocol::Visibility::Private) {
                    // The server already knows that the user is private.
                    self.turn_private("the server stored the presence as private");
                }
            }
            Answer::Limited(wait) => self.limited(wait),
            Answer::NotMapped => {
                self.not_mapped(cloud, run.account, game).await;
            }
            Answer::Refused(status) => {
                tracing::warn!(status, %game, "the server refused the presence; the run sends no more");
                self.silence(game, "refused");
            }
            Answer::Skipped => {
                tracing::debug!(%game, "the presence call got no usable answer; the next heartbeat tries again");
            }
            Answer::AccountGone => self.drop_account(),
        }
    }

    fn silence(&mut self, game: GameId, why: &str) {
        if let Some(run) = self.runs.get_mut(&game) {
            run.silenced = true;
            tracing::debug!(%game, reason = why, "a run sends no more presence");
        }
    }

    fn limited(&mut self, wait: Duration) {
        tracing::info!(
            wait_s = wait.as_secs(),
            "the server limits presence calls; waiting"
        );
        self.wait_until = Some(Instant::now() + wait);
    }

    /// `409 games.not_mapped`: as the session upsert, the mapping goes and `game.resolve` is
    /// queued. The run stays.
    async fn not_mapped(&self, cloud: &Cloud, account: CloudAccountId, game: GameId) {
        let now = db::now();
        let result = crate::games::write_tx(cloud.pool(), async |conn| {
            if mapping::clear(conn, account, game).await? {
                tracing::info!(game_id = %game, "the server lost the game's mapping; resolving it again");
            }
            // Only for the current account: a forgotten one has no rows any more.
            if accounts::current(&mut *conn)
                .await?
                .is_some_and(|current| current.id == account)
            {
                outbox::enqueue(conn, account, OutboxKind::GameResolve, game.as_uuid(), now)
                    .await?;
            }
            Ok(())
        })
        .await;
        match result {
            Ok(()) => cloud.events().outbox_written(),
            Err(error) => {
                tracing::warn!(code = %error.code(), "cannot queue the game's resolve after presence");
            }
        }
    }

    /// Sends the waiting `DELETE`s, unless a `429` wait runs.
    async fn flush_deletes(&mut self, cloud: &Cloud) {
        let stale = self.timing.stale;
        self.deletes.retain(|delete| delete.since.elapsed() < stale);
        while let Some(delete) = self.deletes.first().copied() {
            if self.waiting() {
                return;
            }
            if self.account_ok(cloud, delete.account).await.is_none() {
                return;
            }
            self.bucket.take().await;
            let path = presence_path(delete.game);
            let result = cloud.api_empty(Method::DELETE, &path).await;
            // Removed only after the call: a shutdown in the middle sends it again.
            self.deletes.remove(0);
            let outcome = answer(result, self.timing.default_retry).0;
            if !matches!(outcome, Answer::Limited(_)) {
                set_presence_sent(cloud.pool(), delete.session, false).await;
            }
            match outcome {
                Answer::Limited(wait) => {
                    self.deletes.insert(0, delete);
                    self.limited(wait);
                    return;
                }
                Answer::AccountGone => {
                    self.drop_account();
                    return;
                }
                Answer::Done => {
                    tracing::debug!(game = %delete.game, "presence ended");
                }
                Answer::NotMapped | Answer::Refused(_) | Answer::Skipped => {
                    tracing::debug!(game = %delete.game, "the presence DELETE failed; not repeated");
                }
            }
        }
    }

    /// The shutdown: the `DELETE`s of the runs that sent a `PUT` and of the waiting ones, at the
    /// same time, within [`PresenceTiming::shutdown`].
    async fn shutdown(&mut self, cloud: &Cloud) {
        let deadline = Instant::now() + self.timing.shutdown;
        let mut games: Vec<(GameId, CloudAccountId, SessionId)> = self
            .deletes
            .drain(..)
            .map(|delete| (delete.game, delete.account, delete.session))
            .collect();
        games.extend(
            self.runs
                .iter()
                .filter(|(_, run)| run.sent && !run.silenced)
                .map(|(game, run)| (*game, run.account, run.session_id)),
        );
        self.runs.clear();
        let mut seen = HashSet::new();
        games.retain(|(game, _, _)| seen.insert(*game));
        if games.is_empty() || self.waiting() {
            return;
        }
        let Ok(Ok(Some(account))) = tokio::time::timeout_at(deadline, sending_account(cloud)).await
        else {
            return;
        };
        let mut calls = JoinSet::new();
        for (game, run_account, session) in games {
            if run_account != account.id {
                continue;
            }
            if !self.bucket.try_take() {
                tracing::debug!("no token left for the presence DELETEs of the shutdown");
                break;
            }
            let cloud = cloud.clone();
            calls.spawn(async move {
                let path = presence_path(game);
                if let Err(error) = cloud.api_empty(Method::DELETE, &path).await {
                    tracing::debug!(?error, %game, "a presence DELETE of the shutdown failed");
                }
                set_presence_sent(cloud.pool(), session, false).await;
            });
        }
        if tokio::time::timeout_at(deadline, calls.join_all())
            .await
            .is_err()
        {
            tracing::info!("the presence DELETEs of the shutdown ran out of time");
        }
    }
}

impl Cloud {
    fn upgrade_presence(inner: &Weak<super::service::Inner>) -> Option<Self> {
        inner.upgrade().map(Self::from_inner)
    }
}

/// The task: see the module documentation. Holds the service weakly, so that it never keeps the
/// core alive.
async fn presence_loop(
    inner: Weak<super::service::Inner>,
    mut events: broadcast::Receiver<CoreEvent>,
    mut stop: oneshot::Receiver<()>,
    recovery: Option<Recovery>,
    timing: PresenceTiming,
) {
    let mut state = Presence::new(timing);
    if let Some(recovery) = recovery
        && let Some(cloud) = Cloud::upgrade_presence(&inner)
    {
        tokio::select! {
            biased;
            _ = &mut stop => {
                state.shutdown(&cloud).await;
                return;
            }
            () = state.recover(&cloud, recovery) => {}
        }
    }
    loop {
        let never = Instant::now() + Duration::from_secs(365 * 24 * 3600);
        let wake = state.next_wake();
        let step = tokio::select! {
            biased;
            _ = &mut stop => {
                if let Some(cloud) = Cloud::upgrade_presence(&inner) {
                    state.shutdown(&cloud).await;
                }
                return;
            }
            event = events.recv() => match event {
                Ok(event) => Step::Event(event),
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the presence task missed core events; reading the running sessions");
                    Step::Resync
                }
                Err(RecvError::Closed) => return,
            },
            () = tokio::time::sleep_until(wake.unwrap_or(never)), if wake.is_some() => Step::Tick,
        };
        let Some(cloud) = Cloud::upgrade_presence(&inner) else {
            return;
        };
        tokio::select! {
            biased;
            _ = &mut stop => {
                // A call in progress is dropped; its run or its `DELETE` is still in the state.
                state.shutdown(&cloud).await;
                return;
            }
            () = state.handle(&cloud, step) => {}
        }
    }
}
