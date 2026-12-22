//! Ends a run that never reached the agent (`writeBeforeStart`,
//! `ProviderTurnStartService.ts:1015-1191`).

use std::error::Error;

use talia_contracts::{
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2ProviderThreadStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus, OrchestrationV2TurnItemError as ErrorItem,
    OrchestrationV2TurnItemStatus,
};
use talia_kernel::{Env, EventSink, Guard, Write};
use talia_model::*;

use crate::failure::{self, Class};
use crate::starter::Halt;

/// The records of a run that is starting.
#[derive(Clone, Debug)]
pub(crate) struct Starting {
    pub run: Run,
    pub attempt: RunAttempt,
    pub root_node: Node,
}

/// Why it ends, as the user reads it.
pub(crate) struct Ending<'a> {
    /// Names the item, so that writing it twice changes nothing.
    pub signal: &'a str,
    pub title: &'a str,
    pub failure: ProviderFailure,
    pub item_provider_thread: Option<ProviderThreadId>,
    /// When it is not the run's own instance.
    pub instance: Option<ProviderInstanceId>,
    /// Some refusals count as started: their run shows a duration.
    pub started: bool,
    pub provider_thread: Option<ProviderThread>,
}

impl<'a> Ending<'a> {
    /// A provider that failed. The message says what the error was, unless the
    /// error has a text for the user.
    pub fn error(
        signal: &'a str,
        title: &'a str,
        error: &(dyn Error + 'static),
        provider_thread: &ProviderThread,
    ) -> Self {
        let message = failure::start_message(error);
        Self::message(signal, title, &message, provider_thread)
    }

    pub fn message(
        signal: &'a str,
        title: &'a str,
        message: &str,
        provider_thread: &ProviderThread,
    ) -> Self {
        Self {
            signal,
            title,
            failure: failure::failure(Class::ProviderError, message, None),
            item_provider_thread: Some(provider_thread.id.clone()),
            instance: None,
            started: false,
            provider_thread: None,
        }
    }

    pub fn code(mut self, code: &str) -> Self {
        let message = self.failure.message.to_string();
        self.failure = failure::failure(self.failure.class, &message, Some(code));
        self
    }
}

/// Writes the failure and ends the run, its attempt and its node, unless the
/// run moved on.
pub(crate) async fn settle(
    env: &Env,
    sink: &dyn EventSink,
    starting: &Starting,
    items: &[TurnItem],
    ending: Ending<'_>,
) -> Result<(), Halt> {
    let Starting {
        run,
        attempt,
        root_node,
    } = starting;
    let now = env.now();
    let item = ErrorItem {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::run_signal_turn_item(&run.id, ending.signal),
        thread_id: run.thread_id.clone(),
        run_id: Some(run.id.clone()),
        node_id: Some(root_node.id.clone()),
        provider_thread_id: ending.item_provider_thread,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: last_ordinal(items, &run.id) + 1,
        status: OrchestrationV2TurnItemStatus::Failed,
        title: Some(ending.title.to_owned()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: Default::default(),
        failure: ending.failure,
        retry: None,
    };
    let mut ended_run = run.clone();
    ended_run.status = RunStatus::Failed;
    ended_run.completed_at = Some(now);
    let mut ended_attempt = attempt.clone();
    ended_attempt.status = AttemptStatus::Failed;
    ended_attempt.completed_at = Some(now);
    let mut ended_node = root_node.clone();
    ended_node.status = NodeStatus::Failed;
    ended_node.completed_at = Some(now);
    if ending.started {
        ended_run.started_at = Some(now);
        ended_attempt.started_at = Some(now);
        ended_node.started_at = Some(now);
    }
    let mut bodies = vec![
        EventBody::TurnItemUpdated(Box::new(TurnItem::Error(Box::new(item)))),
        EventBody::RunUpdated(Box::new(ended_run)),
        EventBody::RunAttemptUpdated(Box::new(ended_attempt)),
        EventBody::NodeUpdated(Box::new(ended_node)),
    ];
    if let Some(thread) = ending.provider_thread {
        bodies.push(EventBody::ProviderThreadUpdated(Box::new(thread)));
    }
    let instance = ending
        .instance
        .as_ref()
        .unwrap_or(&run.provider_instance_id);
    let events = bodies.into_iter().map(|body| {
        EventDraft::new(run.thread_id.clone(), now, body)
            .run(run.id.clone())
            .node(root_node.id.clone())
            .instance(instance.clone())
            .with_id(env.event_id())
    });
    sink.write(Write {
        events: events.collect(),
        guard: starting.guard(RunStatus::Starting),
        ..Write::default()
    })
    .await?;
    Ok(())
}

impl Starting {
    /// `None` when the run's node or attempt is not stored.
    pub fn of(records: &ThreadRecords, run: &Run) -> Option<Self> {
        let mut nodes = records.nodes.iter();
        let mut attempts = records.attempts.iter();
        let (node, attempt) = (run.root_node_id.as_ref()?, run.active_attempt_id.as_ref()?);
        Some(Self {
            root_node: nodes.find(|known| known.id == *node)?.clone(),
            attempt: attempts.find(|known| known.id == *attempt)?.clone(),
            run: run.clone(),
        })
    }

    /// Writes only while this attempt is the run's and the run has this status.
    pub fn guard(&self, status: RunStatus) -> Guard {
        Guard::RunCurrent {
            thread_id: self.run.thread_id.clone(),
            run_id: self.run.id.clone(),
            attempt_id: self.attempt.id.clone(),
            status,
            unless_interrupt_requested: None,
        }
    }
}

/// The provider thread as it is when nothing was started on it.
pub(crate) fn at_rest(thread: &ProviderThread, now: Timestamp) -> ProviderThread {
    use OrchestrationV2ProviderThreadStatus as Status;
    let mut thread = thread.clone();
    if thread.status != Status::Error {
        thread.status = match thread.native_thread_ref {
            None => Status::NotLoaded,
            Some(_) => Status::Idle,
        };
    }
    thread.updated_at = now;
    thread
}

/// The items are a union without shared accessors; their JSON has the fields.
pub(crate) fn last_ordinal(items: &[TurnItem], run: &RunId) -> u64 {
    let ordinals = items.iter().filter_map(|item| {
        let item = serde_json::to_value(item).ok()?;
        (item["runId"] == run.as_str()).then(|| item["ordinal"].as_u64())?
    });
    ordinals.max().unwrap_or(0)
}
