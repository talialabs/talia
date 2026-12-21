//! Changing a thread's model or provider: `ProviderSwitchService.plan` and
//! `decideProviderSessionTransition` (`ProviderSessionTransitionPolicy.ts`),
//! as far as `thread.model-selection.set` reads the answer.

use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_kernel::{Decide, DispatchError, cause};
use talia_model::{
    Command, ModelSelection, ProviderSession, ProviderSessionId, ProviderThread, Thread,
};
use talia_provider::{AdapterCatalog, SelectionTransition};
use talia_rules::model_selections_equal;

use crate::helpers::refuse;

pub(crate) struct SwitchPlan {
    pub instance_changed: bool,
    /// Live sessions the change ends.
    pub release: Vec<ProviderSessionId>,
}

pub(crate) fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}

enum Transition {
    Keep,
    RestartAndResume,
    CreateWithHandoff,
}

pub(crate) async fn plan(
    adapters: Option<&dyn AdapterCatalog>,
    cx: &Decide<'_>,
    command: &Command,
    thread: &Thread,
    sessions: &[ProviderSession],
    provider_threads: &[ProviderThread],
    target: &ModelSelection,
) -> Result<SwitchPlan, DispatchError> {
    let unknown = || DispatchError::Adapter {
        command_id: command.command_id().clone(),
        provider_instance_id: target.instance_id.clone(),
        cause: Some(cause(format!(
            "Provider instance {} is not available.",
            target.instance_id
        ))),
    };
    let adapters = adapters.ok_or_else(unknown)?;
    let adapter = adapters
        .get(&target.instance_id)
        .await
        .ok_or_else(unknown)?;

    let current = &thread.model_selection;
    let instance_changed = current.instance_id != target.instance_id;
    let current_instance = adapters.metadata(&current.instance_id).await;
    let target_instance = adapters.metadata(&target.instance_id).await;
    let mut current_sessions: Vec<&ProviderSession> = sessions
        .iter()
        .filter(|session| session.provider_instance_id == current.instance_id)
        .collect();
    current_sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
    let current_session = current_sessions.iter().copied().find(|s| is_live(s));
    let negotiated = current_session
        .or_else(|| current_sessions.first().copied())
        .map(|session| &session.capabilities);
    let has_native_thread = provider_threads.iter().any(|provider_thread| {
        thread.active_provider_thread_id.as_ref() == Some(&provider_thread.id)
            && provider_thread.provider_instance_id == current.instance_id
            && provider_thread.native_thread_ref.is_some()
    });
    let selection_changed = !model_selections_equal(current, target);
    let continuing = current_session.is_some() || has_native_thread;

    let selection =
        if instance_changed || !selection_changed || current_instance.is_none() || !continuing {
            None
        } else {
            Some(match negotiated {
                // No session record left to switch in place; the next session starts with it.
                None => SelectionTransition::ApplyOnNextTurn,
                Some(capabilities) => adapter
                    .plan_selection_transition(current, target, capabilities)
                    .await
                    .map_err(|error| cx.fail(command, cause(error)))?,
            })
        };

    let Some(target_instance) = target_instance.filter(|instance| instance.enabled) else {
        return Err(refuse(
            cx,
            command,
            "The target provider instance is unavailable.",
        ));
    };
    let transition = match current_instance.filter(|_| continuing) {
        None => Transition::CreateWithHandoff,
        Some(from)
            if from.driver != target_instance.driver
                || from.continuation_key != target_instance.continuation_key =>
        {
            Transition::CreateWithHandoff
        }
        Some(_) => match &selection {
            Some(SelectionTransition::CreateWithHandoff) => Transition::CreateWithHandoff,
            Some(SelectionTransition::Reject { reason }) => {
                return Err(refuse(cx, command, reason.clone()));
            }
            None if selection_changed && !instance_changed => {
                return Err(refuse(
                    cx,
                    command,
                    "The provider adapter did not classify the selection change.",
                ));
            }
            Some(SelectionTransition::RestartSession) => Transition::RestartAndResume,
            _ if instance_changed => Transition::RestartAndResume,
            _ => Transition::Keep,
        },
    };

    let release = sessions
        .iter()
        .filter(|session| is_live(session))
        .filter(|session| match transition {
            // Release only the replaced session; peers can serve pooled or delegated bindings.
            Transition::RestartAndResume => {
                current_session.is_some_and(|current| current.id == session.id)
            }
            Transition::CreateWithHandoff => session.provider_instance_id != target.instance_id,
            Transition::Keep => false,
        })
        .map(|session| session.id.clone())
        .collect();
    Ok(SwitchPlan {
        instance_changed,
        release,
    })
}
