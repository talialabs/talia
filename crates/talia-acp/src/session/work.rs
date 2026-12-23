//! The work an agent of version 2 does by itself, which it reports with
//! `state_update`, outside any prompt too (`followAgentWorkState`, `agentWork`
//! and `agentBackgroundWork` of `adapter.ts`). Such an agent says when a turn
//! is over: the answer to the prompt does not end it.

use serde_json::{Value, json};
use talia_model::Timestamp;
use talia_provider::AdapterEvent;

use super::background::Follow;
use super::children::Children;
use super::terminals::Terminals;
use super::turn::Ending;
use super::{Shared, State};
use crate::js::{Object, object, put, text as text_of};
use crate::update::{Speaker, Update};

#[derive(Default)]
pub(super) struct Work {
    /// Whether the agent of this process says how its work goes.
    pub follows: bool,
    /// The last it said.
    said: Option<Said>,
    /// What it names as running behind its back.
    background: Vec<Value>,
    pub terminals: Terminals,
    pub children: Children,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Said {
    state: String,
    reason: Option<String>,
    error: Option<Value>,
    /// Until a turn has counted it.
    usage: Option<Value>,
}

impl Work {
    pub fn new(follows: bool) -> Self {
        Self {
            follows,
            ..Self::default()
        }
    }

    /// The process is gone, or the user stopped its work.
    pub fn forget(&mut self) {
        self.said = None;
        self.background.clear();
    }

    /// What holds now, kept while a turn reads what came before it.
    pub fn now(&self) -> (Option<Said>, Vec<Value>) {
        (self.said.clone(), self.background.clone())
    }

    pub fn restore(&mut self, (said, background): (Option<Said>, Vec<Value>)) {
        self.said = said;
        self.background = background;
    }

    pub fn has_listed(&self) -> bool {
        !self.background.is_empty()
    }

    fn is(&self, state: &str) -> bool {
        self.said.as_ref().is_some_and(|said| said.state == state)
    }
}

/// Whether it is work of the agent (`acpRootSessionUpdateIngestsOutput`).
fn is_work(kind: &str, updates: &[Update]) -> bool {
    match kind {
        "agent_message_chunk" | "agent_thought_chunk" | "agent_message" | "agent_thought" => {
            updates.iter().any(|update| match update {
                Update::Text { text, .. } | Update::Thought { text, .. } => !text.is_empty(),
                Update::Message { speaker, text, .. } => {
                    !matches!(speaker, Speaker::User(_)) && !text.is_empty()
                }
                _ => false,
            })
        }
        "tool_call"
        | "tool_call_update"
        | "plan"
        | "plan_update"
        | "plan_removed"
        | "compaction_update"
        | "compaction_summary_chunk" => updates
            .iter()
            .any(|it| matches!(it, Update::ToolCall(_) | Update::Plan { .. })),
        _ => false,
    }
}

/// A terminal that is listed is at work until it reports an exit.
fn runs(work: &Work, session: &str, listed: &Value) -> bool {
    let terminal = listed["terminalId"]
        .as_str()
        .filter(|_| listed["type"] == "terminal");
    let known = terminal.and_then(|id| work.terminals.get(session, id));
    known.is_none_or(|known| !known.exited())
}

impl State {
    /// One update of the session of such an agent. `None` leaves it to be read
    /// as any other is.
    pub(super) fn follow_work(
        &mut self,
        params: &Object,
        updates: &[Update],
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> Option<Option<Follow>> {
        let update = object(params.get("update"))?;
        let kind = text_of(update, "sessionUpdate")?;
        let works = match kind {
            "state_update" => {
                let word = |key| text_of(update, key).map(str::to_owned);
                self.work.said = Some(Said {
                    state: word("state").unwrap_or_default(),
                    reason: word("stopReason"),
                    error: update.get("error").cloned(),
                    usage: update.get("usage").filter(|it| !it.is_null()).cloned(),
                });
                let background = update.get("background").and_then(Value::as_array);
                self.work.background = background.cloned().unwrap_or_default();
                if self.turn.is_none() {
                    self.refresh_roster(text_of(params, "sessionId")?, out, now);
                } else if self.work.is("idle") {
                    return Some(Some(Follow::Settle));
                }
                self.work.is("running")
            }
            // The agent has read what it was sent; a turn does not show it.
            "user_message" | "user_message_chunk" => {
                self.work.said = Some(Said {
                    state: "running".to_owned(),
                    ..Said::default()
                });
                if let Some(turn) = self.turn.as_mut() {
                    turn.held.work_accepted = true;
                    return Some(None);
                }
                true
            }
            kind => is_work(kind, updates),
        };
        if works && self.turn.is_none() && !self.restart && self.loading.is_none() {
            self.background.keep(params);
            return Some(Some(Follow::Wake));
        }
        None
    }

    /// Ends the turn if the agent is idle and waits for nothing of the user
    /// (`settleIdleWork`).
    pub(super) fn settle_work(
        &mut self,
        shared: &Shared,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if !self.work.follows || !self.requests.is_empty() {
            return;
        }
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        // An idle before any word of work is of an earlier prompt.
        if !turn.held.work_accepted && !turn.interrupted {
            return;
        }
        let Some(said) = self.work.said.as_mut().filter(|it| it.state == "idle") else {
            return;
        };
        if turn.held.work_accepted
            && let Some(usage) = said.usage.take()
        {
            turn.add_usage(Some(&usage));
        }
        // Its numbers come with its idle, not with each prompt.
        turn.counted_prompts = turn.counted_prompts.max(turn.prompts);
        let reason = said.reason.clone().unwrap_or_default();
        let error = said.error.clone().unwrap_or(Value::Null);
        let failure = match turn.interrupted {
            true => None,
            false => shared.stop_failure(&reason, &error),
        };
        let ending = match &failure {
            Some(_) => Ending::Failed,
            None if reason == "cancelled" => Ending::Cancelled,
            None => Ending::Completed,
        };
        if failure.is_some() {
            self.with_turn(out, now, |_, turn, emit| {
                turn.end_tools(emit, "failed", false)
            });
        }
        self.finish(shared, ending, failure, out, now);
    }

    /// A turn such an agent asked for has what was said before it began, and
    /// ends when the agent is idle.
    pub(super) fn woken_by_work(
        &mut self,
        shared: &Shared,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        if let Some(turn) = self.turn.as_mut() {
            turn.held.settled = None;
            turn.held.work_accepted = true;
            turn.held.awaits_idle = true;
        }
        self.settle_work(shared, out, now);
    }

    /// Whether by the agent's word there is work of it (`hasPendingBackgroundWork`).
    pub(super) fn works_on_its_own(&self) -> bool {
        let session = self.active.as_deref().unwrap_or("");
        self.work.follows
            && ((self.work.is("running") && self.turn.is_none())
                || self.work.is("requires_action")
                || !self.requests.is_empty()
                || self.background.has_waiting()
                || self.work.children.work_below(session)
                || (self.work.background.iter()).any(|it| runs(&self.work, session, it)))
    }

    /// The terminals that run behind the agent's back, as the thread lists them
    /// (`pendingAgentBackgroundTerminals`).
    pub(super) fn pending_terminals(&self, session: &str) -> Vec<Value> {
        let listed = self.work.background.iter();
        listed
            .filter(|it| it["type"] == "terminal" && runs(&self.work, session, it))
            .filter_map(|it| {
                let id = it["terminalId"].as_str()?;
                let terminal = self.work.terminals.get(session, id);
                let id = talia_prims::js::trim(id);
                let mut task = Object::new();
                task.insert("taskId".to_owned(), json!(id));
                task.insert("kind".to_owned(), json!("command"));
                let command = terminal.and_then(|it| it.command.as_deref());
                let command = command.map(talia_prims::js::trim);
                put(
                    &mut task,
                    "description",
                    command.filter(|it| !it.is_empty()),
                );
                (!id.is_empty()).then_some(Value::Object(task))
            })
            .collect()
    }
}
