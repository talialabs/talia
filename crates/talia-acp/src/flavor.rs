//! What makes one agent different from the next: `AcpAdapterFlavor`.
//!
//! Every method has the answer of an agent without peculiarities.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::Command;
use talia_contracts::ChatAttachment;
use talia_model::*;
use talia_provider::{OpenSession, RuntimePolicy};

use crate::error::AcpError;
use crate::js::Object;
use crate::model::ToolCall;
use crate::policy::{Disposition, Policy};
use crate::runtime::{Runtime, model_option, offers};

/// How the agent is started.
#[derive(Debug, Clone)]
pub struct Start {
    pub command: Command,
    pub auth_method: Option<String>,
    pub authenticate_eagerly: bool,
    pub client_info: Value,
    pub client_capabilities: Value,
}

/// What a permission card says beside the tool call.
#[derive(Debug, Clone, Default)]
pub struct Card {
    /// `command`, `file-read` or `file-change`.
    pub kind: Option<&'static str>,
    pub prompt: Option<String>,
}

/// When messages sent into a running turn count as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Ignore,
    /// The step before the steer is over; what follows may be the answer to it.
    ReplyComplete,
    /// The agent has read what was sent.
    Release,
    /// The reply so far is an answer of its own.
    FinishReply,
}

/// What is known when an update may be such a boundary.
#[derive(Debug, Clone, Copy)]
pub struct BoundaryState {
    pub is_output: bool,
    pub pending_steers: bool,
    pub reply_complete: bool,
    pub known_call: bool,
}

pub trait SteerBoundary: Send {
    fn update(&mut self, params: &Object, state: BoundaryState) -> Boundary;
    fn permission(&mut self, _state: BoundaryState) -> Boundary {
        Boundary::Ignore
    }
}

#[async_trait]
pub trait Flavor: Send + Sync {
    fn driver(&self) -> &'static str;
    /// The name the agent is told it runs under.
    fn harness(&self) -> &'static str;
    fn capabilities(&self) -> &ProviderCapabilities;
    fn continuation_key(&self, instance: &ProviderInstanceId) -> String {
        format!("{}:instance:{instance}", self.driver())
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        None
    }

    /// Finds the agent and says how to start it.
    async fn start(&self, session: &OpenSession, cwd: &str) -> Result<Start, AcpError>;
    fn prefer_resume(&self) -> bool {
        false
    }
    /// Whether the agent takes MCP servers over HTTP without saying so.
    fn accepts_http_mcp(&self) -> bool {
        false
    }
    /// The `_meta` of a request that opens a session.
    fn session_meta(&self, _initialized: &Value) -> Option<Value> {
        None
    }

    /// Whether another message can be sent while a prompt runs.
    fn steers_with_prompt(&self, _initialized: &Value) -> bool {
        false
    }
    fn steer_boundary(&self) -> Option<Box<dyn SteerBoundary>> {
        None
    }
    /// Whether Stop starts the agent anew before the next turn.
    fn restarts_after_interrupt(&self) -> bool {
        false
    }

    async fn select_model(
        &self,
        runtime: &Runtime,
        selection: &ModelSelection,
    ) -> Result<(), AcpError> {
        let model = selection.model.as_str();
        let options = runtime.config_options();
        let Some(option) = model_option(&options).filter(|option| offers(option, model)) else {
            return Ok(());
        };
        let id = option["id"].as_str().unwrap_or("model").to_owned();
        runtime.set_config_option(&id, &json!(model)).await
    }
    /// The agent's mode for the thread's permission level.
    fn mode_for_policy(&self, _policy: &RuntimePolicy) -> Option<&'static str> {
        None
    }
    fn permission(&self, policy: &Policy, request: &Object) -> Disposition {
        policy.permission(request)
    }
    fn card(&self, _request: &Object) -> Card {
        Card::default()
    }

    /// Rewrites a `session/update` into what other agents send. `false` drops it.
    fn normalize_update(&self, _params: &mut Object) -> bool {
        true
    }
    fn normalize_call(&self, call: ToolCall) -> ToolCall {
        call
    }

    /// The prompt for a message with files, or `None` for the general one.
    fn prompt_with_files(
        &self,
        _text: &str,
        _files: &[(ChatAttachment, PathBuf)],
        _initialized: &Value,
    ) -> Option<Result<Vec<Value>, AcpError>> {
        None
    }

    /// A failure in words for the user.
    fn failure(&self, _error: &AcpError) -> Option<String> {
        None
    }
    fn requires_sign_in(&self, error: &AcpError) -> bool {
        error.code() == Some(crate::error::AUTH_REQUIRED)
    }
    /// Whether `inputTokens` leaves out what was read from the cache.
    fn gemini_usage(&self) -> bool {
        false
    }
}

pub type SharedFlavor = Arc<dyn Flavor>;
