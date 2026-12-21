//! The fields every kind of turn item has.

use talia_contracts::OrchestrationV2TurnItemStatus;
use talia_model::{
    NodeId, ProviderThreadId, ProviderTurnId, RunId, ThreadId, Timestamp, TurnItem, TurnItemId,
};

macro_rules! each_variant {
    ($item:expr, $inner:ident => $body:expr) => {
        match $item {
            TurnItem::Notification($inner) => $body,
            TurnItem::UserMessage($inner) => $body,
            TurnItem::AssistantMessage($inner) => $body,
            TurnItem::Reasoning($inner) => $body,
            TurnItem::ProposedPlan($inner) => $body,
            TurnItem::TodoList($inner) => $body,
            TurnItem::UserInputRequest($inner) => $body,
            TurnItem::FileChange($inner) => $body,
            TurnItem::CommandExecution($inner) => $body,
            TurnItem::FileSearch($inner) => $body,
            TurnItem::WebSearch($inner) => $body,
            TurnItem::ApprovalRequest($inner) => $body,
            TurnItem::Checkpoint($inner) => $body,
            TurnItem::RunInterruptRequest($inner) => $body,
            TurnItem::RunInterruptResult($inner) => $body,
            TurnItem::SystemNotice($inner) => $body,
            TurnItem::Error($inner) => $body,
            TurnItem::Compaction($inner) => $body,
            TurnItem::Handoff($inner) => $body,
            TurnItem::Fork($inner) => $body,
            TurnItem::ThreadCreated($inner) => $body,
            TurnItem::SecretRequest($inner) => $body,
            TurnItem::LinkRequest($inner) => $body,
            TurnItem::FeedbackRequest($inner) => $body,
            TurnItem::HandoffRequest($inner) => $body,
            TurnItem::Subagent($inner) => $body,
            TurnItem::DynamicTool($inner) => $body,
        }
    };
}

// The SQL fold reads the fields `place` does not.
#[allow(dead_code)]
pub(crate) struct TurnItemFields<'a> {
    pub id: &'a TurnItemId,
    pub thread_id: &'a ThreadId,
    pub run_id: Option<&'a RunId>,
    pub node_id: Option<&'a NodeId>,
    pub provider_thread_id: Option<&'a ProviderThreadId>,
    pub provider_turn_id: Option<&'a ProviderTurnId>,
    pub parent_item_id: Option<&'a TurnItemId>,
    pub ordinal: u64,
    pub kind: &'static str,
    pub status: &'static str,
    pub state: OrchestrationV2TurnItemStatus,
    pub updated_at: Timestamp,
}

impl<'a> TurnItemFields<'a> {
    pub(crate) fn of(item: &'a TurnItem) -> Self {
        each_variant!(item, item => {
            fn kind<T: Tag>(_: &T) -> &'static str {
                T::VALUE
            }
            Self {
                id: &item.id,
                thread_id: &item.thread_id,
                run_id: item.run_id.as_ref(),
                node_id: item.node_id.as_ref(),
                provider_thread_id: item.provider_thread_id.flat(),
                provider_turn_id: item.provider_turn_id.as_ref(),
                parent_item_id: item.parent_item_id.as_ref(),
                ordinal: item.ordinal,
                kind: kind(&item.r#type),
                status: item.status.as_str(),
                state: item.status,
                updated_at: item.updated_at,
            }
        })
    }
}

/// `providerThreadId` is optional on a fork item and nullable on the others.
trait Flat<T> {
    fn flat(&self) -> Option<&T>;
}

impl<T> Flat<T> for Option<T> {
    fn flat(&self) -> Option<&T> {
        self.as_ref()
    }
}

impl<T> Flat<T> for Option<Option<T>> {
    fn flat(&self) -> Option<&T> {
        self.as_ref().and_then(Option::as_ref)
    }
}

pub(crate) fn set_ordinal(item: &mut TurnItem, ordinal: u64) {
    each_variant!(item, item => item.ordinal = ordinal);
}

/// The `type` of a turn item's struct.
pub(crate) trait Tag {
    const VALUE: &'static str;
}

macro_rules! tags {
    ($($name:ident),* $(,)?) => {
        $(impl Tag for talia_contracts::lit::$name {
            const VALUE: &'static str = talia_contracts::lit::$name::VALUE;
        })*
    };
}

tags!(
    ApprovalRequest,
    AssistantMessage,
    Checkpoint,
    CommandExecution,
    Compaction,
    DynamicTool,
    Error,
    FeedbackRequest,
    FileChange,
    FileSearch,
    Fork,
    Handoff,
    HandoffRequest,
    LinkRequest,
    Notification,
    ProposedPlan,
    Reasoning,
    RunInterruptRequest,
    RunInterruptResult,
    SecretRequest,
    Subagent,
    SystemNotice,
    ThreadCreated2,
    TodoList,
    UserInputRequest,
    UserMessage,
    WebSearch,
);
