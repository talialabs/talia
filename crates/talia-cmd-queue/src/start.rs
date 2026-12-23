//! Starting the next queued run (`startNextQueuedRun`,
//! `Orchestrator.ts:2922-3942`).

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2ProviderSessionStatus as SessionStatus, OrchestrationV2ThreadHandoff as Handoff,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
};
use talia_kernel::{
    DispatchError, HandoffError, HandoffRun, RecentRuns, RecordFilter, SinkError, StartNext,
    SwitchHandoffs, SwitchHistory, SwitchPlan, SwitchStart, SwitchTransition, ThreadGuard,
};
use talia_model::*;
use talia_prims::random::SystemRandom;
use talia_prims::schedule::Schedule;
use talia_provider::ProviderAdapter;
use talia_rules as rules;
use talia_rules::GoalCommand;

use crate::commit::Start;
use crate::common::{
    failed, failed_by, is_held, projection, run_updated, start_command, unbuilt, value,
};
use crate::{Queue, RewindStart};

/// The options of `startNextQueuedRunOnce`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Options {
    pub asked: StartNext,
    /// The run whose end this start follows.
    pub ended_run_id: Option<RunId>,
    /// The same run, when it failed.
    pub failed_run_id: Option<RunId>,
}

enum Outcome {
    Waits,
    /// A failed provider holds the queue except for some runs.
    LeftUnheld,
    Started,
}

/// A queued run about to start, with the records it consists of.
pub(crate) struct Next {
    /// With the selection it starts on.
    pub run: Run,
    pub message: Message,
    pub root_node: Node,
    pub attempt: RunAttempt,
    pub ordinal: u64,
    /// The provider thread that was reserved when the message was queued.
    pub reserved: ProviderThread,
    pub scope: Option<CheckpointScope>,
    pub now: Timestamp,
}

impl Next {
    pub fn is_fresh(&self) -> bool {
        self.run.fresh_context == Some(Some(true))
    }

    pub fn is_scheduled(&self) -> bool {
        value(&self.message.scheduled_task_id).is_some()
    }
}

impl Queue {
    /// True when a run started. A run that cannot start fails, with the reason
    /// in the thread.
    pub(crate) async fn start(
        &self,
        lock: &ThreadGuard,
        options: Options,
    ) -> Result<bool, DispatchError> {
        let outcome = match self.start_once(lock, &options).await? {
            // A second pass starts the first run exempt from the hold.
            Outcome::LeftUnheld => self.start_once(lock, &Options::default()).await?,
            outcome => outcome,
        };
        Ok(matches!(outcome, Outcome::Started))
    }

    async fn start_once(
        &self,
        lock: &ThreadGuard,
        options: &Options,
    ) -> Result<Outcome, DispatchError> {
        let error = match self.try_start(lock.thread_id(), options).await {
            Ok(outcome) => return Ok(outcome),
            Err(error) => error,
        };
        tracing::warn!(
            thread_id = %lock.thread_id(),
            error = &error as &dyn std::error::Error,
            "a queued run could not start"
        );
        let chosen = options.asked.queued_run_id.as_ref();
        self.fail_start(lock.thread_id(), &error, chosen).await?;
        Ok(Outcome::Waits)
    }

    /// `canStartQueuedRun`: without the large read, whether one can start.
    async fn has_startable_run(&self, thread_id: &ThreadId) -> Result<bool, DispatchError> {
        let filter = RecordFilter {
            run_statuses: Some(vec![
                RunStatus::Queued,
                RunStatus::Preparing,
                RunStatus::Starting,
                RunStatus::Running,
                RunStatus::Waiting,
            ]),
            ..Default::default()
        };
        let records = self.read(thread_id, &[RecordField::Runs], filter).await?;
        let (queued, busy): (Vec<&Run>, Vec<&Run>) =
            { records.runs.iter() }.partition(|run| run.status == RunStatus::Queued);
        Ok(records.thread.archived_at.is_none()
            && records.thread.deleted_at.is_none()
            && busy.is_empty()
            && queued.into_iter().any(|run| !is_held(run)))
    }

    async fn try_start(
        &self,
        thread_id: &ThreadId,
        options: &Options,
    ) -> Result<Outcome, DispatchError> {
        if !self.has_startable_run(thread_id).await? {
            return Ok(Outcome::Waits);
        }
        let StartNext {
            user_started,
            queued_run_id,
            latest_run_ended,
        } = &options.asked;
        let keep = [&options.failed_run_id, &options.ended_run_id, queued_run_id];
        let recent = RecentRuns {
            keep_run_ids: keep.into_iter().flatten().cloned().collect(),
            omit_older_completed_runs: true,
            ..Default::default()
        };
        let mut records = self
            .command_records(thread_id, Some(recent.clone()))
            .await?;
        let moves = value(&records.thread.handoff);
        if records.thread.archived_at.is_some()
            || records.thread.deleted_at.is_some()
            // Waiting to move, moving or moved: nothing more starts here.
            || moves.is_some_and(|moves| !matches!(moves, Handoff::Variant3(_)))
            || records.runs.iter().any(rules::is_active_run)
        {
            return Ok(Outcome::Waits);
        }
        if self.cancel_stale_questions(&records).await? {
            records = self
                .command_records(thread_id, Some(recent.clone()))
                .await?;
        }
        let deferred = self.rewinds().get(thread_id).cloned();
        if let Some(deferred) = deferred.filter(|start| start.selected && queued_run_id.is_none())
            && queued(&records, &deferred.run_id).is_some()
        {
            return Ok(Outcome::Waits);
        }
        let mut picked = match queued_run_id {
            Some(run_id) => queued(&records, run_id).cloned(),
            None => rules::next_queued_run(&records).cloned(),
        };
        while let Some(stale) = &picked
            && rules::is_stale_pull_request_watch_wake(&records, stale)
        {
            let events = rules::queued_run_cancellation_events(&records, stale, self.now());
            self.write(thread_id, events, Vec::new()).await?;
            records = self
                .command_records(thread_id, Some(recent.clone()))
                .await?;
            picked = rules::next_queued_run(&records).cloned();
        }
        let Some(mut run) = picked else {
            return Ok(Outcome::Waits);
        };
        // A wake that outlived some of its pull requests tells only the others.
        if let Some(mut wake) = rules::current_pull_request_watch_wake(&records, &run) {
            let now = self.now();
            wake.updated_at = now;
            let body = EventBody::MessageUpdated(Box::new(wake));
            let mut event = EventDraft::new(thread_id.clone(), now, body)
                .run(run.id.clone())
                .instance(run.provider_instance_id.clone());
            event.node_id = run.root_node_id.clone();
            self.write(thread_id, vec![event], Vec::new()).await?;
            records = self.command_records(thread_id, Some(recent)).await?;
            let current = records.runs.iter().find(|stored| stored.id == run.id);
            match current {
                Some(current) => run = current.clone(),
                None => return Ok(Outcome::Waits),
            }
        }
        run.model_selection = rules::queued_run_model_selection(&records, &run).clone();
        run.provider_instance_id = run.model_selection.instance_id.clone();
        // A limited provider would fail and consume every waiting message.
        let now = (!user_started).then(|| self.now());
        if rules::usage_limit_holds_queue(&records, run.provider_instance_id.as_str(), now) {
            return Ok(Outcome::Waits);
        }
        let latest = rules::latest_executed_run(&records.runs);
        let (ended, failed) = match latest {
            Some(latest) if *latest_run_ended => (
                Some(&latest.id),
                (latest.status == RunStatus::Failed)
                    .then_some(&latest.id)
                    .or(options.failed_run_id.as_ref()),
            ),
            _ if *latest_run_ended => (None, options.failed_run_id.as_ref()),
            _ => (
                options.ended_run_id.as_ref(),
                options.failed_run_id.as_ref(),
            ),
        };
        let ended = ended.cloned();
        if let Some(unheld) = self.runs_to_hold(&records, &run, ended.as_ref(), failed) {
            return self.hold(&records, unheld).await;
        }
        let next = self.next(&records, run).await?;
        self.deliver(records, next, options, ended.as_ref()).await
    }

    /// A message that tells of a task's question does not start once the question
    /// is closed (`cancelStaleQuestionWakes`).
    async fn cancel_stale_questions(&self, records: &ThreadRecords) -> Result<bool, DispatchError> {
        let thread_id = &records.thread.id;
        let mut events = Vec::new();
        for run in &records.runs {
            if run.status != RunStatus::Queued {
                continue;
            }
            let message = { records.messages.iter() }.find(|it| it.id == run.user_message_id);
            let Some(message) = message else {
                continue;
            };
            let Some(task_ids) = rules::question_wake_tasks(value(&message.notification)) else {
                continue;
            };
            match self.is_stale_question(records, message, task_ids).await {
                Ok(false) => {}
                Ok(true) => {
                    let now = self.now();
                    events.extend(rules::queued_run_cancellation_events(records, run, now));
                }
                // The child's records must not keep back the parent's next run.
                Err(error) => tracing::warn!(
                    run_id = %run.id,
                    error = &error as &dyn std::error::Error,
                    "failed to check a queued question of a task"
                ),
            }
        }
        if events.is_empty() {
            return Ok(false);
        }
        self.write(thread_id, events, Vec::new()).await?;
        Ok(true)
    }

    async fn is_stale_question(
        &self,
        records: &ThreadRecords,
        message: &Message,
        task_ids: &[NodeId],
    ) -> Result<bool, DispatchError> {
        let thread_id = &records.thread.id;
        let known = { records.subagents.iter() }.find(|task| task_ids.contains(&task.id));
        let task = match known {
            Some(task) => Some(task.clone()),
            None => {
                let filter = RecordFilter {
                    subagent_ids: Some(task_ids.to_vec()),
                    ..Default::default()
                };
                let read = self.read(thread_id, &[RecordField::Subagents], filter);
                read.await?.subagents.into_iter().next()
            }
        };
        let Some(task) = task else {
            return Ok(false);
        };
        let asked = match &task.child_thread_id {
            Some(child) if !rules::is_settled_task(&task) => {
                let fields = &[RecordField::RuntimeRequests];
                let read = self.read(child, fields, RecordFilter::default());
                read.await?.runtime_requests
            }
            _ => Vec::new(),
        };
        Ok(rules::is_stale_question_wake(
            thread_id,
            &message.id,
            &task,
            &asked,
        ))
    }

    /// The runs a hold leaves out, when the end of `latest` or the agent's
    /// settings hold the queue.
    fn runs_to_hold(
        &self,
        records: &ThreadRecords,
        run: &Run,
        ended: Option<&RunId>,
        failed: Option<&RunId>,
    ) -> Option<Vec<RunId>> {
        let latest = rules::latest_executed_run(&records.runs);
        let class = latest
            .filter(|latest| Some(&latest.id) == failed)
            .and_then(|latest| {
                rules::latest_root_provider_failure(Some(latest), &records.turn_items)
            })
            .map(|failure| failure.class);
        // Queued work would run in the project's own folder; wait for the user.
        let worktree_missing = latest.is_some_and(|latest| {
            Some(&latest.id) == ended
                && latest.started_at.is_none()
                && matches!(
                    value(&latest.workspace_preparation),
                    Some(WorkspaceStrategy::Worktree(_))
                )
                && records.thread.worktree_path.is_none()
        });
        let disabled = self.services().settings.get().is_some_and(|settings| {
            rules::instance_disabled_for_project(
                &settings.current(),
                records.thread.project_id.as_str(),
                run.provider_instance_id.as_str(),
            )
        });
        if worktree_missing || disabled {
            return Some(Vec::new());
        }
        let latest = latest?;
        let class = class.filter(|class| {
            *class != FailureClass::ValidationError
                && latest.provider_instance_id == run.provider_instance_id
        })?;
        // Holding the next fresh occurrence would block every later tick of the
        // same schedule.
        let failed_task = matches!(
            class,
            FailureClass::ProviderError | FailureClass::TransportError
        )
        .then(|| rules::scheduled_run_task_id(latest, &records.turn_items))
        .flatten();
        let unheld = rules::queued_runs_in_delivery_order(records)
            .into_iter()
            .filter(|run| {
                let message = { records.messages.iter() }.find(|m| m.id == run.user_message_id);
                !is_held(run)
                    && message.is_some_and(|message| {
                        rules::is_buffered_provider_notification(message)
                            || (run.fresh_context == Some(Some(true))
                                && failed_task.is_some()
                                && value(&message.scheduled_task_id).map(|id| id.as_str())
                                    == failed_task)
                    })
            });
        Some(unheld.map(|run| run.id.clone()).collect())
    }

    /// Holds every queued run except `unheld`.
    async fn hold(
        &self,
        records: &ThreadRecords,
        unheld: Vec<RunId>,
    ) -> Result<Outcome, DispatchError> {
        let now = self.now();
        let events = { records.runs.iter() }
            .filter(|run| run.status == RunStatus::Queued && !unheld.contains(&run.id))
            .map(|run| {
                let mut run = run.clone();
                run.queue_held = Some(Some(true));
                run_updated(run, now)
            });
        self.write(&records.thread.id, events.collect(), Vec::new())
            .await?;
        Ok(match unheld.is_empty() {
            true => Outcome::Waits,
            false => Outcome::LeftUnheld,
        })
    }

    /// Collects the records of the run, and its place in the transcript.
    async fn next(&self, records: &ThreadRecords, run: Run) -> Result<Next, DispatchError> {
        let thread_id = &records.thread.id;
        // The run goes after those that started while it waited. Started runs
        // have prompts; cancelled queued messages do not.
        let newer: Vec<Option<RunId>> = { records.runs.iter() }
            .filter(|other| other.status != RunStatus::Queued && other.ordinal > run.ordinal)
            .map(|other| Some(other.id.clone()))
            .collect();
        let mut ordinal = run.ordinal;
        if !newer.is_empty() {
            let filter = RecordFilter {
                turn_item_types: Some(vec!["user_message", "notification"]),
                turn_item_run_ids: Some(newer),
                ..Default::default()
            };
            let prompts = self.read(thread_id, &[RecordField::TurnItems], filter);
            if !prompts.await?.turn_items.is_empty() {
                ordinal = rules::next_run_ordinal(&records.runs);
            }
        }
        let (Some(node_id), Some(attempt_id), Some(provider_thread_id)) = (
            &run.root_node_id,
            &run.active_attempt_id,
            &run.provider_thread_id,
        ) else {
            let why = format!("Queued run {} is missing execution identity.", run.id);
            return Err(failed(&run.id, why));
        };
        let root_node = records.nodes.iter().find(|node| node.id == *node_id);
        let scope_id = root_node.and_then(|node| node.checkpoint_scope_id.as_ref());
        let scope = { records.checkpoint_scopes.iter() }.find(|scope| Some(&scope.id) == scope_id);
        let message = { records.messages.iter() }.find(|m| m.id == run.user_message_id);
        let attempt = { records.attempts.iter() }.find(|attempt| attempt.id == *attempt_id);
        let reserved = { records.provider_threads.iter() }.find(|t| t.id == *provider_thread_id);
        let (Some(root_node), Some(attempt), Some(message), Some(reserved)) =
            (root_node, attempt, message, reserved)
        else {
            return Err(missing_state(&run));
        };
        if scope_id.is_some() && scope.is_none() {
            return Err(missing_state(&run));
        }
        self.goal_is_supported(&run, message).await?;
        Ok(Next {
            message: message.clone(),
            root_node: root_node.clone(),
            attempt: attempt.clone(),
            reserved: reserved.clone(),
            scope: scope.cloned(),
            run,
            ordinal,
            now: self.now(),
        })
    }

    /// The thread may be on another agent since `/goal` was sent
    /// (`ensureGoalCommandSupported`).
    async fn goal_is_supported(&self, run: &Run, message: &Message) -> Result<(), DispatchError> {
        let goal = rules::parse_goal_command(&message.text, &message.attachments);
        let Some(goal) = goal.filter(|goal| !matches!(goal, GoalCommand::Set { .. })) else {
            return Ok(());
        };
        let adapter = self.adapter(&run.id, &run.provider_instance_id).await?;
        match adapter.driver().as_str() {
            "antigravity" => {
                let turns = adapter.capabilities().await;
                let turns = turns.map_err(|error| failed(&run.id, error))?.turns;
                if turns.supports_native_goals != Some(Some(true)) {
                    return Ok(());
                }
                Err(failed(
                    &run.id,
                    "Antigravity accepts /goal followed by an objective. Interrupt the running turn, then ask Antigravity to stop the current goal.",
                ))
            }
            "claudeAgent" if matches!(goal, GoalCommand::Pause | GoalCommand::Resume) => {
                Err(failed(
                    &run.id,
                    "Claude goals cannot be paused or resumed. Send /goal clear to remove the goal.",
                ))
            }
            _ => Ok(()),
        }
    }

    /// Finds the conversation the run continues and the sessions it replaces,
    /// and stores the start.
    async fn deliver(
        &self,
        mut records: ThreadRecords,
        next: Next,
        options: &Options,
        ended: Option<&RunId>,
    ) -> Result<Outcome, DispatchError> {
        let instance = &next.run.provider_instance_id;
        let adapter = self.adapter(&next.run.id, instance).await?;
        let fresh = next.is_fresh();
        let superseded = (fresh && !next.is_scheduled())
            .then(|| rules::pending_fork_transfer(&records).cloned())
            .flatten();
        let active = rules::dispatch_provider_thread(&records, &next.message, fresh).cloned();
        let boundary = match fresh {
            true => next.ordinal,
            false => rules::context_boundary_ordinal(&records),
        };
        let mut thread = self
            .provider_thread(&records, &next, active.as_ref(), boundary, &adapter)
            .await?;
        if self
            .waits_for_rewind(&records, &thread, &next, options)
            .await?
        {
            return Ok(Outcome::Waits);
        }

        let selection = &next.run.model_selection;
        let selection_changed =
            !rules::model_selections_equal(&records.thread.model_selection, selection);
        let active_differs =
            { active.as_ref() }.is_some_and(|active| active.provider_instance_id != *instance);
        // Another agent is handed what ran since it last saw the thread, so
        // that reads every run.
        if active_differs
            || (selection_changed && records.thread.model_selection.instance_id != *instance)
        {
            records = self.command_records(&records.thread.id, None).await?;
        }
        // The picker may already have moved ahead of the agent's conversation.
        let left = { active.as_ref() }
            .filter(|_| active_differs && rules::follows_current_conversation(Some(&next.message)));
        let mut current = records.thread.model_selection.clone();
        if let Some(left) = left {
            current.instance_id = left.provider_instance_id.clone();
        }
        let plan = match selection_changed || left.is_some() {
            true => Some(self.plan_switch(&records, &current, &next.run).await?),
            false => None,
        };
        let mut releasable: Vec<&ProviderSession> = { records.provider_sessions.iter() }
            .filter(|session| {
                { plan.as_ref() }.is_some_and(|plan| plan.releases.contains(&session.id))
                    && is_live(session)
            })
            .collect();
        if fresh {
            let sessions = &records.provider_sessions;
            releasable.extend(rules::sessions_released_by_fresh_context(
                sessions,
                active.as_ref(),
            ));
        }
        let mut detached = rules::unique_sessions(&releasable);
        // A fresh start of the user's ends a busy session too: it would take
        // turns outside the new conversation.
        if !fresh || next.is_scheduled() {
            let mut busy = Vec::new();
            for session in &detached {
                if self
                    .has_background_work(session, &records.provider_threads)
                    .await
                {
                    busy.push(session.id.clone());
                }
            }
            // A restart resumes the conversation of the busy session, so it
            // waits. Any other start leaves that session running.
            let restarts = { plan.as_ref() }
                .is_some_and(|plan| plan.transition == SwitchTransition::RestartAndResume);
            if !busy.is_empty() && !fresh && restarts {
                tracing::info!(
                    thread_id = %records.thread.id,
                    run_id = %next.run.id,
                    "holding the queue: the replaced session still runs background work"
                );
                return self.hold(&records, Vec::new()).await;
            }
            detached.retain(|session| !busy.contains(&session.id));
        }
        let resumed = { active.as_ref() }.filter(|active| {
            !fresh
                && active.native_thread_ref.is_some()
                && plan.as_ref().is_some_and(|plan| {
                    plan.instance_changed && plan.transition == SwitchTransition::RestartAndResume
                })
        });
        let told = match (fresh, resumed) {
            (true, _) => SwitchHandoffs::default(),
            // The next instance reads the same native conversation.
            (false, Some(active)) => {
                thread.status = active.status;
                thread.native_thread_ref = active.native_thread_ref.clone();
                thread.native_conversation_head_ref = active.native_conversation_head_ref.clone();
                thread.native_metadata = active.native_metadata.clone();
                SwitchHandoffs::default()
            }
            (false, None) => {
                let from = active.as_ref();
                self.told(&records, &next, &thread, from, boundary, &adapter)
                    .await?
            }
        };
        let released = plan.map(|plan| plan.releases).unwrap_or_default();
        let start = Start {
            records: &records,
            next: &next,
            thread,
            adapter,
            released: &released,
            resumed,
            told,
            detached: &detached,
            superseded: superseded.as_ref(),
            selection_changed,
            ended,
        };
        self.commit(start).await?;
        Ok(Outcome::Started)
    }

    /// The agent's conversation the run goes to, or a new one.
    async fn provider_thread(
        &self,
        records: &ThreadRecords,
        next: &Next,
        active: Option<&ProviderThread>,
        boundary: u64,
        adapter: &Arc<dyn ProviderAdapter>,
    ) -> Result<ProviderThread, DispatchError> {
        let (reserved, instance) = (&next.reserved, &next.run.provider_instance_id);
        let on_instance = reserved.provider_instance_id == *instance;
        // Read now: another agent may have compacted since the run was queued.
        let compactions = self.compactions(records).await?;
        let retired = rules::provider_threads_retired_by_compaction(records, &compactions);
        // A run queued before a fresh one started names the conversation that
        // one left behind.
        let follows_latest = !next.is_fresh()
            && (rules::follows_current_conversation(Some(&next.message))
                || !on_instance
                || rules::provider_thread_predates_boundary(reserved, boundary)
                || retired.contains(&&reserved.id));
        let target = if follows_latest {
            let active = active.filter(|active| {
                active.provider_instance_id == *instance
                    && !rules::provider_thread_predates_boundary(active, boundary)
            });
            active.or_else(|| {
                let id = instance.as_str();
                let roots = rules::root_provider_threads_for_provider(records, id, &retired);
                roots.first().copied()
            })
        } else if next.is_fresh()
            // The reserved row may belong to another agent, or have run since.
            && (!on_instance
                || reserved.first_run_ordinal.is_some()
                || reserved.native_thread_ref.is_some())
        {
            None
        } else {
            Some(reserved)
        };
        if let Some(target) = target {
            return Ok(target.clone());
        }
        let run_id = &next.run.id;
        // The queue reserved `pending:<run>`, which another run may have taken.
        let native = match (next.is_fresh(), on_instance) {
            (true, _) => format!("pending:{run_id}:fresh"),
            (false, true) => format!("pending:{run_id}"),
            (false, false) => format!("pending:{run_id}:{instance}"),
        };
        Ok(ProviderThread {
            id: derive::provider_thread(adapter.driver(), None, &native),
            driver: adapter.driver().clone(),
            provider_instance_id: instance.clone(),
            provider_session_id: None,
            app_thread_id: Some(records.thread.id.clone()),
            owner_node_id: None,
            native_thread_ref: None,
            native_conversation_head_ref: None,
            status: talia_contracts::OrchestrationV2ProviderThreadStatus::NotLoaded,
            first_run_ordinal: None,
            last_run_ordinal: None,
            handoff_ids: Vec::new(),
            forked_from: None,
            // Upstream leaves these keys out of a new thread.
            pending_background_tasks: Default::default(),
            context_usage: Default::default(),
            native_metadata: Default::default(),
            goal: Default::default(),
            created_at: next.now,
            updated_at: next.now,
        })
    }

    /// The compactions that may have retired a conversation: none while the
    /// thread's own ones ran on one agent
    /// (`readProviderThreadsRetiredByCompaction`).
    async fn compactions(&self, records: &ThreadRecords) -> Result<Vec<TurnItem>, DispatchError> {
        let thread_id = &records.thread.id;
        let mut instances = { records.provider_threads.iter() }
            .filter(|thread| {
                thread.app_thread_id.as_ref() == Some(thread_id) && thread.owner_node_id.is_none()
            })
            .map(|thread| &thread.provider_instance_id);
        let first = instances.next();
        if instances.all(|instance| Some(instance) == first) {
            return Ok(Vec::new());
        }
        let filter = RecordFilter {
            turn_item_types: Some(vec!["compaction"]),
            turn_item_statuses: Some(vec!["completed"]),
            ..Default::default()
        };
        let read = self.read(thread_id, &[RecordField::TurnItems], filter);
        Ok(read.await?.turn_items)
    }

    /// `sessionHasBackgroundWork`.
    async fn has_background_work(
        &self,
        session: &ProviderSession,
        threads: &[ProviderThread],
    ) -> bool {
        let live = match self.services().sessions.get() {
            Some(sessions) => sessions.get(&session.id).await,
            None => None,
        };
        let Some(live) = live else { return false };
        let shared = &session.capabilities.sessions;
        if !shared.supports_multiple_provider_threads_per_session {
            return live.has_background_work(None).await;
        }
        for thread in threads {
            if thread.provider_session_id.as_ref() == Some(&session.id)
                && live.has_background_work(Some(thread)).await
            {
                return true;
            }
        }
        false
    }

    /// Nothing may change the conversation while a rewind works on it. The run
    /// starts when that is done.
    async fn waits_for_rewind(
        &self,
        records: &ThreadRecords,
        to: &ProviderThread,
        next: &Next,
        options: &Options,
    ) -> Result<bool, DispatchError> {
        let thread = &records.thread;
        let changes = Some(&to.id) != thread.active_provider_thread_id.as_ref()
            || to.provider_instance_id != thread.model_selection.instance_id;
        let Some(rollback) = value(&thread.rollback_request_id).filter(|_| changes) else {
            return Ok(false);
        };
        let outbox = self.services().outbox.get();
        let pending = outbox.unsettled_of_command(rollback).await;
        let Some(effect) = pending.map_err(|error| projection(&thread.id, error))? else {
            return Ok(false);
        };
        let start = Arc::new(RewindStart {
            run_id: next.run.id.clone(),
            selected: options.asked.queued_run_id.is_some(),
        });
        self.rewinds().insert(thread.id.clone(), Arc::clone(&start));
        let thread_id = thread.id.clone();
        self.later(
            self.clone()
                .after_rewind(thread_id, effect, start, options.clone()),
        );
        Ok(true)
    }

    fn after_rewind(
        self,
        thread_id: ThreadId,
        effect: String,
        start: Arc<RewindStart>,
        options: Options,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            // Outside the lock, which the rewind needs.
            let outbox = self.services().outbox.get();
            let clock = self.services().env.get().clock.clone();
            let schedule = Schedule::exponential(Duration::from_millis(100)).times(3);
            let waited = talia_prims::schedule::retry(
                &schedule,
                clock.as_ref(),
                &SystemRandom,
                |_: &SinkError| true,
                || outbox.wait_settled(&effect),
            );
            // The start looks into the outbox again, so it goes ahead also
            // when the wait keeps failing (`Orchestrator.ts:3231-3236`).
            if let Err(error) = waited.await {
                let error = &error as &dyn std::error::Error;
                tracing::warn!(%thread_id, error, "could not wait for a rewind");
            }
            let dispatcher = self.services().dispatcher.get();
            let lock = dispatcher.lock_thread(&thread_id).await;
            {
                let mut rewinds = self.rewinds();
                let own = rewinds.get(&thread_id);
                // A later start may have taken over.
                if !own.is_some_and(|own| Arc::ptr_eq(own, &start)) {
                    return;
                }
                rewinds.remove(&thread_id);
            }
            if let Err(error) = self.start(&lock, options).await {
                tracing::warn!(
                    %thread_id,
                    error = &error as &dyn std::error::Error,
                    "failed to resume the queue after a rewind"
                );
            }
        })
    }

    /// `ProviderSwitchService.plan` from `current` to the run's selection.
    async fn plan_switch(
        &self,
        records: &ThreadRecords,
        current: &ModelSelection,
        run: &Run,
    ) -> Result<SwitchPlan, DispatchError> {
        let Some(handoffs) = self.services().handoffs.get() else {
            return Err(unbuilt(&run.id, "Changing the model of a thread"));
        };
        let plan = handoffs.plan_switch(records, current, &run.model_selection);
        plan.await.map_err(|error| failed_by(&run.id, error))
    }

    /// What an agent that has not seen the conversation, or not all of it, is
    /// told.
    async fn told(
        &self,
        records: &ThreadRecords,
        next: &Next,
        to: &ProviderThread,
        active: Option<&ProviderThread>,
        boundary: u64,
        adapter: &Arc<dyn ProviderAdapter>,
    ) -> Result<SwitchHandoffs, DispatchError> {
        let run = &next.run;
        let services = self.services();
        let Some(handoffs) = services.handoffs.get() else {
            return Ok(SwitchHandoffs::default());
        };
        let capabilities = adapter.capabilities().await;
        let capabilities = capabilities.map_err(|error| failed(&run.id, error))?;
        let input = SwitchHistory {
            run: HandoffRun {
                command_id: &start_command(&run.id),
                run_id: &run.id,
                node_id: &next.root_node.id,
                selection: &run.model_selection,
                capabilities: &capabilities,
                provider_thread_id: &to.id,
                created_by: next.message.created_by,
                now: next.now,
            },
            records,
            ordinal: next.ordinal * 100 - 1,
            active,
            boundary,
            needs_full: to.native_thread_ref.is_none(),
            start: SwitchStart::Queue,
        };
        let told = handoffs.switch_history(services.reads.get(), services.env.get(), input);
        told.await.map_err(|error| match error {
            HandoffError::Read(error) => projection(&records.thread.id, error),
            HandoffError::Refused(error) => failed_by(&run.id, error),
        })
    }
}

fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}

fn queued<'a>(records: &'a ThreadRecords, run_id: &RunId) -> Option<&'a Run> {
    let mut runs = records.runs.iter();
    runs.find(|run| run.id == *run_id && run.status == RunStatus::Queued)
}

fn missing_state(run: &Run) -> DispatchError {
    let why = format!("Queued run {} is missing projection state.", run.id);
    failed(&run.id, why)
}
