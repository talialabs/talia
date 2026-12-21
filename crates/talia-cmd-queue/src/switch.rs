//! What becomes of the agent's session when the next run is on another model
//! (`ProviderSwitchService.ts:64-203`, `ProviderSessionTransitionPolicy.ts`).

use std::cmp::Reverse;

use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_kernel::DispatchError;
use talia_model::*;
use talia_provider::SelectionTransition;
use talia_rules as rules;

use crate::Queue;
use crate::common::failed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transition {
    /// The session takes the new selection with its next turn.
    InSession,
    /// A new process resumes the same native conversation.
    Restart,
    /// The other agent gets the conversation as text.
    Handoff,
}

#[derive(Debug)]
pub(crate) struct Plan {
    pub transition: Transition,
    /// Sessions the new one replaces.
    pub releases: Vec<ProviderSessionId>,
}

pub(crate) fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}

impl Queue {
    /// `ProviderSwitchService.plan` from `current` to the run's selection.
    ///
    /// Two instances never share a conversation here: the catalog has no
    /// continuation keys, and upstream's default key names the instance.
    pub(crate) async fn plan_switch(
        &self,
        records: &ThreadRecords,
        current: &ModelSelection,
        run: &Run,
    ) -> Result<Plan, DispatchError> {
        let target = &run.model_selection;
        let handoff = || Plan {
            transition: Transition::Handoff,
            releases: { records.provider_sessions.iter() }
                .filter(|session| {
                    is_live(session) && session.provider_instance_id != target.instance_id
                })
                .map(|session| session.id.clone())
                .collect(),
        };
        if current.instance_id != target.instance_id {
            return Ok(handoff());
        }
        let mut sessions: Vec<&ProviderSession> = { records.provider_sessions.iter() }
            .filter(|session| session.provider_instance_id == current.instance_id)
            .collect();
        sessions.sort_by_key(|session| Reverse(session.updated_at));
        let live = sessions.iter().find(|session| is_live(session)).copied();
        let has_conversation = records.provider_threads.iter().any(|thread| {
            Some(&thread.id) == records.thread.active_provider_thread_id.as_ref()
                && thread.provider_instance_id == current.instance_id
                && thread.native_thread_ref.is_some()
        });
        if live.is_none() && !has_conversation {
            return Ok(handoff());
        }
        let in_session = Plan {
            transition: Transition::InSession,
            releases: Vec::new(),
        };
        if rules::model_selections_equal(current, target) {
            return Ok(in_session);
        }
        // Without a session record there is nothing to switch in place; the next
        // session starts with the new selection.
        let Some(session) = live.or(sessions.first().copied()) else {
            return Ok(in_session);
        };
        let adapter = self.adapter(&run.id, &target.instance_id).await?;
        let planned = adapter.plan_selection_transition(current, target, &session.capabilities);
        match planned.await.map_err(|error| failed(&run.id, error))? {
            SelectionTransition::ApplyOnNextTurn => Ok(in_session),
            SelectionTransition::RestartSession => Ok(Plan {
                transition: Transition::Restart,
                releases: live.map(|session| session.id.clone()).into_iter().collect(),
            }),
            SelectionTransition::CreateWithHandoff => Ok(handoff()),
            SelectionTransition::Reject { reason } => Err(failed(&run.id, reason)),
        }
    }
}
