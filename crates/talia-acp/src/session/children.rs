//! Subagents that an agent of version 2 tells of as sessions of their own, with
//! `subagent_update` and `session_message` (`extractSubagentSessionEvent`,
//! `followNativeChild` and `syncNativeChildren` of `adapter.ts`). Such a child
//! is shown on the turn that claims it and works on when that turn completes.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde_json::Value;
use talia_model::*;
use talia_provider::AdapterEvent;

use super::State;
use super::background::Follow;
use super::emit::Emit;
use super::subagents::Subagent;
use super::turn::Turn;
use super::turns::unfinished;
use crate::flavor::{SharedFlavor, SubagentReport, SubagentStatus};
use crate::js::{Object, object, text as text_of};
use crate::update::Update;
use crate::update::parse;

/// How many updates of a child wait for a turn to show them.
const HELD: usize = 256;

struct Child {
    parent: Option<String>,
    status: SubagentStatus,
    result: Option<String>,
    /// The message that last gave it work, and what it said.
    delegation: Option<String>,
    prompt: String,
    title: Option<String>,
    /// Announced without a word of its activity.
    unsaid: bool,
    /// Its card, and the turn that shows it.
    task: Option<String>,
    owner: Option<ProviderTurnId>,
    /// The delegations its thread has.
    told: HashSet<String>,
    /// What waits for a turn.
    held: Vec<Object>,
}

impl Child {
    fn new() -> Self {
        Self {
            parent: None,
            status: SubagentStatus::Running,
            result: None,
            delegation: None,
            prompt: String::new(),
            title: None,
            unsaid: false,
            task: None,
            owner: None,
            told: HashSet::new(),
            held: Vec::new(),
        }
    }
}

/// The children of the open session, by their own sessions.
#[derive(Default)]
pub(super) struct Children {
    known: IndexMap<String, Child>,
    /// The finished turns that still show one.
    kept: Vec<Turn>,
    /// The last turn left one at work, which the next one counts as its own
    /// (`carryoverSubagents`).
    pub left_working: bool,
}

impl Children {
    pub fn knows(&self, session: &str) -> bool {
        self.known.contains_key(session)
    }

    /// Whether `turn` shows this subagent as one of these children.
    pub fn shows(&self, subagent: &Subagent, turn: &Turn) -> bool {
        let child = subagent.session().and_then(|it| self.known.get(it));
        // Not another launch of it, which the turn carries as its own.
        child.is_some_and(|child| {
            child.owner.as_ref() == Some(&turn.id) && child.task.as_deref() == Some(subagent.task())
        })
    }

    /// The cards `turn` shows of them, by their tasks.
    pub fn cards(&self, turn: &Turn) -> HashSet<String> {
        let own = self.known.values();
        own.filter(|child| child.owner.as_ref() == Some(&turn.id))
            .filter_map(|child| child.task.clone())
            .collect()
    }

    /// Whether the turn `id` is one that completed and is kept.
    fn completed(&self, id: &ProviderTurnId) -> bool {
        self.kept.iter().any(|it| it.id == *id && !it.cut_short)
    }

    pub fn keeps_turns(&self) -> bool {
        !self.kept.is_empty()
    }

    pub fn has_task(&self, task: &str) -> bool {
        self.kept.iter().any(|it| it.subagents.contains_key(task))
    }

    /// The best claim of a card that a finished turn shows to what `call` says.
    pub fn claim(&self, report: &SubagentReport, call: &str) -> Option<(bool, bool)> {
        let cards = self.kept.iter().flat_map(|turn| turn.subagents.values());
        cards.filter_map(|it| it.claim_of_child(report, call)).max()
    }

    /// Takes in what `call` says of a child that a finished turn shows.
    /// `false`: none takes it.
    pub fn report(&mut self, emit: &mut Emit<'_>, report: SubagentReport, call: &str) -> bool {
        let Some(best) = self.claim(&report, call) else {
            return false;
        };
        let mut kept = self.kept.iter_mut();
        let turn = kept.find(|turn| {
            let mut cards = turn.subagents.values();
            cards.any(|it| it.claim_of_child(&report, call) == Some(best))
        });
        turn.map(|turn| turn.subagent(emit, report)).is_some()
    }

    /// The nearest of `session` and its parents that has a card.
    fn carded(&self, session: &str) -> Option<String> {
        let mut seen = HashSet::new();
        let mut at = session.to_owned();
        while let Some(child) = self.known.get(&at) {
            if child.task.is_some() {
                return Some(at);
            }
            if !seen.insert(at.clone()) {
                break;
            }
            at = child.parent.clone()?;
        }
        None
    }

    /// Whether a child of `session`, or one of theirs, works
    /// (`hasWorkingDescendant`).
    pub fn work_below(&self, session: &str) -> bool {
        self.known.iter().any(|(id, child)| {
            if id == session || child.status != SubagentStatus::Running {
                return false;
            }
            let mut seen = HashSet::new();
            let mut parent = child.parent.as_deref();
            while let Some(at) = parent {
                if at == session {
                    return true;
                }
                if !seen.insert(at) {
                    break;
                }
                parent = self.known.get(at).and_then(|it| it.parent.as_deref());
            }
            false
        })
    }
}

/// What the two updates say.
enum Told {
    State {
        child: String,
        parent: String,
        status: Option<SubagentStatus>,
        result: Option<String>,
        /// Also that it has none.
        title: Option<Option<String>>,
    },
    Delegation {
        child: String,
        parent: Option<String>,
        id: String,
        prompt: String,
    },
    Message {
        sender: Option<String>,
        recipient: Option<String>,
    },
}

/// A string, or `null`; nothing where the field is anything else.
fn optional<'a>(of: &'a Value, key: &str) -> Option<Option<&'a str>> {
    match of.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text)),
        Some(_) => None,
    }
}

/// `extractAcpSubagentSessionEvent`
fn read(session: &str, update: &Value) -> Option<Told> {
    match update["sessionUpdate"].as_str()? {
        "subagent_update" => {
            let child = update["sessionId"].as_str()?.to_owned();
            let title = optional(update, "title")?;
            let description = optional(update, "description")?;
            let given = update.get("title").is_some() || update.get("description").is_some();
            let state = match update.get("state") {
                None | Some(Value::Null) => None,
                Some(state) => {
                    state["state"].as_str()?;
                    optional(state, "stopReason")?;
                    if !state["error"].is_null() {
                        state["error"]["message"].as_str()?;
                    }
                    Some(state)
                }
            };
            let reason = state.and_then(|it| it["stopReason"].as_str());
            let unfinished = reason.and_then(unfinished);
            let status = state.map(|state| match state["state"].as_str() {
                Some("running" | "requires_action") => SubagentStatus::Running,
                _ if reason == Some("error") || unfinished.is_some() => SubagentStatus::Failed,
                word if reason == Some("cancelled") || word == Some("unknown") => {
                    SubagentStatus::Cancelled
                }
                _ => SubagentStatus::Completed,
            });
            let error = state.and_then(|it| it["error"]["message"].as_str());
            Some(Told::State {
                child,
                parent: session.to_owned(),
                status,
                result: error.or(unfinished).map(str::to_owned),
                title: given.then(|| title.or(description).map(str::to_owned)),
            })
        }
        "session_message" => {
            let id = update["messageId"].as_str()?.to_owned();
            let word = |key: &str| match update.get(key) {
                None => Some(None),
                Some(Value::String(text)) => Some(Some(text.clone())),
                Some(Value::Null) if key == "recipientSessionId" => Some(None),
                Some(_) => None,
            };
            let sender = word("senderSessionId")?;
            let recipient = word("recipientSessionId")?;
            let mut said = Vec::new();
            for block in update["content"].as_array()? {
                let kind = block["type"].as_str()?;
                let text = match block.get("text") {
                    None => None,
                    Some(text) => Some(text.as_str()?),
                };
                said.extend(text.filter(|_| kind == "text"));
            }
            // Only a message the child received delegates to it, not one it
            // sent.
            let elsewhere = recipient.as_deref().is_some_and(|to| to != session);
            Some(if sender.as_deref() == Some(session) || elsewhere {
                Told::Message { sender, recipient }
            } else {
                Told::Delegation {
                    child: session.to_owned(),
                    parent: sender,
                    id,
                    prompt: said.join("\n"),
                }
            })
        }
        _ => None,
    }
}

fn is_over(status: SubagentStatus) -> bool {
    !matches!(status, SubagentStatus::Pending | SubagentStatus::Running)
}

impl State {
    /// Runs `change` with the turn `id`, running or kept for its children.
    fn with_owner<T>(
        &mut self,
        id: &ProviderTurnId,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
        change: impl FnOnce(&mut Turn, &mut Emit<'_>) -> T,
    ) -> Option<T> {
        if self.turn.as_ref().is_some_and(|turn| turn.id == *id) {
            return self.with_turn(out, now, |_, turn, emit| change(turn, emit));
        }
        let turn = self.work.children.kept.iter_mut();
        let turn = turn.into_iter().find(|turn| turn.id == *id)?;
        let mut emit = Emit {
            names: &self.names,
            now,
            out,
        };
        Some(change(turn, &mut emit))
    }

    /// Writes how a child stands on its card, and ends what it has open once
    /// it is over (`publishNativeChildStatus`).
    fn publish_child(
        &mut self,
        session: &str,
        status: SubagentStatus,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let Some(child) = self.work.children.known.get(session) else {
            return;
        };
        let (Some(task), Some(owner)) = (child.task.clone(), child.owner.clone()) else {
            return;
        };
        let result = child.result.clone();
        let session = session.to_owned();
        self.with_owner(&owner, out, now, |turn, emit| {
            let Some(known) = turn.subagents.get(&task) else {
                return;
            };
            if is_over(status) {
                turn.end_subagent_calls(emit, &task);
            } else if is_over(known.status()) {
                turn.resume_subagent(emit, known.clone());
            }
            let Some(known) = turn.subagents.get(&task) else {
                return;
            };
            let report = SubagentReport {
                task: task.clone(),
                prompt: known.prompt().to_owned(),
                title: known.title().map(str::to_owned),
                model: None,
                status,
                session: Some(session),
                result,
            };
            turn.subagent(emit, report);
        });
    }

    /// The card of a child, and whether it is over.
    fn card_over(&self, session: &str) -> Option<bool> {
        let child = self.work.children.known.get(session)?;
        let (task, owner) = (child.task.as_ref()?, child.owner.as_ref()?);
        let turns = self.turn.iter().chain(&self.work.children.kept);
        let subagent = turns
            .filter(|turn| turn.id == *owner)
            .find_map(|turn| turn.subagents.get(task))?;
        Some(is_over(subagent.status()))
    }

    /// Says how a child that is over stands, once nothing below it works.
    fn close_child(&mut self, session: &str, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        let children = &self.work.children;
        let Some(child) = children.known.get(session) else {
            return;
        };
        let status = child.status;
        if is_over(status) && !children.work_below(session) {
            self.publish_child(session, status, out, now);
        }
    }

    /// Takes in how a child stands. As it takes up work again, what it said
    /// before is not its result (`setNativeChildState`).
    fn set_child(
        &mut self,
        session: &str,
        status: SubagentStatus,
        result: Option<String>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let Some(child) = self.work.children.known.get_mut(session) else {
            return;
        };
        let anew = child.status != SubagentStatus::Running && status == SubagentStatus::Running;
        child.status = status;
        child.result = result;
        if anew && let (Some(task), Some(owner)) = (child.task.clone(), child.owner.clone()) {
            self.with_owner(&owner, out, now, |turn, emit| {
                turn.restart_subagent(emit, &task);
            });
        }
    }

    /// Gives the running turn the children of the open session that are its
    /// (`syncNativeChildren`).
    pub(super) fn sync_children(
        &mut self,
        flavor: &SharedFlavor,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let Some(turn) = self.turn.as_ref().map(|turn| turn.id.clone()) else {
            return;
        };
        let root = self.active.clone();
        let own: Vec<String> = (self.work.children.known.iter())
            .filter(|(_, child)| child.parent.is_some() && child.parent == root)
            .map(|(session, _)| session.clone())
            .collect();
        for session in own {
            self.claim_child(&session, &turn, out, now);
        }
        let all: Vec<String> = self.work.children.known.keys().cloned().collect();
        for session in all {
            let children = &self.work.children;
            let Some(carded) = children.carded(&session) else {
                continue;
            };
            let owner = children.known[&carded].owner.clone();
            let shown = owner
                .as_ref()
                .is_some_and(|owner| *owner == turn || children.completed(owner));
            if !shown {
                continue;
            }
            let held = self.work.children.known.get_mut(&session);
            for params in held
                .map(|it| std::mem::take(&mut it.held))
                .unwrap_or_default()
            {
                // What is held again asks for no further turn from here.
                self.child_frame(flavor, &session, &params, out, now);
            }
            self.close_child(&session, out, now);
        }
        let known = &self.work.children.known;
        (self.work.children.kept)
            .retain(|kept| known.values().any(|it| it.owner.as_ref() == Some(&kept.id)));
    }

    /// One child of the open session, for the turn `turn`.
    fn claim_child(
        &mut self,
        session: &str,
        turn: &ProviderTurnId,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let Some(child) = self.work.children.known.get(session) else {
            return;
        };
        // A launch call with the delegation's id claims the child; else the
        // delegation makes the card.
        if child.task.is_none()
            && let Some(task) = child.delegation.clone()
        {
            let prompt = child.prompt.clone();
            let title = child.title.clone();
            let result = child.result.clone();
            let session = session.to_owned();
            let claimed = self.with_turn(out, now, |_, turn, emit| {
                let launched = turn.subagents.get(&task);
                let report = SubagentReport {
                    task: task.clone(),
                    prompt: launched.map_or(prompt, |it| it.prompt().to_owned()),
                    title: launched
                        .and_then(|it| it.title())
                        .map(str::to_owned)
                        .or(title),
                    model: None,
                    status: SubagentStatus::Running,
                    session: Some(session.clone()),
                    result,
                };
                turn.subagent(emit, report);
                turn.subagents.contains_key(&task).then(|| task.clone())
            });
            if let Some(task) = claimed.flatten()
                && let Some(child) = self.work.children.known.get_mut(&session)
            {
                child.told.insert(task.clone());
                child.task = Some(task);
                child.owner = Some(turn.clone());
            }
        }
        let Some(child) = self.work.children.known.get(session) else {
            return;
        };
        let (Some(task), Some(owner)) = (child.task.clone(), child.owner.clone()) else {
            return;
        };
        let more = child
            .delegation
            .clone()
            .filter(|id| !child.told.contains(id));
        let prompt = child.prompt.clone();
        if more.is_some() && child.status != SubagentStatus::Running {
            self.set_child(session, SubagentStatus::Running, None, out, now);
        }
        let children = &self.work.children;
        let Some(child) = children.known.get(session) else {
            return;
        };
        let works = child.status == SubagentStatus::Running || children.work_below(session);
        let waits = !child.held.is_empty();
        let completed = children.completed(&owner);
        // A completed turn keeps its child until it is given more to do; one
        // that was cut short hands it to the next, whatever it has to say.
        let moves = (works && self.card_over(session) == Some(true))
            || (owner != *turn && (!completed || more.is_some()) && (works || waits));
        if moves {
            let known = if owner == *turn {
                let turn = self.turn.as_ref();
                turn.and_then(|it| it.subagents.get(&task)).cloned()
            } else {
                let kept = self.work.children.kept.iter_mut();
                let kept = kept.into_iter().find(|it| it.id == owner);
                kept.and_then(|it| it.subagents.shift_remove(&task))
            };
            if let Some(subagent) = known {
                self.with_turn(out, now, |_, turn, emit| {
                    turn.resume_subagent(emit, subagent);
                    turn.show_subagent_calls(emit, &task);
                });
                if let Some(child) = self.work.children.known.get_mut(session) {
                    child.owner = Some(turn.clone());
                }
            }
        }
        if let Some(id) = more {
            let native = format!("{session}:prompt:{id}");
            let owner = self.work.children.known[session].owner.clone();
            if let Some(owner) = owner {
                self.with_owner(&owner, out, now, |turn, emit| {
                    turn.tell_subagent(emit, &task, &native, &prompt);
                });
            }
            if let Some(child) = self.work.children.known.get_mut(session) {
                child.told.insert(id);
            }
        }
    }

    /// Shows one update of a child, or holds it for a turn
    /// (`projectNativeChildFrame`). Returns whether a turn is to be asked for.
    fn child_frame(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        params: &Object,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> bool {
        let children = &self.work.children;
        let Some(child) = children.known.get(session) else {
            return false;
        };
        let working = child.status == SubagentStatus::Running;
        let carded = children.carded(session);
        let card = carded.as_deref().and_then(|at| {
            let child = &children.known[at];
            Some((at.to_owned(), child.task.clone()?, child.owner.clone()?))
        });
        let shown = card.as_ref().filter(|(at, _, owner)| {
            let held =
                self.turn.as_ref().is_some_and(|it| it.id == *owner) || children.completed(owner);
            held && !(self.card_over(at) == Some(true) && working)
        });
        let Some((_, task, owner)) = shown else {
            if let Some(child) = self.work.children.known.get_mut(session)
                && child.held.len() < HELD
            {
                child.held.push(params.clone());
            }
            return card.is_some() && self.turn.is_none();
        };
        let (task, owner) = (task.clone(), owner.clone());
        // Named as the thread's own calls are (`normalizeToolCall`).
        let mut updates = parse(params);
        for update in &mut updates {
            if let Update::ToolCall(call) = update {
                **call = flavor.normalize_call((**call).clone());
            }
        }
        let running = self.turn.as_ref().is_some_and(|it| it.id == owner);
        self.with_owner(&owner, out, now, |turn, emit| {
            // The child's own card (`child.subagent`): a later launch of it
            // may have another.
            if let Some(known) = turn.subagents.get_mut(&task) {
                for update in updates {
                    // This server runs no commands for an agent of version 2.
                    known.hear(emit, update, None);
                }
            }
            // Nothing else writes what a kept turn holds back.
            if !running {
                for subagent in turn.subagents.values_mut() {
                    subagent.flush(emit);
                }
            }
        });
        false
    }

    /// An update that tells of a child, or is one's. `None` leaves it to be
    /// read as any other is (`followNativeChild`).
    pub(super) fn follow_child(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        params: &Object,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> Option<Option<Follow>> {
        let update = params.get("update")?;
        let told = read(session, update);
        let children = &self.work.children;
        // A message delegates only to an announced child, from its announced
        // parent. Agents also publish a child's reply on the parent's session.
        let event = match &told {
            Some(Told::State { child, .. }) => Some(child.clone()),
            Some(Told::Delegation { child, parent, .. }) => (children.known.get(child))
                .filter(|known| parent.is_none() || *parent == known.parent)
                .map(|_| child.clone()),
            _ => None,
        };
        let root =
            self.active.as_deref() == Some(session) || self.loading.as_deref() == Some(session);
        if let (Some(child), Some(told)) = (event, &told) {
            if self.background.stopped {
                return Some(None);
            }
            return Some(self.hear_child(flavor, &child, told, out, now));
        }
        if root {
            // Agents mirror a child's delegation and reply onto the parent;
            // its card shows both.
            let (one, other) = match told? {
                Told::State { .. } => return None,
                Told::Message { sender, recipient } => (sender, recipient),
                Told::Delegation { child, parent, .. } => (parent, Some(child)),
            };
            let below = |child: &Option<String>, parent: &Option<String>| {
                let child = child.as_ref().and_then(|it| children.known.get(it));
                parent.is_some() && child.is_some_and(|it| it.parent == *parent)
            };
            return (below(&one, &other) || below(&other, &one)).then_some(None);
        }
        // Children are announced before their traffic.
        if !children.knows(session) {
            return None;
        }
        if self.background.stopped {
            return Some(None);
        }
        let child = self.work.children.known.get_mut(session)?;
        if std::mem::take(&mut child.unsaid) {
            child.status = SubagentStatus::Running;
        }
        if let Some(update) = object(Some(update))
            && text_of(update, "sessionUpdate") == Some("state_update")
        {
            let idle = text_of(update, "state") == Some("idle");
            let reason = text_of(update, "stopReason").filter(|_| idle);
            let unfinished = reason.and_then(unfinished);
            let status = match reason {
                _ if !idle => SubagentStatus::Running,
                Some("cancelled") => SubagentStatus::Cancelled,
                reason if reason == Some("error") || unfinished.is_some() => SubagentStatus::Failed,
                _ => SubagentStatus::Completed,
            };
            let error = update.get("error").filter(|_| idle);
            let error = error.and_then(|it| it["message"].as_str());
            let result = error.or(unfinished).map(str::to_owned);
            self.set_child(session, status, result, out, now);
        }
        self.sync_children(flavor, out, now);
        let wake = self.child_frame(flavor, session, params, out, now);
        if let Some(carded) = self.work.children.carded(session) {
            self.close_child(&carded, out, now);
        }
        Some(wake.then_some(Follow::Wake))
    }

    /// Takes in what was told of a child.
    fn hear_child(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        told: &Told,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> Option<Follow> {
        let known = self.work.children.knows(session);
        let child = self
            .work
            .children
            .known
            .entry(session.to_owned())
            .or_insert_with(Child::new);
        match told {
            Told::State {
                parent,
                status,
                result,
                title,
                ..
            } => {
                // Only the announcement on the parent's session says whose it
                // is; a sender does not.
                child.parent = Some(parent.clone());
                if let Some(title) = title {
                    child.title.clone_from(title);
                }
                if let Some(status) = *status {
                    child.unsaid = false;
                    self.set_child(session, status, result.clone(), out, now);
                } else if !known {
                    child.unsaid = true;
                    child.status = SubagentStatus::Completed;
                }
            }
            Told::Delegation { id, prompt, .. } => {
                child.delegation = Some(id.clone());
                child.prompt.clone_from(prompt);
                if std::mem::take(&mut child.unsaid) {
                    child.status = SubagentStatus::Running;
                }
            }
            Told::Message { .. } => return None,
        }
        self.sync_children(flavor, out, now);
        let carded = self.work.children.carded(session)?;
        let child = &self.work.children.known[&carded];
        let status = child.status;
        if is_over(status) && !self.work.children.work_below(&carded) {
            self.publish_child(&carded, status, out, now);
        } else if self.card_over(&carded) == Some(true) && self.turn.is_none() {
            return Some(Follow::Wake);
        }
        None
    }

    /// A finished turn keeps the cards of its children, over or not: a child
    /// can always be given more (`child.subagent` and `child.owner`). Each is
    /// in one turn, which goes once its children are another's or forgotten.
    pub(super) fn keep_for_children(&mut self, mut turn: Turn, completed: bool) {
        let children = &mut self.work.children;
        let cards = children.cards(&turn);
        if cards.is_empty() {
            return;
        }
        // One that is over is shown at work as long as one below it works.
        children.left_working |= children.known.values().any(|child| {
            let task = child.task.as_ref();
            let card = task.and_then(|task| turn.subagents.get(task));
            child.owner.as_ref() == Some(&turn.id)
                && (child.status == SubagentStatus::Running
                    || card.is_some_and(Subagent::is_working))
        });
        turn.cut_short = !completed;
        turn.keep_cards_only(&cards);
        children.kept.push(turn);
    }

    /// Ends the children that work, as their process ends or Stop ends them,
    /// and forgets them all.
    pub(super) fn end_children(
        &mut self,
        status: SubagentStatus,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let working: Vec<String> = (self.work.children.known.iter())
            .filter(|(_, child)| child.status == SubagentStatus::Running)
            .map(|(session, _)| session.clone())
            .collect();
        for session in working {
            self.set_child(&session, status, None, out, now);
        }
        // Also the cards of those that waited only for one below them.
        let shown: Vec<String> = self.work.children.known.keys().cloned().collect();
        for session in shown {
            if self.card_over(&session) == Some(false) {
                self.set_child(&session, status, None, out, now);
                self.publish_child(&session, status, out, now);
            }
        }
        self.work.children = Children::default();
    }
}
