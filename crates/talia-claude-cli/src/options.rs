//! The session options, named after the SDK's `Options`. Only what upstream sets
//! and what follows directly from it is here; see the as-built note for the
//! SDK options left out.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::handlers::{
    CanUseTool, ElicitationHandler, HookCallback, SdkMcpServer, StderrHandler, UserDialogHandler,
};

/// An environment, replacing the process's own when given.
pub type Env = BTreeMap<OsString, OsString>;

/// The environment of this process.
pub fn process_env() -> Env {
    std::env::vars_os().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    Default,
    AcceptEdits,
    BypassPermissions,
    Plan,
    DontAsk,
    Auto,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::BypassPermissions => "bypassPermissions",
            Self::Plan => "plan",
            Self::DontAsk => "dontAsk",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Thinking {
    Adaptive {
        display: Option<String>,
    },
    Enabled {
        budget_tokens: Option<u64>,
        display: Option<String>,
    },
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tools {
    List(Vec<String>),
    /// `{type: "preset", preset: "claude_code"}`.
    Preset,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Settings {
    /// A settings file.
    Path(String),
    /// Inline settings, written as JSON on the command line.
    Inline(Value),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SystemPrompt {
    /// No option: the SDK sends an empty prompt.
    #[default]
    Unset,
    Text(String),
    /// `{type: "preset", preset: "claude_code"}` with an addition.
    Preset {
        append: Option<String>,
        exclude_dynamic_sections: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    pub path: String,
    pub skip_mcp_discovery: bool,
}

#[derive(Clone)]
pub struct HookMatcher {
    pub matcher: Option<String>,
    pub hooks: Vec<Arc<dyn HookCallback>>,
    /// Seconds.
    pub timeout: Option<u64>,
}

impl HookMatcher {
    pub fn new(hook: Arc<dyn HookCallback>) -> Self {
        Self {
            matcher: None,
            hooks: vec![hook],
            timeout: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct Options {
    /// `pathToClaudeCodeExecutable`: a path or a name looked up on `PATH`.
    pub executable: String,
    /// Arguments before the script path when the executable is a script.
    pub executable_args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// `None` takes this process's environment.
    pub env: Option<Env>,

    pub thinking: Option<Thinking>,
    pub max_thinking_tokens: Option<u64>,
    pub effort: Option<String>,
    pub max_turns: Option<u64>,
    pub max_budget_usd: Option<f64>,
    pub task_budget: Option<u64>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub betas: Vec<String>,
    pub json_schema: Option<Value>,
    pub debug_file: Option<String>,
    pub debug: bool,
    pub permission_prompt_tool_name: Option<String>,
    pub continue_conversation: bool,
    pub resume: Option<String>,
    pub resume_session_at: Option<String>,
    pub session_id: Option<String>,
    pub fork_session: bool,
    pub persist_session: Option<bool>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub tools: Option<Tools>,
    /// Process, http and sse servers, in order. They go on the command line;
    /// upstream registers its own with `set_mcp_servers` instead.
    pub mcp_servers: Vec<(String, Value)>,
    pub setting_sources: Option<Vec<String>>,
    pub strict_mcp_config: bool,
    pub permission_mode: Option<PermissionMode>,
    pub allow_dangerously_skip_permissions: bool,
    pub fallback_model: Option<String>,
    pub include_hook_events: bool,
    pub include_partial_messages: bool,
    pub additional_directories: Vec<String>,
    pub plugins: Vec<Plugin>,
    pub settings: Option<Settings>,
    /// `--key value`, or `--key` for `None`, in order.
    pub extra_args: Vec<(String, Option<String>)>,

    pub system_prompt: SystemPrompt,
    pub title: Option<String>,
    pub agents: Option<Value>,
    pub prompt_suggestions: Option<bool>,
    pub supported_dialog_kinds: Option<Vec<String>>,

    /// Hook events in registration order.
    pub hooks: Vec<(String, Vec<HookMatcher>)>,
    pub can_use_tool: Option<Arc<dyn CanUseTool>>,
    pub on_elicitation: Option<Arc<dyn ElicitationHandler>>,
    pub on_user_dialog: Option<Arc<dyn UserDialogHandler>>,
    /// MCP servers served from this process.
    pub sdk_mcp_servers: Vec<(String, Arc<dyn SdkMcpServer>)>,
    pub on_stderr: Option<Arc<dyn StderrHandler>>,
}

impl Options {
    pub fn new(executable: impl Into<String>) -> Self {
        Self {
            executable: executable.into(),
            ..Self::default()
        }
    }

    /// Whether the CLI may ask this client for anything, which changes how
    /// long stdin stays open.
    pub(crate) fn has_callbacks(&self) -> bool {
        !self.sdk_mcp_servers.is_empty()
            || !self.hooks.is_empty()
            || self.can_use_tool.is_some()
            || self.on_elicitation.is_some()
            || self.on_user_dialog.is_some()
    }
}
