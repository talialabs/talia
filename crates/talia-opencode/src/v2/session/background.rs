//! What runs beside the turns of a session: shells, scripts and images that
//! outlast the call that began them, and the reports they and subagents leave
//! in the session's inbox (`owesWork`, `onReport`, `takeReports`,
//! `recoverShells`, `recoverScripts` and `stopBackground` of `v2/adapter.ts`).
//! It is counted, so that nothing is cut or closed under it, and Stop ends it.

use std::collections::HashSet;
use std::sync::Arc;

use hyper::Method;
use serde_json::{Value, json};
use talia_claude_events::shared::{Kind, Report};
use talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome;
use talia_prims::{js, timeout};

use super::{INVENTORY, Shared, State, Thread, encoded};
use crate::session::Out;
use crate::version;

/// How many shells are remembered (`shellInfo`).
const REMEMBERED: usize = 128;

/// A shell that runs on after the tool that began it.
pub(super) struct Shell {
    /// The session that runs it.
    pub session: String,
    pub command: String,
}

/// What OpenCode said of a shell, whether or not a tool has named it.
#[derive(Default)]
pub(super) struct Known {
    pub ended: Option<Ended>,
}

/// How a shell ended.
#[derive(Clone, Copy)]
pub(super) struct Ended;

/// A report that waits in the inbox.
pub(super) struct Reported {
    pub inbox: String,
    /// The job or the subagent's session it is of.
    of: String,
    pub text: String,
    pub report: Report,
}

/// The job a tool's answer says it left running.
enum Launched {
    Shell(String),
    Script(String),
    Image { id: String, model: String },
}

/// Whether the answer of a shell holds the end of its command, which then ran
/// in the foreground.
pub(super) fn is_over(metadata: &Value) -> bool {
    !metadata["exit"].is_null() || !metadata["signal"].is_null() || metadata["timeout"] == true
}

fn launched(tool: &str, metadata: &Value) -> Option<Launched> {
    let text = |key: &str| metadata[key].as_str().map(str::to_owned);
    match tool {
        "shell" => (!is_over(metadata))
            .then(|| text("shellID"))?
            .map(Launched::Shell),
        "execute" => text("jobID").map(Launched::Script),
        "experimental_image_generate" => {
            text("path")?;
            Some(Launched::Image {
                id: text("jobID")?,
                model: text("model")?,
            })
        }
        _ => None,
    }
}

/// `reportOutcome`
fn outcome(state: Option<&str>) -> Outcome {
    match state {
        Some("completed") => Outcome::Completed,
        Some("error") => Outcome::Failed,
        Some("cancelled") => Outcome::Cancelled,
        _ => Outcome::Unknown,
    }
}

impl State {
    /// `owesWork`
    fn owes_work(&self, session: &str, thread: &Thread) -> bool {
        !thread.scripts.is_empty()
            || self.shells.values().any(|it| it.session == session)
            || !thread.images.is_empty()
            || !thread.wakes.is_empty()
            || !thread.reports.is_empty()
            || (thread.child.is_some() && thread.busy)
            || self
                .calls
                .iter()
                .any(|((caller, _), call)| caller == session && call.background && call.runs())
    }

    /// Whether work runs beside the turns of `session` or of a subagent below
    /// it (`hasBackground`).
    pub(super) fn has_background(&self, session: &str) -> bool {
        let mut below = { self.threads.iter() }.filter(|(id, _)| self.is_under(id, session));
        below.any(|(id, thread)| self.owes_work(id, thread))
    }

    /// The same for all sessions.
    pub(super) fn has_any_background(&self) -> bool {
        self.threads
            .iter()
            .any(|(id, thread)| self.owes_work(id, thread))
    }

    /// The sessions `native` is above, itself first (`sessionsOf`).
    pub(super) fn sessions_of(&self, native: &str) -> Vec<String> {
        let below = { self.threads.keys() }
            .filter(|session| *session != native && self.is_under(session, native));
        std::iter::once(native.to_owned())
            .chain(below.cloned())
            .collect()
    }

    /// What a person sees running beside the turns of `native`.
    fn roster(&self, native: &str) -> Vec<Value> {
        let sessions = self.sessions_of(native);
        let mut roster = Vec::new();
        for session in &sessions {
            let made = self
                .calls
                .iter()
                .filter(|((caller, _), _)| caller == session);
            roster.extend(made.filter_map(|(_, call)| call.task()));
        }
        for (id, shell) in &self.shells {
            if !sessions.contains(&shell.session) {
                continue;
            }
            let mut task = json!({ "taskId": id, "kind": "command" });
            let command = js::trim(&shell.command);
            if !command.is_empty() {
                task["description"] = command.into();
            }
            let child = self
                .threads
                .get(&shell.session)
                .and_then(|it| it.child.as_ref());
            if let Some(call) = child.and_then(|it| self.calls.get(&it.call)) {
                task["parentTaskId"] = call.native().into();
            }
            roster.push(task);
        }
        let threads = || sessions.iter().filter_map(|it| self.threads.get(it));
        let work = |id: &str, what: &str| json!({ "taskId": id, "kind": "background_task", "description": what });
        for thread in threads() {
            roster.extend(thread.scripts.iter().map(|id| work(id, "Code Mode script")));
        }
        for thread in threads() {
            let images = thread.images.iter();
            roster
                .extend(images.map(|(id, model)| work(id, &format!("Image generation ({model})"))));
        }
        roster
    }

    /// `syncRoster`: what is said already is not said again.
    pub(super) fn sync_one(&mut self, out: &mut Out, session: &str) {
        let Some(thread) = self.threads.get(session) else {
            return;
        };
        let roster = self.roster(session);
        let said = serde_json::to_value(&thread.record.pending_background_tasks);
        let said = said.unwrap_or_default();
        let said = said.as_array().map_or(&[][..], Vec::as_slice);
        let same = |(said, now): (&Value, &Value)| {
            let compared = ["taskId", "description", "awaited", "needsUserAction"];
            compared.iter().all(|key| said[key] == now[key])
                && (said["kind"] != "subagent" && now["kind"] != "subagent"
                    || said["childThreadId"] == now["childThreadId"])
        };
        if thread.published == Some(self.has_background(session))
            && said.len() == roster.len()
            && said.iter().zip(&roster).all(same)
        {
            return;
        }
        let patch = json!({ "pendingBackgroundTasks": roster, "updatedAt": out.now });
        self.thread(out, session, patch);
    }

    /// Says of `session` and those above it that work beneath them began or
    /// ended (`syncRosterAncestors`).
    pub(super) fn sync_roster(&mut self, out: &mut Out, session: &str) {
        let mut current = Some(session.to_owned());
        while let Some(session) = current {
            self.sync_one(out, &session);
            let child = self.threads.get(&session).and_then(|it| it.child.as_ref());
            current = child.map(|it| it.call.0.clone());
        }
    }

    /// A tool of `native`'s turn, called with `command` if it is a shell,
    /// answered.
    pub(super) fn job_launched(
        &mut self,
        native: &str,
        tool: &str,
        command: Option<String>,
        metadata: &Value,
    ) {
        match launched(tool, metadata) {
            Some(Launched::Shell(id)) => {
                // A quick one can end before the tool says that it runs.
                let known = self.known_shells.get(&id).and_then(|it| it.ended);
                if known.is_none() && !self.replaying.contains_key(&id) {
                    let shell = Shell {
                        session: native.to_owned(),
                        command: command.unwrap_or_else(|| "Shell command".to_owned()),
                    };
                    self.shells.insert(id, shell);
                }
            }
            Some(Launched::Script(id)) => {
                if let Some(thread) = self.threads.get_mut(native)
                    && !thread.reports.values().any(|it| it.of == id)
                {
                    thread.scripts.insert(id);
                }
            }
            Some(Launched::Image { id, model }) => {
                if let Some(thread) = self.threads.get_mut(native) {
                    thread.images.insert(id, model);
                }
            }
            None => {}
        }
    }

    /// OpenCode names no session when a shell ends.
    pub(super) fn shell_ended(&mut self, out: &mut Out, id: &str) {
        if let Some(shell) = self.shells.shift_remove(id) {
            self.sync_roster(out, &shell.session);
            return;
        }
        let known = self.known_shells.entry(id.to_owned()).or_default();
        known.ended = Some(Ended);
        if self.known_shells.len() > REMEMBERED {
            self.known_shells.shift_remove_index(0);
        }
    }

    /// `onReport`: work that ran beside the turns ended, and its report waits
    /// in the inbox of `native` as `inbox`.
    pub(super) fn reported(&mut self, out: &mut Out, native: &str, inbox: &str, payload: &Value) {
        let metadata = &payload["metadata"];
        let text = |key: &str| metadata[key].as_str().map(str::to_owned);
        let outcome = outcome(metadata["state"].as_str());
        let words = payload["text"].as_str().unwrap_or_default();
        let report = |kind, label| Report {
            kind,
            label,
            outcome,
            thread: None,
            exit_code: None,
        };
        let (of, report) = match metadata["source"].as_str() {
            Some("codemode") => {
                let Some(id) = text("jobID") else { return };
                if let Some(thread) = self.threads.get_mut(native) {
                    thread.scripts.shift_remove(&id);
                }
                (id, report(Kind::Task, Some("Code Mode script".to_owned())))
            }
            Some("shell") => {
                let id = text("shellID");
                let shell = id.as_deref().and_then(|id| self.shells.get(id));
                if shell.is_some_and(|it| it.session != native) {
                    return;
                }
                let described = payload["description"].as_str().map(str::to_owned);
                let label = shell.map(|it| it.command.clone()).or(described);
                if let Some(id) = &id {
                    if self.shells.shift_remove(id).is_none() {
                        self.ended_in_wake(native, id, Ended);
                    }
                    self.known_shells.shift_remove(id);
                }
                (
                    id.unwrap_or_else(|| inbox.to_owned()),
                    report(Kind::Command, label),
                )
            }
            Some("experimental_image_generate") => {
                if outcome != Outcome::Unknown
                    && let Some(id) = text("jobID")
                    && let Some(thread) = self.threads.get_mut(native)
                {
                    thread.images.shift_remove(&id);
                }
                return;
            }
            Some("subagent") => {
                let Some(child) = text("childID") else { return };
                self.strays.shift_remove(&child);
                let label = text("description");
                self.subagent_reported(out, native, inbox, &child, outcome, label, words);
                return;
            }
            _ => return,
        };
        self.keep_report(native, inbox, of, words, report);
    }

    fn keep_report(&mut self, native: &str, inbox: &str, of: String, text: &str, report: Report) {
        let kept = Reported {
            inbox: inbox.to_owned(),
            of,
            text: text.to_owned(),
            report,
        };
        if let Some(thread) = self.threads.get_mut(native) {
            thread.reports.insert(inbox.to_owned(), kept);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn subagent_reported(
        &mut self,
        out: &mut Out,
        native: &str,
        inbox: &str,
        child: &str,
        outcome: Outcome,
        label: Option<String>,
        words: &str,
    ) {
        let answered = self.answered_by(native, child, words);
        let call = answered.call.as_ref().and_then(|key| self.calls.get(key));
        let report = Report {
            kind: Kind::Subagent,
            label: call.and_then(|it| it.title().map(str::to_owned)).or(label),
            outcome,
            thread: call.and_then(|it| it.child_thread().cloned()),
            exit_code: None,
        };
        self.keep_report(native, inbox, child.to_owned(), words, report);
        let stopped = { self.threads.get(native) }.is_some_and(|it| it.stopped.contains(child));
        let status = match outcome {
            _ if stopped => "interrupted",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
            _ => "completed",
        };
        self.settle_answered(out, answered, status, words);
    }

    /// An execution of `native` began without a turn and reads the reports. The
    /// second is whether all of them are of work that was stopped
    /// (`takeReports`).
    pub(super) fn take_reports(&mut self, native: &str) -> (Vec<Reported>, bool) {
        let Some(thread) = self.threads.get_mut(native) else {
            return (Vec::new(), false);
        };
        let read: Vec<Reported> = std::mem::take(&mut thread.reports).into_values().collect();
        let stopped = !read.is_empty() && read.iter().all(|it| thread.stopped.contains(&it.of));
        for report in &read {
            thread.stopped.remove(&report.of);
        }
        if stopped {
            self.mark_unsettled(native);
        }
        (read, stopped)
    }

    /// Nothing more is heard of what ran beside the turns.
    pub(super) fn lose_background(&mut self, out: &mut Out) {
        for key in self.running_calls() {
            self.settle_call(out, &key, "failed", None);
        }
        let sessions: Vec<String> = self.threads.keys().cloned().collect();
        self.shells.clear();
        for thread in self.threads.values_mut() {
            thread.scripts.clear();
            thread.images.clear();
            thread.wakes.clear();
            thread.reports.clear();
        }
        for native in sessions {
            self.sync_roster(out, &native);
        }
    }
}

impl Shared {
    /// What still runs beside the turns of a session that talia loads. An end
    /// it did not hear of would be waited for, so only what OpenCode lists
    /// counts.
    pub(super) async fn recover_background(&self, native: &str) {
        let probed = self.instance.probed_version().unwrap_or_default();
        if !version::lists_shells(&probed) {
            return;
        }
        let clock = &*self.instance.host.env.clock;
        let jobs = |query: String| async move {
            let path = format!(
                "/api/experimental/job?sessionID={}&{query}",
                encoded(native)
            );
            let read = timeout(clock, INVENTORY, self.api().list(&path, None)).await;
            read.and_then(Result::ok)
        };
        let running = |found: Vec<Value>, key: &'static str| {
            let runs = found.into_iter().filter(|it| it["status"] == "running");
            runs.filter_map(move |it| it[key].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        // Those of its subagents too: their sessions are not loaded.
        let listed = if version::slow_tools(&probed) {
            None
        } else {
            jobs("kind=shell&descendants=true".to_owned()).await
        };
        let shells = match listed {
            Some(listed) => running(listed, "shellID"),
            None => {
                let directory = {
                    let state = self.lock();
                    state.threads.get(native).map(|it| it.directory.clone())
                };
                let read = self.api().list("/api/shell", directory.as_deref());
                let read = timeout(clock, INVENTORY, read).await;
                let mut found = read.and_then(Result::ok).unwrap_or_default();
                found.retain(|it| it["metadata"]["sessionID"] == native);
                running(found, "id")
            }
        };
        let scripts = if version::precomputes(&probed) {
            let read = jobs("kind=codemode&status=running".to_owned()).await;
            running(read.unwrap_or_default(), "id")
        } else {
            Vec::new()
        };
        let mut state = self.lock();
        for id in shells {
            let shell = Shell {
                session: native.to_owned(),
                command: "Shell command".to_owned(),
            };
            let known = state.known_shells.get(&id);
            if known.is_none_or(|it| it.ended.is_none()) {
                state.shells.insert(id, shell);
            }
        }
        if let Some(thread) = state.threads.get_mut(native) {
            thread.scripts.extend(scripts);
        }
    }

    /// Stop ends what runs beside the turns too: it would go on, and its
    /// reports would wake the model again (`stopBackground`).
    pub(super) async fn stop_background(self: &Arc<Self>, native: &str) {
        let clock = &*self.instance.host.env.clock;
        let (shells, scripts, calls, follow_ups) = {
            let state = self.lock();
            let below = state.sessions_of(native);
            let directory = |session: &str| {
                let thread = state.threads.get(session);
                thread.map(|it| it.directory.clone()).unwrap_or_default()
            };
            let shells: Vec<(String, String)> = { state.shells.iter() }
                .filter(|(_, it)| below.contains(&it.session))
                .map(|(id, it)| (id.clone(), directory(&it.session)))
                .collect();
            let mut scripts = Vec::new();
            for session in &below {
                let thread = state.threads.get(session);
                let running = thread.into_iter().flat_map(|it| &it.scripts);
                scripts.extend(running.map(|id| (session.clone(), id.clone())));
            }
            // One whose call has ended can run again to read reports of its own.
            let follow_ups: Vec<String> = { below.into_iter() }
                .filter(|session| state.answers_reports(session))
                .collect();
            (shells, scripts, state.background_calls(native), follow_ups)
        };
        let stop = |method: Method, path: String| async move {
            let stop = self.call(method, &path, None);
            let stopped = matches!(timeout(clock, INVENTORY, stop).await, Some(Ok(_)));
            if !stopped {
                tracing::warn!("could not stop what an OpenCode session runs in the background");
            }
            stopped
        };
        for (id, directory) in shells {
            let path = format!(
                "/api/shell/{}?location%5Bdirectory%5D={}",
                encoded(&id),
                encoded(&directory)
            );
            if stop(Method::DELETE, path).await {
                let mut state = self.lock();
                if let Some(shell) = state.shells.shift_remove(&id)
                    && let Some(thread) = state.threads.get_mut(&shell.session)
                {
                    thread.stopped.insert(id);
                }
            }
        }
        for (session, id) in scripts {
            let path = format!("/api/experimental/job/{}/cancel", encoded(&id));
            if stop(Method::POST, path).await
                && let Some(thread) = self.lock().threads.get_mut(&session)
            {
                thread.scripts.shift_remove(&id);
                thread.stopped.insert(id);
            }
        }
        let mut unreached = HashSet::new();
        for ((caller, _), children) in &calls {
            for child in children {
                if let Some(thread) = self.lock().threads.get_mut(caller) {
                    thread.stopped.insert(child.clone());
                }
                if !self.interrupt_session(child).await {
                    unreached.insert(child.clone());
                }
            }
        }
        for session in follow_ups {
            self.interrupt_session(&session).await;
        }
        {
            let _one = self.order.lock().await;
            let woken = self.update(|state, out| {
                for (key, children) in &calls {
                    if !children.iter().any(|child| unreached.contains(child)) {
                        state.settle_call(out, key, "interrupted", None);
                    }
                }
                let below = state.sessions_of(native);
                for session in &below {
                    if let Some(thread) = state.threads.get_mut(session) {
                        let waiting = thread.reports.values().map(|it| it.of.clone());
                        thread.stopped.extend(waiting);
                    }
                }
                let wakes = { state.threads.get_mut(native) }
                    .map(|it| std::mem::take(&mut it.wakes))
                    .unwrap_or_default();
                let woken = wakes.iter().any(|wake| wake.running);
                state.discard(native, wakes);
                if woken {
                    state.mark_unsettled(native);
                }
                for session in &below {
                    state.sync_roster(out, session);
                }
                woken
            });
            if woken {
                self.interrupt_session(native).await;
            }
        }
        self.stop_strays(native).await;
    }
}
