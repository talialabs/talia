//! Ends a run that never reached the agent (`writeBeforeStart`,
//! `ProviderTurnStartService.ts:1015-1191`).

use std::error::Error;

use talia_contracts::{
    OrchestrationV2ExecutionNodeStatus as NodeStatus, OrchestrationV2ProviderThreadStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2TurnItemCommandExecution as CommandItem,
    OrchestrationV2TurnItemCompaction as CompactionItem, OrchestrationV2TurnItemError as ErrorItem,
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

/// How it ends.
pub(crate) enum Outcome {
    Failed(ProviderFailure),
    /// The native session holds none of the conversation yet, so compacting it
    /// would summarise nothing.
    NothingToCompact {
        driver: ProviderDriverKind,
        summary: &'static str,
    },
    /// The message, trimmed, was a command that the server has carried out.
    Done {
        input: String,
        output: &'static str,
    },
}

/// Why it ends, as the user reads it.
pub(crate) struct Ending<'a> {
    /// Names the item, so that writing it twice changes nothing.
    pub signal: &'a str,
    pub title: &'a str,
    pub outcome: Outcome,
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
            outcome: Outcome::Failed(failure::failure(Class::ProviderError, message, None)),
            item_provider_thread: Some(provider_thread.id.clone()),
            instance: None,
            started: false,
            provider_thread: None,
        }
    }

    pub fn failed(&mut self, class: Class, message: &str) {
        self.outcome = Outcome::Failed(failure::failure(class, message, None));
    }

    pub fn code(mut self, code: &str) -> Self {
        if let Outcome::Failed(failed) = &mut self.outcome {
            let message = failed.message.to_string();
            *failed = failure::failure(failed.class, &message, Some(code));
        }
        self
    }
}

/// Writes how it ended and ends the run, its attempt and its node, unless the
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
    let id = derive::run_signal_turn_item(&run.id, ending.signal);
    let ordinal = last_ordinal(items, &run.id) + 1;
    let title = Some(ending.title.to_owned());
    // The items have the same first fields.
    macro_rules! item {
        ($kind:ident, $status:ident, $($field:ident: $value:expr),*) => {
            $kind {
                deferred_work: None,
                tool_non_execution_kind: None,
                tool_surface: None,
                tool_icon: None,
                tool_source: None,
                id,
                thread_id: run.thread_id.clone(),
                run_id: Some(run.id.clone()),
                node_id: Some(root_node.id.clone()),
                provider_thread_id: ending.item_provider_thread,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal,
                status: OrchestrationV2TurnItemStatus::$status,
                title,
                started_at: Some(now),
                completed_at: Some(now),
                updated_at: now,
                r#type: Default::default(),
                $($field: $value),*
            }
        };
    }
    let (item, run_status, attempt_status, node_status) = match ending.outcome {
        Outcome::Failed(failure) => (
            TurnItem::Error(Box::new(
                item!(ErrorItem, Failed, failure: failure, retry: None),
            )),
            RunStatus::Failed,
            AttemptStatus::Failed,
            NodeStatus::Failed,
        ),
        Outcome::NothingToCompact { driver, summary } => (
            TurnItem::Compaction(Box::new(item!(
                CompactionItem, Failed,
                driver: Some(driver),
                summary: Some(Some(summary.to_owned())),
                before_token_count: None,
                after_token_count: None
            ))),
            RunStatus::Failed,
            AttemptStatus::Failed,
            NodeStatus::Failed,
        ),
        Outcome::Done { input, output } => (
            TurnItem::CommandExecution(Box::new(item!(
                CommandItem, Completed,
                input: input,
                output: Some(Some(output.to_owned())),
                exit_code: Some(Some(0)),
                description: None,
                output_omitted: None,
                output_expired: None,
                output_indicates_failure: None,
                monitor: None,
                completion_wake: None,
                failed_test_count: None
            ))),
            RunStatus::Completed,
            AttemptStatus::Completed,
            NodeStatus::Completed,
        ),
    };
    let mut ended_run = run.clone();
    ended_run.status = run_status;
    ended_run.completed_at = Some(now);
    let mut ended_attempt = attempt.clone();
    ended_attempt.status = attempt_status;
    ended_attempt.completed_at = Some(now);
    let mut ended_node = root_node.clone();
    ended_node.status = node_status;
    ended_node.completed_at = Some(now);
    if ending.started {
        ended_run.started_at = Some(now);
        ended_attempt.started_at = Some(now);
        ended_node.started_at = Some(now);
    }
    let mut bodies = vec![
        EventBody::TurnItemUpdated(Box::new(item)),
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
