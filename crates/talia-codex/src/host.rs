//! What the server gives this driver.

use std::path::PathBuf;
use std::sync::Arc;

use talia_agent_scope::AgentScopes;
use talia_codex_client::{Command, Connection, Env, Error};
use talia_kernel::{ImportedWork, RateLimitReports, Reads, SettingsReader, SettingsWriter};
use talia_provider::{Continuations, McpSessions};

use crate::managed::Managed;

/// Starts an app-server.
pub type Spawn = Arc<dyn Fn(&Command) -> Result<Connection, Error> + Send + Sync>;

#[derive(Clone)]
pub struct Host {
    pub env: talia_kernel::Env,
    /// The environment of this server.
    pub process_env: Env,
    /// The user's home.
    pub home: PathBuf,
    pub attachments_dir: PathBuf,
    /// How each thread's agent reaches this server's MCP endpoint. A thread
    /// that is not in it gets no tools of the server.
    pub mcp: Arc<McpSessions>,
    /// Where a command that ends after its turn asks for a turn.
    pub continuations: Arc<Continuations>,
    /// Who is told what the account has left.
    pub rate_limits: Option<Arc<dyn RateLimitReports>>,
    /// What another server on this machine goes on with.
    pub imported: Option<Arc<dyn ImportedWork>>,
    /// For the accounts whose login the server keeps, if they can run here.
    pub managed: Option<Managed>,
    /// Where those have their homes.
    pub state_dir: PathBuf,
    pub settings: Option<Arc<dyn SettingsReader>>,
    /// The turns a subagent had before this session.
    pub reads: Option<Arc<dyn Reads>>,
    /// Where a lasting yes to one of this server's own tools is kept.
    pub settings_writer: Option<Arc<dyn SettingsWriter>>,
    pub spawn: Spawn,
    /// Where app-servers run with a limit on their memory, if that is turned on.
    pub scopes: AgentScopes,
}

impl Host {
    /// Whether another server goes on with this conversation, so that only a
    /// copy of it may go on here.
    pub(crate) fn is_shared(&self, native: &str) -> bool {
        let imported = self.imported.as_ref();
        imported.is_some_and(|imported| imported.has_native_session(native))
    }
}
