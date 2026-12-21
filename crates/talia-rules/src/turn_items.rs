//! The fields every turn item has, whatever its type.

use talia_contracts::OrchestrationV2TurnItemStatus as TurnItemStatus;
use talia_model::{NodeId, ProviderThreadId, RunId, ThreadId, Timestamp, TurnItem, TurnItemId};

/// Upstream's `OrchestrationV2TurnItemBase`.
pub trait TurnItemFields {
    fn id(&self) -> &TurnItemId;
    fn thread_id(&self) -> &ThreadId;
    fn run_id(&self) -> Option<&RunId>;
    fn node_id(&self) -> Option<&NodeId>;
    fn provider_thread_id(&self) -> Option<&ProviderThreadId>;
    fn ordinal(&self) -> u64;
    fn status(&self) -> TurnItemStatus;
    fn title(&self) -> Option<&str>;
    fn updated_at(&self) -> Timestamp;
}

/// `providerThreadId` is optional on a fork row and nullable elsewhere.
trait PresentId {
    fn present(&self) -> Option<&ProviderThreadId>;
}

impl PresentId for Option<ProviderThreadId> {
    fn present(&self) -> Option<&ProviderThreadId> {
        self.as_ref()
    }
}

impl PresentId for Option<Option<ProviderThreadId>> {
    fn present(&self) -> Option<&ProviderThreadId> {
        self.as_ref().and_then(Option::as_ref)
    }
}

macro_rules! turn_item_fields {
    ($($variant:ident),*) => {
        macro_rules! field {
            ($item:ident, $of:ident => $value:expr) => {
                match $item {
                    $(TurnItem::$variant($of) => $value,)*
                }
            };
        }

        impl TurnItemFields for TurnItem {
            fn id(&self) -> &TurnItemId {
                field!(self, item => &item.id)
            }
            fn thread_id(&self) -> &ThreadId {
                field!(self, item => &item.thread_id)
            }
            fn run_id(&self) -> Option<&RunId> {
                field!(self, item => item.run_id.as_ref())
            }
            fn node_id(&self) -> Option<&NodeId> {
                field!(self, item => item.node_id.as_ref())
            }
            fn provider_thread_id(&self) -> Option<&ProviderThreadId> {
                field!(self, item => item.provider_thread_id.present())
            }
            fn ordinal(&self) -> u64 {
                field!(self, item => item.ordinal)
            }
            fn status(&self) -> TurnItemStatus {
                field!(self, item => item.status)
            }
            fn title(&self) -> Option<&str> {
                field!(self, item => item.title.as_deref())
            }
            fn updated_at(&self) -> Timestamp {
                field!(self, item => item.updated_at)
            }
        }
    };
}

turn_item_fields!(
    Notification,
    UserMessage,
    AssistantMessage,
    Reasoning,
    ProposedPlan,
    TodoList,
    UserInputRequest,
    FileChange,
    CommandExecution,
    FileSearch,
    WebSearch,
    ApprovalRequest,
    Checkpoint,
    RunInterruptRequest,
    RunInterruptResult,
    SystemNotice,
    Error,
    Compaction,
    Handoff,
    Fork,
    ThreadCreated,
    SecretRequest,
    LinkRequest,
    FeedbackRequest,
    HandoffRequest,
    Subagent,
    DynamicTool
);
