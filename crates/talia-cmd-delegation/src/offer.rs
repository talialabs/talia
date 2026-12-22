//! Wakes that are to be sent. A decision or a reaction offers one; it is sent
//! outside every lock, in order for each thread
//! (`offerDelegatedCompletionDelivery`, `Orchestrator.ts:2475`, and the delegated
//! part of `ProviderContinuationService.ts`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2CommandMessageDispatchDelegatedCompletion as SentWake,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive as QueueAfterActive,
    OrchestrationV2DelegatedCompletionDelivery as Delivery,
};
use talia_kernel::{DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

use crate::Delegation;
use crate::plan::{is_away, is_open, outstanding};
use crate::records::{PlainMessage, plain_message};
use crate::support::lock;

/// Names one wake. The same wake may be offered more than once.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Wake {
    thread_id: ThreadId,
    parent_run_id: RunId,
    generation: u64,
    message_id: MessageId,
}

struct Offer {
    wake: Wake,
    delay: Option<Duration>,
}

enum Asked {
    Now(Offer),
    /// The wake is held back for this long. Others that offer it wait too.
    Held(Offer, Duration),
    /// It could not be sent.
    Again(Offer, Duration),
}

/// How long a wake that could not be sent waits, doubled each time.
const FIRST_RETRY: Duration = Duration::from_millis(100);
const LAST_RETRY: Duration = Duration::from_secs(5);

/// The offers on their way.
pub(crate) struct Offers {
    send: UnboundedSender<Asked>,
    receive: Mutex<Option<UnboundedReceiver<Asked>>>,
    /// Those of one thread go one after the other. A thread in the map has a
    /// task that works on them.
    waiting: Mutex<HashMap<ThreadId, VecDeque<Offer>>>,
    delayed: Mutex<HashSet<Wake>>,
    failures: Mutex<HashMap<Wake, u32>>,
}

impl Default for Offers {
    fn default() -> Self {
        let (send, receive) = unbounded_channel();
        Self {
            send,
            receive: Mutex::new(Some(receive)),
            waiting: Mutex::default(),
            delayed: Mutex::default(),
            failures: Mutex::default(),
        }
    }
}

impl Offers {
    fn send(&self, asked: Asked) {
        // The receiver lives as long as `self`, until the server stops.
        let _ = self.send.send(asked);
    }
}

impl Delegation {
    /// Offers the parent the wake that is out for this run's tasks, unless it was
    /// sent already.
    pub(crate) async fn offer(
        &self,
        thread_id: &ThreadId,
        parent_run_id: &RunId,
        delay: Option<Duration>,
    ) -> Result<(), DispatchError> {
        if let Some((_, delivery)) = self.unsent(thread_id, parent_run_id).await? {
            let wake = Wake {
                thread_id: thread_id.clone(),
                parent_run_id: parent_run_id.clone(),
                generation: delivery.generation,
                message_id: delivery.message_id,
            };
            self.offers().send(Asked::Now(Offer { wake, delay }));
        }
        Ok(())
    }

    /// Offers every wake of the thread that is out
    /// (`offerDelegatedCompletionDeliveries`).
    pub(crate) async fn offer_all(&self, thread_id: &ThreadId) -> Result<(), DispatchError> {
        let filter = RecordFilter {
            delegated_deliveries_only: true,
            ..Default::default()
        };
        let records = self.records();
        let found = { records.of(thread_id, &[RecordField::Runs], filter) }.await?;
        for run in found.runs {
            self.offer(thread_id, &run.id, None).await?;
        }
        Ok(())
    }

    /// Offers the wakes of the runs that delegated to this child
    /// (`offerChildTaskDeliveries`).
    pub(crate) async fn offer_for_child(
        &self,
        parent_id: &ThreadId,
        child_id: &ThreadId,
    ) -> Result<(), DispatchError> {
        let filter = RecordFilter {
            subagent_child_thread_ids: Some(vec![child_id.clone()]),
            ..Default::default()
        };
        let records = self.records();
        let found = { records.of(parent_id, &[RecordField::Subagents], filter) }.await?;
        let mut offered = HashSet::new();
        for run_id in found.subagents.into_iter().filter_map(|task| task.run_id) {
            if offered.insert(run_id.clone()) {
                self.offer(parent_id, &run_id, None).await?;
            }
        }
        Ok(())
    }

    /// The thread, with the wake of this run that the agent does not have yet.
    async fn unsent(
        &self,
        thread_id: &ThreadId,
        parent_run_id: &RunId,
    ) -> Result<Option<(Thread, Delivery)>, DispatchError> {
        let records = self.records();
        let filter = RecordFilter {
            run_ids: Some(vec![parent_run_id.clone()]),
            ..Default::default()
        };
        let found = { records.of(thread_id, &[RecordField::Runs], filter) }.await?;
        let run = found.runs.first().filter(|run| is_open(run));
        let delivery = run.and_then(outstanding);
        let (Some(run), Some(delivery)) = (run, delivery) else {
            return Ok(None);
        };
        if is_away(&found.thread) || delivery.task_ids.is_empty() {
            return Ok(None);
        }
        let filter = RecordFilter {
            message_ids: Some(vec![delivery.message_id.clone()]),
            ..Default::default()
        };
        let mut sent = { records.of(thread_id, &[RecordField::Messages], filter) }.await?;
        if let Some(message) = sent.messages.first() {
            let Some(run_id) = message.run_id.clone() else {
                return Ok(None);
            };
            let filter = RecordFilter {
                run_ids: Some(vec![run_id]),
                ..Default::default()
            };
            sent.runs = { records.of(thread_id, &[RecordField::Runs], filter) }
                .await?
                .runs;
            let attempt = { sent.runs.first() }.and_then(|run| run.active_attempt_id.clone());
            let filter = RecordFilter {
                provider_turn_attempt_ids: Some(attempt.into_iter().collect()),
                ..Default::default()
            };
            let turns = records.of(thread_id, &[RecordField::ProviderTurns], filter);
            sent.provider_turns = turns.await?.provider_turns;
            if !rules::is_undelivered_mailbox_steer(&sent, &delivery.message_id) {
                return Ok(None);
            }
        }
        let filter = RecordFilter {
            provider_thread_ids: Some(run.provider_thread_id.iter().cloned().collect()),
            ..Default::default()
        };
        let own = { records.of(thread_id, &[RecordField::ProviderThreads], filter) }.await?;
        if own.provider_threads.is_empty() {
            return Ok(None);
        }
        Ok(Some((found.thread.clone(), delivery.clone())))
    }

    /// Sends what is offered, for as long as the server runs. Dropping the future
    /// ends everything it started. The feature starts it.
    pub async fn send_offers(self) {
        let Some(mut asked) = lock(&self.offers().receive).take() else {
            return;
        };
        let mut tasks = JoinSet::new();
        loop {
            let next = tokio::select! {
                next = asked.recv() => next,
                Some(_) = tasks.join_next() => continue,
            };
            match next {
                None => return,
                Some(Asked::Now(offer)) => {
                    let thread_id = offer.wake.thread_id.clone();
                    let mut waiting = lock(&self.offers().waiting);
                    let is_new = !waiting.contains_key(&thread_id);
                    waiting
                        .entry(thread_id.clone())
                        .or_default()
                        .push_back(offer);
                    if is_new {
                        tasks.spawn(self.clone().send_for(thread_id));
                    }
                }
                Some(Asked::Held(offer, wait)) => {
                    tasks.spawn(self.clone().send_after(offer, wait, true));
                }
                Some(Asked::Again(offer, wait)) => {
                    tasks.spawn(self.clone().send_after(offer, wait, false));
                }
            }
        }
    }

    async fn send_after(self, offer: Offer, wait: Duration, was_held: bool) {
        let clock = self.services().env.get().clock.clone();
        clock.sleep(wait).await;
        if was_held {
            lock(&self.offers().delayed).remove(&offer.wake);
        }
        self.offers().send(Asked::Now(offer));
    }

    async fn send_for(self, thread_id: ThreadId) {
        loop {
            let next = {
                let mut waiting = lock(&self.offers().waiting);
                let next = waiting.get_mut(&thread_id).and_then(VecDeque::pop_front);
                if next.is_none() {
                    waiting.remove(&thread_id);
                }
                next
            };
            let Some(offer) = next else { return };
            let (wake, delay) = (offer.wake.clone(), offer.delay);
            let Err(error) = self.send(offer).await else {
                continue;
            };
            tracing::warn!(
                thread_id = %thread_id,
                error = &error as &dyn std::error::Error,
                "failed to send the result of a delegated task; trying again"
            );
            let attempt = {
                let mut failures = lock(&self.offers().failures);
                let count = failures.entry(wake.clone()).or_default();
                *count += 1;
                *count - 1
            };
            let wait = FIRST_RETRY * 2u32.pow(attempt.min(6));
            let offer = Offer { wake, delay };
            self.offers()
                .send(Asked::Again(offer, wait.min(LAST_RETRY)));
        }
    }

    /// Sends the message that wakes the parent, if it is still owed.
    async fn send(&self, offer: Offer) -> Result<(), DispatchError> {
        let Offer { wake, delay } = offer;
        let current = self.unsent(&wake.thread_id, &wake.parent_run_id).await?;
        let Some((thread, delivery)) = current.filter(|(_, delivery)| {
            delivery.generation == wake.generation && delivery.message_id == wake.message_id
        }) else {
            lock(&self.offers().failures).remove(&wake);
            return Ok(());
        };
        if let Some(delay) = delay {
            if lock(&self.offers().delayed).insert(wake.clone()) {
                let offer = Offer { wake, delay: None };
                self.offers().send(Asked::Held(offer, delay));
            }
            return Ok(());
        }
        if lock(&self.offers().delayed).contains(&wake) {
            return Ok(());
        }
        let disabled = self.services().settings.get().is_some_and(|settings| {
            let project = thread.project_id.as_str();
            let instance = thread.provider_instance_id.as_str();
            rules::instance_disabled_for_project(&settings.current(), project, instance)
        });
        if disabled {
            // The parent's agent is switched off, so nobody will read the result.
            for task_id in delivery.task_ids {
                let dispose = ClientCommand::DelegatedTaskCompletionDeliveryDispose(
                    talia_contracts::OrchestrationV2CommandDelegatedTaskCompletionDeliveryDispose {
                        r#type: Default::default(),
                        command_id: self.command_id("dispose-disabled"),
                        parent_thread_id: wake.thread_id.clone(),
                        task_id,
                    },
                );
                self.dispatch(dispose.into()).await?;
            }
        } else {
            let message = plain_message(PlainMessage {
                command_id: self.command_id("dispatch"),
                thread_id: wake.thread_id.clone(),
                message_id: delivery.message_id,
                text: rules::delegated_completion_text(&delivery.task_ids),
                dispatch_mode: DispatchMode::QueueAfterActive(QueueAfterActive {
                    r#type: Default::default(),
                }),
            });
            let message = talia_contracts::OrchestrationV2CommandMessageDispatch {
                delegated_completion: Some(Some(SentWake {
                    parent_run_id: wake.parent_run_id.clone(),
                    generation: delivery.generation,
                    task_ids: delivery.task_ids,
                })),
                ..message
            };
            let message = ClientCommand::MessageDispatch(Box::new(message));
            self.dispatch(message.into()).await?;
        }
        lock(&self.offers().failures).remove(&wake);
        Ok(())
    }

    fn command_id(&self, name: &str) -> CommandId {
        let uuid = self.services().env.get().uuids.v4();
        let id = talia_prims::ids::command("delegated-completion", name, &uuid);
        CommandId::new(id).expect("the id has a prefix")
    }

    /// A command of the server's own. The caller holds no lock.
    pub(crate) async fn dispatch(&self, command: Command) -> Result<(), DispatchError> {
        let dispatcher = self.services().dispatcher.get();
        dispatcher
            .dispatch(command, Default::default())
            .await
            .map(drop)
    }
}
