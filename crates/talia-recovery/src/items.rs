//! What all turn items have in common. The contract's union has no accessors.

use talia_model::*;

use crate::names::*;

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
    pub run_id: Option<&'a RunId>,
    pub node_id: Option<&'a NodeId>,
    pub provider_thread_id: Option<&'a ProviderThreadId>,
    pub native_id: Option<&'a str>,
    pub status: ItemStatus,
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
        run_id: i.run_id.as_ref(),
        node_id: i.node_id.as_ref(),
        provider_thread_id: i.provider_thread_id.known(),
        native_id: i.native_item_ref.as_ref().and_then(|native| native.native_id.as_deref()),
        status: i.status,
    })
}

/// A command, a tool or a subagent: what can outlive the turn that started it.
pub(crate) fn can_run_in_background(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::CommandExecution(_) | TurnItem::DynamicTool(_) | TurnItem::Subagent(_)
    )
}

/// A `delegate_task` child. Its own thread is recovered on its own and reports
/// back, so it is not the agent's background work.
pub(crate) fn is_delegation_item(item: &TurnItem) -> bool {
    matches!(item, TurnItem::Subagent(task)
        if task.origin == ItemOrigin::AppOwned
            && (task.child_thread_id.is_some() || task.remote_child.is_some()))
}

pub(crate) fn is_delegation(task: &Subagent) -> bool {
    task.origin == SubagentOrigin::AppOwned
        && (task.child_thread_id.is_some() || task.remote_child.is_some())
}

/// `cancelledItem`
pub(crate) fn cancelled(mut item: TurnItem, now: Timestamp) -> TurnItem {
    match &mut item {
        TurnItem::AssistantMessage(item) => item.streaming = false,
        TurnItem::Reasoning(item) => item.streaming = false,
        TurnItem::ProposedPlan(item) => item.streaming = false,
        TurnItem::SecretRequest(item) if item.secret_status == SecretStatus::Pending => {
            item.secret_status = SecretStatus::Cancelled;
        }
        _ => {}
    }
    ended(item, now)
}

/// As cancelled, and nothing else.
pub(crate) fn ended(mut item: TurnItem, now: Timestamp) -> TurnItem {
    any_item!(&mut item, i => {
        i.status = ItemStatus::Cancelled;
        i.completed_at = Some(now);
        i.updated_at = now;
    });
    item
}

/// Pending, running or waiting (`isOrchestrationV2WorkActive`), for the status
/// types that have these.
pub(crate) trait Open {
    fn is_open(&self) -> bool;
}

macro_rules! open {
    ($($status:ty),*) => {
        $(impl Open for $status {
            fn is_open(&self) -> bool {
                matches!(self, Self::Pending | Self::Running | Self::Waiting)
            }
        })*
    };
}
open!(ItemStatus, NodeStatus, SubagentStatus);

/// A provider turn has no `waiting`.
impl Open for TurnStatus {
    fn is_open(&self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

pub(crate) fn is_user_input(kind: &RequestKind) -> bool {
    *kind == RequestKind::Variant1(OtherRequestKind::UserInput)
}

/// Neither stopped nor failed.
pub(crate) fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}
