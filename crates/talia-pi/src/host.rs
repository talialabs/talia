//! What the driver takes from the server it runs in.

use std::path::PathBuf;
use std::sync::Arc;

use talia_agent_scope::AgentScopes;
use talia_kernel::SettingsReader;
use talia_provider::{Continuations, McpSessions};

use crate::launch::Env;

#[derive(Clone)]
pub struct Host {
    pub env: talia_kernel::Env,
    pub process_env: Env,
    pub home: PathBuf,
    /// The server's own folder, where a session without one runs.
    pub cwd: PathBuf,
    /// Where the extension is written, and where Pi is asked at a check.
    pub state_dir: PathBuf,
    pub attachments_dir: PathBuf,
    pub mcp: Arc<McpSessions>,
    /// The server's settings, read when they matter; without them nothing they
    /// turn on happens.
    pub settings: Option<Arc<dyn SettingsReader>>,
    pub continuations: Arc<Continuations>,
    /// Where Pi runs with a limit on its memory, if that is turned on.
    pub scopes: AgentScopes,
}
