//! How freely Claude runs: `ClaudeAdapter.ts:3994-4260`.

use std::collections::BTreeMap;

use serde_json::Value;
use talia_claude_cli::PermissionMode;
use talia_model::{ProviderInteractionMode, RuntimeMode};
use talia_provider::{RuntimePolicy, Secret, Workspace};

use crate::mcp::Mcp;
use crate::settings::Availability;

const READ_ONLY_TOOLS: [&str; 3] = ["Read", "Glob", "Grep"];

/// `ClaudeRuntimeQueryPolicy`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryPolicy {
    pub permission_mode: PermissionMode,
    /// `None` is Claude Code's whole set.
    pub tools: Option<Vec<String>>,
    pub allowed_tools: Option<Vec<String>>,
    pub allow_dangerously_skip_permissions: bool,
    /// Whether tools need a person's answer when Claude asks about them.
    pub asks: bool,
}

/// What a running process was started with and cannot change
/// (`claudeEffectiveQueryPolicyKey`).
#[derive(Clone, PartialEq)]
pub struct PolicyKey {
    policy: QueryPolicy,
    environment: BTreeMap<String, Secret>,
    workspace: Option<Workspace>,
    mcp: Option<Mcp>,
}

impl PolicyKey {
    /// Whether the two would be equal but for the thread's folders.
    pub fn differs_only_in_workspace(&self, other: &Self) -> bool {
        self.policy == other.policy
            && self.environment == other.environment
            && self.mcp == other.mcp
    }

    pub fn new(policy: &QueryPolicy, runtime: &RuntimePolicy, mcp: Option<&Mcp>) -> Self {
        Self {
            policy: policy.clone(),
            environment: runtime.environment.clone(),
            workspace: runtime.workspace.clone(),
            mcp: mcp.cloned(),
        }
    }
}

fn sandbox(policy: &RuntimePolicy) -> Option<&str> {
    policy
        .sandbox_policy
        .as_ref()
        .and_then(|sandbox| sandbox.get("type"))
        .and_then(Value::as_str)
        .filter(|kind| {
            matches!(
                *kind,
                "dangerFullAccess" | "externalSandbox" | "readOnly" | "workspaceWrite"
            )
        })
}

pub fn is_read_only(policy: &RuntimePolicy) -> bool {
    sandbox(policy) == Some("readOnly")
}

pub fn never_asks(policy: &RuntimePolicy) -> bool {
    policy.approval_policy.as_ref().and_then(Value::as_str) == Some("never")
}

/// `permissionModeForClaudeRuntimePolicy`.
pub fn permission_mode(policy: &RuntimePolicy) -> PermissionMode {
    use PermissionMode as Mode;
    let supervised = policy.runtime_mode == RuntimeMode::ApprovalRequired;
    if policy.interaction_mode == ProviderInteractionMode::Plan {
        return Mode::Plan;
    }
    if never_asks(policy) {
        return match sandbox(policy) {
            Some("readOnly") => Mode::DontAsk,
            Some("dangerFullAccess" | "externalSandbox") => Mode::BypassPermissions,
            _ if supervised => Mode::DontAsk,
            _ if policy.runtime_mode == RuntimeMode::AutoAcceptEdits => Mode::AcceptEdits,
            _ => Mode::BypassPermissions,
        };
    }
    if policy.approval_policy.is_some() {
        return Mode::Default;
    }
    match sandbox(policy) {
        Some("readOnly") => return Mode::DontAsk,
        Some("dangerFullAccess") if supervised => return Mode::Default,
        Some("dangerFullAccess") => return Mode::BypassPermissions,
        _ => {}
    }
    match policy.runtime_mode {
        RuntimeMode::ApprovalRequired => Mode::Default,
        RuntimeMode::AutoAcceptEdits => Mode::AcceptEdits,
        RuntimeMode::Auto => Mode::Auto,
        RuntimeMode::FullAccess => Mode::BypassPermissions,
    }
}

/// `claudeRuntimeQueryPolicyForRuntimePolicy`.
pub fn query_policy(policy: &RuntimePolicy, availability: &Availability) -> QueryPolicy {
    let requested = permission_mode(policy);
    let downgraded = requested == PermissionMode::BypassPermissions && availability.bypass_disabled;
    let permission_mode = match (downgraded, availability.auto_disabled) {
        (false, _) => requested,
        (true, true) => PermissionMode::Default,
        (true, false) => PermissionMode::Auto,
    };
    let read_only = || READ_ONLY_TOOLS.map(str::to_owned).to_vec();
    let is_read_only = is_read_only(policy);
    let reads_everywhere = policy
        .sandbox_policy
        .as_ref()
        .and_then(|sandbox| sandbox.get("access"))
        .and_then(|access| access.get("type"))
        .and_then(Value::as_str)
        == Some("fullAccess");
    let asks = downgraded
        || permission_mode == PermissionMode::Auto
        || match &policy.approval_policy {
            None => matches!(
                policy.runtime_mode,
                RuntimeMode::ApprovalRequired | RuntimeMode::AutoAcceptEdits
            ),
            Some(_) => !never_asks(policy),
        };
    let plan = permission_mode == PermissionMode::Plan;
    QueryPolicy {
        permission_mode,
        tools: is_read_only.then(read_only),
        allowed_tools: (is_read_only && reads_everywhere).then(read_only),
        allow_dangerously_skip_permissions: permission_mode == PermissionMode::BypassPermissions,
        asks: plan || asks,
    }
}

impl QueryPolicy {
    /// `requiresClaudeApproval`.
    pub fn requires_approval(&self) -> bool {
        self.asks || self.permission_mode == PermissionMode::BypassPermissions
    }
}
