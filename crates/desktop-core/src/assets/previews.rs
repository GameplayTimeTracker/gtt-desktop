//! The queue of the SteamGridDB previews ([ADR 0100] § 1): which preview runs next, who waits for
//! it, and what a cancel does. What a preview is and where it comes from is the
//! [`Loader`]'s part ([`super::remote`]).
//!
//! - **The newest first.** At most [`MAX_RUNNING`] previews work at once. The ones that were asked
//!   for last go first, because they are the rows that the user looks at now.
//! - **In steps.** A preview runs without a call first: the asset lists in memory and the disk
//!   cache may have everything. When it needs a call, it goes back to the queue until the source's
//!   [`Pace`] gives it one. So a preview that waits for the pace holds no place, and one from the
//!   cache never waits behind it.
//! - **Once.** The same preview asked again joins the one that waits or runs.
//! - **Cancel.** A request number stands for one search or one dialog of the page. A cancel
//!   answers its previews with [`SgdbPreview::Cancelled`], drops what waits and aborts what runs,
//!   unless another request wants the same preview. A cancel can arrive before a preview of its
//!   request, so the last [`MAX_CANCELLED`] numbers are kept for [`CANCELLED_FOR`].
//! - **Bounded.** At most [`MAX_ASKED`] previews are asked for at once, whatever the page does. One
//!   more cancels the oldest that waits.
//!
//! [ADR 0100]: ../../../../docs/decisions/0100-sgdb-previews-the-image-cache-and-picked-images.md

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use sgdb::SgdbError;
use tokio::sync::oneshot;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::pace::{LONG_PAUSE, Pace};
use super::remote::Via;
use crate::assets::ImageKind;
use crate::error::{CoreError, CoreResult};

/// The most previews that work at once.
pub(super) const MAX_RUNNING: usize = 4;

/// The most previews that are asked for at once.
pub(super) const MAX_ASKED: usize = 200;

/// The cancelled request numbers that are kept.
pub(super) const MAX_CANCELLED: usize = 64;

/// How long a cancelled request number is kept.
pub(super) const CANCELLED_FOR: Duration = Duration::from_secs(60);

/// How often a source may refuse one preview before the preview fails.
const MAX_REFUSALS: u8 = 3;

/// The most steps of one preview. It needs far fewer: this only ends a loop that a bug makes.
const MAX_STEPS: u8 = 24;

/// What a preview command answers. In JSON: `{ "outcome": "ready", "url": "data:…", "width": 96,
/// "height": 96 }`, `{ "outcome": "none" }` or `{ "outcome": "cancelled" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SgdbPreview {
    /// The small picture: a PNG that the core made.
    Ready {
        /// A `data:image/png;base64,` URL.
        url: String,
        width: u32,
        height: u32,
    },
    /// SteamGridDB has no such image.
    None,
    /// The request was cancelled, or newer previews took its place in a full queue.
    Cancelled,
}

/// Which preview: the best image of a kind, or one asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PreviewKey {
    pub(super) sgdb_id: u64,
    pub(super) kind: ImageKind,
    /// `None`: the best one.
    pub(super) asset_id: Option<u64>,
}

/// What one step of a preview came to.
#[derive(Debug)]
pub(super) enum Step {
    /// The answer.
    Done(CoreResult<SgdbPreview>),
    /// It needs a call through this source.
    Call(Via),
    /// It goes on through this source, first without a call.
    Again(Via),
    /// The source refused the call. Its pace is paused; the preview tries again after that.
    Refused(Via),
}

/// Runs the steps of a preview.
pub(super) trait Loader: Clone + Send + Sync + 'static {
    /// The queue that the loader's previews are in.
    fn previews(&self) -> &Previews;

    /// The pace of a source.
    fn pace(&self, via: Via) -> &Pace;

    /// One step through `via`, or through the source that the loader picks when it is `None`.
    /// `call`: the step may make one call.
    fn step(
        &self,
        key: PreviewKey,
        via: Option<Via>,
        call: bool,
    ) -> impl Future<Output = Step> + Send;
}

/// An error that every asker of one preview gets.
#[derive(Debug, Clone)]
enum Failure {
    Sgdb(SgdbError),
    NoKey,
    Image(&'static str),
    Other(String),
}

impl From<CoreError> for Failure {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::Sgdb(error) => Self::Sgdb(error),
            CoreError::SgdbKeyMissing => Self::NoKey,
            CoreError::ImageRejected { reason } => Self::Image(reason),
            other => Self::Other(other.to_string()),
        }
    }
}

impl From<Failure> for CoreError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Sgdb(error) => Self::Sgdb(error),
            Failure::NoKey => Self::SgdbKeyMissing,
            Failure::Image(reason) => Self::ImageRejected { reason },
            Failure::Other(detail) => Self::Internal { detail },
        }
    }
}

type Answer = Result<SgdbPreview, Failure>;

struct Asker {
    request: u64,
    /// When it asked, as a count.
    order: u64,
    answer: oneshot::Sender<Answer>,
}

struct Job {
    id: u64,
    key: PreviewKey,
    /// The last time it was asked for, as a count: the highest goes first.
    order: u64,
    askers: Vec<Asker>,
    via: Option<Via>,
    /// It waits for a call, not only for a place.
    needs_call: bool,
    /// Its source was picked again because of a long pause: that happens once.
    picked_again: bool,
    running: Option<AbortHandle>,
    refusals: u8,
    steps: u8,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    /// The next ID or count.
    next: u64,
    cancelled: VecDeque<(u64, Instant)>,
    /// Starts the queue again when a pace has a call.
    timer: Option<AbortHandle>,
}

impl Queue {
    fn count(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn was_cancelled(&self, request: u64) -> bool {
        self.cancelled
            .iter()
            .any(|(number, at)| *number == request && at.elapsed() < CANCELLED_FOR)
    }

    /// Drops the askers that `gone` picks (with the answer "cancelled") and the jobs that nobody
    /// wants any more.
    fn drop_askers(&mut self, mut gone: impl FnMut(&Asker) -> bool) {
        for job in &mut self.jobs {
            for asker in job.askers.extract_if(.., |asker| gone(asker)) {
                // The asker may have stopped waiting.
                let _ = asker.answer.send(Ok(SgdbPreview::Cancelled));
            }
        }
        self.jobs.retain(|job| {
            if job.askers.is_empty()
                && let Some(running) = &job.running
            {
                running.abort();
            }
            !job.askers.is_empty()
        });
    }

    /// Makes room for one more asker.
    fn make_room(&mut self) {
        let asked: usize = self.jobs.iter().map(|job| job.askers.len()).sum();
        if asked < MAX_ASKED {
            return;
        }
        let oldest = |running: bool| {
            self.jobs
                .iter()
                .filter(|job| job.running.is_some() == running)
                .flat_map(|job| &job.askers)
                .map(|asker| asker.order)
                .min()
        };
        if let Some(oldest) = oldest(false).or_else(|| oldest(true)) {
            self.drop_askers(|asker| asker.order == oldest);
        }
    }
}

/// The queue.
#[derive(Default)]
pub(super) struct Previews {
    queue: Mutex<Queue>,
}

impl Previews {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.lock().jobs.len()
    }

    #[cfg(test)]
    pub(super) fn cancelled_len(&self) -> usize {
        self.lock().cancelled.len()
    }
}

/// Asks for a preview and waits for its answer.
///
/// # Errors
///
/// The error of the last source.
pub(super) async fn ask<L: Loader>(
    loader: &L,
    request: u64,
    key: PreviewKey,
) -> CoreResult<SgdbPreview> {
    let answer = {
        let mut queue = loader.previews().lock();
        if queue.was_cancelled(request) {
            return Ok(SgdbPreview::Cancelled);
        }
        queue.drop_askers(|asker| asker.answer.is_closed());
        queue.make_room();
        let (send, answer) = oneshot::channel();
        let order = queue.count();
        let asker = Asker {
            request,
            order,
            answer: send,
        };
        if let Some(job) = queue.jobs.iter_mut().find(|job| job.key == key) {
            job.order = order;
            job.askers.push(asker);
        } else {
            let id = queue.count();
            queue.jobs.push(Job {
                id,
                key,
                order,
                askers: vec![asker],
                via: None,
                needs_call: false,
                picked_again: false,
                running: None,
                refusals: 0,
                steps: 0,
            });
        }
        answer
    };
    run_next(loader);
    match answer.await {
        Ok(answer) => answer.map_err(CoreError::from),
        // The queue always answers; this is a core that shuts down.
        Err(_) => Ok(SgdbPreview::Cancelled),
    }
}

/// Cancels a request: what waits is dropped and what runs is aborted.
pub(super) fn cancel<L: Loader>(loader: &L, request: u64) {
    {
        let mut queue = loader.previews().lock();
        queue
            .cancelled
            .retain(|(number, at)| *number != request && at.elapsed() < CANCELLED_FOR);
        if queue.cancelled.len() >= MAX_CANCELLED {
            queue.cancelled.pop_front();
        }
        queue.cancelled.push_back((request, Instant::now()));
        queue.drop_askers(|asker| asker.request == request);
    }
    run_next(loader);
}

/// Starts the newest previews that can start, and sets the timer for the ones that wait for a
/// pace.
fn run_next<L: Loader>(loader: &L) {
    let mut queue = loader.previews().lock();
    let mut order: Vec<(u64, usize)> = queue
        .jobs
        .iter()
        .enumerate()
        .filter(|(_, job)| job.running.is_none())
        .map(|(at, job)| (job.order, at))
        .collect();
    order.sort_unstable_by(|a, b| b.cmp(a));
    let mut running = queue.jobs.len() - order.len();
    let mut waiting = [false; Via::ALL.len()];
    for (_, at) in order {
        if running >= MAX_RUNNING {
            break;
        }
        let job = &mut queue.jobs[at];
        if let Some(via) = job.via.filter(|_| job.needs_call) {
            let blocked = &mut waiting[via as usize];
            if *blocked || !loader.pace(via).try_preview() {
                if job.picked_again || loader.pace(via).wait() <= LONG_PAUSE {
                    *blocked = true;
                    continue;
                }
                // The source refused calls after this preview picked it: there may be another.
                job.picked_again = true;
                (job.via, job.needs_call) = (None, false);
            }
        }
        job.steps += 1;
        let task = tokio::spawn(run_step(
            loader.clone(),
            job.id,
            job.key,
            job.via,
            job.needs_call,
        ));
        job.running = Some(task.abort_handle());
        running += 1;
    }
    if running >= MAX_RUNNING {
        // The end of a running one comes back here, so no preview waits for a pace alone.
        waiting = [false; Via::ALL.len()];
    }
    let again = Via::ALL
        .into_iter()
        .filter_map(|via| {
            let waits = waiting[via as usize];
            let again = loader.pace(via).preview_waits(waits);
            waits.then_some(again)
        })
        .min();
    if let Some(timer) = queue.timer.take() {
        timer.abort();
    }
    if let Some(again) = again {
        let loader = loader.clone();
        let timer = tokio::spawn(async move {
            tokio::time::sleep(again).await;
            run_next(&loader);
        });
        queue.timer = Some(timer.abort_handle());
    }
}

async fn run_step<L: Loader>(loader: L, id: u64, key: PreviewKey, via: Option<Via>, call: bool) {
    let panicked = OnPanic {
        loader: &loader,
        id,
    };
    let step = loader.step(key, via, call).await;
    std::mem::forget(panicked);
    end_step(&loader, id, step);
}

/// Frees the place of a step that panicked. A step that is aborted has no job any more, and at
/// the end of the runtime nothing may be started, so both do nothing.
struct OnPanic<'a, L: Loader> {
    loader: &'a L,
    id: u64,
}

impl<L: Loader> Drop for OnPanic<'_, L> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let error = CoreError::Internal {
                detail: "a preview panicked".to_owned(),
            };
            end_step(self.loader, self.id, Step::Done(Err(error)));
        }
    }
}

/// Takes the result of a step: the answer, or the job goes back to the queue.
fn end_step<L: Loader>(loader: &L, id: u64, step: Step) {
    {
        let mut queue = loader.previews().lock();
        // Cancelled in the meantime.
        let Some(at) = queue.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        let job = &mut queue.jobs[at];
        job.running = None;
        let done = match step {
            Step::Done(answer) => Some(answer),
            _ if job.steps >= MAX_STEPS => Some(Err(CoreError::Internal {
                detail: "a preview did not come to an end".to_owned(),
            })),
            Step::Call(via) => {
                (job.via, job.needs_call) = (Some(via), true);
                None
            }
            Step::Again(via) => {
                (job.via, job.needs_call) = (Some(via), false);
                None
            }
            Step::Refused(via) => {
                (job.via, job.needs_call) = (Some(via), true);
                job.refusals += 1;
                (job.refusals >= MAX_REFUSALS)
                    .then_some(Err(SgdbError::RateLimited { retry_after: None }.into()))
            }
        };
        if let Some(answer) = done {
            let answer = answer.map_err(Failure::from);
            for asker in queue.jobs.swap_remove(at).askers {
                let _ = asker.answer.send(answer.clone());
            }
        }
    }
    run_next(loader);
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::*;
    use crate::assets::pace::{PROXY_BURST, PROXY_INTERVAL};

    /// What a fake preview does.
    #[derive(Clone, Copy)]
    enum Does {
        /// Is in the cache.
        Cached,
        /// Makes one call that takes a second.
        Loads,
        /// Its call is refused this many times, with a `Retry-After` of 30 s.
        Refused(u8),
        Panics,
    }

    #[derive(Default)]
    struct State {
        does: HashMap<u64, Does>,
        /// The SGDB IDs whose call started, with the time since the start.
        calls: Vec<(u64, Duration)>,
        /// The calls that ran to their end.
        ended: usize,
        working: usize,
        most_working: usize,
    }

    struct Shared {
        previews: Previews,
        proxy: Pace,
        key: Pace,
        start: Instant,
        state: Mutex<State>,
    }

    #[derive(Clone)]
    struct Fake(Arc<Shared>);

    impl Fake {
        fn new() -> Self {
            Self(Arc::new(Shared {
                previews: Previews::default(),
                proxy: Pace::proxy(),
                key: Pace::key(),
                start: Instant::now(),
                state: Mutex::default(),
            }))
        }

        fn state(&self) -> MutexGuard<'_, State> {
            self.0.state.lock().expect("state")
        }

        fn does(&self, id: u64, does: Does) {
            self.state().does.insert(id, does);
        }

        fn calls(&self) -> Vec<u64> {
            self.state().calls.iter().map(|(id, _)| *id).collect()
        }

        fn ask(&self, request: u64, id: u64) -> tokio::task::JoinHandle<CoreResult<SgdbPreview>> {
            let fake = self.clone();
            tokio::spawn(async move { ask(&fake, request, key(id)).await })
        }
    }

    /// Counts a call that works, until it ends or is aborted.
    struct Working(Fake);

    impl Drop for Working {
        fn drop(&mut self) {
            self.0.state().working -= 1;
        }
    }

    impl Loader for Fake {
        fn previews(&self) -> &Previews {
            &self.0.previews
        }

        fn pace(&self, via: Via) -> &Pace {
            match via {
                Via::Proxy => &self.0.proxy,
                Via::Key => &self.0.key,
            }
        }

        async fn step(&self, key: PreviewKey, via: Option<Via>, call: bool) -> Step {
            let id = key.sgdb_id;
            let does = self.state().does.get(&id).copied().unwrap_or(Does::Loads);
            match does {
                Does::Cached => return Step::Done(Ok(picture(id))),
                Does::Panics => panic!("a preview that panics"),
                _ if !call => return Step::Call(via.unwrap_or(Via::Proxy)),
                Does::Loads | Does::Refused(_) => {}
            }
            let _working = {
                let mut state = self.state();
                state.calls.push((id, self.0.start.elapsed()));
                state.working += 1;
                state.most_working = state.most_working.max(state.working);
                Working(self.clone())
            };
            if let Does::Refused(times @ 1..) = does {
                self.does(id, Does::Refused(times - 1));
                self.pace(Via::Proxy).pause(Some(Duration::from_secs(30)));
                return Step::Refused(Via::Proxy);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.state().ended += 1;
            Step::Done(Ok(picture(id)))
        }
    }

    fn key(id: u64) -> PreviewKey {
        PreviewKey {
            sgdb_id: id,
            kind: ImageKind::Icon,
            asset_id: None,
        }
    }

    fn picture(id: u64) -> SgdbPreview {
        SgdbPreview::Ready {
            url: format!("data:{id}"),
            width: 1,
            height: 1,
        }
    }

    /// Lets every task run that can.
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn four_at_once_the_newest_first_in_the_pace_of_the_proxy() {
        let fake = Fake::new();
        let mut asked = Vec::new();
        for id in 1..=12 {
            asked.push(fake.ask(1, id));
            settle().await;
        }
        assert_eq!(fake.calls(), [1, 2, 3, 4], "the first four start at once");
        for (id, task) in (1..).zip(asked) {
            assert_eq!(task.await.expect("join").expect("answer"), picture(id));
        }
        assert_eq!(fake.calls(), [1, 2, 3, 4, 12, 11, 10, 9, 8, 7, 6, 5]);
        let state = fake.state();
        assert_eq!(state.most_working, MAX_RUNNING);
        // The burst, and then one call an interval.
        let burst = PROXY_BURST as usize;
        assert!(state.calls[burst - 1].1 < PROXY_INTERVAL);
        for pair in state.calls[burst - 1..].windows(2) {
            assert!(
                pair[1].1 - pair[0].1 >= Duration::from_millis(1000),
                "{pair:?}"
            );
        }
        assert_eq!(state.calls[11].1, PROXY_INTERVAL * 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cached_preview_does_not_wait_for_the_pace() {
        let fake = Fake::new();
        fake.pace(Via::Proxy).pause(Some(Duration::from_secs(600)));
        let waiting: Vec<_> = (1..=10).map(|id| fake.ask(1, id)).collect();
        settle().await;
        fake.does(99, Does::Cached);
        let start = Instant::now();
        assert_eq!(
            fake.ask(1, 99).await.expect("join").expect("answer"),
            picture(99)
        );
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(fake.calls().is_empty());
        for task in waiting {
            task.await.expect("join").expect("after the pause");
        }
        assert!(start.elapsed() >= Duration::from_secs(600));
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_preview_asked_again_runs_once() {
        let fake = Fake::new();
        let first = fake.ask(1, 5);
        settle().await;
        let others: Vec<_> = (2..6).map(|request| fake.ask(request, 5)).collect();
        settle().await;
        // One of them stops; the others still get the picture.
        cancel(&fake, 1);
        assert_eq!(
            first.await.expect("join").expect("answer"),
            SgdbPreview::Cancelled
        );
        for task in others {
            assert_eq!(task.await.expect("join").expect("answer"), picture(5));
        }
        assert_eq!(fake.calls(), [5]);
        assert_eq!(fake.state().ended, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancel_drops_what_waits_and_aborts_what_runs() {
        let fake = Fake::new();
        let old: Vec<_> = (1..=10).map(|id| fake.ask(1, id)).collect();
        settle().await;
        let start = Instant::now();
        cancel(&fake, 1);
        for task in old {
            assert_eq!(
                task.await.expect("join").expect("answer"),
                SgdbPreview::Cancelled
            );
        }
        settle().await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(fake.calls().len(), 4);
        assert_eq!(fake.state().ended, 0, "the running calls were aborted");
        assert_eq!(fake.state().working, 0);
        assert_eq!(fake.0.previews.len(), 0);
        // Their places are free.
        let new: Vec<_> = (21..=24).map(|id| fake.ask(2, id)).collect();
        for task in new {
            task.await.expect("join").expect("answer");
        }
        assert_eq!(start.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancel_that_comes_first_still_counts_for_a_while() {
        let fake = Fake::new();
        cancel(&fake, 7);
        let answer = ask(&fake, 7, key(1)).await.expect("answer");
        assert_eq!(answer, SgdbPreview::Cancelled);
        assert!(fake.calls().is_empty());
        // The numbers do not pile up, whatever the page sends.
        for request in 1000..5000 {
            cancel(&fake, request);
        }
        assert_eq!(fake.0.previews.cancelled_len(), MAX_CANCELLED);
        cancel(&fake, 8);
        tokio::time::sleep(CANCELLED_FOR).await;
        let answer = ask(&fake, 8, key(1)).await.expect("answer");
        assert_eq!(answer, picture(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_holds_every_waiting_preview() {
        let fake = Fake::new();
        fake.does(1, Does::Refused(1));
        let first = fake.ask(1, 1);
        settle().await;
        let others: Vec<_> = (2..=4).map(|id| fake.ask(1, id)).collect();
        settle().await;
        assert_eq!(fake.calls(), [1]);
        assert_eq!(first.await.expect("join").expect("answer"), picture(1));
        for task in others {
            task.await.expect("join").expect("answer");
        }
        let state = fake.state();
        assert_eq!(
            state.calls.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [1, 4, 3, 2, 1],
            "the refused one tries again in its turn"
        );
        assert_eq!(state.calls[1].1, Duration::from_secs(30));
        // No burst after the pause.
        assert_eq!(state.calls[2].1, Duration::from_secs(30) + PROXY_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn a_preview_that_is_refused_again_and_again_fails() {
        let fake = Fake::new();
        fake.does(1, Does::Refused(200));
        let error = ask(&fake, 1, key(1)).await.expect_err("refused");
        assert_eq!(error.code(), "sgdb.rate_limited");
        assert_eq!(fake.calls().len(), usize::from(MAX_REFUSALS));
    }

    #[tokio::test(start_paused = true)]
    async fn the_queue_is_bounded_and_drops_the_oldest() {
        let fake = Fake::new();
        fake.pace(Via::Proxy).pause(Some(Duration::from_secs(3000)));
        let mut asked = Vec::new();
        for id in 1..=1000 {
            asked.push(fake.ask(1, id));
        }
        // The same one in a loop is bounded too.
        for _ in 0..1000 {
            asked.push(fake.ask(2, 5000));
        }
        for _ in 0..50 {
            settle().await;
        }
        assert!(fake.0.previews.len() <= MAX_ASKED);
        let answered = asked.iter().filter(|task| task.is_finished()).count();
        assert_eq!(answered, 2000 - MAX_ASKED);
        assert!(!asked[1999].is_finished());
        cancel(&fake, 1);
        cancel(&fake, 2);
        for task in asked {
            assert_eq!(
                task.await.expect("join").expect("answer"),
                SgdbPreview::Cancelled
            );
        }
        assert!(fake.calls().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_that_stops_waiting_leaves_the_queue() {
        let fake = Fake::new();
        fake.pace(Via::Proxy).pause(Some(Duration::from_secs(600)));
        let gone = fake.ask(1, 1);
        settle().await;
        gone.abort();
        let _ = gone.await;
        fake.does(2, Does::Cached);
        ask(&fake, 1, key(2)).await.expect("answer");
        assert_eq!(fake.0.previews.len(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_frees_the_place() {
        let fake = Fake::new();
        for id in 1..=8 {
            fake.does(id, Does::Panics);
            let error = ask(&fake, 1, key(id)).await.expect_err("panics");
            assert_eq!(error.code(), "internal.unexpected");
        }
        assert_eq!(ask(&fake, 1, key(9)).await.expect("answer"), picture(9));
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_does_not_starve_behind_the_previews() {
        let fake = Fake::new();
        let previews: Vec<_> = (1..=60).map(|id| fake.ask(1, id)).collect();
        // The burst is gone, and the previews wait for each call.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let start = Instant::now();
        for _ in 0..4 {
            fake.pace(Via::Proxy)
                .take(Duration::from_secs(15))
                .await
                .expect("a call");
        }
        assert!(
            start.elapsed() <= PROXY_INTERVAL * 8,
            "{:?}",
            start.elapsed()
        );
        assert!(previews.iter().any(|task| !task.is_finished()));
        cancel(&fake, 1);
    }
}
