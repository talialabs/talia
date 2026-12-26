//! What runs beside the turns of a session: shells, scripts, images and
//! subagents that outlast the call that began them, and the reports they leave
//! in the session's inbox (`syncRoster`, `owesWork`, `onReport`, `takeReports`,
//! `recoverScripts` and `stopBackground` of `v2/adapter.ts`). A person sees it
//! running, nothing is cut or closed under it, and Stop ends it.

use std::collections::HashSet;
use std::sync::Arc;

use hyper::Method;
use serde_json::{Value, json};
use talia_claude_events::shared::{Kind, Report};
use talia_contracts::OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome;
use talia_prims::{js, timeout};

use super::images::Image;
use super::shells::Ended;
use super::{INVENTORY, Shared, State, Thread, encoded};
use crate::session::Out;

/// A report that waits in the inbox.
pub(super) struct Reported {
    pub inbox: String,
    /// The job or the subagent's session it is of.
    of: String,
    pub text: String,
    pub report: Report,
}

/// What is still to be done about a report that was taken in.
enum Settles {
    /// The row of a shell, which ended like this.
    Shell(String, &'static str),
    Image,
}

/// Whether the answer of a shell holds the end of its command, which then ran
/// in the foreground.
pub(super) fn is_over(metadata: &Value) -> bool {
    !metadata["exit"].is_null() || !metadata["signal"].is_null() || metadata["timeout"] == true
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

impl Thread {
    /// A script ended or was stopped: a list that is read from now on may still
    /// name it.
    fn script_over(&mut self, id: &str) {
        self.scripts.shift_remove(id);
        if let Some(over) = &mut self.unread_scripts {
            over.insert(id.to_owned());
        }
    }
}

impl State {
    /// `owesWork`
    fn owes_work(&self, session: &str, thread: &Thread) -> bool {
        // A list of scripts that could not be read may name some.
        thread.unread_scripts.is_some()
            || !thread.scripts.is_empty()
            || self.runs_shell(session)
            || thread.images.values().any(Image::runs)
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
            if !shell.running || !sessions.contains(&shell.session) {
                continue;
            }
            let mut task = json!({ "taskId": id, "kind": "command" });
            let command = js::trim(&shell.command);
            if !command.is_empty() {
                task["description"] = command.into();
            }
            if shell.mark.awaited {
                task["awaited"] = true.into();
            }
            if shell.mark.needs_user {
                task["needsUserAction"] = true.into();
            }
            if let Some(action) = &shell.mark.action {
                task["userAction"] = action.clone();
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
            let images = thread.images.iter().filter(|(_, it)| it.runs());
            roster.extend(
                images.map(|(id, it)| work(id, &format!("Image generation ({})", it.model))),
            );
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
            let compared = [
                "taskId",
                "description",
                "awaited",
                "needsUserAction",
                "userAction",
            ];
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

    /// A tool of `native`'s turn answered with `metadata`. If that is a script
    /// that goes on, it is said before the call is over.
    pub(super) fn script_launched(&mut self, out: &mut Out, native: &str, metadata: &Value) {
        if let Some(id) = metadata["jobID"].as_str()
            && let Some(thread) = self.threads.get_mut(native)
            // A quick one can report before its call answers.
            && !thread.reports.values().any(|it| it.of == id)
        {
            thread.scripts.insert(id.to_owned());
            self.sync_roster(out, native);
        }
    }

    /// `onReport`: work that ran beside the turns ended, and its report waits
    /// in the inbox of `native` as `inbox`.
    fn take_in(
        &mut self,
        out: &mut Out,
        native: &str,
        inbox: &str,
        payload: &Value,
    ) -> Option<Settles> {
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
                let id = text("jobID")?;
                if let Some(thread) = self.threads.get_mut(native) {
                    thread.script_over(&id);
                }
                (id, report(Kind::Task, Some("Code Mode script".to_owned())))
            }
            Some("shell") => {
                let id = text("shellID");
                let shell = id.as_deref().and_then(|id| self.shells.get(id));
                if shell.is_some_and(|it| it.session != native) {
                    return None;
                }
                let tracked = shell.is_some();
                let described = payload["description"].as_str().map(str::to_owned);
                let label = shell.map(|it| it.command.clone()).or(described);
                let report = report(Kind::Command, label);
                let Some(id) = id else {
                    self.keep_report(native, inbox, inbox.to_owned(), words, report);
                    return None;
                };
                self.keep_report(native, inbox, id.clone(), words, report);
                let status = match outcome {
                    Outcome::Failed => "failed",
                    Outcome::Cancelled => "interrupted",
                    _ => "completed",
                };
                if !tracked {
                    // What is known outranks the report, which calls a timeout
                    // completed.
                    let known = self.known_shells.get(&id).copied().flatten();
                    let ended = known.unwrap_or(Ended { status, exit: None });
                    self.ended_in_wake(native, &id, ended);
                }
                return Some(Settles::Shell(id, status));
            }
            Some("experimental_image_generate") => return Some(Settles::Image),
            Some("subagent") => {
                let child = text("childID")?;
                self.strays.shift_remove(&child);
                let label = text("description");
                self.subagent_reported(out, native, inbox, &child, outcome, label, words);
                return None;
            }
            _ => return None,
        };
        self.keep_report(native, inbox, of, words, report);
        None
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

    /// Nothing more is heard of what runs beside the turns of `native`: `why`.
    pub(super) fn lose_background(&mut self, out: &mut Out, native: &str, why: &str) {
        for key in self.running_calls() {
            if self.is_under(&key.0, native) {
                self.settle_call(out, &key, "failed", None);
            }
        }
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        thread.scripts.clear();
        thread.unread_scripts = None;
        thread.wakes.clear();
        thread.reports.clear();
        let mut images = std::mem::take(&mut thread.images);
        for image in images.values_mut().filter(|it| it.runs()) {
            image.lose(out, why);
        }
        self.sync_roster(out, native);
    }
}

impl Shared {
    /// The report `inbox` came into the inbox of `native`.
    pub(super) async fn reported(&self, native: &str, inbox: &str, payload: &Value) {
        let settles = self.update(|state, out| state.take_in(out, native, inbox, payload));
        match settles {
            Some(Settles::Shell(id, status)) => self.shell_reported(native, &id, status).await,
            Some(Settles::Image) => self.image_reported(native, payload).await,
            None => {}
        }
    }

    /// The scripts OpenCode runs for a session (`recoverScripts`). As long as
    /// the list could not be read, the session counts as at work.
    pub(super) async fn recover_scripts(&self, native: &str) {
        let looked = |thread: &Thread| thread.unread_scripts.is_some();
        let Some((unread, known)) = ({
            let state = self.lock();
            let thread = state.threads.get(native);
            thread.map(|it| (looked(it), it.scripts.clone()))
        }) else {
            return;
        };
        let running = self.running_scripts(native).await;
        let _one = self.order.lock().await;
        self.update(|state, out| {
            // Another read may have been quicker.
            let Some(thread) = { state.threads.get_mut(native) }.filter(|it| looked(it) == unread)
            else {
                return;
            };
            if let Some(running) = running {
                if let Some(over) = thread.unread_scripts.take() {
                    let new = running.iter().filter(|id| !over.contains(*id));
                    thread.scripts.extend(new.cloned());
                }
                thread
                    .scripts
                    .retain(|id| !known.contains(id) || running.contains(id));
            }
            state.sync_roster(out, native);
        });
    }

    async fn running_scripts(&self, native: &str) -> Option<Vec<String>> {
        let path = format!(
            "/api/experimental/job?sessionID={}&kind=codemode&status=running",
            encoded(native)
        );
        for _ in 0..2 {
            let api = self.api();
            let read = api.list(&path, None);
            match timeout(&*self.instance.host.env.clock, INVENTORY, read).await {
                Some(Ok(jobs)) => {
                    let mine = jobs.iter().filter(|it| it["sessionID"] == native);
                    let ids = mine.filter_map(|it| it["id"].as_str().map(str::to_owned));
                    return Some(ids.collect());
                }
                // It would be refused again.
                Some(Err(error)) if error.is_permanent() => break,
                _ => {}
            }
        }
        tracing::warn!("could not list the scripts of an OpenCode session");
        None
    }

    pub(super) async fn stop_script(&self, native: &str, id: &str) -> Result<(), String> {
        let _one = self.order.lock().await;
        let runs = {
            let state = self.lock();
            let thread = state.threads.get(native);
            thread.is_some_and(|it| it.scripts.contains(id))
        };
        if !runs {
            return Ok(());
        }
        let path = format!("/api/experimental/job/{}/cancel", encoded(id));
        let cancel = self.call(Method::POST, &path, None);
        match timeout(&*self.instance.host.env.clock, INVENTORY, cancel).await {
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(error.to_string()),
            None => return Err("OpenCode did not answer in time.".to_owned()),
        }
        self.update(|state, out| {
            if let Some(thread) = state.threads.get_mut(native) {
                thread.script_over(id);
                thread.stopped.insert(id.to_owned());
            }
            state.sync_roster(out, native);
        });
        Ok(())
    }

    /// The scripts of `native` and of its subagents.
    async fn stop_scripts(&self, native: &str) {
        let below = self.lock().sessions_of(native);
        for session in below {
            let unread = {
                let state = self.lock();
                let thread = state.threads.get(&session);
                thread.is_some_and(|it| it.unread_scripts.is_some())
            };
            if unread {
                self.recover_scripts(&session).await;
            }
            let running = {
                let state = self.lock();
                let thread = state.threads.get(&session);
                thread.map(|it| it.scripts.clone()).unwrap_or_default()
            };
            for id in running {
                if let Err(error) = self.stop_script(&session, &id).await {
                    tracing::warn!(%error, "could not stop an OpenCode script");
                }
            }
        }
    }

    /// Stop ends what runs beside the turns too: it would go on, and its
    /// reports would wake the model again (`stopBackground`).
    pub(super) async fn stop_background(self: &Arc<Self>, native: &str) {
        self.stop_shells(native).await;
        self.stop_scripts(native).await;
        let (calls, follow_ups) = {
            let state = self.lock();
            // One whose call has ended can run again to read reports of its own.
            let follow_ups: Vec<String> = { state.sessions_of(native).into_iter() }
                .filter(|session| state.answers_reports(session))
                .collect();
            (state.background_calls(native), follow_ups)
        };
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
