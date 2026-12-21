//! What a turn started and has not reported as finished
//! (`trackChildLifecycle`, `RunExecutionService.ts:1639-1968`): when the turn or
//! its process ends, these records are ended with it, and while something still
//! runs in the background, the run's events are still followed.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use talia_contracts::{
    OrchestrationV2ExecutionNodeKind as NodeKind, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::Env;
use talia_model::*;
use talia_provider::AdapterEvent;

use crate::items::{Active, End, ItemFields, is_ended_turn};
use crate::routing::Routing;

/// The latest snapshots of the open records, in the order they appeared.
#[derive(Clone, Default)]
pub(crate) struct OpenWork {
    pub subagents: IndexMap<NodeId, Subagent>,
    /// The parent's item of a subagent, by the subagent's id.
    pub subagent_items: IndexMap<NodeId, TurnItem>,
    pub child_items: IndexMap<TurnItemId, TurnItem>,
    pub nodes: IndexMap<NodeId, Node>,
    /// Stays after the subagent ended: its thread can have open nodes longer.
    pub child_threads: HashSet<ThreadId>,
}

fn keep<K: std::hash::Hash + Eq, V>(map: &mut IndexMap<K, V>, key: K, open: bool, value: V) {
    if open {
        map.insert(key, value);
    } else {
        map.shift_remove(&key);
    }
}

fn mark<K: std::hash::Hash + Eq>(set: &mut HashSet<K>, key: K, open: bool) {
    if open {
        set.insert(key);
    } else {
        set.remove(&key);
    }
}

pub(crate) struct Tracker {
    thread: ThreadId,
    run: RunId,
    inherited: HashMap<TurnItemId, RunId>,
    pub open: OpenWork,
    /// Tool calls on the run's own thread.
    pub root_tool_calls: HashSet<TurnItemId>,
    child_turns: HashSet<ProviderTurnId>,
    child_subagents: HashMap<NodeId, ThreadId>,
    background_items: HashSet<TurnItemId>,
    background_turns: HashSet<ProviderTurnId>,
    /// Children whose native thread last said that work is pending.
    busy_child_threads: HashSet<ProviderThreadId>,
}

impl Tracker {
    pub fn new(thread: &ThreadId, run: &RunId, inherited: &HashMap<TurnItemId, RunId>) -> Self {
        Self {
            thread: thread.clone(),
            run: run.clone(),
            background_items: inherited.keys().cloned().collect(),
            inherited: inherited.clone(),
            open: OpenWork::default(),
            root_tool_calls: HashSet::new(),
            child_turns: HashSet::new(),
            child_subagents: HashMap::new(),
            background_turns: HashSet::new(),
            busy_child_threads: HashSet::new(),
        }
    }

    /// No child is at work.
    pub fn children_settled(&self) -> bool {
        self.background_turns.is_empty()
            && self.child_turns.is_empty()
            && self.child_subagents.is_empty()
    }

    pub fn background_settled(&self) -> bool {
        self.background_items.is_empty() && self.busy_child_threads.is_empty()
    }

    /// `delivered` is false for a snapshot that was held back.
    pub fn observe(&mut self, event: &AdapterEvent, routing: &Routing, delivered: bool) {
        let own_run = |run: Option<&RunId>| run == Some(&self.run);
        match event {
            AdapterEvent::TurnUpdated { turn, .. } if !routing.is_root_turn(turn) => {
                let open = !is_ended_turn(turn.status);
                mark(&mut self.child_turns, turn.id.clone(), open);
            }
            AdapterEvent::BackgroundWorkUpdated { turn, pending } => {
                mark(&mut self.background_turns, turn.clone(), *pending);
            }
            AdapterEvent::ThreadUpdated {
                thread,
                pending_background_work: Some(pending),
                ..
            } => mark(&mut self.busy_child_threads, thread.id.clone(), *pending),
            AdapterEvent::SubagentUpdated { subagent, .. } => {
                let own = own_run(subagent.run_id.as_ref());
                let of_child = routing.owns_child(&subagent.thread_id);
                let open = subagent.status.active();
                if own || of_child {
                    self.child_subagents.remove(&subagent.id);
                    if open {
                        let thread = subagent.thread_id.clone();
                        self.child_subagents.insert(subagent.id.clone(), thread);
                    }
                }
                // An agent records the subagents of its subagents on the child's
                // thread, without a run. They end with this run too.
                let nested = of_child
                    && subagent.run_id.is_none()
                    && subagent.origin == Origin::ProviderNative;
                if own || nested {
                    self.open
                        .child_threads
                        .extend(subagent.child_thread_id.clone());
                    let (id, subagent) = (subagent.id.clone(), (**subagent).clone());
                    keep(&mut self.open.subagents, id, open, subagent);
                }
            }
            AdapterEvent::NodeUpdated(node) => {
                let own = own_run(node.run_id.as_ref());
                let of_child = routing.owns_child(&node.thread_id);
                if (node.kind == NodeKind::Subagent && own)
                    || (of_child && (node.run_id.is_none() || own))
                {
                    let (id, open) = (node.id.clone(), node.status.active());
                    keep(&mut self.open.nodes, id, open, (**node).clone());
                }
            }
            AdapterEvent::TurnItemUpdated { item, .. } => {
                self.observe_item(item, routing, delivered);
            }
            _ => {}
        }
    }

    fn observe_item(&mut self, item: &TurnItem, routing: &Routing, delivered: bool) {
        let own = item.run_id() == Some(&self.run);
        let on_root_thread = *item.thread_id() == self.thread;
        let of_child = routing.owns_child(item.thread_id());
        let inherited = on_root_thread
            && item.run_id().is_some()
            && item.run_id() == self.inherited.get(item.id());
        let open = item.is_active();
        let id = || item.id().clone();
        if item.is_background_capable() && (own || of_child || inherited) {
            mark(&mut self.background_items, id(), open);
            if on_root_thread && item.is_process_bound() {
                mark(&mut self.root_tool_calls, id(), open);
            }
        }
        if of_child && (item.run_id().is_none() || own) && delivered {
            keep(&mut self.open.child_items, id(), open, item.clone());
        }
        if own && let TurnItem::Subagent(subagent) = item {
            let child = subagent.child_thread_id.clone();
            self.open.child_threads.extend(child);
            let key = subagent.subagent_id.clone();
            keep(&mut self.open.subagent_items, key, open, item.clone());
        }
    }

    /// A child's work belongs to a later run now: this run neither waits for it
    /// nor ends it.
    pub fn forget_moved(&mut self, moved: &Subagent, routing: &Routing) {
        let Some(child) = &moved.child_thread_id else {
            return;
        };
        let open = &mut self.open;
        let mut subagents = HashSet::from([moved.id.clone()]);
        let nested = open.subagents.values().filter(|s| s.thread_id == *child);
        subagents.extend(nested.map(|subagent| subagent.id.clone()));
        let items = open
            .child_items
            .values()
            .chain(open.subagent_items.values());
        let items: HashSet<TurnItemId> = items
            .filter(|item| item.thread_id() == child || item.node_id() == Some(&moved.id))
            .map(|item| item.id().clone())
            .collect();
        open.subagents.retain(|id, _| !subagents.contains(id));
        open.subagent_items.shift_remove(&moved.id);
        open.child_items.retain(|_, item| item.thread_id() != child);
        open.nodes
            .retain(|id, node| *id != moved.id && node.thread_id != *child);
        open.child_threads.remove(child);
        self.child_subagents
            .retain(|id, thread| !subagents.contains(id) && thread != child);
        self.child_turns.retain(|id| routing.turns.contains_key(id));
        self.background_turns
            .retain(|id| routing.turns.contains_key(id));
        self.busy_child_threads
            .retain(|id| routing.provider_threads.contains(id));
        self.background_items.retain(|id| !items.contains(id));
    }
}

/// `cascadeTerminalizeRunOwnedSubagents`: ends a run's subagents with the run.
pub(crate) fn end_children(
    env: &Env,
    run: &Run,
    open: &OpenWork,
    end: End,
    at: Timestamp,
) -> Vec<Event> {
    let mut events = Vec::new();
    let mut threads = open.child_threads.clone();
    threads.extend(
        open.subagents
            .values()
            .filter_map(|s| s.child_thread_id.clone()),
    );
    threads.extend(open.subagent_items.values().filter_map(|item| match item {
        TurnItem::Subagent(item) => item.child_thread_id.clone(),
        _ => None,
    }));
    let mut keys: Vec<&NodeId> = Vec::new();
    let all = open.subagents.keys().chain(open.subagent_items.keys());
    for key in all.chain(open.nodes.keys()) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let draft = |thread: &ThreadId, run_id: Option<&RunId>, body| {
        EventDraft::new(thread.clone(), at, body)
            .run(run_id.unwrap_or(&run.id).clone())
            .instance(run.provider_instance_id.clone())
    };
    for key in keys {
        if let Some(subagent) = open.subagents.get(key) {
            let body = EventBody::SubagentUpdated(Box::new(Subagent {
                status: end.into(),
                completed_at: Some(at),
                updated_at: at,
                ..subagent.clone()
            }));
            let draft = draft(&subagent.thread_id, None, body)
                .node(subagent.id.clone())
                .instance(subagent.provider_instance_id.clone());
            let draft = EventDraft {
                driver: Some(subagent.driver.clone()),
                ..draft
            };
            events.push(draft.with_id(env.event_id()));
        }
        if let Some(node) = open.nodes.get(key)
            && ((node.thread_id == run.thread_id && node.run_id.as_ref() == Some(&run.id))
                || threads.contains(&node.thread_id))
        {
            let body = EventBody::NodeUpdated(Box::new(Node {
                status: end.into(),
                completed_at: Some(at),
                ..node.clone()
            }));
            let draft = draft(&node.thread_id, node.run_id.as_ref(), body).node(node.id.clone());
            events.push(draft.with_id(env.event_id()));
        }
        if let Some(item) = open.subagent_items.get(key)
            && item.run_id() == Some(&run.id)
        {
            events.push(ended_item(env, run, item, end.into(), at));
        }
    }
    let items = open.child_items.values();
    events.extend(
        items
            .filter(|item| threads.contains(item.thread_id()))
            .map(|item| ended_item(env, run, item, end.into(), at)),
    );
    events
}

pub(crate) fn ended_item(
    env: &Env,
    run: &Run,
    item: &TurnItem,
    status: ItemStatus,
    at: Timestamp,
) -> Event {
    let body = EventBody::TurnItemUpdated(Box::new(item.ended(status, at)));
    let draft = EventDraft::new(item.thread_id().clone(), at, body)
        .run(item.run_id().unwrap_or(&run.id).clone())
        .instance(run.provider_instance_id.clone());
    let draft = EventDraft {
        node_id: item.node_id().cloned(),
        ..draft
    };
    draft.with_id(env.event_id())
}
