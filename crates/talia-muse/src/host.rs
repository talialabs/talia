//! What the driver takes from the server it runs in.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use talia_provider::{Continuations, McpSessions};

/// The whole environment of a process.
pub type Env = BTreeMap<OsString, OsString>;

#[derive(Clone)]
pub struct Host {
    pub env: talia_kernel::Env,
    pub process_env: Env,
    pub home: PathBuf,
    /// The server's own folder, where a session without one runs.
    pub cwd: PathBuf,
    pub attachments_dir: PathBuf,
    pub mcp: Arc<McpSessions>,
    pub continuations: Arc<Continuations>,
}
