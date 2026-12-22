//! What every handler here needs: absent-or-null fields, errors, event scopes,
//! turn items of any type, and live sessions.

use std::sync::Arc;

use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_kernel::{Decide, DispatchError, ReadError, cause};
use talia_model::*;
use talia_provider::SessionRuntime;
use talia_rules::TurnItemFields;

use crate::Services;

/// The value of a field that may be absent or `undefined`.
pub(crate) fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

/// Upstream's `OrchestratorDispatchError` with a sentence as its cause.
pub(crate) fn failed(cx: &Decide<'_>, command: &Command, why: impl Into<String>) -> DispatchError {
    cx.fail(command, cause(why.into()))
}

/// Upstream's `OrchestratorProjectionError`.
pub(crate) fn projection(thread_id: &ThreadId, error: ReadError) -> DispatchError {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
}

/// The session of a provider thread or request, while its process is alive.
pub(crate) async fn live_session(
    services: &Services,
    id: Option<&ProviderSessionId>,
) -> Option<Arc<dyn SessionRuntime>> {
    services.sessions.get()?.get(id?).await
}

/// `nextTurnItemOrdinal`: after everything stored and everything in `items`.
pub(crate) async fn next_ordinal<'a>(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    items: impl IntoIterator<Item = &'a TurnItem>,
) -> Result<u64, DispatchError> {
    let next = cx.reads.next_turn_item_ordinal(thread_id).await;
    let next = next.map_err(|error| projection(thread_id, error))?;
    Ok(items
        .into_iter()
        .fold(next, |next, item| next.max(item.ordinal() + 1)))
}

/// The turn items this plan writes, in order.
pub(crate) fn planned_items<'a>(
    cx: &'a Decide<'_>,
) -> impl DoubleEndedIterator<Item = &'a TurnItem> {
    cx.plan.events.iter().filter_map(|event| match &event.body {
        EventBody::TurnItemUpdated(item) => Some(item.as_ref()),
        _ => None,
    })
}

/// `{ threadId, runId, nodeId, providerInstanceId, occurredAt }`, as upstream
/// spreads it into events. A part without a value is left out.
#[derive(Clone)]
pub(crate) struct Scope {
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub node_id: Option<NodeId>,
    pub instance: Option<ProviderInstanceId>,
    pub driver: Option<ProviderDriverKind>,
    pub at: Timestamp,
}

impl Scope {
    pub fn new(thread_id: ThreadId, at: Timestamp) -> Self {
        Self {
            thread_id,
            run_id: None,
            node_id: None,
            instance: None,
            driver: None,
            at,
        }
    }

    /// The thread, run, root node and agent of a run.
    pub fn of_run(command: &Command, run: &Run, root: &NodeId, at: Timestamp) -> Self {
        Self::new(command.thread_id().clone(), at)
            .run(Some(&run.id))
            .node(Some(root))
            .instance(Some(&run.provider_instance_id))
    }

    pub fn run(mut self, run_id: Option<&RunId>) -> Self {
        self.run_id = run_id.cloned();
        self
    }

    pub fn node(mut self, node_id: Option<&NodeId>) -> Self {
        self.node_id = node_id.cloned();
        self
    }

    pub fn instance(mut self, instance: Option<&ProviderInstanceId>) -> Self {
        self.instance = instance.cloned();
        self
    }

    pub fn driver(mut self, driver: Option<&ProviderDriverKind>) -> Self {
        self.driver = driver.cloned();
        self
    }

    pub fn emit(&self, cx: &mut Decide<'_>, body: EventBody) {
        let mut draft = EventDraft::new(self.thread_id.clone(), self.at, body);
        draft.run_id = self.run_id.clone();
        draft.node_id = self.node_id.clone();
        draft.provider_instance_id = self.instance.clone();
        draft.driver = self.driver.clone();
        cx.emit(draft);
    }

    pub fn item(&self, cx: &mut Decide<'_>, item: TurnItem) {
        self.emit(cx, EventBody::TurnItemUpdated(Box::new(item)));
    }
}

macro_rules! every_item {
    ($item:expr, $of:ident => $do:expr) => {
        match $item {
            TurnItem::Notification($of) => $do,
            TurnItem::UserMessage($of) => $do,
            TurnItem::AssistantMessage($of) => $do,
            TurnItem::Reasoning($of) => $do,
            TurnItem::ProposedPlan($of) => $do,
            TurnItem::TodoList($of) => $do,
            TurnItem::UserInputRequest($of) => $do,
            TurnItem::FileChange($of) => $do,
            TurnItem::CommandExecution($of) => $do,
            TurnItem::FileSearch($of) => $do,
            TurnItem::WebSearch($of) => $do,
            TurnItem::ApprovalRequest($of) => $do,
            TurnItem::Checkpoint($of) => $do,
            TurnItem::RunInterruptRequest($of) => $do,
            TurnItem::RunInterruptResult($of) => $do,
            TurnItem::SystemNotice($of) => $do,
            TurnItem::Error($of) => $do,
            TurnItem::Compaction($of) => $do,
            TurnItem::Handoff($of) => $do,
            TurnItem::Fork($of) => $do,
            TurnItem::ThreadCreated($of) => $do,
            TurnItem::SecretRequest($of) => $do,
            TurnItem::LinkRequest($of) => $do,
            TurnItem::FeedbackRequest($of) => $do,
            TurnItem::HandoffRequest($of) => $do,
            TurnItem::Subagent($of) => $do,
            TurnItem::DynamicTool($of) => $do,
        }
    };
}

/// `{ ...item, status, completedAt, updatedAt }`.
pub(crate) fn close(item: &TurnItem, status: ItemStatus, at: Timestamp) -> TurnItem {
    close_as_of(item, status, at, at)
}

/// The same, for work that ended before it was written down.
pub(crate) fn close_as_of(
    item: &TurnItem,
    status: ItemStatus,
    completed_at: Timestamp,
    updated_at: Timestamp,
) -> TurnItem {
    let mut item = item.clone();
    every_item!(&mut item, of => {
        of.status = status;
        of.completed_at = Some(completed_at);
        of.updated_at = updated_at;
    });
    item
}

/// `"streaming" in item ? { streaming: false } : {}`.
pub(crate) fn stop_streaming(item: &mut TurnItem) {
    match item {
        TurnItem::AssistantMessage(item) => item.streaming = false,
        TurnItem::Reasoning(item) => item.streaming = false,
        TurnItem::ProposedPlan(item) => item.streaming = false,
        _ => {}
    }
}
