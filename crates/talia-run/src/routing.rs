//! Which events of a session belong to a run (`routeProviderEvent`,
//! `RunExecutionService.ts:478-656`). One process can serve several threads, and
//! a run's children report on threads of their own.

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2SubagentOrigin as Origin,
};
use talia_model::*;
use talia_provider::AdapterEvent;

use crate::items::{Active, ItemFields, given};

pub(crate) struct Routing {
    thread: ThreadId,
    run: RunId,
    attempt: RunAttemptId,
    provider_thread: ProviderThreadId,
    pub threads: HashSet<ThreadId>,
    /// After the turn ended, a new child belongs to the next run unless its
    /// coordinator still works for this one.
    pub root_ended: bool,
    /// Workflow member to the thread of its coordinator.
    members: HashMap<ThreadId, ThreadId>,
    pub provider_threads: HashSet<ProviderThreadId>,
    pub turns: HashMap<ProviderTurnId, ProviderThreadId>,
    /// Background work that an earlier, stopped run left in the same process.
    pub inherited: HashMap<TurnItemId, RunId>,
    pub root_turn: Option<ProviderTurnId>,
}

pub(crate) struct Routed {
    pub accepted: bool,
    /// A child whose work now belongs to another run.
    pub moved_away: bool,
}

impl Routing {
    pub fn new(
        attempt: &RunAttempt,
        thread: &ThreadId,
        related_threads: &[ThreadId],
        related_provider_threads: &[ProviderThreadId],
        inherited: HashMap<TurnItemId, RunId>,
    ) -> Self {
        let provider_thread = &attempt.provider_thread_id;
        Self {
            thread: thread.clone(),
            run: attempt.run_id.clone(),
            attempt: attempt.id.clone(),
            provider_thread: provider_thread.clone(),
            threads: std::iter::once(thread)
                .chain(related_threads)
                .cloned()
                .collect(),
            root_ended: false,
            members: HashMap::new(),
            provider_threads: std::iter::once(provider_thread)
                .chain(related_provider_threads)
                .cloned()
                .collect(),
            turns: attempt
                .provider_turn_id
                .iter()
                .map(|turn| (turn.clone(), provider_thread.clone()))
                .collect(),
            inherited,
            root_turn: attempt.provider_turn_id.clone(),
        }
    }

    fn owns_run(&self, run: Option<&RunId>) -> bool {
        run == Some(&self.run)
    }

    pub fn owns_child(&self, thread: &ThreadId) -> bool {
        *thread != self.thread && self.threads.contains(thread)
    }

    /// Some agents keep one plan per session, so a turn can update the plan of
    /// an earlier turn. Only a turn that still runs does.
    fn adopts_plan(&self, thread: &ThreadId) -> bool {
        *thread == self.thread && !self.root_ended
    }

    pub fn is_root_turn(&self, turn: &ProviderTurn) -> bool {
        turn.run_attempt_id.as_ref() == Some(&self.attempt)
            || self.root_turn == Some(turn.id.clone())
    }

    fn inherits(&self, item: &TurnItem) -> bool {
        *item.thread_id() == self.thread
            && item.run_id().is_some()
            && item.run_id() == self.inherited.get(item.id())
            && item.is_background_capable()
    }

    /// Whether text that was held back still belongs to this run.
    pub fn owns_content(&self, event: &AdapterEvent) -> bool {
        match event {
            AdapterEvent::MessageUpdated(message) => {
                self.owns_run(message.run_id.as_ref()) || self.owns_child(&message.thread_id)
            }
            AdapterEvent::TurnItemUpdated { item, .. } => {
                self.owns_run(item.run_id())
                    || self.owns_child(item.thread_id())
                    || (matches!(**item, TurnItem::TodoList(_) | TurnItem::ProposedPlan(_))
                        && self.adopts_plan(item.thread_id()))
                    || self.inherits(item)
            }
            _ => false,
        }
    }

    pub fn route(&mut self, event: &AdapterEvent) -> Routed {
        let mut moved_away = false;
        let accepted = match event {
            AdapterEvent::SessionUpdated(_) => false,
            AdapterEvent::AppThreadCreated { thread, .. } => {
                let parent = thread.lineage.parent_thread_id.as_ref();
                let own_child = thread.lineage.relationship_to_parent
                    == Some(Relationship::Subagent)
                    && parent.is_some_and(|parent| {
                        self.threads.contains(parent)
                            && (!self.root_ended || self.members.get(&thread.id) == Some(parent))
                    });
                if own_child {
                    self.threads.insert(thread.id.clone());
                }
                own_child || thread.id == self.thread
            }
            AdapterEvent::ModelSelectionUpdated { thread, .. } => *thread == self.thread,
            AdapterEvent::ThreadUpdated { thread, .. } => {
                let belongs = self.provider_threads.contains(&thread.id)
                    || thread
                        .app_thread_id
                        .as_ref()
                        .is_some_and(|thread| self.threads.contains(thread));
                if belongs {
                    self.provider_threads.insert(thread.id.clone());
                }
                belongs
            }
            AdapterEvent::TurnUpdated { thread, turn, .. } => {
                let root = turn.run_attempt_id.as_ref() == Some(&self.attempt);
                let belongs = root
                    || (turn.provider_thread_id != self.provider_thread
                        && self.provider_threads.contains(&turn.provider_thread_id))
                    || self.turns.contains_key(&turn.id)
                    || thread
                        .as_ref()
                        .is_some_and(|thread| self.owns_child(thread));
                if belongs {
                    self.turns
                        .insert(turn.id.clone(), turn.provider_thread_id.clone());
                }
                if root {
                    self.root_turn = Some(turn.id.clone());
                }
                belongs
            }
            AdapterEvent::NodeUpdated(node) => {
                let belongs = self.owns_run(node.run_id.as_ref())
                    || self.owns_child(&node.thread_id)
                    || (matches!(node.kind, NodeKind::TodoList | NodeKind::Plan)
                        && self.adopts_plan(&node.thread_id));
                if let Some(thread) = node.provider_thread_id.as_ref().filter(|_| belongs) {
                    self.provider_threads.insert(thread.clone());
                }
                belongs
            }
            AdapterEvent::SubagentUpdated { subagent, .. } => {
                moved_away = self.moves_away(subagent);
                !moved_away && self.route_subagent(subagent)
            }
            AdapterEvent::MessageUpdated(_) => self.owns_content(event),
            AdapterEvent::TurnItemUpdated { item, .. } => {
                let belongs = self.owns_content(event);
                if self.inherits(item) && !item.is_active() {
                    self.inherited.remove(item.id());
                }
                belongs
            }
            AdapterEvent::SteerUpdated { run, .. } => self.owns_run(Some(run)),
            AdapterEvent::PlanUpdated(plan) => {
                let (run, thread) = match &**plan {
                    Plan::ProposedPlan(plan) => (plan.run_id.as_ref(), &plan.thread_id),
                    Plan::TodoList(plan) => (plan.run_id.as_ref(), &plan.thread_id),
                };
                self.owns_run(run) || self.owns_child(thread) || self.adopts_plan(thread)
            }
            AdapterEvent::RuntimeRequestUpdated { thread, request } => {
                thread
                    .as_ref()
                    .is_some_and(|thread| self.owns_child(thread))
                    || request
                        .provider_turn_id
                        .as_ref()
                        .is_some_and(|turn| self.turns.contains_key(turn))
            }
            AdapterEvent::BackgroundWorkUpdated { turn, .. } => self.turns.contains_key(turn),
            // The session manager handles these; runs never see them.
            AdapterEvent::BackgroundWorkLost { .. }
            | AdapterEvent::CommandOutput { .. }
            | AdapterEvent::PromptSuggestion { .. } => false,
            AdapterEvent::TurnTerminal { turn, .. } => {
                let root = self.root_turn.as_ref() == Some(turn);
                self.root_ended |= root;
                root
            }
        };
        Routed {
            accepted,
            moved_away,
        }
    }

    /// A later run resumed one of this run's children.
    fn moves_away(&mut self, subagent: &Subagent) -> bool {
        let Some(child) = subagent.child_thread_id.as_ref() else {
            return false;
        };
        if subagent.origin != Origin::ProviderNative
            || subagent.thread_id != self.thread
            || subagent.run_id.is_none()
            || self.owns_run(subagent.run_id.as_ref())
            || !self.owns_child(child)
        {
            return false;
        }
        self.threads.remove(child);
        if let Some(thread) = &subagent.provider_thread_id {
            self.provider_threads.remove(thread);
            self.turns.retain(|_, owner| owner != thread);
        }
        true
    }

    fn route_subagent(&mut self, subagent: &Subagent) -> bool {
        let own = self.owns_run(subagent.run_id.as_ref());
        let belongs = own || self.owns_child(&subagent.thread_id);
        let Some(child) = subagent.child_thread_id.as_ref().filter(|_| own) else {
            return belongs;
        };
        // A resumed child joins the live run, which may not have seen it start.
        if !self.root_ended && subagent.status.active() && subagent.origin == Origin::ProviderNative
        {
            self.threads.insert(child.clone());
        }
        if let Some(workflow) = given(&subagent.workflow) {
            for member in &workflow.agents {
                if let Some(thread) = given(&member.child_thread_id) {
                    self.members.insert(thread.clone(), child.clone());
                }
            }
        }
        true
    }
}
