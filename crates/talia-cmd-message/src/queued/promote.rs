//! "Send now": a queued message joins the turn that runs
//! (`dispatchQueuedMessagePromoteToSteer`, `Orchestrator.ts:14078-14404`).

use talia_contracts::{
    OrchestrationV2CommandQueuedMessagePromoteToSteer as Promote,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules::{self as rules, GoalCommand};

use super::{find, is_automatic, message_of, queued};
use crate::dispatch::Stop;
use crate::queue::{put_first, run_updated, stop_run};
use crate::refuse::{failed, value};
use crate::steer::{self, Steer};
use crate::{Services, ask, goals};

/// One queued message, and the run it is sent into.
struct Promotion<'a, 'd> {
    services: &'a Services,
    cx: &'a mut Decide<'d>,
    command: &'a Command,
    records: &'a ThreadRecords,
    run: &'a Run,
    message: &'a Message,
    selection: &'a ModelSelection,
    /// What its provider makes of it, if it is a goal command there.
    goal: Option<GoalCommand>,
    target_run_id: &'a RunId,
    target: Option<&'a Run>,
    /// A scheduled task's delivery, which never disturbs the turn.
    unattended: bool,
}

pub(super) async fn run(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    promote: &Promote,
) -> Result<(), DispatchError> {
    const FIELDS: &[RecordField] = &[
        RecordField::Runs,
        RecordField::Nodes,
        RecordField::Attempts,
        RecordField::Messages,
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
        RecordField::ProviderSessions,
        RecordField::TurnItems,
        RecordField::RuntimeRequests,
        RecordField::Subagents,
    ];
    let filter = RecordFilter {
        turn_item_types: Some(vec!["user_message"]),
        message_roles: Some(vec!["user"]),
        omit_settled_leaf_nodes: true,
        ..Default::default()
    };
    let thread_id = &promote.thread_id;
    let records = &cx.records(thread_id, FIELDS, filter).await?;
    if records.thread.archived_at.is_some() || records.thread.deleted_at.is_some() {
        let why = format!("Thread {thread_id} is not active.");
        return Err(failed(cx, command, why));
    }
    let run = queued(cx, command, records, &promote.queued_run_id, "Queued run")?;
    let has_node = { records.nodes.iter() }.any(|node| Some(&node.id) == run.root_node_id.as_ref());
    let has_attempt =
        { records.attempts.iter() }.any(|it| Some(&it.id) == run.active_attempt_id.as_ref());
    let message = message_of(records, run).filter(|_| has_node && has_attempt);
    let Some(message) = message else {
        let why = format!(
            "Queued run {} is missing message or execution state.",
            run.id
        );
        return Err(failed(cx, command, why));
    };
    if is_automatic(message) {
        let why = "Automatic completion deliveries cannot be promoted to Steer.";
        return Err(failed(cx, command, why));
    }
    // A scheduled delivery steers on the thread's current pick.
    let selection = rules::queued_run_model_selection(records, run);
    let content = (message.text.as_str(), message.attachments.as_slice());
    let instance = &selection.instance_id;
    let promotion = Promotion {
        goal: goals::native(services, cx, command, content, instance).await?,
        services,
        cx,
        command,
        records,
        run,
        message,
        selection,
        target_run_id: &promote.target_run_id,
        target: find(records, &promote.target_run_id),
        unattended: value(&promote.unattended) == Some(&true),
    };
    promotion.send().await
}

impl Promotion<'_, '_> {
    fn fail(&self, why: &str) -> DispatchError {
        failed(self.cx, self.command, why)
    }

    fn unattended_refusal(&self) -> DispatchError {
        self.fail("The current turn can't take this message as is, so it stays queued.")
    }

    async fn send(mut self) -> Result<(), DispatchError> {
        let (records, message) = (self.records, self.message);
        let (text, files) = (&message.text, &message.attachments);
        let is_slash_command = rules::is_slash_command(text, files);
        let joins = || {
            let has_files = !files.is_empty();
            rules::unattended_steer_allowed(records, self.target_run_id, self.selection, has_files)
        };
        if self.unattended
            && (rules::parse_goal_command(text, files).is_some() || is_slash_command || !joins())
        {
            return Err(self.unattended_refusal());
        }
        let working_on = self.target.and_then(|target| message_of(records, target));
        // A turn that compacts takes no input, so it is skipped instead.
        if let Some(target) = self.target
            && working_on.is_some_and(|it| rules::is_compaction_command(&it.text, &it.attachments))
        {
            if self.goal.is_some() {
                self.goal_is_supported().await?;
            }
            // First in line before it is known whether the turn stops.
            self.move_first();
            let stops = rules::is_live_run(target) && !self.stop_reached(target).await?;
            let stop = stops.then_some((target, "Skipped compaction to send a queued message"));
            return self.stop_for_it(stop).await;
        }
        if self.run.fresh_context == Some(Some(true)) {
            return Err(
                self.fail("A message that starts a fresh session can't steer the current turn.")
            );
        }
        if value(&self.run.output_schema).is_some() {
            return Err(self.fail("A message that asks for a result can't steer the current turn."));
        }
        // A command would replace the turn's task, so it only goes first.
        let is_command = self.goal.is_some() || is_slash_command;
        if is_command || self.needs_own_turn().await {
            return self.go_first(is_command, working_on).await;
        }
        if let Some(target) = self.target
            && self.is_not_ready(target)
            && !self.stop_reached(target).await?
        {
            return self.park(target).await;
        }
        let now = self.cx.now();
        for event in rules::queued_run_cancellation_events(records, self.run, now) {
            self.cx.emit(event);
        }
        let steer = Steer {
            services: self.services,
            cx: self.cx,
            command: self.command,
            records,
            selection: self.selection,
            target_run_id: self.target_run_id,
            message: Message {
                follows_thread_selection: None,
                workflow_script: None,
                media_sizes: None,
                streaming: false,
                ..message.clone()
            },
            promoted: true,
            force_restart: false,
        };
        steer.dispatch().await
    }

    async fn goal_is_supported(&self) -> Result<(), DispatchError> {
        let content = (
            self.message.text.as_str(),
            self.message.attachments.as_slice(),
        );
        let instance = &self.selection.instance_id;
        goals::ensure_supported(self.services, self.cx, self.command, content, instance).await
    }

    async fn stop_reached(&self, run: &Run) -> Result<bool, DispatchError> {
        ask::stop_reached(self.cx, self.command, &run.id).await
    }

    /// The agent would send this message back, so it runs next.
    async fn needs_own_turn(&self) -> bool {
        let target = self.target.filter(|target| rules::is_live_run(target));
        let thread = target.and_then(|it| Some((it, it.provider_thread_id.as_ref()?)));
        let Some((target, thread)) = thread else {
            return false;
        };
        match ask::adapter(self.services, &target.provider_instance_id).await {
            Ok(adapter) => adapter.needs_own_turn(&self.message.text, thread).await,
            Err(_) => false,
        }
    }

    /// It moves to the front of the queue. A goal command that starts or ends
    /// goal work stops the turn too.
    async fn go_first(
        mut self,
        is_command: bool,
        working_on: Option<&Message>,
    ) -> Result<(), DispatchError> {
        if self.unattended {
            return Err(self.unattended_refusal());
        }
        let records = self.records;
        let mut stop = None;
        if let Some(goal) = &self.goal {
            self.goal_is_supported().await?;
            let thread = self
                .target
                .and_then(|target| target.provider_thread_id.as_ref());
            let mut threads = records.provider_threads.iter();
            let status = threads.find(|it| Some(&it.id) == thread);
            let status = status
                .and_then(|it| it.goal.as_ref())
                .map(|goal| goal.status);
            let is_maintenance = working_on
                .is_some_and(|it| rules::is_native_maintenance_command(&it.text, &it.attachments));
            if let Some(target) = self.target
                && rules::is_live_run(target)
                && rules::goal_command_stops_active_run(goal, status)
                && !is_maintenance
                && !self.stop_reached(target).await?
            {
                stop = Some((target, "Stopped to apply /goal"));
            }
        }
        let mut in_order = rules::queued_runs_in_delivery_order(records).into_iter();
        let first = in_order.find(|run| !rules::is_automatic_completion_run(records, run));
        if stop.is_none() && first.is_some_and(|run| run.id == self.run.id) {
            return Err(self.fail(match is_command {
                true => "Commands can't be sent into a running turn; it will run next.",
                false => {
                    "Skills can't join a running turn; this message will run when the turn ends."
                }
            }));
        }
        self.move_first();
        self.stop_for_it(stop).await
    }

    fn move_first(&mut self) {
        let mut run = self.run.clone();
        run.queue_position = Some(Some(1));
        let now = self.cx.now();
        self.cx.emit(run_updated(run, now));
    }

    /// The others follow, and the run in the way stops.
    async fn stop_for_it(self, stop: Option<(&Run, &'static str)>) -> Result<(), DispatchError> {
        let (cx, command) = (self.cx, self.command);
        let now = cx.now();
        put_first(cx, self.records, &self.run.id, now);
        if let Some((run, reason)) = stop {
            let stop = Stop {
                run_id: run.id.clone(),
                reason,
                skips_held_queue: false,
            };
            stop_run(cx, command, &stop).await;
        }
        Ok(())
    }

    /// The run is active, but its agent has no turn yet that takes a message.
    fn is_not_ready(&self, target: &Run) -> bool {
        match target.status {
            RunStatus::Preparing | RunStatus::Starting => true,
            RunStatus::Running => !self.records.provider_turns.iter().any(|turn| {
                turn.run_attempt_id == target.active_attempt_id
                    && turn.status == TurnStatus::Running
            }),
            _ => false,
        }
    }

    /// It joins the turn once that takes messages.
    async fn park(self, target: &Run) -> Result<(), DispatchError> {
        if steer::limit_forbids_parked(self.cx) {
            return Err(self.fail("The current turn is not running yet. Try again once it is."));
        }
        let Message {
            text, attachments, ..
        } = self.message;
        steer::can_steer(self.cx, self.command, text, attachments)?;
        let instance = &target.provider_instance_id;
        steer::ensure_steers(self.services, self.cx, self.command, instance).await?;
        let mut run = self.run.clone();
        run.steer_when_ready_run_id = Some(Some(target.id.clone()));
        let now = self.cx.now();
        self.cx.emit(run_updated(run, now));
        Ok(())
    }
}
