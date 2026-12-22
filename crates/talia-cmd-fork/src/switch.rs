//! What becomes of the agent's session when a conversation goes on with another
//! model or provider instance (`ProviderSwitchService.ts:64-203`,
//! `ProviderSessionTransitionPolicy.ts`).

use std::cmp::Reverse;

use talia_app::Want;
use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_kernel::{Cause, SwitchPlan, SwitchTransition, cause};
use talia_model::*;
use talia_provider::{AdapterCatalog, SelectionTransition};
use talia_rules as rules;

/// `ProviderSwitchPlanError`: it reaches the user through its cause.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Rejected(String);

fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}

pub(crate) async fn plan(
    adapters: &Want<dyn AdapterCatalog>,
    records: &ThreadRecords,
    current: &ModelSelection,
    target: &ModelSelection,
) -> Result<SwitchPlan, Cause> {
    let rejected = |why: &str| cause(Rejected(why.to_owned()));
    let unavailable = || rejected("The target provider instance is unavailable.");
    let catalog = adapters.get().ok_or_else(unavailable)?;
    let instance_changed = current.instance_id != target.instance_id;
    let from = catalog.metadata(&current.instance_id).await;
    let to = catalog.metadata(&target.instance_id).await;
    let to = to.ok_or_else(unavailable)?;
    let adapter = catalog.get(&target.instance_id).await;
    let adapter = adapter.ok_or_else(unavailable)?;

    let mut sessions: Vec<&ProviderSession> = { records.provider_sessions.iter() }
        .filter(|session| session.provider_instance_id == current.instance_id)
        .collect();
    sessions.sort_by_key(|session| Reverse(session.updated_at));
    let live = sessions.iter().find(|session| is_live(session)).copied();
    let has_conversation = live.is_some()
        || records.provider_threads.iter().any(|thread| {
            Some(&thread.id) == records.thread.active_provider_thread_id.as_ref()
                && thread.provider_instance_id == current.instance_id
                && thread.native_thread_ref.is_some()
        });
    let selection_changed = !rules::model_selections_equal(current, target);
    let known = live.or(sessions.first().copied());
    let in_place = match known {
        _ if instance_changed || !selection_changed || !has_conversation || from.is_none() => None,
        // No session record left to switch in place; the next one starts with it.
        None => Some(SelectionTransition::ApplyOnNextTurn),
        Some(session) => {
            let planned = adapter.plan_selection_transition(current, target, &session.capabilities);
            Some(planned.await.map_err(cause)?)
        }
    };

    if !to.enabled {
        return Err(unavailable());
    }
    let shares = from.is_some_and(|from| {
        has_conversation && from.driver == to.driver && from.continuation_key == to.continuation_key
    });
    let transition = if !shares {
        SwitchTransition::CreateWithHandoff
    } else if instance_changed {
        SwitchTransition::RestartAndResume
    } else {
        match in_place {
            None => SwitchTransition::Reuse,
            Some(SelectionTransition::ApplyOnNextTurn) => SwitchTransition::SwitchModelInSession,
            Some(SelectionTransition::RestartSession) => SwitchTransition::RestartAndResume,
            Some(SelectionTransition::CreateWithHandoff) => SwitchTransition::CreateWithHandoff,
            Some(SelectionTransition::Reject { reason }) => return Err(rejected(&reason)),
        }
    };
    let released = records.provider_sessions.iter().filter(|session| {
        is_live(session)
            && match transition {
                // Its peers can serve other threads.
                SwitchTransition::RestartAndResume => {
                    live.is_some_and(|live| live.id == session.id)
                }
                SwitchTransition::CreateWithHandoff => {
                    session.provider_instance_id != target.instance_id
                }
                SwitchTransition::Reuse | SwitchTransition::SwitchModelInSession => false,
            }
    });
    Ok(SwitchPlan {
        instance_changed,
        transition,
        releases: released.map(|session| session.id.clone()).collect(),
    })
}
