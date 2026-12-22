//! The machine as the providers see it, handed in so that tests never touch the
//! real home.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use talia_claude::ClaudeModels;
use talia_claude_cli::options::Env;

#[derive(Clone, Debug)]
pub struct Host {
    /// The server's own environment. `HOME` in it is the user's home.
    pub env: Env,
    /// Where probes run: `claude` wrappers that scope themselves to their
    /// directory refuse to run in some others.
    pub state_dir: PathBuf,
    /// Where an administrator's Claude Code settings live.
    pub managed_dir: PathBuf,
    pub timeouts: Timeouts,
    /// The models on offer, shared with the sessions that send turns.
    pub models: Arc<ClaudeModels>,
}

#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// For `claude --version`.
    pub version: Duration,
    /// For the answer to `initialize`.
    pub initialize: Duration,
    /// For the answer to `get_settings`, after that.
    pub settings: Duration,
    /// For the answer to `get_usage`, after that.
    pub usage: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            version: talia_claude_cli::executable::VERSION_TIMEOUT,
            initialize: Duration::from_secs(25),
            settings: Duration::from_secs(4),
            usage: Duration::from_secs(4),
        }
    }
}

impl Host {
    /// This process's machine.
    pub fn current(state_dir: PathBuf) -> Self {
        Self {
            env: talia_claude_cli::options::process_env(),
            state_dir,
            managed_dir: PathBuf::from("/etc/claude-code"),
            timeouts: Timeouts::default(),
            models: Arc::new(ClaudeModels::bundled()),
        }
    }

    pub fn home(&self) -> PathBuf {
        self.env
            .get(std::ffi::OsStr::new("HOME"))
            .map_or_else(|| PathBuf::from("/"), PathBuf::from)
    }
}
