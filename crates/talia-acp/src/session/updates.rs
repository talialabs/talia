//! What the agent reports about its session: `handleSessionUpdate`.

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderThreadStatus as ProviderThreadStatus;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_prims::{Random, uuid};
use talia_provider::{AdapterEvent, SteerStatus};

use super::State;
use super::background::{Follow, says_something};
use super::emit::{Emit, record};
use super::text::Kind;
use super::turn::{PendingSteer, Turn, status_name};
use crate::chunks;
use crate::flavor::{Boundary, BoundaryState, SharedFlavor};
use crate::js::{Object, object, text as text_of};
use crate::model::{CallStatus, ToolCall};
use crate::update::{Speaker, Update, parse};

/// A record with some of its fields replaced.
pub(super) fn amended(
    driver: &ProviderDriverKind,
    thread: &ProviderThread,
    changes: Value,
) -> ProviderThread {
    let mut value = serde_json::to_value(thread).unwrap_or_default();
    if let (Value::Object(value), Value::Object(changes)) = (&mut value, changes) {
        value.extend(changes);
    }
    match record(driver, value) {
        Ok(thread) => thread,
        Err(error) => {
            tracing::error!(%error, "kept the older record of a provider thread");
            thread.clone()
        }
    }
}

/// Whether an update is output of the model, which shows that a request it was
/// making again went through (`acpRootSessionUpdateIngestsOutput`). A change
/// to a call or a plan may be of work from before.
fn brings_output(params: &Object, updates: &[Update]) -> bool {
    let kind = params
        .get("update")
        .and_then(|it| it["sessionUpdate"].as_str());
    !matches!(
        kind,
        Some("tool_call_update" | "plan" | "plan_update" | "plan_removed")
    ) && updates.iter().any(|update| match update {
        Update::ToolCall(_) => true,
        Update::Text { text, .. } | Update::Thought { text, .. } => !text.is_empty(),
        Update::Message { speaker, text, .. } => {
            !matches!(speaker, Speaker::User(_)) && !text.is_empty()
        }
        _ => false,
    })
}

impl State {
    /// Takes in one notification. Returns what is left to be done with the
    /// state unlocked.
    pub(super) fn update(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        params: &Object,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
        random: &dyn Random,
    ) -> Option<Follow> {
        self.hear(flavor, session, params);
        let updates = parse(params);
        let state = updates
            .iter()
            .any(|it| matches!(it, Update::Usage(_) | Update::SessionInfo(_)));
        let active = [&self.active, &self.loading]
            .iter()
            .any(|known| known.as_deref() == Some(session));
        let at = now.epoch_millis();
        let works = flavor.works_after_prompt();
        let wakes = flavor.wakes_after_turn();
        let kind = params
            .get("update")
            .and_then(|it| it["sessionUpdate"].as_str());
        self.watch_update(session, kind, at);
        if matches!(kind, Some("terminal_update" | "terminal_output_chunk")) {
            if let Some(update) = object(params.get("update")) {
                self.terminal(flavor, session, update, out, now);
            }
            return None;
        }
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.session == session)
        {
            self.boundary_update(params, &updates, out, now);
        }
        if state {
            let ends_reply = works
                && flavor.reply_ends_with_usage()
                && updates.iter().any(|it| matches!(it, Update::Usage(_)));
            if ends_reply {
                match self.turn.as_mut() {
                    Some(turn) if turn.session == session && !turn.interrupted => {
                        turn.held.reply_open = false;
                        turn.held.heard = at;
                        self.watch_reply_end(flavor, at);
                        return Some(Follow::ReplyEnded {
                            session: session.to_owned(),
                            updates,
                        });
                    }
                    // A reply can end before the turn asked for it starts.
                    None if active => self.buffer_reply_end(params),
                    _ => {}
                }
            }
            self.session_state(session, updates, out, now);
            return None;
        }
        if self.work.follows
            && let Some(follow) = self.follow_child(flavor, session, params, out, now)
        {
            return follow;
        }
        // The sessions of subagents report here too, and what they say and call
        // is read in their threads.
        if !active {
            if self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.has_subagent_session(session))
            {
                self.with_turn(out, now, |_, turn, _| turn.held.heard = at);
            }
            self.child_update(flavor, session, updates, out, now);
            return None;
        }
        // The end of a subagent is written at once, also if a turn is asked for,
        // which is told of it again.
        let told = self.turn.is_none()
            && !self.background.stopped
            && self.loading.is_none()
            && updates
                .iter()
                .any(|it| self.carried_call(flavor, it, out, now));
        if self.work.follows
            && !self.background.stopped
            && self.active.as_deref() == Some(session)
            && let Some(follow) = self.follow_work(params, &updates, out, now)
        {
            return follow;
        }
        let mut updates = updates;
        if self.has_released() {
            let (rest, ended) = self.released_update(flavor, session, updates, out, now);
            if rest.is_empty() {
                // Only the end of such a command asks for a turn.
                return (ended && self.turn.is_none()).then_some(Follow::Wake);
            }
            updates = rest;
        }
        if self.turn.is_none() {
            if wakes
                && !self.restart
                && !self.background.stopped
                && self.loading.is_none()
                && let Some(asks) = self.buffer(flavor, params, &updates)
            {
                return asks.then_some(Follow::Wake);
            }
            if !told {
                self.remember_history(params, &updates, now);
            }
            return None;
        }
        if works {
            self.heard(flavor, &updates, at);
        }
        let cancelled = flavor.cancel_check().is_some_and(|check| check(params));
        if brings_output(params, &updates) {
            let done = ItemStatus::Completed;
            self.with_turn(out, now, |_, turn, emit| turn.show_retry(emit, done));
        }
        let mut look = false;
        for update in updates {
            if self.carried_call(flavor, &update, out, now) {
                continue;
            }
            if cancelled
                && let Update::ToolCall(call) = &update
                && let Some(turn) = self.turn.as_mut()
            {
                turn.cancelled(call);
            }
            look |= self.turn_update(flavor, session, update, out, now, random);
        }
        if !works {
            return None;
        }
        self.rearm(flavor, at);
        look.then_some(Follow::Look)
    }

    /// Returns whether the subagents have to be looked at.
    fn turn_update(
        &mut self,
        flavor: &SharedFlavor,
        session: &str,
        update: Update,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
        random: &dyn Random,
    ) -> bool {
        // A piece of a call is the call with that much more.
        let update = match update {
            Update::Content { id, content } => {
                let known = self.turn.as_ref().and_then(|turn| turn.tools.get(&id));
                match chunks::appended(known, &id, &content) {
                    Some(call) => Update::ToolCall(Box::new(call)),
                    None => return false,
                }
            }
            update => update,
        };
        let changed = self.with_turn(out, now, |state, turn, emit| match update {
            Update::Text { message_id, text } => {
                turn.append_text(emit, Kind::Assistant, &text, message_id.as_deref());
                false
            }
            Update::Thought { message_id, text } => {
                turn.append_text(emit, Kind::Reasoning, &text, message_id.as_deref());
                false
            }
            Update::Message {
                speaker,
                message_id,
                text,
            } => {
                let kind = match speaker {
                    Speaker::User(content) if turn.is_echo(&message_id, &content) => return false,
                    Speaker::User(_) => Kind::User,
                    Speaker::Agent => Kind::Assistant,
                    Speaker::Thought => Kind::Reasoning,
                };
                turn.replace_text(emit, kind, &text, &message_id);
                false
            }
            Update::ToolCall(call) => {
                state.work.terminals.link(session, &call);
                let mut usage = state.usage.remove(session);
                let compacted = call.id.starts_with("acp-compaction:")
                    && call.status == Some(CallStatus::Completed);
                let previous = turn.tools.get(&call.id).map(|known| known.status);
                let reads = !flavor.subagents_need_work_state() || state.work.follows;
                turn.tool(
                    emit,
                    &call,
                    None,
                    |call| flavor.normalize_call(call),
                    |call| reads.then(|| flavor.subagent(call)).flatten(),
                    &mut usage,
                );
                state
                    .usage
                    .extend(usage.map(|usage| (session.to_owned(), usage)));
                if compacted {
                    state.forget_told(session);
                }
                // Whether the call may have started, ended or woken a subagent
                // (`toolMayChangeOutlivingSubagents`). One that is shown as a
                // subagent says so itself.
                let shown = turn.tools.get(&call.id);
                let shown = shown.filter(|_| !turn.is_subagent_call(&call.id));
                shown.is_some_and(|known| {
                    let runs = status_name(known.status) == "running";
                    let ran = previous.is_some_and(|status| status_name(status) == "running");
                    let done = known.status == Some(CallStatus::Completed);
                    let was_done = previous == Some(Some(CallStatus::Completed));
                    ((runs && !ran) || (done && !was_done)) && flavor.may_change_outliving(known)
                })
            }
            Update::Plan {
                id,
                plan,
                turns_own,
            } => {
                let known = if turns_own {
                    turn.own_plan.take()
                } else {
                    let plans = state.plans.entry(session.to_owned());
                    plans.or_default().remove(&id)
                };
                let new_id = || {
                    let turn = &turn.input;
                    let uuid = uuid::v4(random);
                    let driver = state.names.driver.as_str();
                    let id = talia_prims::ids::plan(
                        turn.thread_id.as_str(),
                        driver,
                        Some(turn.run_id.as_str()),
                        &uuid,
                    );
                    PlanId::try_from(id).expect("a made id is not blank")
                };
                let made = new_id();
                let plan = turn.plan(emit, &id, &plan, known, || made);
                if turns_own {
                    turn.own_plan = plan;
                } else {
                    let plans = state.plans.entry(session.to_owned());
                    plans.or_default().extend(plan.map(|plan| (id, plan)));
                }
                false
            }
            Update::Notice {
                severity,
                title,
                description,
            } => {
                turn.notice(emit, &severity, &title, description.as_deref());
                false
            }
            Update::Unknown(kind) => {
                let mut data = Object::new();
                data.insert("updateType".to_owned(), json!(kind));
                let call = ToolCall {
                    id: format!("{}:unsupported:{kind}", turn.native),
                    kind: Some("other".to_owned()),
                    title: Some(format!("Unsupported ACP update: {kind}")),
                    status: Some(CallStatus::Completed),
                    command: None,
                    detail: None,
                    data,
                    changed_paths: None,
                    approval_command: None,
                };
                turn.tool(
                    emit,
                    &call,
                    None,
                    |call| flavor.normalize_call(call),
                    |call| flavor.subagent(call),
                    &mut None,
                );
                false
            }
            Update::ModeChanged(_)
            | Update::Content { .. }
            | Update::ConfigOptions(_)
            | Update::Commands(_)
            | Update::Usage(_)
            | Update::SessionInfo(_) => false,
        });
        changed.unwrap_or(false)
    }

    /// Usage and title belong to the thread, not to a turn
    /// (`publishProviderThreadState`).
    pub(super) fn session_state(
        &mut self,
        session: &str,
        updates: Vec<Update>,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        for update in updates {
            match update {
                Update::Usage(usage) => {
                    self.usage.insert(session.to_owned(), Value::Object(usage));
                }
                Update::SessionInfo(info) => {
                    self.metadata
                        .entry(session.to_owned())
                        .or_default()
                        .extend(info);
                }
                _ => {}
            }
        }
        let Some(known) = self.threads.get(session) else {
            return;
        };
        let running = self.turn.is_some();
        let mut changes = Object::new();
        if !running && known.status == ProviderThreadStatus::Active {
            changes.insert("status".to_owned(), json!("idle"));
        }
        if let Some(usage) = self.usage.get(session) {
            changes.insert("contextUsage".to_owned(), usage.clone());
        }
        if let Some(metadata) = self.metadata.get(session) {
            changes.insert("nativeMetadata".to_owned(), json!(metadata));
        }
        // A late report has to sort after the record that closed the turn.
        let least = known.updated_at.epoch_millis() + i64::from(!running);
        let at = if running {
            now.epoch_millis()
        } else {
            now.epoch_millis().max(least)
        };
        let at = Timestamp::from_epoch_millis(at).unwrap_or(now);
        changes.insert("updatedAt".to_owned(), json!(at));
        let thread = amended(&self.names.driver, known, Value::Object(changes));
        self.threads.insert(session.to_owned(), thread.clone());
        Emit {
            names: &self.names,
            now,
            out,
        }
        .thread(thread, !running);
    }

    /// Finds out whether the agent has come to a message sent into the turn
    /// (`applySteerBoundaryUpdate`).
    fn boundary_update(
        &mut self,
        params: &Object,
        updates: &[Update],
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        self.with_turn(out, now, |_, turn, emit| {
            let known_call = object(params.get("update"))
                .and_then(|update| text_of(update, "toolCallId"))
                .is_some_and(|id| turn.tools.contains_key(id));
            let state = BoundaryState {
                is_output: updates.iter().any(|update| {
                    matches!(
                        update,
                        Update::Text { .. }
                            | Update::Thought { .. }
                            | Update::ToolCall(_)
                            | Update::Plan { .. }
                    ) || says_something(update)
                }),
                pending_steers: !turn.steers.is_empty(),
                reply_complete: turn.completed_step.is_some(),
                known_call,
            };
            let action = turn
                .boundary
                .as_mut()
                .map(|boundary| boundary.update(params, state));
            match action {
                Some(Boundary::ReplyComplete) => turn.completed_step = Some(turn.last_reply()),
                Some(Boundary::Release) => turn.release_steers(emit),
                Some(Boundary::FinishReply) => {
                    if let Some(reply) = turn.last_reply() {
                        turn.finish_reply(emit, &reply);
                    }
                }
                Some(Boundary::Ignore) | None => {}
            }
        });
    }
}

fn steer(
    turn: &Turn,
    message: &MessageId,
    status: SteerStatus,
    at_prompt_start: bool,
) -> AdapterEvent {
    AdapterEvent::SteerUpdated {
        thread: turn.input.thread_id.clone(),
        run: turn.input.run_id.clone(),
        message: message.clone(),
        status,
        at_prompt_start,
    }
}

impl Turn {
    pub(super) fn announce_steer(&mut self, emit: &mut Emit<'_>, message: &MessageId) {
        let steer_of = |it: &&mut PendingSteer| &it.message == message && !it.announced;
        if let Some(pending) = self.steers.iter_mut().find(steer_of) {
            pending.announced = true;
            emit.out
                .push(steer(self, message, SteerStatus::Pending, false));
        }
    }

    /// The agent has come to what was sent into the turn
    /// (`releaseDeferredPromptSteers`).
    pub(super) fn release_steers(&mut self, emit: &mut Emit<'_>) {
        let Some(reply) = self.completed_step.take() else {
            return;
        };
        let (ready, waiting) = std::mem::take(&mut self.steers)
            .into_iter()
            .partition(|it| it.sent);
        self.steers = waiting;
        let ready: Vec<PendingSteer> = ready;
        if ready.is_empty() {
            return;
        }
        match reply {
            Some(reply) => self.finish_reply(emit, &reply),
            None => self.close_texts(emit),
        }
        for pending in ready {
            if !pending.announced {
                emit.out
                    .push(steer(self, &pending.message, SteerStatus::Pending, false));
            }
            emit.out
                .push(steer(self, &pending.message, SteerStatus::Completed, true));
        }
    }

    /// The turn is over with messages the agent may not have come to
    /// (`settlePendingPromptSteers`).
    pub(super) fn settle_steers(&mut self, emit: &mut Emit<'_>, completed: bool) {
        self.completed_step = None;
        for pending in std::mem::take(&mut self.steers) {
            if completed && pending.sent {
                if pending.announced {
                    emit.out
                        .push(steer(self, &pending.message, SteerStatus::Completed, false));
                }
            } else if pending.sent && !pending.announced {
                // Left pending: the message is sent again in a turn of its own.
                emit.out
                    .push(steer(self, &pending.message, SteerStatus::Pending, false));
            }
        }
    }
}

impl State {
    /// Texts an agent repeats when it loads an old session
    /// (`rememberSnapshotText`).
    fn remember_history(&mut self, params: &Object, updates: &[Update], now: Timestamp) {
        let update = object(params.get("update"));
        let kind = update
            .and_then(|update| text_of(update, "sessionUpdate"))
            .unwrap_or("");
        let id = update
            .and_then(|update| text_of(update, "messageId"))
            .filter(|id| !id.is_empty());
        let content = || {
            let content = update.and_then(|update| update.get("content"))?;
            crate::model::content_text(content).filter(|text| !text.is_empty())
        };
        if let [
            Update::Message {
                speaker,
                message_id,
                text,
            },
        ] = updates
        {
            match speaker {
                // Kept as written; the instructions are taken off when it is read.
                Speaker::User(content) => {
                    let blocks = content.as_array().into_iter().flatten();
                    let written = blocks.filter_map(crate::model::content_text);
                    let written = written.collect::<Vec<_>>().join("\n");
                    self.history.replace("user", message_id, &written, now);
                }
                Speaker::Agent => self.history.replace("assistant", message_id, text, now),
                Speaker::Thought => self.history.pause(),
            }
            return;
        }
        let (role, text) = match (kind, updates) {
            ("user_message_chunk", _) => ("user", content()),
            (_, [Update::Text { text, .. }]) => ("assistant", Some(text.clone())),
            _ => {
                self.history.pause();
                return;
            }
        };
        if let Some(text) = text {
            self.history.append(role, id, &text, now);
        }
    }
}
