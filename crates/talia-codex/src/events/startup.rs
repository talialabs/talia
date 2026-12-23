//! What the session waits for before a thread can answer: a resume, or the
//! MCP servers of a new thread.

use std::collections::HashMap;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use talia_model::*;
use talia_provider::AdapterEvent;

use super::{Action, Events, Phase, Step};
use crate::adapter::driver;

/// The servers of this program, whose start nobody needs to hear about.
const OWN_SERVERS: [&str; 2] = ["t3-code", "t3-code-direct"];

pub(crate) struct Startup {
    session: ProviderSession,
    shown: Option<(&'static str, ThreadId)>,
    resuming: IndexSet<ThreadId>,
    /// The servers each native thread still starts.
    starting: IndexMap<String, IndexSet<String>>,
    app_threads: HashMap<String, ThreadId>,
    roots: HashMap<String, ProviderThread>,
    /// What is not reported yet, by native thread: whether a sign-in would
    /// help a server that failed, or nothing for one that is ready.
    outcomes: HashMap<String, IndexMap<String, Option<bool>>>,
}

impl Startup {
    pub(super) fn new(session: ProviderSession) -> Self {
        Self {
            session,
            shown: None,
            resuming: IndexSet::new(),
            starting: IndexMap::new(),
            app_threads: HashMap::new(),
            roots: HashMap::new(),
            outcomes: HashMap::new(),
        }
    }

    /// The session with the phase it is in.
    pub fn session(&self) -> ProviderSession {
        let mut session = self.session.clone();
        if let Some((phase, thread)) = &self.shown {
            session.startup_phase = (*phase).try_into().ok();
            session.startup_phase_thread_id = Some(thread.clone());
        }
        session
    }

    fn current(&self) -> Option<(&'static str, ThreadId)> {
        if let Some(thread) = self.resuming.last() {
            return Some(("resume", thread.clone()));
        }
        let thread = self
            .starting
            .keys()
            .rev()
            .find_map(|native| self.app_threads.get(native));
        thread.map(|thread| ("mcp", thread.clone()))
    }

    fn update(&mut self, now: Timestamp, step: &mut Step) {
        let current = self.current();
        if current != self.shown {
            self.shown = current;
            let mut session = self.session();
            session.updated_at = now;
            step.events
                .push(AdapterEvent::SessionUpdated(Box::new(session)));
        }
    }

    pub fn resuming(&mut self, thread: &ThreadId, now: Timestamp) -> Step {
        let mut step = Step::default();
        self.resuming.insert(thread.clone());
        self.update(now, &mut step);
        step
    }

    pub fn resumed(&mut self, thread: &ThreadId, now: Timestamp) -> Step {
        let mut step = Step::default();
        self.resuming.shift_remove(thread);
        self.update(now, &mut step);
        step
    }

    /// Whether a resume runs, which holds back a new title.
    pub fn is_resuming(&self) -> bool {
        !self.resuming.is_empty()
    }

    pub fn is_known(&self, native: &str) -> bool {
        self.app_threads.contains_key(native)
    }

    /// The thread of the app a native thread is.
    pub fn belongs(&mut self, native: &str, thread: &ThreadId, now: Timestamp) -> Step {
        let mut step = Step::default();
        self.app_threads.insert(native.to_owned(), thread.clone());
        self.update(now, &mut step);
        self.report(native, &mut step);
        step
    }

    /// `rememberRootProviderThread`.
    pub fn knows(&mut self, native: &str, thread: &ProviderThread) {
        self.roots.insert(native.to_owned(), thread.clone());
    }

    pub fn root(&self, native: &str) -> Option<&ProviderThread> {
        self.roots.get(native)
    }

    pub(super) fn root_mut(&mut self, native: &str) -> Option<&mut ProviderThread> {
        self.roots.get_mut(native)
    }

    /// The run of the thread is over.
    pub(super) fn rests(&mut self, native: &str) {
        if let Some(root) = self.roots.get_mut(native) {
            root.status = talia_contracts::OrchestrationV2ProviderThreadStatus::Idle;
        }
    }

    /// Codex answers without the servers that are still missing.
    pub(super) fn turn_opened(&mut self, native: &str, now: Timestamp, step: &mut Step) {
        if self.starting.shift_remove(native).is_some() {
            self.update(now, step);
        }
    }

    /// The servers of a subagent are nothing to wait for, nor to tell of.
    pub(super) fn is_a_subagent(&mut self, native: &str, now: Timestamp, step: &mut Step) {
        self.outcomes.remove(native);
        self.turn_opened(native, now, step);
    }

    /// `reportMcpStartup`.
    pub(super) fn report(&mut self, native: &str, step: &mut Step) {
        let root = self.roots.get(native);
        let thread = root
            .and_then(|root| root.app_thread_id.clone())
            .or_else(|| self.app_threads.get(native).cloned());
        let Some(thread) = thread else {
            return;
        };
        let provider_thread = match root {
            Some(root) => root.id.clone(),
            None => derive::provider_thread(&driver(), None, native),
        };
        for (name, failed) in self.outcomes.remove(native).unwrap_or_default() {
            step.actions.push(Action::McpServer {
                thread: thread.clone(),
                name,
                failed,
                provider_thread: provider_thread.clone(),
            });
        }
    }
}

impl Events {
    /// `mcpServer/startupStatus/updated`.
    pub(super) fn mcp_startup(
        &mut self,
        thread: &str,
        params: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        if thread.is_empty() {
            return;
        }
        let name = params["name"].as_str().unwrap_or_default();
        let status = params["status"].as_str().unwrap_or_default();
        let has_turn = self
            .turns
            .values()
            .any(|turn| turn.phase == Phase::Active && turn.native_thread == thread);
        let startup = &mut self.startup;
        let mut starting = startup.starting.shift_remove(thread).unwrap_or_default();
        if status == "starting" {
            starting.insert(name.to_owned());
        } else {
            starting.shift_remove(name);
        }
        if !starting.is_empty() && !has_turn {
            startup.starting.insert(thread.to_owned(), starting);
        }
        startup.update(now, step);
        if OWN_SERVERS.contains(&name) {
            return;
        }
        let outcome = match status {
            "ready" => None,
            "failed" => {
                let error = params["error"].as_str().unwrap_or_default();
                let expired = params["failureReason"] == "reauthenticationRequired";
                Some(expired || error.contains("mcp login"))
            }
            _ => {
                if let Some(outcomes) = startup.outcomes.get_mut(thread) {
                    outcomes.shift_remove(name);
                }
                return;
            }
        };
        startup
            .outcomes
            .entry(thread.to_owned())
            .or_default()
            .insert(name.to_owned(), outcome);
        startup.report(thread, step);
    }
}
