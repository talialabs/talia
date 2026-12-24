//! What the server gives this driver.

use std::path::PathBuf;
use std::sync::Arc;

use talia_agent_scope::AgentScopes;
use talia_claude_cli::{Env, Ids, ProcessSpawner, RandomIds, Spawner};
use talia_kernel::{
    ImportedWork, ProviderSnapshots, RateLimitReports, Reads, Sessions, SettingsReader,
};
use talia_model::ThreadId;
use talia_prims::Random;
use talia_provider::{Continuations, McpSessions};

use crate::models::ClaudeModels;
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
    /// Threads and sessions that another server goes on with.
    pub imported: Option<Arc<dyn ImportedWork>>,
    /// Who is told what a turn says the account has left.
    pub rate_limits: Option<Arc<dyn RateLimitReports>>,
    /// The provider list, told of a folder a session has started in.
    pub snapshots: Option<Arc<dyn ProviderSnapshots>>,
    /// The server's settings, read when they matter. Without them what they
    /// can switch on stays off.
    pub settings: Option<Arc<dyn SettingsReader>>,
    /// Where the CLIs run with a limit on their memory, if that is turned on.
    pub scopes: AgentScopes,
    /// What the server stores, to see whether work of its own will wake a
    /// thread.
    pub reads: Option<Arc<dyn Reads>>,
    /// Who says when a CLI may start: not while an update replaces it.
    pub sessions: Option<Arc<dyn Sessions>>,
    /// The models on offer, shared with whoever checks the CLIs.
    pub models: Arc<ClaudeModels>,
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
            imported: None,
            rate_limits: None,
            snapshots: None,
            settings: None,
            scopes: AgentScopes::default(),
            reads: None,
            sessions: None,
            models: Arc::new(ClaudeModels::bundled()),
            spawners: Arc::new(|marker| {
                Arc::new(ProcessSpawner {
                    marker: Some(marker),
                    ..ProcessSpawner::default()
                })
            }),
        }
    }

    /// Whether another server resumes this session of Claude Code, so that only
    /// a copy of it may go on here.
    pub(crate) fn is_shared(&self, native: &str) -> bool {
        let imported = self.imported.as_ref();
        imported.is_some_and(|imported| imported.has_native_session(native))
    }

    /// Whether another server has the thread too.
    pub(crate) fn is_imported(&self, thread: &ThreadId) -> bool {
        let imported = self.imported.as_ref();
        imported.is_some_and(|imported| imported.has_thread(thread))
    }

    /// Whether Claude is asked to predict the next message, as the setting
    /// says now (`promptSuggestionsEnabled`).
    pub(crate) fn suggests_prompts(&self) -> bool {
        let settings = self.settings.as_ref();
        settings.is_some_and(|settings| settings.current().prompt_suggestions_enabled)
    }

    /// The name of the thread's task list. Another server that has the thread
    /// too keeps its list under the thread's id.
    pub(crate) fn task_list(&self, thread: &ThreadId) -> String {
        if self.is_imported(thread) {
            format!("talia-{thread}")
        } else {
            thread.to_string()
        }
    }
}
