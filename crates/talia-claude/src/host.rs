//! What the server gives this driver.

use std::path::PathBuf;
use std::sync::Arc;

use talia_claude_cli::{Env, Ids, ProcessSpawner, RandomIds, Spawner};
use talia_prims::Random;
use talia_provider::{Continuations, McpSessions};

use crate::settings::Places;

/// Makes the spawner of one process. It gets a fresh uuid, which marks the
/// process and all it starts.
pub type Spawners = Arc<dyn Fn(String) -> Arc<dyn Spawner> + Send + Sync>;

#[derive(Clone)]
pub struct Host {
    pub env: talia_kernel::Env,
    pub random: Arc<dyn Random>,
    /// Ids on the wire to the CLI.
    pub ids: Arc<dyn Ids>,
    /// The environment of this server.
    pub process_env: Env,
    pub places: Places,
    pub attachments_dir: PathBuf,
    pub spawners: Spawners,
    /// How each thread's CLI reaches this server's MCP endpoint. A thread that
    /// is not in it gets no tools of the server.
    pub mcp: Arc<McpSessions>,
    /// Where a CLI that goes on by itself asks for a turn.
    pub continuations: Arc<Continuations>,
}

impl Host {
    /// Runs real CLIs with this process's environment.
    pub fn new(
        env: talia_kernel::Env,
        random: Arc<dyn Random>,
        places: Places,
        attachments_dir: PathBuf,
        mcp: Arc<McpSessions>,
        continuations: Arc<Continuations>,
    ) -> Self {
        Self {
            env,
            random,
            ids: Arc::new(RandomIds::default()),
            process_env: talia_claude_cli::process_env(),
            places,
            attachments_dir,
            mcp,
            continuations,
            spawners: Arc::new(|marker| {
                Arc::new(ProcessSpawner {
                    marker: Some(marker),
                    ..ProcessSpawner::default()
                })
            }),
        }
    }
}
