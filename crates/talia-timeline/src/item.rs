//! What every kind of turn item shares.

use std::sync::Arc;

use talia_contracts::OrchestrationV2TurnItemStatus as Status;
use talia_model::{MessageId, NodeId, ProviderThreadId, RunId, ThreadId, TurnItem, TurnItemId};

/// A turn item as a projection holds it. `turnItems` and `visibleTurnItems`
/// share one, as upstream's objects are shared: omitting the local rows relies
/// on it.
pub type Item = Arc<TurnItem>;

/// Runs `$body` with `$v` bound to whichever record the item is.
macro_rules! each_item {
    ($item:expr, $v:ident => $body:expr) => {{
        use talia_model::TurnItem as T;
        match $item {
            T::Notification($v) => $body,
            T::UserMessage($v) => $body,
            T::AssistantMessage($v) => $body,
            T::Reasoning($v) => $body,
            T::ProposedPlan($v) => $body,
            T::TodoList($v) => $body,
            T::UserInputRequest($v) => $body,
            T::FileChange($v) => $body,
            T::CommandExecution($v) => $body,
            T::FileSearch($v) => $body,
            T::WebSearch($v) => $body,
            T::ApprovalRequest($v) => $body,
            T::Checkpoint($v) => $body,
            T::RunInterruptRequest($v) => $body,
            T::RunInterruptResult($v) => $body,
            T::SystemNotice($v) => $body,
            T::Error($v) => $body,
            T::Compaction($v) => $body,
            T::Handoff($v) => $body,
            T::Fork($v) => $body,
            T::ThreadCreated($v) => $body,
            T::SecretRequest($v) => $body,
            T::LinkRequest($v) => $body,
            T::FeedbackRequest($v) => $body,
            T::HandoffRequest($v) => $body,
            T::Subagent($v) => $body,
            T::DynamicTool($v) => $body,
        }
    }};
}

/// Some kinds declare this id `NullOr`, others `optional(NullOr)`.
trait ProviderThread {
    fn id_str(&self) -> Option<&str>;
}

impl ProviderThread for Option<ProviderThreadId> {
    fn id_str(&self) -> Option<&str> {
        self.as_ref().map(ProviderThreadId::as_str)
    }
}

impl ProviderThread for Option<Option<ProviderThreadId>> {
    fn id_str(&self) -> Option<&str> {
        self.as_ref()
            .and_then(Option::as_ref)
            .map(ProviderThreadId::as_str)
    }
}

pub fn id(item: &TurnItem) -> &TurnItemId {
    each_item!(item, v => &v.id)
}

pub fn thread_id(item: &TurnItem) -> &ThreadId {
    each_item!(item, v => &v.thread_id)
}

pub fn run_id(item: &TurnItem) -> Option<&RunId> {
    each_item!(item, v => v.run_id.as_ref())
}

pub fn node_id(item: &TurnItem) -> Option<&NodeId> {
    each_item!(item, v => v.node_id.as_ref())
}

pub fn provider_thread_id(item: &TurnItem) -> Option<&str> {
    each_item!(item, v => v.provider_thread_id.id_str())
}

pub fn provider_turn_id(item: &TurnItem) -> Option<&str> {
    each_item!(item, v => v.provider_turn_id.as_ref().map(|id| id.as_str()))
}

pub fn ordinal(item: &TurnItem) -> u64 {
    each_item!(item, v => v.ordinal)
}

pub fn status(item: &TurnItem) -> Status {
    each_item!(item, v => v.status)
}

/// Makes a record stand for the row with these columns.
pub(crate) fn place(
    item: &mut TurnItem,
    id: TurnItemId,
    run_id: Option<RunId>,
    node_id: Option<NodeId>,
    ordinal: u64,
    status: Status,
) {
    each_item!(item, v => {
        v.id = id;
        v.run_id = run_id;
        v.node_id = node_id;
        v.ordinal = ordinal;
        v.status = status;
    });
}

/// Makes the item stand for the folded work that it is the first row of.
pub(crate) fn set_deferred_work(item: &mut TurnItem, work: crate::fold::DeferredWork) {
    each_item!(item, v => v.deferred_work = Some(work));
}

/// The message a user or assistant item shows.
pub fn message_id(item: &TurnItem) -> Option<&MessageId> {
    match item {
        TurnItem::UserMessage(v) => Some(&v.message_id),
        TurnItem::AssistantMessage(v) => Some(&v.message_id),
        _ => None,
    }
}

/// A user message that opens a turn (`isThreadHistoryTurnStart`).
pub fn is_turn_start(item: &TurnItem) -> bool {
    use talia_contracts::OrchestrationV2UserMessageInputIntent as Intent;
    matches!(item, TurnItem::UserMessage(message)
        if matches!(message.input_intent, Intent::TurnStart | Intent::QueuedTurn))
}

/// A turn a person opened (`isThreadHistoryUserTurn`).
pub fn is_user_turn(item: &TurnItem) -> bool {
    use talia_contracts::OrchestrationV2Actor as Actor;
    is_turn_start(item)
        && matches!(item, TurnItem::UserMessage(message) if message.created_by == Actor::User)
}

/// The order upstream sorts loose items into.
pub fn by_ordinal_then_id(left: &TurnItem, right: &TurnItem) -> std::cmp::Ordering {
    ordinal(left)
        .cmp(&ordinal(right))
        .then_with(|| talia_prims::collate::locale_compare(id(left).as_str(), id(right).as_str()))
}
