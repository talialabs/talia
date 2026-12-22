//! The server's own MCP server as an agent is told about it: upstream's
//! `provider-core/src/server/mcpSession.ts` and the session part of
//! `McpProviderSessions.ts`.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_model::{ProviderInstanceId, ThreadId};

use crate::input::Secret;

/// The name every adapter registers the server under.
pub const MCP_SERVER: &str = "t3-code";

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
    /// Upstream's tools this server does not offer yet. The instructions an
    /// agent gets leave out what speaks of them.
    pub missing_tools: BTreeSet<&'static str>,
}

/// The MCP session of each thread that has one. Whoever issues the credentials
/// writes it, the adapters read it.
#[derive(Debug, Default)]
pub struct McpSessions(Mutex<HashMap<ThreadId, Arc<McpSession>>>);

impl McpSessions {
    fn sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, Arc<McpSession>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read(&self, thread_id: &ThreadId) -> Option<Arc<McpSession>> {
        self.sessions().get(thread_id).cloned()
    }

    pub fn set(&self, session: McpSession) {
        let thread_id = session.thread_id.clone();
        self.sessions().insert(thread_id, Arc::new(session));
    }

    /// Forgets the thread's session if it still is this one.
    pub fn clear(&self, thread_id: &ThreadId, credential_id: &str) {
        let mut sessions = self.sessions();
        let current = sessions.get(thread_id);
        if current.is_some_and(|session| session.credential_id == credential_id) {
            sessions.remove(thread_id);
        }
    }
}
