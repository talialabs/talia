//! Changing a thread's model or provider: what `talia-cmd-fork` decides about
//! the session, with the errors of `thread.model-selection.set`.

use std::sync::Arc;

use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_kernel::{Decide, DispatchError, SwitchPlan, cause};
use talia_model::{Command, ModelSelection, ProviderSession, ThreadRecords};

use crate::Services;

pub(crate) fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}

/// `records` has the sessions and the provider threads.
pub(crate) async fn plan(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    records: &ThreadRecords,
    target: &ModelSelection,
) -> Result<SwitchPlan, DispatchError> {
    let adapter = match services.adapters.get() {
        Some(adapters) => adapters.get(&target.instance_id).await,
        None => None,
    };
    let handoffs = services.handoffs.get().map(Arc::clone);
    let (Some(_), Some(handoffs)) = (adapter, handoffs) else {
        return Err(DispatchError::Adapter {
            command_id: command.command_id().clone(),
            provider_instance_id: target.instance_id.clone(),
            cause: Some(cause(format!(
                "Provider instance {} is not available.",
                target.instance_id
            ))),
        });
    };
    let current = &records.thread.model_selection;
    let plan = handoffs.plan_switch(records, current, target).await;
    plan.map_err(|error| cx.fail(command, error))
}
