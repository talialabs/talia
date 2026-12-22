//! Building the records of upstream's schema.

use talia_contracts::{
    OrchestrationV2ExecutionNodeKind, OrchestrationV2ExecutionNodeStatus,
    OrchestrationV2NativeRefStrength, OrchestrationV2ProviderRef,
    OrchestrationV2ProviderTurnStatus, OrchestrationV2SubagentStatus,
    OrchestrationV2TurnItemStatus, ToolActivityIcon, ToolActivitySource, TrimmedNonEmptyString,
};
use talia_model::*;

/// The statuses this crate gives to turns, nodes, items and subagents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Running,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}

macro_rules! status_into {
    ($($target:ident),*) => {$(
        impl From<Status> for $target {
            fn from(status: Status) -> Self {
                match status {
                    Status::Running => Self::Running,
                    Status::Completed => Self::Completed,
                    Status::Failed => Self::Failed,
                    Status::Interrupted => Self::Interrupted,
                    Status::Cancelled => Self::Cancelled,
                }
            }
        }
    )*};
}

status_into!(
    OrchestrationV2ExecutionNodeStatus,
    OrchestrationV2ProviderTurnStatus,
    OrchestrationV2SubagentStatus,
    OrchestrationV2TurnItemStatus
);

pub(crate) use OrchestrationV2NativeRefStrength::{Strong, Weak};

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from("claudeAgent".to_owned()).expect("a driver name is not blank")
}

/// Upstream's schema trims these strings and refuses blank ones.
pub(crate) fn non_blank(text: &str) -> Option<TrimmedNonEmptyString> {
    TrimmedNonEmptyString::try_from(text.to_owned()).ok()
}

pub(crate) fn native_ref(
    native_id: &str,
    strength: OrchestrationV2NativeRefStrength,
) -> OrchestrationV2ProviderRef {
    OrchestrationV2ProviderRef {
        driver: driver(),
        native_id: non_blank(native_id),
        strength,
        fingerprint: None,
        ordinal: None,
    }
}

/// The fields every turn item has.
#[derive(Clone, Debug)]
pub(crate) struct Common {
    pub id: TurnItemId,
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub node_id: Option<NodeId>,
    pub provider_thread_id: Option<ProviderThreadId>,
    pub provider_turn_id: Option<ProviderTurnId>,
    pub native: Option<OrchestrationV2ProviderRef>,
    pub ordinal: u64,
    pub status: Status,
    pub title: Option<String>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub updated_at: Timestamp,
    pub non_execution: Option<String>,
    pub icon: Option<ToolActivityIcon>,
    pub source: Option<ToolActivitySource>,
}

/// `item!(Variant, Struct, common, { own fields })`.
macro_rules! item {
    ($variant:ident, $record:ident, $common:expr, { $($field:ident: $value:expr),* $(,)? }) => {{
        let common: $crate::items::Common = $common;
        talia_model::TurnItem::$variant(Box::new(talia_contracts::$record {
            deferred_work: None,
            tool_non_execution_kind: common.non_execution.map(Some),
            tool_surface: None,
            tool_icon: common.icon.map(Some),
            tool_source: common.source.map(Some),
            id: common.id,
            thread_id: common.thread_id,
            run_id: common.run_id,
            node_id: common.node_id,
            provider_thread_id: common.provider_thread_id,
            provider_turn_id: common.provider_turn_id,
            native_item_ref: common.native,
            parent_item_id: None,
            ordinal: common.ordinal,
            status: common.status.into(),
            title: common.title,
            started_at: common.started_at,
            completed_at: common.completed_at,
            updated_at: common.updated_at,
            r#type: talia_contracts::lit::$variant,
            $($field: $value),*
        }))
    }};
}
pub(crate) use item;

/// An execution node of a native item.
pub(crate) struct NodeOf<'a> {
    pub native_item_id: &'a str,
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub parent: Option<NodeId>,
    pub root: NodeId,
    pub kind: OrchestrationV2ExecutionNodeKind,
    pub status: Status,
    pub provider_thread_id: Option<ProviderThreadId>,
    pub provider_turn_id: Option<ProviderTurnId>,
    pub started_at: Timestamp,
    pub completed_at: Option<Timestamp>,
}

pub(crate) fn node(of: NodeOf<'_>) -> Node {
    Node {
        id: node_id(of.native_item_id),
        thread_id: of.thread_id,
        run_id: of.run_id,
        parent_node_id: of.parent,
        root_node_id: of.root,
        kind: of.kind,
        status: of.status.into(),
        counts_for_run: false,
        provider_thread_id: of.provider_thread_id,
        provider_turn_id: of.provider_turn_id,
        native_item_ref: Some(native_ref(of.native_item_id, Strong)),
        runtime_request_id: None,
        checkpoint_scope_id: None,
        started_at: Some(of.started_at),
        completed_at: of.completed_at,
    }
}

pub(crate) fn node_id(native_item_id: &str) -> NodeId {
    derive::node_from_provider_item(&driver(), native_item_id)
}

pub(crate) fn item_id(native_item_id: &str) -> TurnItemId {
    derive::turn_item_from_provider_item(&driver(), native_item_id)
}
