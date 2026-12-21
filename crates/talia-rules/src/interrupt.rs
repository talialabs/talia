//! The row that ends a stopped run (`runInterruptResult.ts`).

use talia_contracts::OrchestrationV2TurnItemRunInterruptResult as InterruptResult;
use talia_model::{Node, ProviderThread, Run, Timestamp, TurnItem, derive};

/// The reason shown when the provider gives none
/// (`RUN_STOPPED_BY_PROVIDER_REASON`).
pub const RUN_STOPPED_BY_PROVIDER_REASON: &str = "Stopped by the provider";

/// `makeInterruptResultTurnItem`.
#[must_use]
pub fn interrupt_result_turn_item(
    run: &Run,
    root_node: &Node,
    provider_thread: &ProviderThread,
    reason: Option<&str>,
    completed_at: Timestamp,
) -> TurnItem {
    TurnItem::RunInterruptResult(Box::new(InterruptResult {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::run_signal_turn_item(&run.id, "interrupt-result"),
        thread_id: run.thread_id.clone(),
        run_id: Some(run.id.clone()),
        node_id: Some(root_node.id.clone()),
        provider_thread_id: Some(provider_thread.id.clone()),
        provider_turn_id: root_node.provider_turn_id.clone(),
        native_item_ref: None,
        parent_item_id: Some(derive::run_signal_turn_item(&run.id, "interrupt-request")),
        ordinal: run.ordinal * 100 + 98,
        status: talia_contracts::OrchestrationV2TurnItemStatus::Interrupted,
        title: Some("Interrupted".to_owned()),
        started_at: Some(completed_at),
        completed_at: Some(completed_at),
        updated_at: completed_at,
        r#type: Default::default(),
        message: reason.unwrap_or(RUN_STOPPED_BY_PROVIDER_REASON).to_owned(),
    }))
}
