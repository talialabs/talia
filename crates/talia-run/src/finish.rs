//! The last events of a run (`writeFinalRunEvents`,
//! `RunExecutionService.ts:841-1213`). They are one transaction: the attempt,
//! the run, its root node and its native thread end together, and with them
//! whatever the turn left open.

use talia_contracts::{
    OrchestrationV2ProviderThreadStatus as ThreadStatus,
    OrchestrationV2TurnItemRunInterruptResult as InterruptResult,
    OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemSystemNotice as SystemNotice,
    OrchestrationV2TurnItemSystemNoticeLevel as NoticeLevel, lit,
};
use talia_kernel::{CancelEffects, EffectRequest, Env, Guard, PendingEffect, Write};
use talia_model::*;
use talia_provider::Disposition;
use talia_provider::failure::{FailurePlace, failure_item};

use crate::items::{End, ItemFields};
use crate::work::{OpenWork, end_children, ended_item};

const STOPPED_BY_PROVIDER: &str = "Stopped by the provider";

/// The records of a run as they were when it started.
pub(crate) struct RunRecords {
    pub run: Run,
    pub root_node: Node,
    pub checkpoint_scope: CheckpointScopeId,
    /// Without the service nothing would ever take the effect, and a capture
    /// that never ends holds back the next run.
    pub captures_checkpoints: bool,
    pub attempt: RunAttempt,
}

/// Everything the last write depends on.
pub(crate) struct Finish<'a> {
    pub thread: &'a ProviderThread,
    pub end: End,
    pub disposition: Disposition,
    /// Of an interrupt or of a stop the agent decided on.
    pub reason: Option<String>,
    /// The row of a failure that is not stored yet.
    pub failure: Option<(FailurePlace, ProviderFailure)>,
    /// How the open children end; `None` leaves them running.
    pub children: Option<(&'a OpenWork, End)>,
    /// The turn as it is when this server ends it itself.
    pub abandoned_turn: Option<&'a ProviderTurn>,
    /// Tool calls that died with their process.
    pub lost_tool_calls: &'a [TurnItem],
    pub handoffs: &'a [ContextHandoff],
    pub at: Timestamp,
}

impl RunRecords {
    fn event(&self, env: &Env, at: Timestamp, body: EventBody) -> Event {
        EventDraft::new(self.run.thread_id.clone(), at, body)
            .run(self.run.id.clone())
            .node(self.root_node.id.clone())
            .instance(self.run.provider_instance_id.clone())
            .with_id(env.event_id())
    }

    /// The write without its guard.
    pub fn finish(&self, env: &Env, finish: &Finish<'_>) -> Write {
        let Finish { end, at, .. } = *finish;
        let run = &self.run;
        let mut events = Vec::new();
        if let Some((open, end)) = finish.children {
            events = end_children(env, run, open, end, at);
        }
        for item in finish.lost_tool_calls {
            events.push(ended_item(env, run, item, ItemStatus::Interrupted, at));
        }
        let mut push = |body| events.push(self.event(env, at, body));
        if let Some(turn) = finish.abandoned_turn {
            push(EventBody::ProviderTurnUpdated(Box::new(turn.clone())));
        }
        push(EventBody::RunAttemptUpdated(Box::new(RunAttempt {
            status: end.into(),
            completed_at: Some(at),
            ..self.attempt.clone()
        })));
        match (end, &finish.reason) {
            (End::Interrupted, reason) => push(EventBody::TurnItemUpdated(Box::new(
                self.interrupt_result(&finish.thread.id, reason.clone(), at),
            ))),
            // A hook that stops the turn is reported as a completed turn.
            (End::Completed, Some(reason)) => push(EventBody::TurnItemUpdated(Box::new(
                self.stop_notice(&finish.thread.id, reason.clone(), at),
            ))),
            _ => {}
        }
        if let Some((place, failure)) = &finish.failure {
            let item = failure_item(place.clone(), failure.clone(), None, None, at);
            push(EventBody::TurnItemUpdated(Box::new(item)));
        }
        push(EventBody::RunUpdated(Box::new(Run {
            status: end.into(),
            completed_at: Some(at),
            // The copy from the start must not undo what was acknowledged since.
            delegated_completion: None,
            ..run.clone()
        })));
        push(EventBody::NodeUpdated(Box::new(Node {
            status: end.into(),
            completed_at: Some(at),
            checkpoint_scope_id: Some(self.checkpoint_scope.clone()),
            ..self.root_node.clone()
        })));
        let thread = EventBody::ProviderThreadUpdated(Box::new(ProviderThread {
            status: match finish.disposition {
                Disposition::Broken => ThreadStatus::Error,
                Disposition::Reusable => ThreadStatus::Idle,
            },
            updated_at: at,
            ..finish.thread.clone()
        }));
        let thread = EventDraft::new(run.thread_id.clone(), at, thread)
            .instance(run.provider_instance_id.clone());
        events.push(thread.with_id(env.event_id()));
        events.extend(self.restored_handoffs(env, finish.handoffs, at));
        Write {
            events,
            effects: self.checkpoint_capture().into_iter().collect(),
            // A steer of a failed run would wait for ever, ahead of the capture.
            cancel_effects: (end == End::Failed).then(|| CancelEffects {
                thread_ids: vec![run.thread_id.clone()],
                kinds: vec!["provider-turn.steer"],
                reason: format!("Run {} failed during steer delivery.", run.id),
            }),
            // The store can have a later report of the usage than this run.
            keep_stored_context_usage: true,
            ..Write::default()
        }
    }

    /// Every settled run is a point to go back to.
    fn checkpoint_capture(&self) -> Option<PendingEffect> {
        let id = format!("effect:checkpoint.capture:{}", self.run.id);
        self.captures_checkpoints.then(|| PendingEffect {
            command_id: CommandId::new(format!("command:{id}")).expect("the id has a prefix"),
            id,
            thread_id: self.run.thread_id.clone(),
            request: EffectRequest::CheckpointCapture {
                run_id: self.run.id.clone(),
                scope_id: self.checkpoint_scope.clone(),
            },
            available_at: None,
        })
    }

    /// What a run that something else already settled still has to say.
    pub fn late(&self, env: &Env, interrupted: Option<(&ProviderThreadId, Option<String>)>,
        handoffs: &[ContextHandoff], at: Timestamp) -> Vec<Event> {
        let result = interrupted.map(|(thread, reason)| {
            let item = self.interrupt_result(thread, reason, at);
            self.event(env, at, EventBody::TurnItemUpdated(Box::new(item)))
        });
        result
            .into_iter()
            .chain(self.restored_handoffs(env, handoffs, at))
            .collect()
    }

    pub fn restored_handoffs(
        &self,
        env: &Env,
        handoffs: &[ContextHandoff],
        at: Timestamp,
    ) -> Vec<Event> {
        let event = |handoff: &ContextHandoff| {
            let body = EventBody::ContextHandoffUpdated(Box::new(ContextHandoff {
                updated_at: at,
                ..handoff.clone()
            }));
            EventDraft::new(self.run.thread_id.clone(), at, body)
                .run(self.run.id.clone())
                .instance(self.run.provider_instance_id.clone())
                .with_id(env.event_id())
        };
        handoffs.iter().map(event).collect()
    }

    fn signal(&self, signal: &str) -> TurnItemId {
        derive::run_signal_turn_item(&self.run.id, signal)
    }

    /// While the first item is stored without the second, a Stop is under way.
    pub fn interrupt_items(&self) -> (TurnItemId, TurnItemId) {
        (
            self.signal("interrupt-request"),
            self.signal("interrupt-result"),
        )
    }

    fn interrupt_result(
        &self,
        thread: &ProviderThreadId,
        reason: Option<String>,
        at: Timestamp,
    ) -> TurnItem {
        let (request, result) = self.interrupt_items();
        TurnItem::RunInterruptResult(Box::new(InterruptResult {
            id: result,
            thread_id: self.run.thread_id.clone(),
            run_id: Some(self.run.id.clone()),
            node_id: Some(self.root_node.id.clone()),
            provider_thread_id: Some(thread.clone()),
            provider_turn_id: self.root_node.provider_turn_id.clone(),
            native_item_ref: None,
            parent_item_id: Some(request),
            ordinal: self.run.ordinal * 100 + 98,
            status: ItemStatus::Interrupted,
            title: Some("Interrupted".to_owned()),
            started_at: Some(at),
            completed_at: Some(at),
            updated_at: at,
            r#type: lit::RunInterruptResult,
            message: reason.unwrap_or_else(|| STOPPED_BY_PROVIDER.to_owned()),
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
        }))
    }

    fn stop_notice(&self, thread: &ProviderThreadId, reason: String, at: Timestamp) -> TurnItem {
        TurnItem::SystemNotice(Box::new(SystemNotice {
            id: self.signal("provider-stop-reason"),
            thread_id: self.run.thread_id.clone(),
            run_id: Some(self.run.id.clone()),
            node_id: Some(self.root_node.id.clone()),
            provider_thread_id: Some(thread.clone()),
            provider_turn_id: self.root_node.provider_turn_id.clone(),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: self.run.ordinal * 100 + 98,
            status: ItemStatus::Completed,
            title: Some(STOPPED_BY_PROVIDER.to_owned()),
            started_at: Some(at),
            completed_at: Some(at),
            updated_at: at,
            r#type: lit::SystemNotice,
            message: reason,
            level: Some(Some(NoticeLevel::Warning)),
            mcp_sign_in: None,
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
        }))
    }
}

/// The write of last resort: the run and the failure, nothing that came from
/// the agent. It is used when the full one cannot be built or collides.
pub(crate) fn without_agent_data<'a>(finish: &Finish<'a>) -> Finish<'a> {
    Finish {
        thread: finish.thread,
        end: finish.end,
        disposition: finish.disposition,
        reason: finish.reason.clone(),
        failure: finish.failure.clone(),
        children: None,
        abandoned_turn: None,
        lost_tool_calls: &[],
        handoffs: &[],
        at: finish.at,
    }
}

pub(crate) fn if_running(run: &RunRecords, unless_interrupted: bool) -> Guard {
    Guard::RunCurrent {
        thread_id: run.run.thread_id.clone(),
        run_id: run.run.id.clone(),
        attempt_id: run.attempt.id.clone(),
        status: RunStatus::Running,
        unless_interrupt_requested: unless_interrupted.then(|| run.interrupt_items()),
    }
}
