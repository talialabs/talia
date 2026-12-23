//! What the driver takes from the server it runs in.

use std::path::PathBuf;

use talia_agent_scope::AgentScopes;
use talia_app::Want;
use talia_kernel::ProviderSnapshots;
use talia_provider::{Continuations, McpSessions};

use crate::process::Env;

#[derive(Clone)]
pub struct Host {
    pub env: talia_kernel::Env,
    pub process_env: Env,
    pub home: PathBuf,
    /// The server's own folder, which the instance's catalog is read for.
    pub cwd: PathBuf,
    /// Where the ledger of started servers is kept.
    pub state_dir: PathBuf,
    pub attachments_dir: PathBuf,
    pub mcp: std::sync::Arc<McpSessions>,
    pub continuations: std::sync::Arc<Continuations>,
    /// Where servers run with a limit on their memory, if that is turned on.
    pub scopes: AgentScopes,
    /// `backgroundCompactionEnabled`, read each time it matters.
    pub background_compaction: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
    /// Told of a list that changed by itself.
    pub snapshots: Want<dyn ProviderSnapshots>,
}
