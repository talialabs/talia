//! Who calls a tool (`McpInvocationContext.ts`): the agent of a thread here,
//! or another environment through its link. Clients that sign in from outside
//! by themselves are not built.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::AuthMcpClientAccess as Access;
use talia_model::{ProviderInteractionMode, RuntimeMode, ThreadId};
use talia_provider::McpCapability;

use crate::catalogue::ListedTo;
use crate::exposure::Exposure;
use crate::registry::Grant;
use crate::tool::ToolError;

/// What another environment may do on one request (`McpClientCaller` with
/// `linked`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkClient {
    pub session_id: String,
    /// What the environment is called now.
    pub label: String,
    /// The most its link allows.
    pub access: Access,
    /// The modes of the agent it calls for (`T3-Mode-Limit`). They only
    /// narrow what the link allows.
    pub narrowed_to: Option<(RuntimeMode, ProviderInteractionMode)>,
    /// The thread there the call is made for (`T3-Sender-Thread`): an
    /// `OrchestrationV2LinkedSender`.
    pub sender: Option<Value>,
    /// Which open questions a wait there knows already (`T3-Question-Cursor`).
    pub question_cursor: Option<String>,
    /// `client:<session>`: ids made from a key of the caller start with it.
    pub namespace: String,
}

fn runtime_rank(mode: RuntimeMode) -> u8 {
    match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

/// The runtime mode an access level stands for. Read-only never reaches a
/// write, so it is the lowest one.
fn approved(access: Access) -> RuntimeMode {
    match access {
        Access::ReadOnly | Access::ApprovalRequired => RuntimeMode::ApprovalRequired,
        Access::AutoAcceptEdits => RuntimeMode::AutoAcceptEdits,
        Access::Auto => RuntimeMode::Auto,
        Access::FullAccess => RuntimeMode::FullAccess,
    }
}

impl LinkClient {
    /// `clientModeCeiling`: what the link was approved with, narrowed by what
    /// the request asked for.
    pub fn modes(&self) -> (RuntimeMode, ProviderInteractionMode) {
        let approved = approved(self.access);
        match self.narrowed_to {
            None => (approved, ProviderInteractionMode::Default),
            Some((runtime, interaction)) if runtime_rank(runtime) < runtime_rank(approved) => {
                (runtime, interaction)
            }
            Some((_, interaction)) => (approved, interaction),
        }
    }

    /// What the work it starts here carries (`callerLinkOrigin`).
    pub fn origin(&self) -> Value {
        json!({
            "sessionId": self.session_id,
            "label": self.label,
            "access": self.access,
        })
    }

    /// Whether it is the link's access that refuses a target in `mode`, and
    /// not the modes of the agent there (`refusedByLinkAccess`).
    pub(crate) fn refuses(&self, mode: &str) -> bool {
        let above = |mode: RuntimeMode| runtime_rank(mode) > runtime_rank(approved(self.access));
        let target = serde_json::from_value(Value::from(mode));
        self.access != Access::ReadOnly
            && target.is_ok_and(above)
            && self.narrowed_to.is_none_or(|(runtime, _)| above(runtime))
    }
}

#[derive(Clone, Debug)]
pub enum Who {
    /// The agent of a thread, and what it may do.
    Agent(Arc<Grant>),
    Link(Arc<LinkClient>),
}

/// The caller of one request (`McpInvocationScope`).
#[derive(Clone, Debug)]
pub struct Caller {
    pub who: Who,
    /// Labs → Thread groups is on.
    pub thread_groups: bool,
    /// Agents may report feedback.
    pub agent_feedback: bool,
    /// The origin the request reached, for links the caller has to fetch.
    pub origin: Option<String>,
    /// Which tools its client wants listed.
    pub(crate) exposure: Exposure,
}

impl Caller {
    /// The thread's agent, for a tool that acts as its thread
    /// (`requireThreadScope`).
    pub fn agent(&self) -> Result<&Arc<Grant>, ToolError> {
        self.agent_for("This tool")
    }

    pub(crate) fn agent_for(&self, operation: &str) -> Result<&Arc<Grant>, ToolError> {
        match &self.who {
            Who::Agent(grant) => Ok(grant),
            Who::Link(_) => Err(ToolError::orchestrator(
                "thread_credential_required",
                format!(
                    "{operation} acts as the calling T3 thread, so it needs an agent running inside T3 Code. This MCP client signed in from outside a thread."
                ),
            )),
        }
    }

    pub fn link(&self) -> Option<&Arc<LinkClient>> {
        match &self.who {
            Who::Agent(_) => None,
            Who::Link(link) => Some(link),
        }
    }

    /// The thread it calls from. A linked environment has none here.
    pub fn thread_id(&self) -> Option<&ThreadId> {
        match &self.who {
            Who::Agent(grant) => Some(&grant.thread_id),
            Who::Link(_) => None,
        }
    }

    /// `requestNamespace`.
    pub fn namespace(&self) -> &str {
        match &self.who {
            Who::Agent(grant) => &grant.credential_id,
            Who::Link(link) => &link.namespace,
        }
    }

    pub fn may(&self, capability: McpCapability) -> bool {
        match &self.who {
            Who::Agent(grant) => grant.capabilities.contains(&capability),
            Who::Link(_) => matches!(
                capability,
                McpCapability::Orchestration
                    | McpCapability::Worktree
                    | McpCapability::PullRequests
            ),
        }
    }

    /// The `EnabledWhen` predicate of a tool. One the caller does not see
    /// cannot be called either.
    pub(crate) fn sees(&self, listed_to: ListedTo) -> bool {
        let agent = matches!(self.who, Who::Agent(_));
        match listed_to {
            ListedTo::Everyone
            // Only an organisation's policy turns links off, and no policy is read.
            | ListedTo::HiddenWhileLinksOff
            // Upstream shows these too while it cannot tell what forge a project
            // is on, and nothing here can tell yet.
            | ListedTo::HiddenWithoutForge => true,
            ListedTo::HiddenFromOutsideClients => agent,
            ListedTo::HiddenFromThreads | ListedTo::LinkedCallersOnly => !agent,
            ListedTo::HiddenFromSubagents => match &self.who {
                Who::Agent(grant) => !grant.subagent,
                Who::Link(_) => true,
            },
            ListedTo::HiddenWithoutBackgroundWait => {
                agent && self.may(McpCapability::BackgroundWait)
            }
            ListedTo::HiddenWhileThreadGroupsOff => self.thread_groups,
            ListedTo::HiddenWhileFeedbackOff => self.agent_feedback,
        }
    }
}
