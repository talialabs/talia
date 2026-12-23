//! The subagents of `pi-subagents`: those a `subagent` call shows while it
//! runs, and the runs it starts in the background, which report through a
//! widget.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_model::*;
use talia_provider::AdapterEvent;

use super::items::Of;
use super::{Shared, State, Turn};
use crate::tool_items::content_text;

/// Begins the widget line that holds the background runs.
const ASYNC_PREFIX: &str = "PI_SUBAGENT_ASYNC_JSON:";
/// How long a finished background run waits for Pi to start by itself with its
/// result (`PI_ASYNC_COMPLETION_WAKE_GRACE`).
const WAKE_GRACE: Duration = Duration::from_secs(5);

/// A subagent of a call that was shown as running.
struct Member {
    agent: String,
    task: String,
    model: Option<String>,
}

/// A run that goes on by itself.
struct AsyncRun {
    /// The turn and the call that launched it, where its members are shown.
    turn: ProviderTurnId,
    call: String,
    /// The state each member was last shown in.
    shown: HashMap<String, String>,
}

#[derive(Default)]
pub(super) struct Subagents {
    /// Shown as running, by call and task.
    open: HashMap<String, IndexMap<String, Member>>,
    /// Background runs, by id.
    runs: IndexMap<String, AsyncRun>,
    /// The runs of the last widget line, which can come before the result that
    /// names one.
    latest: Vec<Value>,
    /// Turns held open until Pi starts with a finished run's result.
    holds: Vec<ProviderTurnId>,
    /// Holds whose time limit is still to be started.
    untimed: Vec<ProviderTurnId>,
}

impl Subagents {
    /// True if a background run of this turn goes on.
    pub(super) fn runs_in(&self, turn: &ProviderTurnId) -> bool {
        self.runs.values().any(|run| run.turn == *turn)
    }

    /// True if there is nothing in the background to wait for.
    pub(super) fn idle(&self) -> bool {
        self.runs.is_empty() && self.holds.is_empty()
    }
}

/// One subagent as it is shown.
struct Shown<'a> {
    agent: &'a str,
    task: &'a str,
    model: Option<&'a str>,
    status: &'a str,
    progress: Option<&'a str>,
    result: Option<&'a str>,
}

fn text<'a>(of: &'a Value, key: &str) -> Option<&'a str> {
    of.get(key).and_then(Value::as_str)
}

fn number(of: &Value, key: &str) -> Option<f64> {
    of.get(key).and_then(Value::as_f64)
}

fn cut(text: &str, length: i64) -> String {
    talia_prims::js::slice(text, 0, Some(length)).into_owned()
}

/// What a subagent said last, or why it failed (`piSubagentOutput`).
fn output(result: &Value) -> String {
    let failed = number(result, "exitCode").unwrap_or_default() != 0.0
        || matches!(text(result, "stopReason"), Some("error" | "aborted"));
    if failed {
        let failure = text(result, "errorMessage")
            .filter(|it| !it.is_empty())
            .or_else(|| text(result, "stderr"));
        if let Some(failure) = failure.filter(|it| !it.is_empty()) {
            return failure.to_owned();
        }
    }
    let messages = result["messages"].as_array();
    messages
        .into_iter()
        .flatten()
        .rev()
        .filter(|message| text(message, "role") == Some("assistant"))
        .map(|message| content_text(&message["content"]))
        .find(|said| !said.is_empty())
        .unwrap_or_default()
}

/// `piAsyncSubagentStatus`.
fn async_status(state: Option<&str>) -> Option<&'static str> {
    Some(match state? {
        "queued" => "pending",
        "running" => "running",
        "paused" => "waiting",
        "complete" | "partial" => "completed",
        "failed" | "rejected" => "failed",
        "stopped" => "interrupted",
        _ => return None,
    })
}

impl State {
    /// `emitSubagent`.
    fn subagent(&self, turn: &mut Turn, call: &str, key: &str, shown: &Shown<'_>) {
        let task = format!("{call}:subagent:{key}");
        let now = self.now();
        let started = *turn.tool_started.entry(task.clone()).or_insert(now);
        let finished = !matches!(shown.status, "running" | "pending" | "waiting");
        let completed = finished.then_some(now);
        let id = derive::node_from_provider_item(&self.driver, &task);
        let mut record = json!({
            "id": id,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": derive::node_from_provider_item(&self.driver, call),
            "origin": "provider_native",
            "createdBy": "agent",
            "driver": self.driver,
            "providerInstanceId": self.session.provider_instance_id,
            "providerThreadId": turn.provider_thread,
            "childThreadId": null,
            "nativeTaskRef": self.native_ref(&task, "strong"),
            "prompt": shown.task,
            "title": shown.agent,
            "model": shown.model,
            "status": shown.status,
            "result": shown.result,
            "startedAt": started,
            "completedAt": completed,
            "updatedAt": now,
        });
        let of = Of {
            native: &task,
            kind: "subagent",
            status: shown.status,
            started,
            completed,
            parent: None,
        };
        let mut item = self.base(turn, &of);
        item.insert("title".to_owned(), shown.agent.into());
        item.insert("type".to_owned(), "subagent".into());
        item.insert("subagentId".to_owned(), json!(id));
        item.insert("origin".to_owned(), "provider_native".into());
        item.insert("driver".to_owned(), json!(self.driver));
        item.insert(
            "providerInstanceId".to_owned(),
            json!(self.session.provider_instance_id),
        );
        item.insert("childThreadId".to_owned(), Value::Null);
        item.insert("prompt".to_owned(), shown.task.into());
        item.insert("result".to_owned(), json!(shown.result));
        if let Some(progress) = shown.progress {
            record["progress"] = progress.into();
            item.insert("progress".to_owned(), progress.into());
        }
        if let Some(subagent) = self.read(record) {
            self.emit(AdapterEvent::SubagentUpdated {
                subagent,
                session_scoped: false,
            });
        }
        self.item(Value::Object(item));
    }

    /// What a `subagent` call's result says of its members
    /// (`emitSubagentTasks`).
    pub(super) fn subagent_tasks(
        &mut self,
        turn: &mut Turn,
        call: &str,
        result: &Value,
        completed: bool,
    ) {
        let details = &result["details"];
        let Some(results) = details["results"].as_array() else {
            return;
        };
        let mut any = false;
        for (index, result) in results.iter().enumerate() {
            let (Some(agent), Some(task)) = (text(result, "agent"), text(result, "task")) else {
                continue;
            };
            any = true;
            let finished = completed || result["finished"] == true;
            let stopped = text(result, "stopReason");
            let interrupted = finished && stopped == Some("aborted");
            let failed = finished
                && !interrupted
                && (number(result, "exitCode").unwrap_or_default() != 0.0
                    || stopped == Some("error"));
            let said = output(result);
            let key = number(result, "step").map_or_else(|| index.to_string(), |it| it.to_string());
            let model = text(result, "model");
            let open = self.subagents.open.entry(call.to_owned()).or_default();
            if finished {
                open.shift_remove(&key);
            } else {
                let member = Member {
                    agent: agent.to_owned(),
                    task: task.to_owned(),
                    model: model.map(str::to_owned),
                };
                open.insert(key.clone(), member);
            }
            let progress = (!finished && !said.is_empty()).then(|| cut(&said, 200));
            let kept = (finished && !said.is_empty()).then(|| cut(&said, 10_000));
            let shown = Shown {
                agent,
                task,
                model,
                status: if interrupted {
                    "interrupted"
                } else if failed {
                    "failed"
                } else if finished {
                    "completed"
                } else {
                    "running"
                },
                progress: progress.as_deref(),
                result: kept.as_deref(),
            };
            self.subagent(turn, call, &key, &shown);
        }
        // A background launch has no results; its members are in the widget.
        let Some(id) = text(details, "asyncId") else {
            return;
        };
        if any || self.subagents.runs.contains_key(id) {
            return;
        }
        let run = AsyncRun {
            turn: turn.id.clone(),
            call: call.to_owned(),
            shown: HashMap::new(),
        };
        self.subagents.runs.insert(id.to_owned(), run);
        // Keeps the run of the turn listening until this one settles.
        self.emit(AdapterEvent::BackgroundWorkUpdated {
            turn: turn.id.clone(),
            pending: true,
        });
        let seen = self.subagents.latest.iter();
        let seen = seen.into_iter().find(|run| text(run, "id") == Some(id));
        if let Some(run) = seen.cloned() {
            self.update_async_run(turn, id, &run);
        }
    }

    /// A call that threw has no results, so what it showed as running ends with
    /// it (`closeOpenSubagentTasks`).
    pub(super) fn close_subagent_tasks(
        &mut self,
        turn: &mut Turn,
        call: &str,
        status: &str,
        error: &str,
    ) {
        let Some(open) = self.subagents.open.remove(call) else {
            return;
        };
        let result = (!error.is_empty()).then(|| cut(error, 10_000));
        for (key, member) in &open {
            let shown = Shown {
                agent: &member.agent,
                task: &member.task,
                model: member.model.as_deref(),
                status,
                progress: None,
                result: result.as_deref(),
            };
            self.subagent(turn, call, key, &shown);
        }
    }

    /// `updateAsyncRun`: `turn` is the one that launched run `id`.
    fn update_async_run(&mut self, turn: &mut Turn, id: &str, run: &Value) {
        let Some(mut tracked) = self.subagents.runs.shift_remove(id) else {
            return;
        };
        let mut settled = true;
        for child in run["children"].as_array().into_iter().flatten() {
            let (Some("step"), Some(step), Some(agent), Some(status)) = (
                text(child, "kind"),
                text(child, "id"),
                text(child, "agent"),
                async_status(text(child, "state")),
            ) else {
                continue;
            };
            settled &= !matches!(status, "running" | "pending");
            let model = text(child, "model");
            let now = format!("{status}:{}", model.unwrap_or("null"));
            if tracked.shown.get(step) == Some(&now) {
                continue;
            }
            tracked.shown.insert(step.to_owned(), now);
            let shown = Shown {
                agent,
                task: "",
                model,
                status,
                progress: None,
                result: None,
            };
            self.subagent(turn, &tracked.call, step, &shown);
        }
        // The run can be settled one line before its last member is.
        let over = !matches!(
            async_status(text(run, "state")),
            None | Some("running" | "pending")
        );
        if !over || !settled {
            self.subagents.runs.insert(id.to_owned(), tracked);
            return;
        }
        if self.subagents.runs_in(&turn.id) {
            return;
        }
        // A busy Pi gets the result as a steer; an idle one starts by itself
        // to read it.
        let idle = self.turn().is_none() && turn.over;
        if idle && !self.closed {
            if !self.subagents.holds.contains(&turn.id) {
                self.subagents.holds.push(turn.id.clone());
            }
            self.subagents.untimed.push(turn.id.clone());
            return;
        }
        self.emit(AdapterEvent::BackgroundWorkUpdated {
            turn: turn.id.clone(),
            pending: false,
        });
    }

    /// The `subagent-async` widget (`updateAsyncSubagents`).
    pub(super) fn async_widget(&mut self, event: &Value) {
        for line in event["widgetLines"].as_array().into_iter().flatten() {
            let Some(json) = line.as_str().and_then(|it| it.strip_prefix(ASYNC_PREFIX)) else {
                continue;
            };
            let Ok(mut snapshot) = serde_json::from_str::<Value>(json) else {
                continue;
            };
            let Some(Value::Array(runs)) = snapshot.get_mut("runs").map(Value::take) else {
                continue;
            };
            self.subagents.latest.clone_from(&runs);
            for run in &runs {
                let Some(id) = text(run, "id") else {
                    continue;
                };
                let Some(origin) = self.subagents.runs.get(id).map(|it| it.turn.clone()) else {
                    continue;
                };
                self.on_turn(Some(&origin), |state, turn| {
                    state.update_async_run(turn, id, run);
                });
            }
        }
    }

    /// Lets turns held for Pi's own start end: all of them, or `only`.
    pub(super) fn release_wake_holds(&mut self, only: Option<&ProviderTurnId>) {
        let (released, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.subagents.holds)
            .into_iter()
            .partition(|turn| only.is_none_or(|only| only == turn));
        self.subagents.holds = held;
        if self.closed {
            return;
        }
        for turn in released {
            self.emit(AdapterEvent::BackgroundWorkUpdated {
                turn,
                pending: false,
            });
        }
    }
}

impl Shared {
    /// Starts the time limit of each new hold.
    pub(super) fn time_wake_holds(self: &Arc<Self>, state: &mut State) {
        for turn in std::mem::take(&mut state.subagents.untimed) {
            let shared = Arc::downgrade(self);
            let sleep = self.instance.host.env.clock.sleep(WAKE_GRACE);
            tokio::spawn(async move {
                sleep.await;
                if let Some(shared) = shared.upgrade() {
                    shared.state.lock().await.release_wake_holds(Some(&turn));
                }
            });
        }
    }
}
