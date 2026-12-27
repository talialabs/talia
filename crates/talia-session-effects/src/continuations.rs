//! Runs for agents that go on by themselves, as Claude does when a command it
//! left in the background ends (`ProviderContinuationService.ts`). Its other
//! half, the results of delegated tasks, is `talia-cmd-delegation`'s.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2Notification as Notification,
};
use talia_kernel::{Cause, Reactor, cause};
use talia_model::*;
use talia_provider::{ContinuationDelivery, ContinuationRequest, Continuations};
use talia_rules as rules;

use crate::Services;

type Retire = Arc<dyn Fn() + Send + Sync>;

/// Dispatches what adapters offer to [`Continuations`].
pub struct ContinuationService {
    services: Services,
    requests: Arc<Continuations>,
    /// Requests whose run has not ended yet, by the message of the run.
    open: Mutex<HashMap<MessageId, Retire>>,
}

impl ContinuationService {
    pub fn new(services: Services, requests: Arc<Continuations>) -> Self {
        Self {
            services,
            requests,
            open: Mutex::default(),
        }
    }

    fn open(&self) -> MutexGuard<'_, HashMap<MessageId, Retire>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Works until it is dropped. A dispatch can wait for its thread's lock, so
    /// only later requests of the same thread wait for it.
    pub async fn run(self: Arc<Self>) {
        let Some(mut requests) = self.requests.requests() else {
            return;
        };
        let mut waiting: HashMap<ThreadId, VecDeque<ContinuationRequest>> = HashMap::new();
        let mut working = FuturesUnordered::new();
        loop {
            let next = tokio::select! {
                request = requests.recv() => {
                    let Some(request) = request else { return };
                    match waiting.get_mut(&request.thread_id) {
                        Some(behind) => {
                            behind.push_back(request);
                            None
                        }
                        None => {
                            waiting.insert(request.thread_id.clone(), VecDeque::new());
                            Some(request)
                        }
                    }
                }
                Some(done) = working.next() => {
                    let next = waiting.get_mut(&done).and_then(VecDeque::pop_front);
                    if next.is_none() {
                        waiting.remove(&done);
                    }
                    next
                }
            };
            if let Some(request) = next {
                working.push(self.handle(request));
            }
        }
    }

    async fn handle(&self, request: ContinuationRequest) -> ThreadId {
        let (thread_id, retire) = (request.thread_id.clone(), Arc::clone(&request.retire));
        let (thread, provider_thread) = (&request.thread_id, &request.provider_thread_id);
        match self.dispatch(&request).await {
            Ok(true) => {}
            Ok(false) => {
                tracing::info!(%thread, %provider_thread, "nobody hears what the agent goes on with");
                retire();
            }
            Err(error) => {
                let error = &*error as &dyn std::error::Error;
                tracing::warn!(%thread, %provider_thread, error, "no run for what the agent goes on with");
                retire();
            }
        }
        thread_id
    }

    /// `false` when the thread or its agent is not in use any more.
    async fn dispatch(&self, request: &ContinuationRequest) -> Result<bool, Cause> {
        let services = &self.services;
        let thread = { services.reads.get().find_thread(&request.thread_id) }
            .await
            .map_err(cause)?
            .ok_or_else(|| cause(format!("Thread {} was not found.", request.thread_id)))?;
        let settings = services.settings.get().current();
        if thread.archived_at.is_some()
            || thread.deleted_at.is_some()
            || rules::instance_disabled_for_project(
                &settings,
                thread.project_id.as_str(),
                thread.provider_instance_id.as_str(),
            )
        {
            return Ok(false);
        }
        if !(request.current)() {
            return Ok(false);
        }
        let message_id = if let ContinuationDelivery::BufferedAs(id) = &request.delivery {
            id.clone()
        } else {
            // Upstream counts the messages of a read that asks for none.
            let uuid = services.env.get().uuids.v4();
            let id = talia_prims::ids::message(request.thread_id.as_str(), 1, &uuid);
            MessageId::new(id).map_err(cause)?
        };
        let command = message(request, message_id.clone())?;
        // Before the run exists: it can end before this gets the answer.
        { self.open() }.insert(message_id.clone(), Arc::clone(&request.retire));
        let command = ClientCommand::MessageDispatch(Box::new(command));
        let sent = { services.dispatcher.get() }
            .dispatch(command.into(), Default::default())
            .await;
        let has_run = |event: &Arc<StoredEvent>| match &event.event.body {
            EventBody::RunCreated(run) => run.user_message_id == message_id,
            _ => false,
        };
        if !sent
            .as_ref()
            .is_ok_and(|sent| sent.events.iter().any(has_run))
        {
            self.open().remove(&message_id);
        }
        sent.map_err(cause)?;
        Ok(true)
    }
}

fn message(request: &ContinuationRequest, message_id: MessageId) -> Result<MessageCommand, Cause> {
    let notification = match &request.notification {
        Some(notification) => (**notification).clone(),
        None => unknown()?,
    };
    let command_id = CommandId::new(format!("provider-continuation:{message_id}"));
    Ok(MessageCommand {
        r#type: Default::default(),
        notification: Some(Some(notification)),
        guest_message_id: None,
        created_by: Actor::Agent,
        // An agent that holds the news itself is not sent the message.
        creation_source: match request.delivery {
            ContinuationDelivery::Buffered | ContinuationDelivery::BufferedAs(_) => {
                CreationSource::Provider
            }
            ContinuationDelivery::MessageText => CreationSource::Server,
        },
        scheduled_task_id: None,
        sender_thread_id: None,
        linked_sender: None,
        idle_compaction: None,
        retry_of_run_id: None,
        done_task_ids: None,
        fresh_context: None,
        output_schema: None,
        command_id: command_id.map_err(cause)?,
        thread_id: request.thread_id.clone(),
        message_id,
        text: { request.detail.clone() }.unwrap_or_else(|| "Background task completed.".to_owned()),
        context: None,
        attachments: Vec::new(),
        title_seed: None,
        model_selection: None,
        source_plan_ref: None,
        restart_continuation_of_run_id: None,
        usage_limit_continuation_of_run_id: None,
        manual_continuation_of_run_id: None,
        steer_follow_up_of_run_id: None,
        steer_follow_up_after_run_ordinal: None,
        usage_limit_recovery_request_id: None,
        delivery_intent: None,
        explicit_queue: None,
        delegated_completion: None,
        dispatch_mode: DispatchMode::QueueAfterActive(
            talia_contracts::OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive {
                r#type: Default::default(),
            },
        ),
    })
}

/// What the agent goes on with when it did not say.
fn unknown() -> Result<Notification, Cause> {
    let notification = serde_json::json!({
        "source": { "kind": "background_task" },
        "outcome": "updated",
        "summary": "Background activity updated",
    });
    serde_json::from_value(notification).map_err(cause)
}

fn has_ended(run: &Run) -> bool {
    !rules::is_active_run(run) && run.status != RunStatus::Queued
}

/// A queued run can be cancelled or stopped before it starts. Then no turn
/// takes what the adapter holds, and only the request can tell it
/// (`releaseIfNeverStarted`).
#[async_trait]
impl Reactor for ContinuationService {
    fn name(&self) -> &'static str {
        "continuations"
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        match &event.event.body {
            EventBody::RunUpdated(run) => {
                has_ended(run) && self.open().contains_key(&run.user_message_id)
            }
            _ => false,
        }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        if let EventBody::RunUpdated(run) = &event.event.body {
            let retire = self.open().remove(&run.user_message_id);
            if let Some(retire) = retire.filter(|_| run.started_at.is_none()) {
                retire();
            }
        }
        Ok(())
    }
}
