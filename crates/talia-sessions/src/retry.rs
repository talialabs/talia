//! Stops a turn whose agent announced a retry and then went silent
//! (`makeRetryStallWatch`, `ProviderSessionManager.ts:3233-3408`).

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2ProviderTurnStatus as TurnStatus, OrchestrationV2TurnItemError as ErrorItem,
};
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_prims::clock::Sleep;
use talia_provider::*;
use tokio::task::JoinSet;

use crate::items::{ItemStatus, head};
use crate::manager::{Inner, Live};

/// Longer than any adapter's own limit.
const STALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
struct Retry {
    item: Box<ErrorItem>,
    /// Tells this announcement from a later one of the same turn.
    number: u64,
}

struct Timer {
    window: Duration,
    sleep: Sleep,
    /// The thread did something since the window began. Some agents leave the
    /// retry open while the recovered answer streams.
    active: bool,
}

#[derive(Default)]
struct Shared {
    running: HashMap<ProviderTurnId, Retry>,
    /// Being stopped. The end this causes is reported as the retry's failure.
    stalled: HashMap<ProviderTurnId, Box<ErrorItem>>,
}

pub(crate) struct RetryWatch {
    inner: Arc<Inner>,
    live: Arc<Live>,
    shared: Arc<Mutex<Shared>>,
    timers: HashMap<ProviderTurnId, Timer>,
    announced: u64,
    /// End with the pump.
    stops: JoinSet<()>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RetryWatch {
    pub fn new(inner: Arc<Inner>, live: Arc<Live>) -> Self {
        Self {
            inner,
            live,
            shared: Arc::default(),
            timers: HashMap::new(),
            announced: 0,
            stops: JoinSet::new(),
        }
    }

    /// Notes what the event says about a retry. Returns the event to pass on.
    pub fn track(&mut self, event: AdapterEvent) -> AdapterEvent {
        self.note_activity(&event);
        match event {
            AdapterEvent::TurnItemUpdated { ref item, .. } => {
                if let TurnItem::Error(item) = &**item
                    && let (Some(Some(retry)), Some(turn), Some(_)) = (
                        &item.retry,
                        &item.provider_turn_id,
                        &item.provider_thread_id,
                    )
                {
                    if item.status == ItemStatus::Running {
                        self.announced += 1;
                        let retry_delay = Duration::from_millis(retry.retry_delay_ms.unwrap_or(0));
                        let announced = Retry {
                            item: item.clone(),
                            number: self.announced,
                        };
                        lock(&self.shared).running.insert(turn.clone(), announced);
                        let window = STALL_TIMEOUT + retry_delay;
                        let timer = Timer {
                            window,
                            sleep: self.inner.env().clock.sleep(window),
                            active: false,
                        };
                        self.timers.insert(turn.clone(), timer);
                    } else {
                        // A stop that was sent still leads to the turn's end.
                        lock(&self.shared).running.remove(turn);
                        self.timers.remove(turn);
                    }
                }
                event
            }
            AdapterEvent::TurnUpdated {
                thread,
                mut turn,
                retained_requests,
            } => {
                if turn.status != TurnStatus::Running {
                    let mut shared = lock(&self.shared);
                    shared.running.remove(&turn.id);
                    self.timers.remove(&turn.id);
                    if shared.stalled.contains_key(&turn.id)
                        && matches!(turn.status, TurnStatus::Interrupted | TurnStatus::Cancelled)
                    {
                        turn.status = TurnStatus::Failed;
                    }
                }
                AdapterEvent::TurnUpdated {
                    thread,
                    turn,
                    retained_requests,
                }
            }
            AdapterEvent::TurnTerminal {
                provider_thread,
                turn,
                run_ordinal,
                status,
                disposition,
                prompt_dropped,
                retained_requests,
            } => {
                let stalled = {
                    let mut shared = lock(&self.shared);
                    shared.running.remove(&turn);
                    shared.stalled.remove(&turn)
                };
                self.timers.remove(&turn);
                let stopped = matches!(
                    status,
                    TerminalStatus::Interrupted { .. } | TerminalStatus::Cancelled { .. }
                );
                let (status, prompt_dropped) = match stalled.filter(|_| stopped) {
                    None => (status, prompt_dropped),
                    Some(item) => (TerminalStatus::Failed(Box::new(failure(*item))), false),
                };
                AdapterEvent::TurnTerminal {
                    provider_thread,
                    turn,
                    run_ordinal,
                    status,
                    disposition,
                    prompt_dropped,
                    retained_requests,
                }
            }
            event => event,
        }
    }

    fn note_activity(&mut self, event: &AdapterEvent) {
        if self.timers.is_empty() {
            return;
        }
        let thread_id = match event {
            AdapterEvent::TurnItemUpdated { item, .. } => head(item).thread_id,
            AdapterEvent::MessageUpdated(message) => &message.thread_id,
            AdapterEvent::NodeUpdated(node) => &node.thread_id,
            AdapterEvent::PlanUpdated(plan) => match &**plan {
                Plan::ProposedPlan(plan) => &plan.thread_id,
                Plan::TodoList(plan) => &plan.thread_id,
            },
            _ => return,
        };
        let shared = lock(&self.shared);
        for (turn, timer) in &mut self.timers {
            let retry = shared.running.get(turn);
            timer.active |= retry.is_some_and(|retry| retry.item.thread_id == *thread_id);
        }
    }

    /// The next turn whose thread was silent for a whole window. Never returns
    /// while no retry is running.
    pub async fn stalled(&mut self) -> ProviderTurnId {
        let clock = Arc::clone(&self.inner.env().clock);
        let timers = &mut self.timers;
        let turn = poll_fn(|cx| {
            for (turn, timer) in timers.iter_mut() {
                while timer.sleep.as_mut().poll(cx).is_ready() {
                    if !timer.active {
                        return Poll::Ready(turn.clone());
                    }
                    timer.active = false;
                    timer.sleep = clock.sleep(timer.window);
                }
            }
            Poll::Pending
        })
        .await;
        self.timers.remove(&turn);
        turn
    }

    /// Beside the pump, which has to go on for the agent to answer.
    pub fn stop(&mut self, turn: ProviderTurnId) {
        while self.stops.try_join_next().is_some() {}
        let Some(retry) = lock(&self.shared).running.get(&turn).cloned() else {
            return;
        };
        let (inner, live) = (Arc::clone(&self.inner), Arc::clone(&self.live));
        let shared = Arc::clone(&self.shared);
        self.stops.spawn(async move {
            match stop_turn(&inner, &live, &shared, &turn, &retry).await {
                // The turn may still end later, and then for the same reason.
                Ok(()) | Err(StopError::Adapter(AdapterError::InterruptTimeout { .. })) => {}
                Err(error) => {
                    lock(&shared).stalled.remove(&turn);
                    tracing::warn!(session = %live.id, %turn, %error, "could not stop a stalled retry");
                }
            }
        });
    }
}

#[derive(Debug, thiserror::Error)]
enum StopError {
    #[error(transparent)]
    Adapter(#[from] AdapterError),
    #[error("{0}")]
    Read(talia_kernel::Cause),
}

async fn stop_turn(
    inner: &Arc<Inner>,
    live: &Arc<Live>,
    shared: &Mutex<Shared>,
    turn: &ProviderTurnId,
    retry: &Retry,
) -> Result<(), StopError> {
    if !inner.is_current(live) {
        return Ok(());
    }
    let wanted = retry.item.provider_thread_id.as_ref();
    let filter = RecordFilter {
        provider_thread_ids: Some(wanted.cloned().into_iter().collect()),
        ..Default::default()
    };
    let fields = [RecordField::ProviderThreads];
    let records = inner.records(&retry.item.thread_id, &fields, filter).await;
    let mut threads = records.map_err(StopError::Read)?.provider_threads;
    threads.retain(|thread| Some(&thread.id) == wanted);
    let Some(provider_thread) = threads.pop() else {
        return Ok(());
    };
    {
        let mut shared = lock(shared);
        if shared.running.get(turn).map(|now| now.number) != Some(retry.number) {
            return Ok(());
        }
        shared.stalled.insert(turn.clone(), retry.item.clone());
    }
    let interrupt = InterruptTurn {
        provider_thread,
        provider_turn_id: turn.clone(),
        request_runtime_restart: false,
    };
    let exposed = crate::exposed::Exposed::new(Arc::clone(inner), Arc::clone(live));
    exposed.interrupt_turn(interrupt).await?;
    Ok(())
}

fn failure(item: ErrorItem) -> TurnFailure {
    TurnFailure {
        failure: ProviderFailure {
            retryable: Some(false),
            ..item.failure
        },
        item_ordinal: i64::try_from(item.ordinal).unwrap_or(i64::MAX),
        item_id: Some(item.id),
        rate_limited: None,
        model_cooldown: None,
        retry: item.retry.flatten(),
        retry_started_at: item.started_at,
        child_turns_continue: false,
    }
}
