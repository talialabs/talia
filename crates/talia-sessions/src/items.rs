//! What all turn items have in common. The contract's union has no accessors.

use talia_contracts::{OrchestrationV2ExecutionNodeStatus, OrchestrationV2TurnItemStatus};
use talia_model::*;

pub(crate) use talia_contracts::OrchestrationV2ExecutionNodeStatus as NodeStatus;
pub(crate) use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;

macro_rules! any_item {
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

pub(crate) struct Head<'a> {
    pub id: &'a TurnItemId,
    pub thread_id: &'a ThreadId,
    pub run_id: Option<&'a RunId>,
    pub node_id: Option<&'a NodeId>,
    pub provider_thread_id: Option<&'a ProviderThreadId>,
    pub status: ItemStatus,
    pub started_at: Option<Timestamp>,
    pub updated_at: Timestamp,
}

/// One item type has a provider thread that may also be absent.
trait Known {
    fn known(&self) -> Option<&ProviderThreadId>;
}

impl Known for Option<ProviderThreadId> {
    fn known(&self) -> Option<&ProviderThreadId> {
        self.as_ref()
    }
}

impl Known for Option<Option<ProviderThreadId>> {
    fn known(&self) -> Option<&ProviderThreadId> {
        self.as_ref()?.as_ref()
    }
}

pub(crate) fn head(item: &TurnItem) -> Head<'_> {
    any_item!(item, i => Head {
        id: &i.id,
        thread_id: &i.thread_id,
        run_id: i.run_id.as_ref(),
        node_id: i.node_id.as_ref(),
        provider_thread_id: i.provider_thread_id.known(),
        status: i.status,
        started_at: i.started_at,
        updated_at: i.updated_at,
    })
}

/// The item with an end.
pub(crate) fn ended(
    mut item: TurnItem,
    status: ItemStatus,
    completed_at: Timestamp,
    now: Timestamp,
) -> TurnItem {
    any_item!(&mut item, i => {
        i.status = status;
        i.completed_at = Some(completed_at);
        i.updated_at = now;
    });
    item
}

pub(crate) fn is_active(status: OrchestrationV2TurnItemStatus) -> bool {
    use OrchestrationV2TurnItemStatus::{Pending, Running, Waiting};
    matches!(status, Pending | Running | Waiting)
}

/// `isOrchestrationV2WorkActive`
pub(crate) fn node_is_active(status: OrchestrationV2ExecutionNodeStatus) -> bool {
    use OrchestrationV2ExecutionNodeStatus::{Pending, Running, Waiting};
    matches!(status, Pending | Running | Waiting)
}
