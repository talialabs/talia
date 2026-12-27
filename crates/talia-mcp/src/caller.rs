//! Who calls a tool (`McpInvocationContext.ts`): the agent of a thread here,
//! or a client signed in from outside: another environment through its link,
//! an agent a person approved (`talia-peers` holds that sign-in), or `t3 thread`.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::AuthMcpClientAccess as Access;
use talia_model::{ProviderInteractionMode, RuntimeMode, ThreadId};
use talia_provider::McpCapability;

use crate::catalogue::ListedTo;
use crate::client_input::ClientInput;
use crate::exposure::Exposure;
use crate::registry::Grant;
use crate::tool::ToolError;

/// What a client outside a thread may do on one request (`McpClientCaller`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutsideClient {
    pub session_id: String,
    /// What it, or the linked environment, is called now.
    pub label: String,
    /// The most its sign-in allows.
    pub access: Access,
    /// The modes of the agent it calls for (`T3-Mode-Limit`). They only
    /// narrow what the sign-in allows.
    pub narrowed_to: Option<(RuntimeMode, ProviderInteractionMode)>,
    /// The thread there the call is made for (`T3-Sender-Thread`): an
    /// `OrchestrationV2LinkedSender`.
    pub sender: Option<Value>,
    /// Which open questions a wait there knows already (`T3-Question-Cursor`).
    pub question_cursor: Option<String>,
    /// `client:<session>`: ids made from a key of the caller start with it.
    pub namespace: String,
    /// Another environment, through its link.
    pub linked: bool,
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

impl OutsideClient {
    /// `clientModeCeiling`: what the client was approved with, narrowed by
    /// what the request asked for.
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
    Outside(Arc<OutsideClient>),
}

/// The label `talia feedback` signs in with (`FEEDBACK_CLI_CLIENT_LABEL`).
pub(crate) const FEEDBACK_COMMAND: &str = "t3 feedback cli";

/// The caller of one request (`McpInvocationScope`).
#[derive(Clone, Debug)]
pub struct Caller {
    pub who: Who,
    /// Labs → Thread groups is on.
    pub thread_groups: bool,
    /// Labs → Workflows is on.
    pub workflows: bool,
    /// `t3_feedback` is listed to this caller.
    pub agent_feedback: bool,
    /// Agents are offered feedback at all (`AGENT_FEEDBACK_OFFERED`).
    pub feedback_offered: bool,
    /// The origin the request reached, for links the caller has to fetch.
    pub origin: Option<String>,
    /// Which tools its client wants listed.
    pub(crate) exposure: Exposure,
    /// Where a tool asks the person behind the client. `None` for a client
    /// with a session that declared no way to.
    pub(crate) input: Option<Arc<ClientInput>>,
}

impl Caller {
    /// Whether it reads talia's names: the agent of a thread here. Linked
    /// environments and command lines may be upstream's or older, and know the
    /// tools by upstream's names, as does whoever set up a client outside.
    pub(crate) fn reads_talias_names(&self) -> bool {
        matches!(self.who, Who::Agent(_))
    }

    /// The thread's agent, for a tool that acts as its thread
    /// (`requireThreadScope`).
    pub fn agent(&self) -> Result<&Arc<Grant>, ToolError> {
        self.agent_for("This tool")
    }

    pub(crate) fn agent_for(&self, operation: &str) -> Result<&Arc<Grant>, ToolError> {
        match &self.who {
            Who::Agent(grant) => Ok(grant),
            Who::Outside(_) => Err(ToolError::orchestrator(
                "thread_credential_required",
                format!(
                    "{operation} acts as the calling T3 thread, so it needs an agent running inside T3 Code. This MCP client signed in from outside a thread."
                ),
            )),
        }
    }

    /// The client signed in from outside a thread, a link or not.
    pub fn outside(&self) -> Option<&Arc<OutsideClient>> {
        match &self.who {
            Who::Agent(_) => None,
            Who::Outside(client) => Some(client),
        }
    }

    /// The linked environment that calls. What only holds for a link asks this.
    pub fn link(&self) -> Option<&Arc<OutsideClient>> {
        self.outside().filter(|client| client.linked)
    }

    /// The thread it calls from. A client outside has none here.
    pub fn thread_id(&self) -> Option<&ThreadId> {
        match &self.who {
            Who::Agent(grant) => Some(&grant.thread_id),
            Who::Outside(_) => None,
        }
    }

    /// `requestNamespace`.
    pub fn namespace(&self) -> &str {
        match &self.who {
            Who::Agent(grant) => &grant.credential_id,
            Who::Outside(client) => &client.namespace,
        }
    }

    pub fn may(&self, capability: McpCapability) -> bool {
        match &self.who {
            Who::Agent(grant) => grant.capabilities.contains(&capability),
            Who::Outside(_) => matches!(
                capability,
                McpCapability::Orchestration
                    | McpCapability::Worktree
                    | McpCapability::PullRequests
            ),
        }
    }

    fn writes_a_report(&self) -> bool {
        let thread = self.thread_id();
        thread.is_some_and(|id| id.as_ref().starts_with(talia_reports::REPORT_THREAD))
    }

    /// The `EnabledWhen` predicate of a tool. One the caller does not see
    /// cannot be called either.
    pub(crate) fn sees(&self, listed_to: ListedTo) -> bool {
        let agent = matches!(self.who, Who::Agent(_));
        // It writes the draft of a public issue out of what a person sent, and
        // only a person files that: it is offered nothing that acts.
        if self.writes_a_report() {
            return false;
        }
        match listed_to {
            ListedTo::Everyone
            // Only an organisation's policy turns links off, and no policy is read.
            | ListedTo::HiddenWhileLinksOff
            // Upstream shows these too while it cannot tell what forge a project
            // is on, and nothing here can tell yet.
            | ListedTo::HiddenWithoutForge => true,
            ListedTo::HiddenFromOutsideClients => agent,
            ListedTo::HiddenFromThreads => !agent,
            ListedTo::LinkedCallersOnly => self.link().is_some(),
            ListedTo::HiddenFromSubagents => match &self.who {
                Who::Agent(grant) => !grant.subagent,
                Who::Outside(_) => true,
            },
            ListedTo::HiddenWithoutBackgroundWait => {
                agent && self.may(McpCapability::BackgroundWait)
            }
            ListedTo::HiddenWhileThreadGroupsOff => self.thread_groups,
            ListedTo::HiddenWhileFeedbackOff => self.agent_feedback,
        }
    }
}
