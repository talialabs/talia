//! The fields all 27 kinds of turn item share, and the statuses of the records
//! a turn writes. The contract generates a type for each and nothing common.

use talia_contracts::{
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderTurnStatus as ProviderTurnStatus,
    OrchestrationV2RunAttemptStatus as AttemptStatus, OrchestrationV2SubagentStatus as SubagentStatus,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_model::*;

macro_rules! each {
    ($item:expr, $body:ident => $result:expr) => {
        match $item {
            TurnItem::Notification($body) => $result,
            TurnItem::UserMessage($body) => $result,
            TurnItem::AssistantMessage($body) => $result,
            TurnItem::Reasoning($body) => $result,
            TurnItem::ProposedPlan($body) => $result,
            TurnItem::TodoList($body) => $result,
            TurnItem::UserInputRequest($body) => $result,
            TurnItem::FileChange($body) => $result,
            TurnItem::CommandExecution($body) => $result,
            TurnItem::FileSearch($body) => $result,
            TurnItem::WebSearch($body) => $result,
            TurnItem::ApprovalRequest($body) => $result,
            TurnItem::Checkpoint($body) => $result,
            TurnItem::RunInterruptRequest($body) => $result,
            TurnItem::RunInterruptResult($body) => $result,
            TurnItem::SystemNotice($body) => $result,
            TurnItem::Error($body) => $result,
            TurnItem::Compaction($body) => $result,
            TurnItem::Handoff($body) => $result,
            TurnItem::Fork($body) => $result,
            TurnItem::ThreadCreated($body) => $result,
            TurnItem::SecretRequest($body) => $result,
            TurnItem::LinkRequest($body) => $result,
            TurnItem::FeedbackRequest($body) => $result,
            TurnItem::HandoffRequest($body) => $result,
            TurnItem::Subagent($body) => $result,
            TurnItem::DynamicTool($body) => $result,
        }
    };
}

pub(crate) trait ItemFields {
    fn id(&self) -> &TurnItemId;
    fn thread_id(&self) -> &ThreadId;
    fn run_id(&self) -> Option<&RunId>;
    fn node_id(&self) -> Option<&NodeId>;
    fn provider_thread_id(&self) -> Option<&ProviderThreadId>;
    fn provider_turn_id(&self) -> Option<&ProviderTurnId>;
    fn ordinal(&self) -> u64;
    fn status(&self) -> ItemStatus;
    fn is_active(&self) -> bool {
        self.status().is_active()
    }
    /// The item with its status, and with its end time when it is over.
    fn ended(&self, status: ItemStatus, at: Timestamp) -> Self;
    /// Work that can go on after the turn that started it.
    fn is_background_capable(&self) -> bool;
    /// A tool call that only a living agent process can end.
    fn is_process_bound(&self) -> bool;
}

/// One kind of item can also have an explicit `null` here.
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
        self.as_ref()?.as_ref()
    }
}

impl ItemFields for TurnItem {
    fn id(&self) -> &TurnItemId {
        each!(self, item => &item.id)
    }
    fn thread_id(&self) -> &ThreadId {
        each!(self, item => &item.thread_id)
    }
    fn run_id(&self) -> Option<&RunId> {
        each!(self, item => item.run_id.as_ref())
    }
    fn node_id(&self) -> Option<&NodeId> {
        each!(self, item => item.node_id.as_ref())
    }
    fn provider_thread_id(&self) -> Option<&ProviderThreadId> {
        each!(self, item => Flat::flat(&item.provider_thread_id))
    }
    fn provider_turn_id(&self) -> Option<&ProviderTurnId> {
        each!(self, item => item.provider_turn_id.as_ref())
    }
    fn ordinal(&self) -> u64 {
        each!(self, item => item.ordinal)
    }
    fn status(&self) -> ItemStatus {
        each!(self, item => item.status)
    }
    fn ended(&self, status: ItemStatus, at: Timestamp) -> Self {
        let mut ended = self.clone();
        each!(&mut ended, item => {
            item.status = status;
            item.completed_at = (!status.is_active()).then_some(at);
            item.updated_at = at;
        });
        match &mut ended {
            Self::AssistantMessage(item) => item.streaming &= status.is_active(),
            Self::Reasoning(item) => item.streaming &= status.is_active(),
            _ => {}
        }
        ended
    }
    fn is_background_capable(&self) -> bool {
        self.is_process_bound() || matches!(self, Self::Subagent(_))
    }
    fn is_process_bound(&self) -> bool {
        matches!(self, Self::CommandExecution(_) | Self::DynamicTool(_))
    }
}

/// `isOrchestrationV2WorkActive`
pub(crate) trait Active {
    fn is_active(self) -> bool;
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Completed,
    Interrupted,
    Cancelled,
    Failed,
}

macro_rules! work_status {
    ($($status:ident),*) => {$(
        impl Active for $status {
            fn is_active(self) -> bool {
                matches!(self, Self::Pending | Self::Running | Self::Waiting)
            }
        }
    )*};
}
work_status!(ItemStatus, SubagentStatus, NodeStatus);

macro_rules! from_end {
    ($($status:ident),*) => {$(
        impl From<End> for $status {
            fn from(end: End) -> Self {
                match end {
                    End::Completed => Self::Completed,
                    End::Interrupted => Self::Interrupted,
                    End::Cancelled => Self::Cancelled,
                    End::Failed => Self::Failed,
                }
            }
        }
    )*};
}
from_end!(
    ItemStatus,
    SubagentStatus,
    NodeStatus,
    RunStatus,
    AttemptStatus,
    ProviderTurnStatus
);

pub(crate) fn is_ended_turn(status: ProviderTurnStatus) -> bool {
    !matches!(
        status,
        ProviderTurnStatus::Pending | ProviderTurnStatus::Running
    )
}

/// `undefined` and `null` in one: the value of an optional field.
pub(crate) fn given<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}
