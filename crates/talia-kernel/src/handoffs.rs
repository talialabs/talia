//! Handing a conversation from one agent to the next: whether the next one can
//! go on with the native conversation, and what it is told when it cannot
//! (`ProviderSwitchService.ts`, `ContextHandoffService.ts`). `talia-cmd-fork`
//! implements it; every decision that starts a turn asks.

use std::sync::Arc;

use async_trait::async_trait;
use talia_contracts::OrchestrationV2Actor as Actor;
use talia_model::*;

use crate::env::Env;
use crate::error::Cause;
use crate::reads::{ReadError, Reads};

/// Always `wants`: without it a thread stays on the agent it started with.
#[async_trait]
pub trait ContextHandoffs: Send + Sync {
    /// What becomes of the agent's session when the conversation that runs on
    /// `current` goes on with `target` (`ProviderSwitchService.plan`).
    async fn plan_switch(
        &self,
        records: &ThreadRecords,
        current: &ModelSelection,
        target: &ModelSelection,
    ) -> Result<SwitchPlan, Cause>;

    /// What a run on another provider thread must be told of the conversation.
    async fn switch_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: SwitchHistory<'_>,
    ) -> Result<SwitchHandoffs, HandoffError>;

    /// The same for a turn that is stopped and restarted on another provider
    /// (`dispatchSteerIntoRun`): always the whole conversation, the stopped
    /// turn included.
    async fn restart_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: RestartHistory<'_>,
    ) -> Result<SwitchHandoff, HandoffError>;

    /// The history of an imported thread, for the first run that has no native
    /// conversation to go on with (`prepareLegacyImport`). `None` when the
    /// thread was not imported or cleared its history.
    async fn imported_history(
        &self,
        reads: &Arc<dyn Reads>,
        env: &Env,
        input: ImportedHistory<'_>,
    ) -> Result<Option<ContextHandoff>, HandoffError>;

    /// The history a thread inherited from the threads it was forked from,
    /// oldest first (`readInheritedHandoffItems`).
    async fn inherited_items(
        &self,
        reads: &Arc<dyn Reads>,
        thread: &Thread,
    ) -> Result<Vec<TurnItem>, ReadError>;
}

/// `ProviderSessionTransition` without `reject`, which is an error here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchTransition {
    /// Nothing about the session changes.
    Reuse,
    /// The session takes the new selection with its next turn.
    SwitchModelInSession,
    /// A new process resumes the same native conversation.
    RestartAndResume,
    /// The next agent is told the conversation.
    CreateWithHandoff,
}

/// `ProviderSwitchPlanV2`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchPlan {
    pub instance_changed: bool,
    pub transition: SwitchTransition,
    /// Live sessions that the switch ends.
    pub releases: Vec<ProviderSessionId>,
}

/// The run that is told, as the decision about it knows it.
#[derive(Clone, Copy, Debug)]
pub struct HandoffRun<'a> {
    pub command_id: &'a CommandId,
    pub run_id: &'a RunId,
    pub node_id: &'a NodeId,
    pub selection: &'a ModelSelection,
    /// Of the instance the run starts on.
    pub capabilities: &'a ProviderCapabilities,
    pub provider_thread_id: &'a ProviderThreadId,
    /// Who sent the message.
    pub created_by: Actor,
    pub now: Timestamp,
}

/// See [`ContextHandoffs::switch_history`].
#[derive(Clone, Copy, Debug)]
pub struct SwitchHistory<'a> {
    pub run: HandoffRun<'a>,
    /// Runs, attempts, provider threads and turns of the whole thread.
    pub records: &'a ThreadRecords,
    /// Where the handoff goes in the timeline.
    pub ordinal: u64,
    /// The provider thread the conversation is on.
    pub active: Option<&'a ProviderThread>,
    /// Runs before this ordinal were cleared.
    pub boundary: u64,
    /// The target has no native conversation, so it is told everything it has
    /// not seen, including what was imported or inherited.
    pub needs_full: bool,
    pub start: SwitchStart,
}

/// The two places a run starts from differ in details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchStart {
    /// A message that starts at once. A merge that is still pending has the
    /// target told everything again.
    Message { merging: bool },
    /// The queue.
    Queue,
}

/// See [`ContextHandoffs::restart_history`].
#[derive(Clone, Copy, Debug)]
pub struct RestartHistory<'a> {
    /// `run_id` is the stopped run, which goes on.
    pub run: HandoffRun<'a>,
    pub records: &'a ThreadRecords,
    /// The provider thread of the stopped turn.
    pub from: &'a ProviderThread,
    pub ordinal: u64,
}

/// See [`ContextHandoffs::imported_history`].
#[derive(Clone, Copy, Debug)]
pub struct ImportedHistory<'a> {
    pub run: HandoffRun<'a>,
    pub thread: &'a Thread,
    pub boundary: u64,
}

/// The records of a switch. Store them all with the run.
#[derive(Clone, Debug)]
pub struct SwitchHandoff {
    pub transfer: ContextTransfer,
    pub handoff: ContextHandoff,
    /// What the timeline shows.
    pub item: TurnItem,
}

#[derive(Clone, Debug, Default)]
pub struct SwitchHandoffs {
    pub switch: Option<SwitchHandoff>,
    /// Imported history that no run has taken up yet, with its item.
    pub imported: Option<(ContextHandoff, TurnItem)>,
}

impl SwitchHandoffs {
    /// The one handoff the run names and the timeline shows.
    #[must_use]
    pub fn active(&self) -> Option<(&ContextHandoff, &TurnItem)> {
        let switch = self.switch.as_ref();
        let switch = switch.map(|switch| (&switch.handoff, &switch.item));
        switch.or_else(|| {
            self.imported
                .as_ref()
                .map(|(handoff, item)| (handoff, item))
        })
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum HandoffError {
    /// Of the thread named, which may be one it was forked from.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The provider cannot be handed a conversation.
    #[error("{0}")]
    Refused(Cause),
}
