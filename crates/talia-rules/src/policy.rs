//! `CommandPolicy.ts`: what a provider can do with a command, and how a message
//! joins active work.

use talia_contracts::{
    OrchestrationV2CommandMessageDispatchDeliveryIntent as DeliveryIntent,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeQueueAfterActive as QueueAfterActive,
    OrchestrationV2CommandMessageDispatchDispatchModeRestartActive as RestartActive,
    OrchestrationV2CommandMessageDispatchDispatchModeStartImmediately as StartImmediately,
    OrchestrationV2CommandMessageDispatchDispatchModeSteerActive as SteerActive,
    OrchestrationV2NativeRefStrength as RefStrength,
    OrchestrationV2ProviderGoalStatus as GoalStatus,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2TurnCapabilities as TurnCapabilities,
};
use talia_model::{
    ChatAttachment, CommandId, ModelSelection, ProviderCapabilities, ProviderInstanceId,
    ProviderInteractionMode, RunId, RunStatus, RuntimeMode, ThreadId, ThreadRecords,
};

use crate::messages::{GoalCommand, is_native_maintenance_command, is_slash_command};
use crate::model_selection::model_selections_equal;
use crate::runs::is_active_run;
use crate::sessions::provider_turn_capabilities;

fn queue_after_active() -> DispatchMode {
    DispatchMode::QueueAfterActive(QueueAfterActive {
        r#type: Default::default(),
    })
}

/// A goal command sent into active work stops that work when it starts or
/// replaces goal work, or ends a goal that is driving the run.
#[must_use]
pub fn goal_command_stops_active_run(
    command: &GoalCommand,
    goal_status: Option<GoalStatus>,
) -> bool {
    match command {
        GoalCommand::Set { .. } | GoalCommand::Resume => true,
        GoalCommand::Clear | GoalCommand::Pause => goal_status == Some(GoalStatus::Active),
        GoalCommand::Show => false,
    }
}

/// The mode a `message.dispatch` takes (`resolveMessageDispatch`). Needs `runs`,
/// `messages`, `provider_turns`, `provider_threads` and `provider_sessions`.
#[must_use]
pub fn resolve_message_dispatch(
    records: &ThreadRecords,
    requested: &DispatchMode,
    intent: Option<DeliveryIntent>,
    text: &str,
    attachments: &[ChatAttachment],
) -> DispatchMode {
    let mode = resolve_message_dispatch_intent(records, requested, intent);
    // A provider runs a steered command in place of the turn's task, so commands wait.
    if matches!(mode, DispatchMode::SteerActive(_)) && is_slash_command(text, attachments) {
        queue_after_active()
    } else {
        mode
    }
}

/// How a message joins active work when it is free to steer
/// (`resolveMessageDispatchIntent`).
#[must_use]
pub fn resolve_message_dispatch_intent(
    records: &ThreadRecords,
    requested: &DispatchMode,
    intent: Option<DeliveryIntent>,
) -> DispatchMode {
    let mode = resolve_delivery_intent(records, requested, intent);
    let DispatchMode::SteerActive(steer) = &mode else {
        return mode;
    };
    // Compaction and sign-out cannot accept steers; queue follow-ups.
    let target = records
        .runs
        .iter()
        .find(|run| run.id == steer.target_run_id);
    let target_message = target.and_then(|run| {
        records
            .messages
            .iter()
            .find(|message| message.id == run.user_message_id)
    });
    if target_message
        .is_some_and(|message| is_native_maintenance_command(&message.text, &message.attachments))
    {
        return queue_after_active();
    }
    // A provider that can neither steer nor restart its turn takes the message
    // after the turn.
    let turns = target.filter(|run| is_active_run(run)).and_then(|run| {
        provider_turn_capabilities(&records.provider_threads, &records.provider_sessions, run)
    });
    if turns.is_some_and(|turns| {
        !turns.supports_active_steering && provider_switch_waits_for_turn(turns)
    }) {
        queue_after_active()
    } else {
        mode
    }
}

fn resolve_delivery_intent(
    records: &ThreadRecords,
    requested: &DispatchMode,
    intent: Option<DeliveryIntent>,
) -> DispatchMode {
    let Some(intent) = intent else {
        return requested.clone();
    };
    let Some(active) = records.runs.iter().rfind(|run| is_active_run(run)) else {
        return DispatchMode::StartImmediately(StartImmediately {
            r#type: Default::default(),
        });
    };
    let steer = || {
        DispatchMode::SteerActive(SteerActive {
            r#type: Default::default(),
            target_run_id: active.id.clone(),
        })
    };
    let restart = || {
        DispatchMode::RestartActive(RestartActive {
            r#type: Default::default(),
            target_run_id: active.id.clone(),
        })
    };
    match intent {
        DeliveryIntent::Steer => return steer(),
        DeliveryIntent::Restart => return restart(),
        DeliveryIntent::Auto => {}
    }
    // A run can be active before its provider turn starts or after it finishes.
    // Queue automatic input in those gaps so steering cannot reject the message.
    if matches!(active.status, RunStatus::Preparing | RunStatus::Starting)
        || !has_running_turn(records, active.active_attempt_id.as_ref())
    {
        return queue_after_active();
    }
    let turns = provider_turn_capabilities(
        &records.provider_threads,
        &records.provider_sessions,
        active,
    );
    match turns {
        Some(turns) if turns.supports_active_steering => steer(),
        Some(turns) if turns.supports_queued_messages => queue_after_active(),
        Some(turns) if turns.supports_steering_by_interrupt_restart => restart(),
        _ => queue_after_active(),
    }
}

fn has_running_turn(
    records: &ThreadRecords,
    attempt_id: Option<&talia_model::RunAttemptId>,
) -> bool {
    records.provider_turns.iter().any(|turn| {
        turn.run_attempt_id.as_ref() == attempt_id && turn.status == TurnStatus::Running
    })
}

/// Providers that key forks on native turn ids can only fork a busy source from
/// a turn with one; a synthetic or missing boundary would fork the live
/// conversation, including the running turn (`canForkBusySourceNatively`).
#[must_use]
pub fn can_fork_busy_source_natively(
    capabilities: &ProviderCapabilities,
    has_native_turn_boundary: bool,
) -> bool {
    capabilities.threads.can_fork_while_source_running == Some(Some(true))
        && (has_native_turn_boundary || !capabilities.turns.exposes_native_turn_id)
}

/// A provider that cannot restart its turn for new input runs a provider switch
/// after the turn (`providerSwitchWaitsForTurn`).
#[must_use]
pub fn provider_switch_waits_for_turn(turns: &TurnCapabilities) -> bool {
    turns.supports_queued_messages
        && !(turns.supports_interrupt && turns.supports_steering_by_interrupt_restart)
}

/// Whether a scheduled task's automatic send may join the target turn right now
/// (`unattendedSteerAllowed`). Needs `runs`, `messages`, `provider_turns`,
/// `provider_threads`, `provider_sessions` and `runtime_requests`.
#[must_use]
pub fn unattended_steer_allowed(
    records: &ThreadRecords,
    target_run_id: &RunId,
    model_selection: &ModelSelection,
    has_attachments: bool,
) -> bool {
    let Some(target) = records.runs.iter().find(|run| &run.id == target_run_id) else {
        return false;
    };
    if target.status != RunStatus::Running {
        return false;
    }
    let target_message = records
        .messages
        .iter()
        .find(|message| message.id == target.user_message_id);
    let turns = provider_turn_capabilities(
        &records.provider_threads,
        &records.provider_sessions,
        target,
    );
    target_message
        .is_some_and(|message| !is_native_maintenance_command(&message.text, &message.attachments))
        && has_running_turn(records, target.active_attempt_id.as_ref())
        && !records
            .runtime_requests
            .iter()
            .any(|request| request.status == RequestStatus::Pending)
        && !records
            .runs
            .iter()
            .any(|run| run.status == RunStatus::Queued && run.queue_held == Some(Some(true)))
        && turns.is_some_and(|turns| {
            turns.supports_active_steering
                && turns.active_steering_interrupts_tools != Some(Some(true))
                && !(has_attachments
                    && turns.active_steering_accepts_attachments == Some(Some(false)))
        })
        && model_selections_equal(&target.model_selection, model_selection)
}

/// What a command needed and the provider cannot do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    QueuedMessages,
    ActiveSteering,
    Interrupt,
    InterruptRestartSteering,
    NativeFork,
    ForkFromTurn,
    Rollback,
    RollbackSnapshot,
    ContextHandoff,
    StrongTerminalStatus,
}

impl Capability {
    /// Upstream's `CommandPolicyCapability` string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::QueuedMessages => "queued_messages",
            Self::ActiveSteering => "active_steering",
            Self::Interrupt => "interrupt",
            Self::InterruptRestartSteering => "interrupt_restart_steering",
            Self::NativeFork => "native_fork",
            Self::ForkFromTurn => "fork_from_turn",
            Self::Rollback => "rollback",
            Self::RollbackSnapshot => "rollback_snapshot",
            Self::ContextHandoff => "context_handoff",
            Self::StrongTerminalStatus => "strong_terminal_status",
        }
    }
}

/// `CommandPolicyCapabilityUnsupportedError`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "{provider_instance_id} cannot satisfy {} for command {command_id}: {detail}",
    capability.as_str()
)]
pub struct CapabilityUnsupported {
    pub command_id: CommandId,
    pub thread_id: ThreadId,
    pub provider_instance_id: ProviderInstanceId,
    pub capability: Capability,
    pub detail: &'static str,
}

/// The command and provider a capability is checked for.
#[derive(Clone, Copy, Debug)]
pub struct CapabilityCheck<'a> {
    pub command_id: &'a CommandId,
    pub thread_id: &'a ThreadId,
    pub provider_instance_id: &'a ProviderInstanceId,
    pub capabilities: &'a ProviderCapabilities,
}

/// How steering is carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteeringExecution {
    ActiveSteering,
    InterruptRestart,
}

/// How a thread is forked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForkExecution {
    NativeFork,
    PortableContext,
}

/// The strategy of a context handoff, as far as the policy tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffStrategy {
    ForkDeltaContext,
    DeltaContext,
    FullThreadSummary,
}

/// What decides how a fork is made.
#[derive(Clone, Copy, Debug)]
pub struct ForkSource {
    pub same_provider: bool,
    pub has_strong_native_source: bool,
    pub has_native_turn_boundary: bool,
    pub source_run_status: RunStatus,
    pub from_specific_turn: bool,
    /// Later source runs are still active.
    pub source_busy: bool,
}

impl CapabilityCheck<'_> {
    fn unsupported(&self, capability: Capability, detail: &'static str) -> CapabilityUnsupported {
        CapabilityUnsupported {
            command_id: self.command_id.clone(),
            thread_id: self.thread_id.clone(),
            provider_instance_id: self.provider_instance_id.clone(),
            capability,
            detail,
        }
    }

    /// `ensureQueuedMessages`.
    pub fn ensure_queued_messages(&self) -> Result<(), CapabilityUnsupported> {
        if self.capabilities.turns.supports_queued_messages {
            return Ok(());
        }
        Err(self.unsupported(
            Capability::QueuedMessages,
            "providerInstanceId does not support app-owned queued turns",
        ))
    }

    /// `decideSteeringExecution`.
    pub fn decide_steering_execution(
        &self,
        force_restart: bool,
    ) -> Result<SteeringExecution, CapabilityUnsupported> {
        let turns = &self.capabilities.turns;
        if !force_restart && turns.supports_active_steering {
            return Ok(SteeringExecution::ActiveSteering);
        }
        if turns.supports_interrupt && turns.supports_steering_by_interrupt_restart {
            return Ok(SteeringExecution::InterruptRestart);
        }
        Err(self.unsupported(
            if force_restart || turns.supports_interrupt {
                Capability::InterruptRestartSteering
            } else {
                Capability::ActiveSteering
            },
            if force_restart {
                "providerInstanceId cannot satisfy a required interrupt-and-restart"
            } else {
                "providerInstanceId cannot steer active turns directly or by interrupt-and-restart"
            },
        ))
    }

    /// `ensureInterrupt`.
    pub fn ensure_interrupt(&self) -> Result<(), CapabilityUnsupported> {
        if self.capabilities.turns.supports_interrupt {
            return Ok(());
        }
        Err(self.unsupported(
            Capability::Interrupt,
            "providerInstanceId does not support turn interrupts",
        ))
    }

    /// `ensureNativeFork`.
    pub fn ensure_native_fork(
        &self,
        from_specific_turn: bool,
    ) -> Result<(), CapabilityUnsupported> {
        let threads = &self.capabilities.threads;
        if !threads.can_fork_thread {
            return Err(self.unsupported(
                Capability::NativeFork,
                "providerInstanceId does not support native thread forks",
            ));
        }
        if from_specific_turn && !threads.can_fork_from_turn {
            return Err(self.unsupported(
                Capability::ForkFromTurn,
                "providerInstanceId cannot fork from a specific completed turn",
            ));
        }
        if self.capabilities.identity.native_thread_ids != RefStrength::Strong {
            return Err(self.unsupported(
                Capability::NativeFork,
                "providerInstanceId does not expose strong native thread ids",
            ));
        }
        Ok(())
    }

    /// `ensureRollback`.
    pub fn ensure_rollback(&self) -> Result<(), CapabilityUnsupported> {
        let capabilities = self.capabilities;
        // Without native truncation, the next turn replays the kept conversation
        // as a handoff.
        if !capabilities.threads.can_rollback_thread
            || (!capabilities
                .checkpointing
                .provider_can_rollback_conversation
                && !capabilities.context.can_consume_handoff_summaries)
        {
            return Err(self.unsupported(
                Capability::Rollback,
                "providerInstanceId conversation rollback is unavailable",
            ));
        }
        if !capabilities
            .checkpointing
            .provider_rollback_returns_snapshot
        {
            return Err(self.unsupported(
                Capability::RollbackSnapshot,
                "rollback must return a providerInstanceId thread snapshot",
            ));
        }
        Ok(())
    }

    /// `ensureContextHandoff`.
    pub fn ensure_context_handoff(
        &self,
        strategy: HandoffStrategy,
    ) -> Result<(), CapabilityUnsupported> {
        let context = &self.capabilities.context;
        let refuse = |detail| Err(self.unsupported(Capability::ContextHandoff, detail));
        if !context.can_consume_handoff_summaries {
            return refuse("providerInstanceId cannot consume handoff summaries");
        }
        if !context.accepts_synthetic_user_context {
            return refuse("providerInstanceId cannot receive synthetic user context");
        }
        match strategy {
            HandoffStrategy::ForkDeltaContext | HandoffStrategy::DeltaContext
                if !context.supports_delta_handoff =>
            {
                refuse("providerInstanceId does not support delta handoff")
            }
            HandoffStrategy::FullThreadSummary if !context.supports_full_thread_handoff => {
                refuse("providerInstanceId does not support full-thread handoff")
            }
            _ => Ok(()),
        }
    }

    /// `decideForkExecution`.
    pub fn decide_fork_execution(
        &self,
        source: ForkSource,
    ) -> Result<ForkExecution, CapabilityUnsupported> {
        let capabilities = self.capabilities;
        // Unsuccessful runs may lack native cursors; fork bounded transcripts to
        // exclude later turns.
        let native = matches!(
            source.source_run_status,
            RunStatus::Completed | RunStatus::Waiting
        ) && source.same_provider
            && source.has_strong_native_source
            && (!source.source_busy
                || can_fork_busy_source_natively(capabilities, source.has_native_turn_boundary))
            && capabilities.threads.can_fork_thread
            && (!source.from_specific_turn || capabilities.threads.can_fork_from_turn)
            && capabilities.identity.native_thread_ids == RefStrength::Strong;
        if native {
            return Ok(ForkExecution::NativeFork);
        }
        self.ensure_context_handoff(HandoffStrategy::FullThreadSummary)?;
        Ok(ForkExecution::PortableContext)
    }
}

/// Which of the modes is above the limit (`exceededDispatchModeLimit`).
#[must_use]
pub fn exceeded_mode(
    limit: (RuntimeMode, ProviderInteractionMode),
    modes: (RuntimeMode, ProviderInteractionMode),
) -> Option<&'static str> {
    let rank = |mode| match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    };
    if rank(modes.0) > rank(limit.0) {
        Some("runtime")
    } else if modes.1 == ProviderInteractionMode::Default
        && limit.1 == ProviderInteractionMode::Plan
    {
        Some("interaction")
    } else {
        None
    }
}
