use talia_claude_cli::Message;
use talia_model::*;

use crate::api::*;

/// One adapter session as a state machine. See the crate's description for who
/// calls what.
pub struct ClaudeEvents {
    config: Config,
    process: Option<(ProcessId, OpenedProcess)>,
    processes: u64,
    active: Option<ActiveTurn>,
    out: Step,
}

struct ActiveTurn {
    id: ProviderTurnId,
    turn: Turn,
}

impl ClaudeEvents {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            process: None,
            processes: 0,
            active: None,
            out: Step::default(),
        }
    }

    /// What the session shows while a CLI starts (`startupPhase`): `launch`,
    /// `mcp`, …; `None` when it is up.
    pub fn startup_phase(&mut self, _phase: Option<&str>, _now: Timestamp) -> Step {
        self.take()
    }

    /// A CLI was started, before its first line is read. It takes the place of
    /// the one before.
    pub fn process_opened(&mut self, process: OpenedProcess) -> ProcessId {
        self.processes += 1;
        let id = ProcessId(self.processes);
        self.process = Some((id, process));
        id
    }

    /// The process side is closing this CLI on purpose, so its exit is not a
    /// failure and its late lines count for less.
    pub fn stopping(&mut self, _process: ProcessId) {}

    /// Attaches a turn to the live process. Call it before the prompt is
    /// written: the CLI can answer at once.
    pub fn start_turn(&mut self, turn: Turn, _now: Timestamp) -> Result<Step, TurnError> {
        if let Some(active) = &self.active {
            return Err(TurnError::PreviousTurnActive(active.id.clone()));
        }
        if self.process.is_none() {
            return Err(TurnError::ProcessEnded);
        }
        let id = Self::turn_id(&turn.input.attempt_id);
        self.active = Some(ActiveTurn { id, turn });
        Ok(self.take())
    }

    /// The id every turn of this driver has.
    pub fn turn_id(attempt: &RunAttemptId) -> ProviderTurnId {
        derive::provider_turn(&driver(), &format!("turn:{attempt}"))
    }

    /// One line of the CLI.
    pub fn message(&mut self, _process: ProcessId, _message: &Message, _now: Timestamp) -> Step {
        self.take()
    }

    /// When [`Self::tick`] has something to do, if nothing else happens first.
    /// Ask again after every call.
    pub fn next_wakeup(&self) -> Option<Timestamp> {
        None
    }

    /// Streamed text that waited to be sent, and turns the CLI left without an
    /// answer.
    pub fn tick(&mut self, _now: Timestamp) -> Step {
        self.take()
    }

    /// The user stopped the turn. Call it before the CLI is interrupted: how
    /// the turn ends depends on it. The turn ends with the CLI's result or with
    /// [`Self::process_exited`].
    pub fn interrupt(&mut self, turn: &ProviderTurnId) -> Result<(), TurnError> {
        match &self.active {
            Some(active) if active.id == *turn => Ok(()),
            _ => Err(TurnError::NotActive(turn.clone())),
        }
    }

    /// Registers a steer. Call it before the prompt is written.
    pub fn steer(&mut self, steer: Steer) -> Result<Step, TurnError> {
        match &self.active {
            Some(active) if active.id == steer.turn => Ok(self.take()),
            _ => Err(TurnError::EndedBeforeSteer(steer.turn)),
        }
    }

    /// The steer could not be written to the CLI.
    pub fn steer_failed(&mut self, _prompt_uuid: &str) -> Step {
        self.take()
    }

    /// The CLI is gone and all its lines were delivered. Ends the turn that ran
    /// on it, and its subagents.
    pub fn process_exited(
        &mut self,
        process: ProcessId,
        _exit: ProcessExit,
        _now: Timestamp,
    ) -> Step {
        self.process.take_if(|(id, _)| *id == process);
        self.active = None;
        self.take()
    }

    // For `canUseTool`, which the process side answers.

    /// Whether root output waits for Claude to acknowledge the prompt. A
    /// question to the user has to let it out first: see
    /// [`Self::release_held`].
    pub fn holds_output(&self) -> bool {
        false
    }

    /// Lets the held output out (`releaseHeldRootFrames`).
    pub fn release_held(&mut self, _now: Timestamp) -> Step {
        self.take()
    }

    /// Claude asks whether it may use a tool. Shows the call, unless its
    /// `tool_use` block already did.
    pub fn tool_requested(
        &mut self,
        _tool_use_id: &str,
        _name: &str,
        _input: &serde_json::Value,
        _now: Timestamp,
    ) -> Step {
        self.take()
    }

    /// The input of `ExitPlanMode`: shows the plan, or keeps it until the held
    /// call is let out.
    pub fn plan_proposed(
        &mut self,
        _tool_use_id: &str,
        _input: &serde_json::Value,
        _now: Timestamp,
    ) -> Step {
        self.take()
    }

    /// The ordinal of an item of the running turn, new or known
    /// (`resolveItemOrdinal`). `None` without a turn.
    pub fn item_ordinal(&mut self, _native_item_id: &str) -> Option<i64> {
        None
    }

    /// The running turn, and what it was started with.
    pub fn active_turn(&self) -> Option<(&ProviderTurnId, &Turn)> {
        self.active
            .as_ref()
            .map(|active| (&active.id, &active.turn))
    }

    /// The session id a native thread goes by now: `/clear` and a retry of the
    /// start change it.
    pub fn native_thread_id<'a>(&'a self, known: &'a str) -> &'a str {
        known
    }

    /// The live process.
    pub fn live_process(&self) -> Option<ProcessId> {
        self.process.as_ref().map(|(id, _)| *id)
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    fn take(&mut self) -> Step {
        std::mem::take(&mut self.out)
    }
}

pub(crate) fn driver() -> ProviderDriverKind {
    ProviderDriverKind::try_from("claudeAgent".to_owned()).expect("a driver name is not blank")
}
