//! The pace of the calls to one SteamGridDB source ([ADR 0100] § 1).
//!
//! - **The proxy** gives a user 10 upstream calls at once and then one every 2 s ([ADR 0046]). A
//!   refused call costs that limit too, so the core stays a little below it ([`Pace::proxy`]).
//!   Only a call that the server cannot answer from its own cache counts there. The core cannot
//!   see that, so it counts every call.
//! - **The user's own key** has no known limit: its calls wait only after a refusal
//!   ([`Pace::key`]).
//! - After a refusal nothing calls before `Retry-After` ([`Pace::pause_of`]), and then one call at a
//!   time in the normal pace, not a new burst.
//!
//! **Turns.** Two kinds of callers share a pace: the previews, which the scheduler starts when a
//! call is free ([`Pace::try_preview`]), and all other calls (a refresh, a search, a choice, the
//! images of a new game), which wait in line ([`Pace::take`]). When both wait, they take turns, so
//! a refresh waits for one preview at most and the images of a long import do not stop the
//! previews.
//!
//! **Another account** ([`Pace::follow`]): the proxy's calls and pauses belong to one pairing. The
//! next one starts with a full bucket.
//!
//! The bucket is kept as one time (`full_at`): each call moves it by one interval, and a call may
//! start while it is less than a full bucket ahead of now.
//!
//! [ADR 0046]: ../../../../docs/decisions/0046-sgdb-proxy-search-and-game-lookup-in-m6.md
//! [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// The calls through the proxy that may start at once: 2 below the server's burst of 10.
pub(super) const PROXY_BURST: u32 = 8;

/// The time between two calls through the proxy after that: the server gives one every 2 s.
pub(super) const PROXY_INTERVAL: Duration = Duration::from_millis(2100);

/// The pause after a refusal without a `Retry-After`.
pub(super) const DEFAULT_PAUSE: Duration = Duration::from_secs(10);

/// A pause that is longer than this sends the callers to another source, if there is one.
pub(super) const LONG_PAUSE: Duration = Duration::from_secs(5);

/// The most calls that wait in line; one more is refused at once.
pub(super) const MAX_IN_LINE: usize = 64;

/// The pace of one source.
#[derive(Debug)]
pub(super) struct Pace {
    interval: Duration,
    /// How far `full_at` may be ahead of now: `(burst - 1) * interval`.
    slack: Duration,
    state: Mutex<State>,
    /// The line of [`take`](Self::take): first come, first served.
    line: tokio::sync::Mutex<()>,
    /// Wakes the first in line when a preview took its turn.
    changed: Notify,
}

#[derive(Debug)]
struct State {
    /// When the bucket is full again.
    full_at: Instant,
    in_line: usize,
    /// Whether a preview waits for nothing but this pace.
    preview_waits: bool,
    /// Whose turn it is when both wait.
    preview_next: bool,
    /// The pairing whose server this is the pace of ([`Pace::follow`]). Always 0 for the key.
    pairing: u64,
}

impl Pace {
    /// The pace of the server's proxy.
    pub(super) fn proxy() -> Self {
        Self::new(PROXY_INTERVAL, PROXY_BURST)
    }

    /// The pace of the user's own key: no limit but the pauses.
    pub(super) fn key() -> Self {
        Self::new(Duration::ZERO, 1)
    }

    fn new(interval: Duration, burst: u32) -> Self {
        Self {
            interval,
            slack: interval * (burst - 1),
            state: Mutex::new(State {
                full_at: Instant::now(),
                in_line: 0,
                preview_waits: false,
                preview_next: false,
                pairing: 0,
            }),
            line: tokio::sync::Mutex::default(),
            changed: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_of(&self, state: &State) -> Duration {
        state
            .full_at
            .saturating_duration_since(Instant::now())
            .saturating_sub(self.slack)
    }

    fn spend(&self, state: &mut State) {
        state.full_at = state.full_at.max(Instant::now()) + self.interval;
    }

    /// The time until the next call may start: zero when one may start now.
    pub(super) fn wait(&self) -> Duration {
        self.wait_of(&self.state())
    }

    /// A refusal: no call starts before `retry_after` ([`DEFAULT_PAUSE`] when the source gave
    /// none), and the bucket is empty then. Does nothing when the server of `pairing` is no longer
    /// the one that is asked: what an old server said last does not hold up the new one.
    pub(super) fn pause_of(&self, pairing: u64, retry_after: Option<Duration>) {
        let mut state = self.state();
        if state.pairing == pairing {
            let until = Instant::now() + retry_after.unwrap_or(DEFAULT_PAUSE);
            state.full_at = state.full_at.max(until + self.slack);
        }
    }

    /// [`pause_of`](Self::pause_of) the pairing that is asked now.
    #[cfg(test)]
    pub(super) fn pause(&self, retry_after: Option<Duration>) {
        let pairing = self.state().pairing;
        self.pause_of(pairing, retry_after);
    }

    /// Forgets every call and pause: another key has a limit of its own.
    pub(super) fn reset(&self) {
        self.state().full_at = Instant::now();
        self.changed.notify_waiters();
    }

    /// [`reset`](Self::reset) when the account was paired again or forgotten since the last call:
    /// `pairing` counts that. An older number than the last one comes from a slow caller.
    pub(super) fn follow(&self, pairing: u64) {
        {
            let mut state = self.state();
            if pairing <= state.pairing {
                return;
            }
            state.pairing = pairing;
            state.full_at = Instant::now();
        }
        self.changed.notify_waiters();
    }

    /// Takes a call for a preview, if one may start now and it is a preview's turn.
    pub(super) fn try_preview(&self) -> bool {
        {
            let mut state = self.state();
            if !self.wait_of(&state).is_zero() || (state.in_line > 0 && !state.preview_next) {
                return false;
            }
            state.preview_next = false;
            self.spend(&mut state);
        }
        self.changed.notify_waiters();
        true
    }

    /// Says whether a preview waits for this pace. Returns when to try again: never zero, also
    /// when it only waits for its turn.
    pub(super) fn preview_waits(&self, waits: bool) -> Duration {
        let mut state = self.state();
        state.preview_waits = waits;
        let wait = self.wait_of(&state);
        if wait.is_zero() {
            // The first in line takes this call, and the next one is a preview's.
            self.interval.max(Duration::from_millis(50))
        } else {
            wait
        }
    }

    /// Takes a call without waiting, if one may start now and nobody waits.
    pub(super) fn try_take(&self) -> bool {
        let mut state = self.state();
        if state.in_line > 0
            || !self.wait_of(&state).is_zero()
            || (state.preview_waits && state.preview_next)
        {
            return false;
        }
        state.preview_next = true;
        self.spend(&mut state);
        true
    }

    /// Waits in line for a call.
    ///
    /// # Errors
    ///
    /// The time until the next call may start, when that is more than `most` (the source refused
    /// a call and asked for a long pause) or when the line is full. Nothing was taken.
    pub(super) async fn take(&self, most: Duration) -> Result<(), Duration> {
        let _in_line = InLine::join(self)?;
        let _first = self.line.lock().await;
        let mut gave_way = false;
        loop {
            let changed = self.changed.notified();
            let wait = {
                let mut state = self.state();
                let wait = self.wait_of(&state);
                if wait.is_zero() {
                    // One preview at most goes first.
                    if gave_way || !(state.preview_waits && state.preview_next) {
                        state.preview_next = true;
                        self.spend(&mut state);
                        return Ok(());
                    }
                    gave_way = true;
                    self.interval
                } else if wait > most {
                    return Err(wait);
                } else {
                    wait
                }
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = changed => {}
            }
        }
    }
}

/// A place in the line of [`Pace::take`], given up when the caller stops waiting.
struct InLine<'a>(&'a Pace);

impl<'a> InLine<'a> {
    fn join(pace: &'a Pace) -> Result<Self, Duration> {
        let mut state = pace.state();
        if state.in_line >= MAX_IN_LINE {
            return Err(pace.wait_of(&state).max(DEFAULT_PAUSE));
        }
        state.in_line += 1;
        drop(state);
        Ok(Self(pace))
    }
}

impl Drop for InLine<'_> {
    fn drop(&mut self) {
        self.0.state().in_line -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_burst_and_then_one_call_an_interval() {
        let pace = Pace::proxy();
        let start = Instant::now();
        for _ in 0..PROXY_BURST {
            pace.take(Duration::MAX).await.expect("burst");
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(!pace.try_take() && !pace.try_preview());
        for n in 1..=3 {
            pace.take(Duration::MAX).await.expect("next");
            assert_eq!(start.elapsed().as_millis(), 2100 * n);
        }
        // Any 60 s hold no more calls than the server allows: its burst and one every 2 s.
        tokio::time::sleep(Duration::from_secs(3600)).await;
        let start = Instant::now();
        let mut calls = 0;
        while start.elapsed() < Duration::from_secs(60) {
            pace.take(Duration::MAX).await.expect("call");
            calls += 1;
        }
        assert!(calls <= 10 + 30, "{calls}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_holds_everything_and_leaves_no_burst() {
        for pace in [Pace::proxy(), Pace::key()] {
            pace.pause(Some(Duration::from_secs(30)));
            assert!(!pace.try_take() && !pace.try_preview());
            assert_eq!(
                pace.take(Duration::from_secs(5)).await,
                Err(Duration::from_secs(30))
            );
            let start = Instant::now();
            pace.take(Duration::MAX).await.expect("after the pause");
            assert_eq!(start.elapsed(), Duration::from_secs(30));
            assert_eq!(pace.wait(), pace.interval);
            // A shorter pause does not end a longer one.
            pace.pause(Some(Duration::from_secs(60)));
            pace.pause(None);
            assert_eq!(pace.wait(), Duration::from_secs(60));
            pace.reset();
            assert!(pace.try_take());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn another_pairing_starts_anew_and_ignores_the_old_server() {
        let pace = std::sync::Arc::new(Pace::proxy());
        pace.pause_of(0, Some(Duration::from_secs(3600)));
        assert_eq!(pace.wait(), Duration::from_secs(3600));
        // The same pairing changes nothing.
        pace.follow(0);
        assert_eq!(pace.wait(), Duration::from_secs(3600));
        let waiting = tokio::spawn({
            let pace = pace.clone();
            async move { pace.take(Duration::MAX).await }
        });
        while pace.state().in_line == 0 {
            tokio::task::yield_now().await;
        }
        let start = Instant::now();
        pace.follow(2);
        waiting.await.expect("task").expect("goes on at once");
        assert_eq!(start.elapsed(), Duration::ZERO);
        // A late refusal of the old server, and a caller that still knows the old pairing.
        pace.pause_of(0, Some(Duration::from_secs(3600)));
        pace.follow(1);
        assert_eq!(pace.wait(), Duration::ZERO);
        pace.pause_of(2, Some(Duration::from_secs(30)));
        assert_eq!(pace.wait(), Duration::from_secs(30));
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_call_lets_one_preview_go_first_at_most() {
        let pace = Pace::proxy();
        for _ in 0..PROXY_BURST {
            assert!(pace.try_take());
        }
        // Previews wait too, and never stop to ask.
        let start = Instant::now();
        let mut order = Vec::new();
        for _ in 0..3 {
            let mut take = std::pin::pin!(pace.take(Duration::MAX));
            loop {
                let again = pace.preview_waits(true);
                tokio::select! {
                    biased;
                    result = &mut take => { result.expect("turn"); order.push('r'); break; }
                    () = tokio::time::sleep(again) => {
                        if pace.try_preview() { order.push('p'); }
                    }
                }
            }
        }
        assert_eq!(order.iter().filter(|c| **c == 'r').count(), 3);
        assert!(order.len() >= 5, "the previews go on too: {order:?}");
        assert!(
            !order.windows(2).any(|w| w == ['p', 'p']),
            "two previews before a waiting call: {order:?}"
        );
        assert!(
            start.elapsed() <= PROXY_INTERVAL * 7,
            "{:?}",
            start.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_line_is_bounded_and_a_dropped_caller_leaves_it() {
        let pace = std::sync::Arc::new(Pace::key());
        pace.pause(Some(Duration::from_secs(1000)));
        let waiting: Vec<_> = (0..MAX_IN_LINE)
            .map(|_| {
                let pace = pace.clone();
                tokio::spawn(async move { pace.take(Duration::MAX).await })
            })
            .collect();
        while pace.state().in_line < MAX_IN_LINE {
            tokio::task::yield_now().await;
        }
        assert!(pace.take(Duration::MAX).await.is_err());
        for task in waiting {
            task.abort();
            let _ = task.await;
        }
        assert_eq!(pace.state().in_line, 0);
        pace.take(Duration::MAX).await.expect("a free line");
    }
}
