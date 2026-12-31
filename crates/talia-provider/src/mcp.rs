//! The server's own MCP server as an agent is told about it: upstream's
//! `provider-core/src/server/mcpSession.ts` and the session part of
//! `McpProviderSessions.ts`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_contracts::{
    McpStartupFailure, McpStartupFailureDefinedBy as DefinedBy, McpStartupFailureSignIn,
};
use talia_model::{ProjectId, ProviderInstanceId, ThreadId};
use tokio::sync::watch;

use crate::approvals::ApprovalRequests;
use crate::input::Secret;
use crate::tool_results::Kept;

/// The name every adapter registers the server under. What is stored and
/// shown says upstream's (`talia_agent_names::STORED_SERVER`).
pub const MCP_SERVER: &str = talia_agent_names::SERVER;

/// What agents are told about work that only the user can finish, beside
/// upstream's own words on `t3_background_wait`, which stay as they are: the
/// arguments are talia's. One line, so that an agent without the tool is not
/// told (`offered`).
pub const USER_ACTION_INSTRUCTIONS: &str = "When you pass `needsUserAction: true` to `t3_background_wait`, always give `action` too: one short sentence that says what the user has to do, in words they understand, such as \"Approve the sign-in on GitHub\". Add `why`, the page as `link`, and `steps` with each command or code to copy. The user sees this in front of the message field, with a Done button and a field in which they can answer you. Never put a password or key in it. As soon as the user's part is done, take the mark down: call `t3_background_wait` again with the same `taskIds` and without `needsUserAction` if you still wait for the work, or with `waiting: false` if you no longer wait for it at all. A message \"Done: ...\" means that the user pressed Done: look first whether it really is done. If it is, take the mark down if it still stands, and go on. If not, set the mark again with what is still missing as `action`, and say what you saw. A message \"About: ...\" repeats your `action` and then says what the user wrote instead of pressing Done: it is not done, and the mark still stands. Answer what they say, and do not wait in silence: if they cannot or will not do it that way, find another way and set the mark again with the new `action`, or take it down if nothing is needed from them any more. If they only ask something or do it later, answer and leave the mark. The words after \"Done: ...\" are theirs too.";

/// What a caller of the MCP endpoint may use (`McpCapability`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum McpCapability {
    Orchestration,
    Worktree,
    PullRequests,
    Issues,
    /// The browser the user sees.
    Preview,
    /// Simulators and emulators.
    Device,
    /// The provider can say that a turn waits for its background tasks.
    BackgroundWait,
}

/// One of the user's own MCP servers, with its secrets filled in.
#[derive(Clone, PartialEq)]
pub struct McpServer {
    pub name: String,
    pub transport: talia_contracts::McpServerTransport,
}

impl fmt::Debug for McpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The user's servers and switches for one thread (`McpProviderSessionTools`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpTools {
    /// Enabled servers, by name.
    pub servers: Vec<McpServer>,
    pub disabled_skills: Vec<String>,
    /// Servers of the agent's own configuration that the session skips.
    pub disabled_agent_servers: Vec<String>,
}

/// The thread's project, and the MCP servers its settings add.
#[derive(Clone, Debug, PartialEq)]
pub struct McpProject {
    pub id: ProjectId,
    pub servers: BTreeSet<String>,
}

/// How a thread's agent reaches the server (`McpProviderSessionConfig`).
#[derive(Clone, Debug, PartialEq)]
pub struct McpSession {
    pub thread_id: ThreadId,
    pub instance_id: ProviderInstanceId,
    /// Upstream's `providerSessionId`; not the id of a `ProviderSession`.
    pub credential_id: String,
    pub endpoint: String,
    /// `Bearer <token>`.
    pub authorization: Secret,
    pub capabilities: BTreeSet<McpCapability>,
    pub subagent: bool,
    pub tools: McpTools,
    /// `None` when the settings or the thread could not be read.
    pub project: Option<McpProject>,
    /// Upstream's tools this server does not offer yet. The instructions an
    /// agent gets leave out what speaks of them.
    pub missing_tools: BTreeSet<&'static str>,
}

/// An MCP server that an agent of this instance could not use when it started.
#[derive(Clone, Debug, PartialEq)]
pub struct StartupFailure {
    pub instance_id: ProviderInstanceId,
    pub failure: McpStartupFailure,
}

/// The MCP session of each thread that has one. Whoever issues the credentials
/// writes it, the adapters read it. The adapters also tell it which of the
/// user's servers did not start.
#[derive(Debug, Default)]
pub struct McpSessions {
    sessions: Mutex<HashMap<ThreadId, Arc<McpSession>>>,
    failures: watch::Sender<Vec<StartupFailure>>,
    /// The servers reached through the gateway that wait for a sign-in.
    waiting: Mutex<HashSet<(ThreadId, String)>>,
    /// What the server's own tools ask the person behind a thread.
    pub approvals: ApprovalRequests,
    /// What the server's own tools answered (`tool_results.rs`).
    kept: Kept,
}

impl McpSessions {
    fn sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, Arc<McpSession>>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read(&self, thread_id: &ThreadId) -> Option<Arc<McpSession>> {
        self.sessions().get(thread_id).cloned()
    }

    pub fn set(&self, session: McpSession) {
        let thread_id = session.thread_id.clone();
        self.waiting().retain(|(thread, _)| *thread != thread_id);
        let mut sessions = self.sessions();
        let known = sessions.get(&thread_id);
        if known.is_none_or(|known| known.credential_id != session.credential_id) {
            self.kept.forget(&thread_id);
            self.approvals.forget_thread(&thread_id);
        }
        sessions.insert(thread_id, Arc::new(session));
    }

    pub(crate) fn kept(&self) -> &Kept {
        &self.kept
    }

    fn waiting(&self) -> MutexGuard<'_, HashSet<(ThreadId, String)>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The gateway could not sign a request of the thread in to the server, or
    /// it could again.
    pub fn set_gateway_sign_in(&self, thread_id: &ThreadId, server: &str, required: bool) {
        let key = (thread_id.clone(), server.to_owned());
        match required {
            true => self.waiting().insert(key),
            false => self.waiting().remove(&key),
        };
    }

    /// Whether the thread's server behind the gateway waits for a sign-in
    /// (`gatewaySignInRequired`): the agent only sees that it failed.
    pub fn gateway_sign_in_required(&self, thread_id: &ThreadId, server: &str) -> bool {
        self.waiting()
            .contains(&(thread_id.clone(), server.to_owned()))
    }

    /// Forgets the thread's session if it still is this one.
    pub fn clear(&self, thread_id: &ThreadId, credential_id: &str) {
        let mut sessions = self.sessions();
        let current = sessions.get(thread_id);
        if current.is_some_and(|session| session.credential_id == credential_id) {
            sessions.remove(thread_id);
            self.approvals.forget_thread(thread_id);
            self.kept.forget(thread_id);
        }
    }

    /// What did not start, and a look at each change to it.
    pub fn startup_failures(&self) -> watch::Receiver<Vec<StartupFailure>> {
        self.failures.subscribe()
    }

    /// The thread's agent has this server: an earlier failure is over.
    pub fn started(&self, thread_id: &ThreadId, instance_id: &ProviderInstanceId, name: &str) {
        self.report(thread_id, instance_id, name, None);
    }

    /// The thread's agent cannot use this server. `sign_in` when a sign-in
    /// from there would help.
    pub fn failed_to_start(
        &self,
        thread_id: &ThreadId,
        instance_id: &ProviderInstanceId,
        name: &str,
        sign_in: Option<McpStartupFailureSignIn>,
    ) {
        self.report(thread_id, instance_id, name, Some(sign_in));
    }

    /// `reportStartup`. A subagent's servers are its parent's, which reports
    /// them.
    fn report(
        &self,
        thread_id: &ThreadId,
        instance_id: &ProviderInstanceId,
        name: &str,
        failed: Option<Option<McpStartupFailureSignIn>>,
    ) {
        let session = self.read(thread_id);
        let session = session.as_deref();
        if session.is_some_and(|session| session.subagent) {
            return;
        }
        let project = session.and_then(|session| session.project.as_ref());
        let supplied = session.is_some_and(|session| {
            let mut servers = session.tools.servers.iter();
            servers.any(|server| server.name == name)
        });
        let defined_by = if !supplied {
            DefinedBy::Agent
        } else if project.is_some_and(|project| project.servers.contains(name)) {
            DefinedBy::Project
        } else {
            DefinedBy::Settings
        };
        let project_id = project
            .filter(|_| defined_by != DefinedBy::Settings)
            .map(|project| project.id.clone());
        let next = failed.map(|sign_in| StartupFailure {
            instance_id: instance_id.clone(),
            failure: McpStartupFailure {
                name: name.to_owned(),
                can_disable: true,
                defined_by,
                project_id: project_id.clone(),
                sign_in,
            },
        });
        self.failures.send_if_modified(|failures| {
            let known = failures.iter().position(|known| {
                known.instance_id == *instance_id
                    && known.failure.name == name
                    && known.failure.defined_by == defined_by
                    && known.failure.project_id == project_id
            });
            match (known, next) {
                (None, None) => return false,
                (Some(index), None) => {
                    failures.remove(index);
                }
                (None, Some(next)) => failures.push(next),
                (Some(index), Some(next)) => {
                    // Another thread that needs the same sign-in is no news.
                    let place = |failure: &StartupFailure| {
                        let sign_in = failure.failure.sign_in.as_ref();
                        sign_in.map(|sign_in| sign_in.provider_thread_id.clone())
                    };
                    if place(&failures[index]) == place(&next) {
                        return false;
                    }
                    failures[index] = next;
                }
            }
            true
        });
    }

    /// Forgets the failures that `over` says yes to.
    pub fn clear_startup_failures(&self, over: impl Fn(&McpStartupFailure) -> bool) {
        self.failures.send_if_modified(|failures| {
            let before = failures.len();
            failures.retain(|known| !over(&known.failure));
            failures.len() != before
        });
    }
}
