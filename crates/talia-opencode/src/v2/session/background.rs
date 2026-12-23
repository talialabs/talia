//! What runs beside the turns of a session: shells, scripts and images that
//! outlast the call that began them, and the reports they and subagents leave
//! in the session's inbox (`owesWork`, `onReport`, `takeReports`,
//! `recoverShells`, `recoverScripts` and `stopBackground` of `v2/adapter.ts`).
//! It is counted, so that nothing is cut or closed under it, and Stop ends it.
//! What a report wakes the model to say is not shown yet.

use std::collections::HashSet;
use std::sync::Arc;

use hyper::Method;
use serde_json::Value;
use talia_prims::timeout;

use super::{CONFIRM, INVENTORY, Shared, State, Thread, encoded, gone};
use crate::session::Out;
use crate::version;

/// How many ended shells are remembered (`shellInfo`).
const ENDED: usize = 128;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Job {
    Shell,
    Script,
    Image,
}

/// The job a tool's answer says it left running. An answer with the end of the
/// command is that of one that ran in the foreground.
fn launched(tool: &str, metadata: &Value) -> Option<(String, Job)> {
    let text = |key: &str| metadata[key].as_str().map(str::to_owned);
    match tool {
        "shell" => {
            let over = !metadata["exit"].is_null()
                || !metadata["signal"].is_null()
                || metadata["timeout"] == true;
            (!over).then(|| text("shellID"))?.map(|id| (id, Job::Shell))
        }
        "execute" => text("jobID").map(|id| (id, Job::Script)),
        "experimental_image_generate" => {
            let named = text("path").is_some() && text("model").is_some();
            named.then(|| text("jobID"))?.map(|id| (id, Job::Image))
        }
        _ => None,
    }
}

impl Thread {
    /// An execution OpenCode began by itself, as to read a report. Those that
    /// talia gave up are not counted.
    fn woken(&self) -> bool {
        self.busy && self.turn.is_none() && self.child.is_none() && !self.unsettled
    }

    /// `owesWork`, but for the calls, which are the session's.
    pub(super) fn owes_work(&self) -> bool {
        !self.jobs.is_empty()
            || !self.reports.is_empty()
            || (self.busy && self.child.is_some())
            || self.woken()
    }
}

impl State {
    /// A tool of `native`'s turn answered.
    pub(super) fn job_launched(&mut self, native: &str, tool: &str, metadata: &Value) {
        let Some((id, job)) = launched(tool, metadata) else {
            return;
        };
        let ended = self.ended_shells.contains(&id);
        if let Some(thread) = self.threads.get_mut(native) {
            // A quick one can end before the tool says that it runs.
            if !ended && !thread.reports.values().any(|it| *it == id) {
                thread.jobs.insert(id, job);
            }
        }
    }

    /// OpenCode names no session when a shell ends.
    pub(super) fn shell_ended(&mut self, out: &mut Out, id: &str) {
        let owner = self.threads.iter_mut().find_map(|(native, thread)| {
            let known = thread.jobs.get(id) == Some(&Job::Shell);
            known.then(|| {
                thread.jobs.shift_remove(id);
                native.clone()
            })
        });
        match owner {
            Some(owner) => self.sync_roster(out, &owner),
            None => {
                self.ended_shells.insert(id.to_owned());
                if self.ended_shells.len() > ENDED {
                    self.ended_shells.shift_remove_index(0);
                }
            }
        }
    }

    /// `onReport`: work that ran beside the turns ended, and its report waits
    /// in the inbox of `native` as `inbox`.
    pub(super) fn reported(&mut self, out: &mut Out, native: &str, inbox: &str, payload: &Value) {
        let metadata = &payload["metadata"];
        let text = |key: &str| metadata[key].as_str().map(str::to_owned);
        let state = metadata["state"].as_str();
        let of = match metadata["source"].as_str() {
            Some("codemode") => text("jobID"),
            Some("shell") => {
                let id = text("shellID").unwrap_or_else(|| inbox.to_owned());
                let elsewhere = |(session, thread): (&String, &Thread)| {
                    session != native && thread.jobs.contains_key(&id)
                };
                if self.threads.iter().any(elsewhere) {
                    return;
                }
                Some(id)
            }
            Some("experimental_image_generate") => {
                let over = matches!(state, Some("completed" | "error" | "cancelled"));
                if let (true, Some(id)) = (over, text("jobID"))
                    && let Some(thread) = self.threads.get_mut(native)
                {
                    thread.jobs.shift_remove(&id);
                }
                return;
            }
            Some("subagent") => text("childID"),
            _ => None,
        };
        let Some(of) = of else {
            return;
        };
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        thread.jobs.shift_remove(&of);
        thread.reports.insert(inbox.to_owned(), of.clone());
        if metadata["source"] == "subagent" {
            let status = match state {
                _ if thread.stopped.contains(&of) => "interrupted",
                Some("error") => "failed",
                Some("cancelled") => "cancelled",
                _ => "completed",
            };
            let words = payload["text"].as_str().unwrap_or_default();
            self.settle_reported(out, native, &of, status, words);
        }
    }

    /// An execution of `native` began. Without a turn it reads the reports;
    /// true when all of them are of work that was stopped (`takeReports`).
    pub(super) fn reads_only_stopped(&mut self, native: &str) -> bool {
        let Some(thread) = self.threads.get_mut(native) else {
            return false;
        };
        if thread.turn.is_some() {
            return false;
        }
        let read = std::mem::take(&mut thread.reports);
        let stopped = !read.is_empty() && read.values().all(|of| thread.stopped.contains(of));
        for of in read.values() {
            thread.stopped.remove(of);
        }
        if stopped {
            self.mark_unsettled(native);
        }
        stopped
    }

    /// Nothing more is heard of what ran beside the turns.
    pub(super) fn lose_background(&mut self, out: &mut Out) {
        for key in self.running_calls() {
            self.settle_call(out, &key, "failed", None);
        }
        let sessions: Vec<String> = self.threads.keys().cloned().collect();
        for thread in self.threads.values_mut() {
            thread.jobs.clear();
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
        let state = &mut *state;
        if let Some(thread) = state.threads.get_mut(native) {
            let shells = shells.into_iter().map(|id| (id, Job::Shell));
            let scripts = scripts.into_iter().map(|id| (id, Job::Script));
            let found = shells.chain(scripts);
            let found = found.filter(|(id, _)| !state.ended_shells.contains(id));
            thread.jobs.extend(found);
        }
    }

    /// Stop ends what runs beside the turns too: it would go on, and its
    /// reports would wake the model again (`stopBackground`).
    pub(super) async fn stop_background(self: &Arc<Self>, native: &str) {
        let clock = &*self.instance.host.env.clock;
        let interrupt = |session: String| async move {
            let path = format!("/api/session/{}/interrupt", encoded(&session));
            let stop = self.call(Method::POST, &path, None);
            match timeout(clock, CONFIRM, stop).await {
                Some(Ok(_)) => true,
                Some(Err(error)) if gone(&error) => true,
                _ => {
                    tracing::warn!("could not stop an OpenCode subagent");
                    false
                }
            }
        };
        let (jobs, calls, follow_ups) = {
            let state = self.lock();
            let below: Vec<&String> = { state.threads.keys() }
                .filter(|session| state.is_under(session, native))
                .collect();
            let mut jobs = Vec::new();
            for session in &below {
                let thread = &state.threads[*session];
                for (id, job) in &thread.jobs {
                    jobs.push((
                        (*session).clone(),
                        id.clone(),
                        *job,
                        thread.directory.clone(),
                    ));
                }
            }
            let calls = state.background_calls(native);
            // One whose call has ended can run again to read reports of its own.
            let follow_ups: Vec<String> = below
                .into_iter()
                .filter(|session| state.answers_reports(session))
                .cloned()
                .collect();
            (jobs, calls, follow_ups)
        };
        for (session, id, job, directory) in jobs {
            let (method, path) = match job {
                Job::Shell => (
                    Method::DELETE,
                    format!(
                        "/api/shell/{}?location%5Bdirectory%5D={}",
                        encoded(&id),
                        encoded(&directory)
                    ),
                ),
                Job::Script => (
                    Method::POST,
                    format!("/api/experimental/job/{}/cancel", encoded(&id)),
                ),
                // Upstream lets an image go on too.
                Job::Image => continue,
            };
            let stop = self.call(method, &path, None);
            if !matches!(timeout(clock, INVENTORY, stop).await, Some(Ok(_))) {
                tracing::warn!("could not stop what an OpenCode session runs in the background");
                continue;
            }
            if let Some(thread) = self.lock().threads.get_mut(&session) {
                thread.jobs.shift_remove(&id);
                thread.stopped.insert(id);
            }
        }
        let mut unreached = HashSet::new();
        for ((caller, _), children) in &calls {
            for child in children {
                if let Some(thread) = self.lock().threads.get_mut(caller) {
                    thread.stopped.insert(child.clone());
                }
                if !interrupt(child.clone()).await {
                    unreached.insert(child.clone());
                }
            }
        }
        for session in follow_ups {
            interrupt(session).await;
        }
        let woken = self.update(|state, out| {
            for (key, children) in &calls {
                if !children.iter().any(|child| unreached.contains(child)) {
                    state.settle_call(out, key, "interrupted", None);
                }
            }
            let sessions: Vec<String> = { state.threads.keys() }
                .filter(|session| state.is_under(session, native))
                .cloned()
                .collect();
            for session in &sessions {
                if let Some(thread) = state.threads.get_mut(session) {
                    thread.stopped.extend(thread.reports.values().cloned());
                }
            }
            let woken = state.threads.get(native).is_some_and(Thread::woken);
            if woken {
                state.mark_unsettled(native);
            }
            for session in &sessions {
                state.sync_roster(out, session);
            }
            woken
        });
        if woken {
            interrupt(native.to_owned()).await;
        }
    }
}
