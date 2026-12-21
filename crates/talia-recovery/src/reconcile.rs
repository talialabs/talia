//! What has to be written so that a thread shows no work a dead process did
//! (`reconcileProjection`, `ProviderRuntimeRecoveryService.ts:259-1160`). The
//! events come in upstream's order.

use std::collections::{HashMap, HashSet};

use talia_contracts::lit;
use talia_kernel::{EffectRequest, EffectStatus, Env, PendingEffect, RecordFilter};
use talia_model::*;
use talia_rules::{
    is_buffered_provider_notification, is_unread_steer, never_started,
    queued_runs_in_delivery_order,
};

use crate::continuation::{is_blocked, run_to_continue, stop_requested};
use crate::items::*;
use crate::names::*;
use crate::narrow::{is_live, is_user_input};
use crate::work::*;
use crate::{Operation, Recovery, RecoveryError, Trigger};

const MAX_RESENDS: usize = 3;
/// A planned restart is over within a minute. An older resend comes from an
/// ordinary stop, and then the user looks at the prompt first.
const MAX_USER_RESEND_AGE_MS: i64 = 5 * 60 * 1_000;

/// What recovery writes about one thread.
pub(crate) struct Decision {
    pub command_id: CommandId,
    pub now: Timestamp,
    /// Why the work ended, also the reason on cancelled effects.
    pub detail: String,
    pub events: Vec<Event>,
    pub effects: Vec<PendingEffect>,
    /// To be stored after the outbox was cleaned up, which would cancel them.
    pub resends: Vec<PendingEffect>,
    pub terminalized_runs: usize,
    pub stopped_sessions: usize,
    pub closed_requests: usize,
}

struct Events<'a> {
    env: &'a Env,
    thread_id: ThreadId,
    now: Timestamp,
    all: Vec<Event>,
}

impl Events<'_> {
    fn draft(&self, body: EventBody) -> EventDraft {
        EventDraft::new(self.thread_id.clone(), self.now, body)
    }

    fn of_run(&self, run: &Run, body: EventBody) -> EventDraft {
        let draft = self.draft(body).run(run.id.clone());
        draft.instance(run.provider_instance_id.clone())
    }

    fn push(&mut self, draft: EventDraft) {
        self.all.push(draft.with_id(self.env.event_id()));
    }

    fn wrote_node(&self, id: &NodeId) -> bool {
        self.wrote(|body| matches!(body, EventBody::NodeUpdated(node) if &node.id == id))
    }

    fn wrote_item(&self, id: &TurnItemId) -> bool {
        self.wrote(|body| matches!(body, EventBody::TurnItemUpdated(item) if head(item).id == id))
    }

    fn wrote(&self, is: impl Fn(&EventBody) -> bool) -> bool {
        self.all.iter().any(|event| is(&event.body))
    }
}

fn node_body(node: &Node, status: NodeStatus, completed_at: Timestamp) -> EventBody {
    EventBody::NodeUpdated(Box::new(Node {
        status,
        completed_at: Some(completed_at),
        ..node.clone()
    }))
}

fn turn_body(turn: &ProviderTurn, now: Timestamp) -> EventBody {
    EventBody::ProviderTurnUpdated(Box::new(ProviderTurn {
        status: TurnStatus::Cancelled,
        completed_at: Some(now),
        ..turn.clone()
    }))
}

fn item_body(item: TurnItem) -> EventBody {
    EventBody::TurnItemUpdated(Box::new(item))
}

fn is_nonterminal(run: &Run) -> bool {
    matches!(
        run.status,
        RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting
    )
}

/// The background work that was lost, by the provider thread that waited for it.
#[derive(Default)]
struct LostWork {
    by_thread: Vec<(ProviderThreadId, Vec<Work>)>,
    native_ids: HashSet<String>,
}

impl LostWork {
    fn add(&mut self, provider_thread_id: Option<&ProviderThreadId>, work: Option<Work>) {
        let (Some(id), Some(work)) = (provider_thread_id, work) else {
            return;
        };
        match self.by_thread.iter_mut().find(|(known, _)| known == id) {
            Some((_, list)) => list.push(work),
            None => self.by_thread.push((id.clone(), vec![work])),
        }
    }

    fn add_item(&mut self, records: &ThreadRecords, item: &TurnItem) {
        if !can_run_in_background(item) {
            return;
        }
        let of = head(item);
        let awaiting = awaiting_provider_thread(item, &records.runs);
        let find = |id: Option<&ProviderThreadId>| {
            let mut threads = records.provider_threads.iter();
            threads.find(|thread| Some(&thread.id) == id)
        };
        let own = (of.provider_thread_id != awaiting)
            .then(|| find(of.provider_thread_id))
            .flatten();
        let resume_id =
            own.and_then(|thread| thread.native_thread_ref.as_ref()?.native_id.as_deref());
        let Some(mut work) = cancelled_item_work(item, resume_id) else {
            return;
        };
        // The agent's own list has this shell too, by its own id or the item's:
        // it is recorded once and stays awaited.
        let listed = match (item, of.native_id) {
            (TurnItem::CommandExecution(_), Some(native_id)) => find(awaiting).and_then(|thread| {
                let mut tasks = thread.pending_background_tasks.iter().map(roster_task);
                tasks.find(|t| t.task_id == native_id || t.native_item_id == Some(native_id))
            }),
            _ => None,
        };
        if listed.as_ref().is_some_and(|task| task.awaited) {
            work.awaited = Some(Some(lit::True));
        }
        self.add(awaiting, Some(work));
        self.native_ids.extend(of.native_id.map(str::to_owned));
        self.native_ids
            .extend(listed.map(|task| task.task_id.to_owned()));
    }

    fn add_listed_tasks(&mut self, thread: &ProviderThread) {
        for task in thread.pending_background_tasks.iter().map(roster_task) {
            // A subagent recorded already covers the shells it started.
            if self.native_ids.contains(task.task_id)
                || task
                    .parent_task_id
                    .is_some_and(|id| self.native_ids.contains(id))
            {
                continue;
            }
            self.native_ids.insert(task.task_id.to_owned());
            self.add(Some(&thread.id), cancelled_roster_work(&task));
        }
    }
}

/// `resolveStaleBackgroundItemProviderInstanceId`
fn instance_of(item: &TurnItem, records: &ThreadRecords) -> ProviderInstanceId {
    let of = head(item);
    if let Some(run) = records.runs.iter().find(|run| Some(&run.id) == of.run_id) {
        return run.provider_instance_id.clone();
    }
    if let TurnItem::Subagent(task) = item {
        return task.provider_instance_id.clone();
    }
    let mut threads = records.provider_threads.iter();
    let own = threads.find(|thread| Some(&thread.id) == of.provider_thread_id);
    own.or(records.provider_threads.first())
        .map_or(&records.thread.provider_instance_id, |thread| {
            &thread.provider_instance_id
        })
        .clone()
}

impl Recovery {
    /// A run is stored as running before the agent has taken the prompt; only a
    /// provider turn proves that it did. The others count as never started
    /// (`rewindUnacceptedRuns`).
    pub(crate) async fn rewind_unaccepted_runs(
        &self,
        mut records: ThreadRecords,
    ) -> Result<ThreadRecords, RecoveryError> {
        let claimed = records.runs.iter().filter(|run| {
            run.status == RunStatus::Running
                || (run.status == RunStatus::Starting && run.started_at.is_some())
        });
        let mut run_of: HashMap<RunAttemptId, RunId> = claimed
            .filter_map(|run| Some((run.active_attempt_id.clone()?, run.id.clone())))
            .collect();
        let mut unaccepted: HashSet<RunId> = run_of.values().cloned().collect();
        let accept = |unaccepted: &mut HashSet<RunId>,
                      run_of: &HashMap<RunAttemptId, RunId>,
                      turns: &[ProviderTurn]| {
            let attempts = turns.iter().filter_map(|turn| turn.run_attempt_id.as_ref());
            for run in attempts.filter_map(|attempt| run_of.get(attempt)) {
                unaccepted.remove(run);
            }
        };
        accept(&mut unaccepted, &run_of, &records.provider_turns);
        if unaccepted.is_empty() {
            return Ok(records);
        }
        for attempt in &records.attempts {
            if unaccepted.contains(&attempt.run_id) {
                run_of.insert(attempt.id.clone(), attempt.run_id.clone());
            }
        }
        // Ended turns are not among the records, such as one a steer replaced.
        let mut attempt_ids: Vec<RunAttemptId> = run_of
            .iter()
            .filter(|(_, run)| unaccepted.contains(*run))
            .map(|(attempt, _)| attempt.clone())
            .collect();
        attempt_ids.sort();
        let filter = RecordFilter {
            provider_turn_attempt_ids: Some(attempt_ids),
            ..RecordFilter::default()
        };
        let read = self
            .read(&records.thread.id, RecordField::ProviderTurns, filter)
            .await?;
        accept(&mut unaccepted, &run_of, &read.provider_turns);
        for run in &mut records.runs {
            if unaccepted.contains(&run.id) {
                run.status = RunStatus::Starting;
                run.started_at = None;
            }
        }
        Ok(records)
    }

    /// A waiting run whose checkpoint is still to be captured ends when that
    /// effect is repeated.
    async fn ends_by_itself(&self, run: &Run, thread_id: &ThreadId) -> Result<bool, RecoveryError> {
        if run.status != RunStatus::Waiting {
            return Ok(false);
        }
        let command = format!("command:effect:checkpoint.capture:{}", run.id);
        let effects = self.effects_of(&command, thread_id).await?;
        Ok(effects.iter().any(|effect| {
            matches!(effect.status, EffectStatus::Pending | EffectStatus::Running)
                && matches!(&effect.request, EffectRequest::CheckpointCapture { run_id, .. }
                    if run_id == &run.id)
        }))
    }

    async fn user_messages_of(
        &self,
        thread_id: &ThreadId,
        runs: Vec<Option<RunId>>,
    ) -> Result<Vec<TurnItem>, RecoveryError> {
        if runs.is_empty() {
            return Ok(Vec::new());
        }
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message"]),
            turn_item_run_ids: Some(runs),
            ..RecordFilter::default()
        };
        let read = self.read(thread_id, RecordField::TurnItems, filter).await?;
        Ok(read.turn_items)
    }

    /// `stopped` has the sessions this pass stopped for earlier threads.
    #[allow(
        clippy::too_many_lines,
        reason = "one ordered list of events, as upstream"
    )]
    pub(crate) async fn decide(
        &self,
        stored: ThreadRecords,
        trigger: Trigger,
        continues: bool,
        stopped: &HashMap<ProviderSessionId, ProviderSession>,
    ) -> Result<Decision, RecoveryError> {
        let now = self.env.now();
        let only_run_never_ran = matches!(stored.runs.as_slice(), [run]
            if run.status == RunStatus::Starting && run.started_at.is_none());
        let records = self.rewind_unaccepted_runs(stored).await?;
        let thread = &records.thread;
        let mut runs: Vec<&Run> = Vec::new();
        for run in records.runs.iter().filter(|run| is_nonterminal(run)) {
            if !self.ends_by_itself(run, &thread.id).await? {
                runs.push(run);
            }
        }

        // Questions the user can still answer, by an ordinary message.
        let pending: Vec<&RuntimeRequest> = {
            let requests = records.runtime_requests.iter();
            requests
                .filter(|request| request.status == RequestStatus::Pending)
                .collect()
        };
        let mut cards = HashMap::new();
        for item in &records.turn_items {
            if let TurnItem::UserInputRequest(card) = item {
                cards.insert(&card.request_id, card);
            }
        }
        let card_of = |request: &RuntimeRequest| {
            let card = cards.get(&request.id);
            card.filter(|card| card.node_id.as_ref() == Some(&request.node_id))
        };
        let is_native_subagent_thread = thread.lineage.relationship_to_parent
            == Some(Relationship::Subagent)
            && thread.creation_source == CreationSource::Provider;
        let becomes_message = |request: &RuntimeRequest| {
            is_user_input(&request.kind)
                && matches!(request.response_capability, ResponseCapability::Live(_))
                && card_of(request).is_some_and(|card| !card.questions.is_empty())
                && !is_native_subagent_thread
        };
        let is_message = |request: &RuntimeRequest| {
            matches!(request.response_capability, ResponseCapability::Message(_))
                && (!is_user_input(&request.kind) || card_of(request).is_some())
        };
        let (questions, other): (Vec<&RuntimeRequest>, Vec<&RuntimeRequest>) = pending
            .iter()
            .copied()
            .partition(|request| becomes_message(request));
        let (messages, requests): (Vec<&RuntimeRequest>, Vec<&RuntimeRequest>) =
            other.into_iter().partition(|request| is_message(request));
        let question_nodes: HashSet<&NodeId> = questions
            .iter()
            .chain(&messages)
            .map(|request| &request.node_id)
            .collect();
        // The child's thread settles these.
        let delegations: HashSet<&NodeId> = {
            let tasks = records.subagents.iter();
            let tasks = tasks
                .filter(|task| is_delegation(task))
                .map(|task| &task.id);
            let items = records.turn_items.iter().filter_map(|item| match item {
                TurnItem::Subagent(task) if is_delegation_item(item) => Some(&task.subagent_id),
                _ => None,
            });
            tasks.chain(items).collect()
        };

        let detail = format!(
            "Cancelled because the server {} before the provider work completed.",
            trigger.happened()
        );
        let command_id = command_id(&format!(
            "command:runtime-reconcile:{}:{}:{now}",
            trigger.name(),
            thread.id
        ));
        let mut events = Events {
            env: &self.env,
            thread_id: thread.id.clone(),
            now,
            all: Vec::new(),
        };
        let mut lost = LostWork::default();

        // Messages the agent never got: sent again, or held for the user.
        let unstarted: Vec<&Run> = {
            let never_got_there = |run: &&&Run| {
                let turns = &records.provider_turns;
                run.status == RunStatus::Starting
                    && never_started(run)
                    && !turns
                        .iter()
                        .any(|t| t.run_attempt_id == run.active_attempt_id)
                    && !pending.iter().any(|request| {
                        let of_run = |node: &Node| {
                            node.id == request.node_id && node.run_id.as_ref() == Some(&run.id)
                        };
                        records.nodes.iter().any(of_run)
                    })
            };
            runs.iter().filter(never_got_there).copied().collect()
        };
        let queued: Vec<&Run> = {
            let queued = records.runs.iter();
            queued
                .filter(|run| run.status == RunStatus::Queued)
                .collect()
        };
        let queued_messages: Vec<Message> = if unstarted.is_empty() && queued.is_empty() {
            Vec::new()
        } else {
            let ids = unstarted.iter().chain(&queued);
            let filter = RecordFilter {
                message_ids: Some(ids.map(|run| run.user_message_id.clone()).collect()),
                ..RecordFilter::default()
            };
            let read = self.read(&thread.id, RecordField::Messages, filter).await?;
            read.messages
        };
        let message_of = |run: &Run| {
            let mut messages = queued_messages.iter();
            messages.find(|message| message.id == run.user_message_id)
        };
        let is_from_the_user = |run: &Run| {
            message_of(run).is_some_and(|message| {
                message.created_by == Actor::User
                    && message
                        .scheduled_task_id
                        .as_ref()
                        .is_none_or(Option::is_none)
                    && message.notification.as_ref().is_none_or(Option::is_none)
                    && message
                        .delegated_completion
                        .as_ref()
                        .is_none_or(Option::is_none)
            })
        };
        let mut resent: Vec<&Run> = Vec::new();
        let mut resends = Vec::new();
        for run in unstarted.iter().copied().filter(|_| continues) {
            let from_the_user = is_from_the_user(run);
            let may_resend = if from_the_user {
                // Only the first message of a thread.
                run.ordinal == 1
                    && only_run_never_ran
                    && run.queue_held != Some(Some(true))
                    && pending.is_empty()
            } else {
                // Nobody looks at a delegated, agent-sent or scheduled prompt.
                message_of(run).is_some_and(|message| {
                    message.notification.as_ref().is_none_or(Option::is_none)
                        && message
                            .delegated_completion
                            .as_ref()
                            .is_none_or(Option::is_none)
                        && (matches!(message.scheduled_task_id, Some(Some(_)))
                            || message.creation_source == CreationSource::Mcp)
                })
            };
            if !may_resend
                || is_blocked(&records, run, now, false)
                || stop_requested(self.reads.as_ref(), thread, run)
                    .await
                    .map_err(|error| Operation::ReadProjections.failed(&thread.id, error))?
            {
                continue;
            }
            let resend_command = format!("command:restart-resend:{}", run.id);
            let earlier = self.effects_of(&resend_command, &thread.id).await?;
            // An orderly stop leaves a resend nobody claimed. Without one the
            // process died, and the user decides about their prompt.
            let left_by_stop = earlier.iter().any(|effect| {
                effect.status == EffectStatus::Pending
                    && effect.attempts == 0
                    && now.epoch_millis() - effect.created_at.epoch_millis()
                        <= MAX_USER_RESEND_AGE_MS
            });
            if trigger == Trigger::Startup && from_the_user && !left_by_stop {
                continue;
            }
            // Otherwise a prompt that crashes the server is sent forever.
            if earlier.iter().filter(|effect| effect.attempts > 0).count() >= MAX_RESENDS {
                tracing::warn!(thread_id = %thread.id, run_id = %run.id,
                    "Not resending a prompt that restarts cut too many times");
                continue;
            }
            resent.push(run);
            resends.push(PendingEffect {
                id: format!("effect:restart-resend:{}:{command_id}", run.id),
                command_id: crate::reconcile::command_id(&resend_command),
                thread_id: thread.id.clone(),
                request: EffectRequest::TurnStart {
                    run_id: run.id.clone(),
                },
                available_at: None,
            });
        }
        for run in &resent {
            let body = EventBody::RunUpdated(Box::new((*run).clone()));
            events.push(events.of_run(run, body));
        }
        let is_resent = |run: &Run| resent.iter().any(|resent| resent.id == run.id);
        let retryable: Vec<&Run> = {
            let mine = unstarted.iter().copied();
            mine.filter(|run| is_from_the_user(run) && !is_resent(run))
                .collect()
        };
        for run in retryable.iter().chain(&resent) {
            for attempt in &records.attempts {
                if Some(&attempt.id) == run.active_attempt_id.as_ref()
                    && attempt.status == AttemptStatus::Running
                {
                    let body = EventBody::RunAttemptUpdated(Box::new(RunAttempt {
                        status: AttemptStatus::Pending,
                        started_at: None,
                        ..attempt.clone()
                    }));
                    let draft = events.of_run(run, body);
                    events.push(draft.node(attempt.root_node_id.clone()));
                }
            }
            for node in &records.nodes {
                if Some(&node.id) == run.root_node_id.as_ref() && node.status == NodeStatus::Running
                {
                    let body = EventBody::NodeUpdated(Box::new(Node {
                        status: NodeStatus::Pending,
                        started_at: None,
                        ..node.clone()
                    }));
                    events.push(events.of_run(run, body).node(node.id.clone()));
                }
            }
        }
        let retryable_ids = retryable.iter().map(|run| Some(run.id.clone())).collect();
        for item in self.user_messages_of(&thread.id, retryable_ids).await? {
            let TurnItem::UserMessage(mut item) = item else {
                continue;
            };
            // Of all runs, as upstream: any retryable message's item.
            let mut waiting = unstarted.iter().chain(&queued);
            if !waiting.any(|run| run.user_message_id == item.message_id && is_from_the_user(run)) {
                continue;
            }
            item.input_intent = InputIntent::QueuedTurn;
            item.status = ItemStatus::Pending;
            item.started_at = None;
            item.completed_at = None;
            item.updated_at = now;
            let run_id = item.run_id.clone();
            let mut draft = events.draft(item_body(TurnItem::UserMessage(item)));
            draft.run_id = run_id;
            events.push(draft);
        }
        let is_kept = |run: &Run| {
            let mut kept = retryable.iter().chain(&resent);
            kept.any(|kept| kept.id == run.id)
        };
        runs.retain(|run| !is_kept(run));

        // The queue waits until the user lets it go on.
        let queue = {
            let mut queue = ThreadRecords::of(thread.clone());
            queue.runs = queued.iter().map(|run| (*run).clone()).collect();
            queue.messages.clone_from(&queued_messages);
            queue
        };
        let in_order: Vec<&Run> = {
            let ordered = queued_runs_in_delivery_order(&queue);
            let ordered = ordered.iter().filter_map(|run| {
                let mut stored = queued.iter().copied();
                stored.find(|stored| stored.id == run.id)
            });
            retryable.iter().copied().chain(ordered).collect()
        };
        for (position, run) in (1..).zip(in_order) {
            if message_of(run).is_some_and(is_buffered_provider_notification) {
                runs.push(run);
                continue;
            }
            if run.queue_held == Some(Some(true)) && retryable.is_empty() {
                continue;
            }
            let mut held = run.clone();
            held.status = RunStatus::Queued;
            held.queue_held = Some(Some(true));
            if !retryable.is_empty() {
                held.queue_position = Some(Some(position));
            }
            events.push(events.of_run(run, EventBody::RunUpdated(Box::new(held))));
        }

        // A continuation after a usage limit that was not sent yet: the worker
        // sends it again under a new request id.
        let unsent_resumes: HashSet<&RunId> = {
            let resumes = runs.iter().filter(|run| {
                run.started_at.is_none()
                    && matches!(run.usage_limit_continuation_of_run_id, Some(Some(_)))
            });
            resumes.map(|run| &run.id).collect()
        };
        if let Some(Some(limit)) = &thread.limit_recovery
            && limit.auto_resume
            && !unsent_resumes.is_empty()
        {
            let mut thread = thread.clone();
            let mut limit = limit.clone();
            limit.request_id = Some(Some(command_id.clone()));
            thread.limit_recovery = Some(Some(limit));
            thread.updated_at = now;
            let body = EventBody::ThreadMetadataUpdated(Box::new(thread));
            events.push(events.draft(body));
        }
        let resume_ids = runs.iter().filter(|run| unsent_resumes.contains(&run.id));
        let resume_ids = resume_ids.map(|run| Some(run.id.clone())).collect();
        let resume_prompts = self.user_messages_of(&thread.id, resume_ids).await?;
        for item in &resume_prompts {
            let TurnItem::UserMessage(item) = item else {
                continue;
            };
            let mut item = item.clone();
            if item.status.is_open() {
                item.status = ItemStatus::Cancelled;
                item.completed_at = Some(now);
            }
            item.input_intent = InputIntent::QueuedTurn;
            item.updated_at = now;
            let run_id = item.run_id.clone();
            let mut draft = events.draft(item_body(TurnItem::UserMessage(item)));
            draft.run_id = run_id;
            events.push(draft);
        }

        for request in &questions {
            let mut question = (*request).clone();
            question.response_capability = message_capability();
            let node = question.node_id.clone();
            let body = EventBody::RuntimeRequestUpdated(Box::new(question));
            events.push(events.draft(body).node(node));
        }
        for request in &requests {
            let mut request = (*request).clone();
            request.status = match trigger {
                Trigger::Startup => RequestStatus::Expired,
                Trigger::Shutdown => RequestStatus::Cancelled,
            };
            request.response_capability = not_resumable(format!(
                "The server {} before this runtime request was resolved.",
                trigger.happened()
            ));
            request.resolved_at = Some(now);
            let node = request.node_id.clone();
            let body = EventBody::RuntimeRequestUpdated(Box::new(request));
            events.push(events.draft(body).node(node));
        }

        for run in &runs {
            end_run(
                &records,
                run,
                &question_nodes,
                &delegations,
                &resume_prompts,
                &mut events,
                &mut lost,
            );
            // These left no turn behind that needs an explanation.
            if run.status == RunStatus::Queued || unsent_resumes.contains(&run.id) {
                continue;
            }
            let mut draft = events.of_run(run, item_body(notice(run, trigger, &detail, now)));
            draft.node_id.clone_from(&run.root_node_id);
            events.push(draft);
        }
        // The wait of a delegated task ends with the turn, so its result has to
        // wake the parent.
        for task in &records.subagents {
            let Some(run_id) = task.run_id.as_ref() else {
                continue;
            };
            if task.origin == SubagentOrigin::AppOwned
                && runs.iter().any(|run| &run.id == run_id)
                && task.completion_wake == Some(Some(CompletionWake::SettledOnly))
                && task.status.is_open()
            {
                let body = EventBody::SubagentUpdated(Box::new(Subagent {
                    completion_wake: Some(Some(CompletionWake::Always)),
                    updated_at: now,
                    ..task.clone()
                }));
                events.push(of_subagent(&events, task, body));
            }
        }

        // The rest belongs to no run that ends here: leftovers.
        let cut = events.all.len();
        end_stale_items(&records, &runs, &mut events, &mut lost);
        for task in &records.subagents {
            end_native_subagent(&records, task, &mut events);
        }
        end_runless_root_turns(&records, &mut events);
        for provider_thread in &records.provider_threads {
            let active = provider_thread.status == ProviderThreadStatus::Active;
            if !active && provider_thread.pending_background_tasks.is_empty() {
                continue;
            }
            if provider_thread.owner_node_id.is_none() {
                lost.add_listed_tasks(provider_thread);
            }
            let mut idle = provider_thread.clone();
            if active {
                idle.status = ProviderThreadStatus::Idle;
            }
            idle.pending_background_tasks.clear();
            idle.updated_at = now;
            let body = EventBody::ProviderThreadUpdated(Box::new(idle));
            let mut draft = events.draft(body);
            draft.driver = Some(provider_thread.driver.clone());
            draft.provider_instance_id = Some(provider_thread.provider_instance_id.clone());
            events.push(draft);
        }
        for session in &records.provider_sessions {
            let failed = session.status == SessionStatus::Error;
            if !is_live(session) && !(failed && !session.extension_statuses.is_empty()) {
                continue;
            }
            let mut stopped = session.clone();
            stopped.extension_statuses.clear();
            stopped.updated_at = now;
            if !failed {
                stopped.status = SessionStatus::Stopped;
                stopped.last_error = None;
            }
            let body = EventBody::ProviderSessionUpdated(Box::new(stopped));
            let mut draft = events.draft(body);
            draft.driver = Some(session.driver.clone());
            draft.provider_instance_id = Some(session.provider_instance_id.clone());
            events.push(draft);
        }
        for (provider_thread_id, work) in lost.by_thread {
            let Some(run) = latest_started_run_on(&records.runs, &provider_thread_id) else {
                continue;
            };
            let earlier = run.restart_cancelled_background_work.as_ref();
            let earlier = earlier.and_then(Option::as_deref).unwrap_or_default();
            let body = RunBackgroundWorkCancelled {
                run_id: run.id.clone(),
                restart_cancelled_background_work: merged(earlier, work),
            };
            let body = EventBody::RunBackgroundWorkCancelled(Box::new(body));
            events.push(events.of_run(run, body));
        }
        for event in &mut events.all[cut..] {
            event.draft.cleanup = true;
        }

        let effects = if continues && trigger == Trigger::Startup {
            self.continuation(&records, stopped, &command_id, now)
                .await?
        } else {
            Vec::new()
        };
        Ok(Decision {
            command_id,
            now,
            detail,
            events: events.all,
            effects,
            resends,
            terminalized_runs: runs.len(),
            stopped_sessions: {
                let sessions = records.provider_sessions.iter();
                sessions.filter(|session| is_live(session)).count()
            },
            closed_requests: requests.len(),
        })
    }

    async fn continuation(
        &self,
        records: &ThreadRecords,
        stopped: &HashMap<ProviderSessionId, ProviderSession>,
        command_id: &CommandId,
        now: Timestamp,
    ) -> Result<Vec<PendingEffect>, RecoveryError> {
        // A session shared by threads stops with the first of them. The others
        // still go by what it was before.
        let mut sessions = records.provider_sessions.clone();
        for thread in &records.provider_threads {
            let id = thread.provider_session_id.as_ref();
            if let Some(session) = id.and_then(|id| stopped.get(id)) {
                sessions.retain(|known| known.id != session.id);
                sessions.push(session.clone());
            }
        }
        let Some(run) = run_to_continue(records, &sessions, now) else {
            return Ok(Vec::new());
        };
        let mut losses = 1;
        if let Some(Some(source)) = &run.restart_continuation_of_run_id
            && !matches!(run.status, RunStatus::Completed | RunStatus::Waiting)
        {
            let id = format!("effect:restart-continuation:{source}");
            let previous = self.reads.stored_effect(&id).await;
            let previous =
                previous.map_err(|e| Operation::Reconcile.failed(&records.thread.id, e))?;
            if let Some(EffectRequest::RuntimeContinue {
                process_loss_count, ..
            }) = previous.map(|effect| effect.request)
            {
                losses += process_loss_count.unwrap_or_default();
            }
        }
        Ok(vec![continuation_effect(
            &records.thread.id,
            run,
            command_id.clone(),
            losses,
        )])
    }
}

pub(crate) fn command_id(text: &str) -> CommandId {
    CommandId::new(text).expect("the id has a prefix")
}

pub(crate) fn continuation_effect(
    thread_id: &ThreadId,
    run: &Run,
    command_id: CommandId,
    process_losses: u64,
) -> PendingEffect {
    PendingEffect {
        id: format!("effect:restart-continuation:{}", run.id),
        command_id,
        thread_id: thread_id.clone(),
        request: EffectRequest::RuntimeContinue {
            source_run_id: run.id.clone(),
            process_loss_count: Some(process_losses),
            cause: None,
        },
        available_at: None,
    }
}

fn message_capability() -> ResponseCapability {
    ResponseCapability::Message(MessageCapability {
        r#type: lit::Message,
    })
}

fn not_resumable(reason: String) -> ResponseCapability {
    ResponseCapability::NotResumable(NotResumable {
        r#type: lit::NotResumable,
        reason,
    })
}

/// The line in the transcript that says why the turn ends here.
fn notice(run: &Run, trigger: Trigger, detail: &str, now: Timestamp) -> TurnItem {
    let title = match trigger {
        Trigger::Startup => "Server restarted",
        Trigger::Shutdown => "Server shut down",
    };
    TurnItem::SystemNotice(Box::new(SystemNotice {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::run_signal_turn_item(&run.id, "server-recovery"),
        thread_id: run.thread_id.clone(),
        run_id: Some(run.id.clone()),
        node_id: run.root_node_id.clone(),
        provider_thread_id: run.provider_thread_id.clone(),
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        // The log gives it its place, after the items of the run.
        ordinal: 0,
        status: ItemStatus::Completed,
        title: Some(title.into()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: lit::SystemNotice,
        message: detail.to_owned(),
        level: None,
        mcp_sign_in: None,
    }))
}

/// The run and everything open under it.
fn end_run(
    records: &ThreadRecords,
    run: &Run,
    question_nodes: &HashSet<&NodeId>,
    delegations: &HashSet<&NodeId>,
    resume_prompts: &[TurnItem],
    events: &mut Events<'_>,
    lost: &mut LostWork,
) {
    let now = events.now;
    let body = EventBody::RunUpdated(Box::new(Run {
        status: RunStatus::Cancelled,
        queue_position: Some(None),
        completed_at: Some(now),
        ..run.clone()
    }));
    events.push(events.of_run(run, body));
    let attempts = || records.attempts.iter().filter(|a| a.run_id == run.id);
    for attempt in attempts() {
        if matches!(
            attempt.status,
            AttemptStatus::Pending | AttemptStatus::Running
        ) {
            let body = EventBody::RunAttemptUpdated(Box::new(RunAttempt {
                status: AttemptStatus::Cancelled,
                completed_at: Some(now),
                ..attempt.clone()
            }));
            let draft = events.of_run(run, body);
            events.push(draft.node(attempt.root_node_id.clone()));
        }
    }
    for node in &records.nodes {
        if node.run_id.as_ref() == Some(&run.id)
            && !question_nodes.contains(&node.id)
            && !delegations.contains(&node.id)
            && node.status.is_open()
        {
            let body = node_body(node, NodeStatus::Cancelled, now);
            events.push(events.of_run(run, body).node(node.id.clone()));
        }
    }
    for turn in &records.provider_turns {
        let of_run = |id: &RunAttemptId| attempts().any(|attempt| &attempt.id == id);
        if turn.run_attempt_id.as_ref().is_some_and(of_run) && turn.status.is_open() {
            let draft = events.of_run(run, turn_body(turn, now));
            events.push(draft.node(turn.node_id.clone()));
        }
    }
    for message in &records.messages {
        if message.run_id.as_ref() == Some(&run.id) && message.streaming {
            let mut ended = message.clone();
            ended.streaming = false;
            ended.updated_at = now;
            let mut draft = events.of_run(run, EventBody::MessageUpdated(Box::new(ended)));
            draft.node_id.clone_from(&message.node_id);
            events.push(draft);
        }
    }
    for item in &records.turn_items {
        let of = head(item);
        let is_resume_prompt = resume_prompts.iter().any(|prompt| head(prompt).id == of.id);
        // A card of these kinds waits for the user, not for the run, and is
        // answered by a message. A steer the agent never read is queued again.
        let waits_for_user = matches!(
            item,
            TurnItem::LinkRequest(_) | TurnItem::FeedbackRequest(_) | TurnItem::HandoffRequest(_)
        );
        if of.run_id != Some(&run.id)
            || is_resume_prompt
            || of.node_id.is_some_and(|node| question_nodes.contains(node))
            || is_delegation_item(item)
            || waits_for_user
            || is_unread_steer(item)
            || !of.status.is_open()
        {
            continue;
        }
        // A native subagent does not come back; a continuation starts it again.
        let is_native = matches!(item, TurnItem::Subagent(task)
            if task.origin == ItemOrigin::ProviderNative);
        if run.status == RunStatus::Waiting || is_native {
            lost.add_item(records, item);
        }
        let mut draft = events.of_run(run, item_body(cancelled(item.clone(), now)));
        draft.node_id = of.node_id.cloned();
        events.push(draft);
    }
}

/// Commands, tools and subagents that outlived the run that started them.
fn end_stale_items(
    records: &ThreadRecords,
    ended: &[&Run],
    events: &mut Events<'_>,
    lost: &mut LostWork,
) {
    let now = events.now;
    let mut ended_nodes = HashSet::new();
    for item in &records.turn_items {
        let of = head(item);
        if ended.iter().any(|run| Some(&run.id) == of.run_id)
            || !can_run_in_background(item)
            || !of.status.is_open()
            || is_delegation_item(item)
        {
            continue;
        }
        let instance = instance_of(item, records);
        lost.add_item(records, item);
        let mut draft = events.draft(item_body(cancelled(item.clone(), now)));
        draft.run_id = of.run_id.cloned();
        draft.node_id = of.node_id.cloned();
        draft.provider_instance_id = Some(instance.clone());
        events.push(draft);
        let mut nodes = records.nodes.iter();
        let node = nodes.find(|node| Some(&node.id) == of.node_id && node.status.is_open());
        if let Some(node) = node
            && ended_nodes.insert(&node.id)
        {
            let mut draft = events.draft(node_body(node, NodeStatus::Cancelled, now));
            draft.run_id = of.run_id.cloned();
            draft.node_id = Some(node.id.clone());
            draft.provider_instance_id = Some(instance);
            events.push(draft);
        }
    }
}

fn of_subagent(events: &Events<'_>, task: &Subagent, body: EventBody) -> EventDraft {
    let mut draft = events.draft(body);
    draft.run_id.clone_from(&task.run_id);
    draft.node_id = Some(task.id.clone());
    draft.driver = Some(task.driver.clone());
    draft.provider_instance_id = Some(task.provider_instance_id.clone());
    draft
}

/// A subagent that ran inside the agent's process, with its node and item
/// (`endOrphanedNativeSubagent`, `provider-core/src/server/subagentProjection.ts:501-600`).
fn end_native_subagent(records: &ThreadRecords, task: &Subagent, events: &mut Events<'_>) {
    if task.origin != SubagentOrigin::ProviderNative {
        return;
    }
    let now = events.now;
    let written = events
        .wrote(|body| matches!(body, EventBody::SubagentUpdated(written) if written.id == task.id));
    let parked = matches!(task.parked, Some(Some(_))) && task.status == SubagentStatus::Idle;
    if parked {
        // Settled already; only the live session could say it still waits.
        if !written {
            let body = EventBody::SubagentUpdated(Box::new(Subagent {
                parked: None,
                updated_at: now,
                ..task.clone()
            }));
            events.push(of_subagent(events, task, body));
        }
        return;
    }
    if task.status.is_open() && !written {
        let body = EventBody::SubagentUpdated(Box::new(Subagent {
            status: SubagentStatus::Cancelled,
            completed_at: Some(now),
            updated_at: now,
            ..task.clone()
        }));
        events.push(of_subagent(events, task, body));
    }
    let of_task = |body| EventDraft {
        driver: None,
        ..of_subagent(events, task, body)
    };
    let node = records.nodes.iter().find(|node| node.id == task.id);
    let node = node.filter(|node| node.status.is_open() && !events.wrote_node(&node.id));
    let node = node.map(|node| of_task(node_body(node, NodeStatus::Cancelled, now)));
    let is_its_item =
        |item: &&TurnItem| matches!(item, TurnItem::Subagent(item) if item.subagent_id == task.id);
    let item = records.turn_items.iter().find(is_its_item);
    let item = item.filter(|item| {
        let of = head(item);
        of.status.is_open() && !events.wrote_item(of.id)
    });
    let item = item.map(|item| of_task(item_body(ended(item.clone(), now))));
    for draft in [node, item].into_iter().flatten() {
        events.push(draft);
    }
}

/// The thread of a native subagent has root turns without a run
/// (`endRunlessRootTurns`, `subagentProjection.ts:602-690`).
fn end_runless_root_turns(records: &ThreadRecords, events: &mut Events<'_>) {
    let now = events.now;
    let instance = &records.thread.provider_instance_id;
    for root in &records.nodes {
        if root.kind != NodeKind::RootTurn || root.run_id.is_some() || !root.status.is_open() {
            continue;
        }
        let push = |events: &mut Events<'_>, body| {
            let draft = events.draft(body).node(root.id.clone());
            events.push(draft.instance(instance.clone()));
        };
        if !events.wrote_node(&root.id) {
            push(events, node_body(root, NodeStatus::Cancelled, now));
        }
        for item in &records.turn_items {
            let of = head(item);
            if of.node_id == Some(&root.id)
                && of.run_id.is_none()
                && of.status.is_open()
                && !events.wrote_item(of.id)
            {
                let mut item = ended(item.clone(), now);
                match &mut item {
                    TurnItem::Reasoning(item) => item.streaming = false,
                    TurnItem::AssistantMessage(item) => item.streaming = false,
                    _ => {}
                }
                push(events, item_body(item));
            }
        }
        for turn in &records.provider_turns {
            let written = events.wrote(
                |body| matches!(body, EventBody::ProviderTurnUpdated(done) if done.id == turn.id),
            );
            if turn.node_id == root.id
                && turn.run_attempt_id.is_none()
                && turn.status.is_open()
                && !written
            {
                push(events, turn_body(turn, now));
            }
        }
    }
}
