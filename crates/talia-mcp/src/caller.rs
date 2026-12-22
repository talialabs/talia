//! Who calls a tool (`McpInvocationContext.ts`). Only agents of threads can so
//! far; clients that sign in from outside a thread are not built.

use std::sync::Arc;

use talia_provider::McpCapability;

use crate::catalogue::ListedTo;
use crate::exposure::Exposure;
use crate::registry::Grant;

/// The caller of one request (`McpInvocationScope`).
#[derive(Clone, Debug)]
pub struct Caller {
    /// The thread and what its agent may do.
    pub grant: Arc<Grant>,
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
    pub fn may(&self, capability: McpCapability) -> bool {
        self.grant.capabilities.contains(&capability)
    }

    /// The `EnabledWhen` predicate of a tool. One the caller does not see
    /// cannot be called either.
    pub(crate) fn sees(&self, listed_to: ListedTo) -> bool {
        match listed_to {
            ListedTo::Everyone
            | ListedTo::HiddenFromOutsideClients
            // Only an organisation's policy turns links off, and no policy is read.
            | ListedTo::HiddenWhileLinksOff
            // Upstream shows these too while it cannot tell what forge a project
            // is on, and nothing here can tell yet.
            | ListedTo::HiddenWithoutForge => true,
            ListedTo::HiddenFromThreads | ListedTo::LinkedCallersOnly => false,
            ListedTo::HiddenFromSubagents => !self.grant.subagent,
            ListedTo::HiddenWithoutBackgroundWait => self.may(McpCapability::BackgroundWait),
            ListedTo::HiddenWhileThreadGroupsOff => self.thread_groups,
            ListedTo::HiddenWhileFeedbackOff => self.agent_feedback,
        }
    }
}
