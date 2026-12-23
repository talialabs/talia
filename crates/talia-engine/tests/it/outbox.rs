//! An outbox in memory. Of one thread, one effect of a lane runs at a time.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::*;
use talia_prims::{Clock, ManualClock};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug)]
pub struct Row {
    pub effect: PendingEffect,
    pub status: Status,
    pub attempts: u32,
    pub due: i64,
    pub error: Option<String>,
    cancelled: CancellationToken,
}

/// Calls that fail before the outbox works again.
#[derive(Default)]
struct Faults {
    claims: usize,
    claim_panics: usize,
    settlements: usize,
}

#[derive(Default)]
struct State {
    rows: Vec<Row>,
    /// Held up by an effect of another lane.
    blocked: Vec<ThreadId>,
    faults: Faults,
    /// What the claims left out, without repeats.
    filters: Vec<DelegateFilter>,
    resends: Vec<(String, bool)>,
    /// The claims whose cancellation token the real outbox would still hold.
    armed: BTreeSet<String>,
}

#[derive(Clone)]
pub struct FakeOutbox {
    clock: ManualClock,
    state: Arc<Mutex<State>>,
    added: Arc<Notify>,
}

fn broken(what: &str) -> SinkError {
    SinkError::Write {
        event_count: 0,
        cause: Some(cause(what)),
    }
}

impl FakeOutbox {
    pub fn new(clock: &ManualClock) -> Self {
        Self {
            clock: clock.clone(),
            state: Arc::default(),
            added: Arc::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn add(&self, name: &str, thread: &str, request: EffectRequest) {
        self.add_silently(name, thread, request);
        self.added.notify_waiters();
    }

    /// As when the notification got lost.
    pub fn add_silently(&self, name: &str, thread: &str, request: EffectRequest) {
        self.state().rows.push(Row {
            effect: PendingEffect {
                id: name.into(),
                command_id: id("c"),
                thread_id: id(thread),
                request,
                available_at: None,
            },
            status: Status::Pending,
            attempts: 0,
            due: self.clock.now_millis(),
            error: None,
            cancelled: CancellationToken::new(),
        });
    }

    /// What a command does that cancels the effect.
    pub fn cancel(&self, name: &str) {
        self.with(name, |row| {
            row.status = Status::Cancelled;
            row.cancelled.cancel();
        });
    }

    /// The effect is cancelled while its claim is on the way to the worker.
    pub fn cancel_at_claim(&self, name: &str) {
        self.with(name, |row| row.cancelled.cancel());
    }

    /// A command ended the effect and its signal has not arrived.
    pub fn end_elsewhere(&self, name: &str) {
        self.with(name, |row| row.status = Status::Cancelled);
    }

    pub fn armed(&self) -> Vec<String> {
        self.state().armed.iter().cloned().collect()
    }

    pub fn with<T>(&self, name: &str, read: impl FnOnce(&mut Row) -> T) -> T {
        let mut state = self.state();
        let row = state.rows.iter_mut().find(|row| row.effect.id == name);
        read(row.expect("the effect"))
    }

    pub fn status(&self, name: &str) -> Status {
        self.with(name, |row| row.status)
    }

    pub fn filters(&self) -> Vec<DelegateFilter> {
        self.state().filters.clone()
    }
    pub fn resends(&self) -> Vec<(String, bool)> {
        self.state().resends.clone()
    }

    pub fn block(&self, thread: &str) {
        self.state().blocked.push(id(thread));
    }
    pub fn unblock(&self) {
        self.state().blocked.clear();
    }

    pub fn fail_claims(&self, count: usize) {
        self.state().faults.claims = count;
    }
    pub fn panic_claims(&self, count: usize) {
        self.state().faults.claim_panics = count;
    }
    pub fn fail_settlements(&self, count: usize) {
        self.state().faults.settlements = count;
    }

    fn settle(&self, name: &str, change: impl FnOnce(&mut Row)) -> Result<bool, SinkError> {
        {
            let faults = &mut self.state().faults;
            if faults.settlements > 0 {
                faults.settlements -= 1;
                return Err(broken("database is locked"));
            }
        }
        let owned = self.with(name, |row| {
            let owned = row.status == Status::Running;
            if owned {
                change(row);
            }
            owned
        });
        if owned {
            self.state().armed.remove(name);
        }
        Ok(owned)
    }
}

#[async_trait]
impl Outbox for FakeOutbox {
    async fn claim_next(&self, lane: Lane, _: &str) -> Result<Option<ClaimedEffect>, SinkError> {
        let now = self.clock.now_millis();
        let mut state = self.state();
        if state.faults.claims > 0 {
            state.faults.claims -= 1;
            return Err(broken("no claim"));
        }
        if state.faults.claim_panics > 0 {
            state.faults.claim_panics -= 1;
            panic!("a broken outbox");
        }
        let of_lane = |row: &&Row| Lane::of(row.effect.request.kind()) == Some(lane);
        let busy: Vec<ThreadId> = state
            .rows
            .iter()
            .filter(of_lane)
            .filter(|row| row.status == Status::Running)
            .map(|row| row.effect.thread_id.clone())
            .chain(state.blocked.iter().cloned())
            .collect();
        let row = state.rows.iter_mut().find(|row| {
            of_lane(&&**row)
                && row.status == Status::Pending
                && row.due <= now
                && !busy.contains(&row.effect.thread_id)
        });
        let claimed = row.map(|row| {
            row.status = Status::Running;
            row.attempts += 1;
            ClaimedEffect {
                effect: row.effect.clone(),
                attempt: row.attempts,
                cancelled: row.cancelled.clone(),
            }
        });
        if let Some(claimed) = &claimed {
            state.armed.insert(claimed.effect.id.clone());
        }
        Ok(claimed)
    }

    fn clear_cancellation(&self, name: &str) {
        self.state().armed.remove(name);
    }

    async fn claim_filtered(
        &self,
        lane: Lane,
        worker: &str,
        filter: &DelegateFilter,
    ) -> Result<Option<ClaimedEffect>, SinkError> {
        if lane == Lane::Turns && self.state().filters.last() != Some(filter) {
            self.state().filters.push(filter.clone());
        }
        self.claim_next(lane, worker).await
    }

    async fn set_resend_waiting(
        &self,
        name: &str,
        _: &str,
        waiting: bool,
    ) -> Result<bool, SinkError> {
        self.state().resends.push((name.into(), waiting));
        Ok(true)
    }

    async fn next_due(&self, lane: Lane) -> Result<Option<Timestamp>, SinkError> {
        let state = self.state();
        let waiting = state.rows.iter().filter(|row| {
            row.status == Status::Pending && Lane::of(row.effect.request.kind()) == Some(lane)
        });
        Ok(waiting
            .map(|row| row.due)
            .min()
            .and_then(Timestamp::from_epoch_millis))
    }

    async fn wait_available(&self, _: Lane) {
        self.added.notified().await;
    }

    async fn succeed(&self, name: &str, _: &str) -> Result<bool, SinkError> {
        self.settle(name, |row| row.status = Status::Succeeded)
    }

    async fn retry(&self, name: &str, _: &str, e: &str, delay: u64) -> Result<bool, SinkError> {
        let now = self.clock.now_millis();
        self.settle(name, |row| {
            row.status = Status::Pending;
            row.error = Some(e.into());
            row.due = now + i64::try_from(delay).expect("a delay");
        })
    }

    async fn fail(&self, name: &str, _: &str, error: &str) -> Result<bool, SinkError> {
        self.settle(name, |row| {
            row.status = Status::Failed;
            row.error = Some(error.into());
        })
    }

    async fn reconcile_after_process_loss(&self) -> Result<(usize, usize), SinkError> {
        unreachable!("recovery calls it")
    }
}
