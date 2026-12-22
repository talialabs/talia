//! The run a wake started has ended, or was dropped unread: its tasks are
//! delivered or wait for another wake
//! (`Orchestrator.ts:18231-18517`, `RestartBackgroundNote.ts:540-621`).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2ConversationMessageRole as Role,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionDelivery as Delivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2ProviderFailureClass as FailureClass, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{DispatchError, RecordFilter, ThreadGuard};
use talia_model::*;
use talia_rules::{self as rules, TurnItemFields};

use crate::Delegation;
use crate::plan::{
    cohort, delivery_state, in_state, is_away, is_open, outstanding, wake_message_id,
};
use crate::support::{Scope, stop_reached, value};

/// How long a wake waits that failed before its prompt reached the agent, by the
/// times this happened.
const START_RETRIES: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];

struct Retry {
    tasks: HashSet<NodeId>,
    delay: Duration,
}

struct Settle<'a> {
    thread: &'a Thread,
    tasks: Vec<Subagent>,
    run: &'a Run,
    cohort: Cohort,
    states: HashMap<NodeId, DeliveryState>,
    now: Timestamp,
    leading: Vec<EventDraft>,
    delay: Option<Duration>,
}

impl Delegation {
    /// A run ended. The caller holds its thread's lock.
    pub(crate) async fn wake_ended(
        &self,
        lock: &ThreadGuard,
        run_id: &RunId,
    ) -> Result<(), DispatchError> {
        let thread_id = lock.thread_id();
        self.finalize_delivery(thread_id, run_id).await?;
        self.reopen_unread(thread_id, run_id).await
    }

    /// `finalizeDelegatedCompletionDelivery`.
    pub(crate) async fn finalize_delivery(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<(), DispatchError> {
        let records = self.records();
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..Default::default()
        };
        let mut found = { records.of(thread_id, &[RecordField::Runs], filter) }.await?;
        let Some(wake_run) = found.runs.pop() else {
            return Ok(());
        };
        let filter = RecordFilter {
            message_ids: Some(vec![wake_run.user_message_id.clone()]),
            ..Default::default()
        };
        let sent = { records.of(thread_id, &[RecordField::Messages], filter) }.await?;
        let Some(ownership) =
            { sent.messages.first() }.and_then(|message| value(&message.delegated_completion))
        else {
            return Ok(());
        };
        let filter = RecordFilter {
            run_ids: Some(vec![ownership.parent_run_id.clone()]),
            subagent_run_ids: Some(vec![ownership.parent_run_id.clone()]),
            ..Default::default()
        };
        let fields = [RecordField::Runs, RecordField::Subagents];
        let parent = records.of(thread_id, &fields, filter).await?;
        let Some(run) = parent.runs.first() else {
            return Ok(());
        };
        let Some((owed, delivery)) = cohort(run).zip(outstanding(run)).filter(|(_, delivery)| {
            delivery.message_id == wake_run.user_message_id
                && delivery.generation == ownership.generation
        }) else {
            return Ok(());
        };
        let failed = matches!(wake_run.status, RunStatus::Failed | RunStatus::Interrupted);
        let may_retry = failed
            && is_open(run)
            && !is_away(&parent.thread)
            && !stop_reached(records.reads, thread_id, run_id).await?;
        let retry = match may_retry {
            true => self.start_retry(&wake_run, &run.id, delivery).await?,
            false => None,
        };
        let mut states = HashMap::new();
        let mut reopened = false;
        for task in &parent.subagents {
            let was_sent = task.origin == Origin::AppOwned
                && delivery.task_ids.contains(&task.id)
                && delivery_state(task) == Some(DeliveryState::Claimed);
            if !was_sent {
                continue;
            }
            let retries = { retry.as_ref() }.is_some_and(|retry| retry.tasks.contains(&task.id));
            reopened |= retries;
            let state = match retries || wake_run.status == RunStatus::Cancelled {
                true => DeliveryState::Pending,
                false => DeliveryState::Delivered,
            };
            states.insert(task.id.clone(), state);
        }
        self.settle_tasks(Settle {
            thread: &parent.thread,
            run,
            cohort: Cohort {
                delivery: None,
                ..owed.clone()
            },
            states,
            now: records.env.now(),
            leading: Vec::new(),
            delay: retry.filter(|_| reopened).map(|retry| retry.delay),
            tasks: parent.subagents,
        })
        .await
    }

    /// `delegatedDeliveryStartRetry`: the agent never got the prompt, so asking
    /// again repeats nothing.
    async fn start_retry(
        &self,
        wake_run: &Run,
        parent_run_id: &RunId,
        delivery: &Delivery,
    ) -> Result<Option<Retry>, DispatchError> {
        let records = self.records();
        let fields = [
            RecordField::Runs,
            RecordField::Messages,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let filter = RecordFilter {
            message_roles: Some(vec!["user"]),
            turn_item_types: Some(vec!["error"]),
            turn_item_run_ids: Some(vec![Some(wake_run.id.clone())]),
            ..Default::default()
        };
        let found = { records.of(&wake_run.thread_id, &fields, filter) }.await?;
        let unsent = |run: &Run| failed_before_prompt(run, &found.provider_turns);
        // These fail the same way however often they start.
        let hopeless = rules::latest_root_provider_failure(Some(wake_run), &found.turn_items)
            .map(|failure| failure.class)
            .is_some_and(|class| {
                matches!(
                    class,
                    FailureClass::UsageLimit
                        | FailureClass::PermissionError
                        | FailureClass::ValidationError
                )
            });
        if !unsent(wake_run) || hopeless {
            return Ok(None);
        }
        let mut failures: HashMap<&NodeId, usize> = HashMap::new();
        for run in &found.runs {
            if run.ordinal > wake_run.ordinal || !unsent(run) {
                continue;
            }
            let message = { found.messages.iter() }.find(|sent| sent.id == run.user_message_id);
            let tasks = message
                .and_then(|message| value(&message.delegated_completion))
                .filter(|ownership| ownership.parent_run_id == *parent_run_id)
                .map(|ownership| ownership.task_ids.iter().collect::<HashSet<_>>());
            for task in tasks.into_iter().flatten() {
                *failures.entry(task).or_default() += 1;
            }
        }
        let mut retry = Retry {
            tasks: HashSet::new(),
            delay: Duration::ZERO,
        };
        for task in &delivery.task_ids {
            let count = failures.get(task).copied().unwrap_or_default();
            let delay = count
                .checked_sub(1)
                .and_then(|index| START_RETRIES.get(index));
            if let Some(delay) = delay {
                retry.tasks.insert(task.clone());
                retry.delay = retry.delay.max(*delay);
            }
        }
        Ok((!retry.tasks.is_empty()).then_some(retry))
    }

    /// An agent can queue a wake that came during its turn and drop it unread
    /// after it was accepted. Its tasks wait for another wake
    /// (`reopenUnreadDelegatedSteers`). Stop drops wakes on purpose.
    async fn reopen_unread(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<(), DispatchError> {
        let records = self.records();
        let filter = RecordFilter {
            message_run_ids: Some(vec![run_id.clone()]),
            ..Default::default()
        };
        let mut found = { records.of(thread_id, &[RecordField::Messages], filter) }.await?;
        found.messages.retain(|message| {
            message.role == Role::User && value(&message.delegated_completion).is_some()
        });
        if found.messages.is_empty() {
            return Ok(());
        }
        let filter = RecordFilter {
            turn_item_types: Some(vec!["notification"]),
            turn_item_statuses: Some(vec!["pending", "cancelled"]),
            turn_item_run_ids: Some(vec![Some(run_id.clone())]),
            ..Default::default()
        };
        let items = { records.of(thread_id, &[RecordField::TurnItems], filter) }.await?;
        let unread: Vec<_> = { found.messages.iter() }
            .filter_map(|message| {
                let own = derive::user_turn_item(&message.id);
                let item = { items.turn_items.iter() }.find(|item| *item.id() == own)?;
                Some((message, item, value(&message.delegated_completion)?))
            })
            .collect();
        if unread.is_empty() || stop_reached(records.reads, thread_id, run_id).await? {
            return Ok(());
        }
        let mut parents: Vec<&RunId> = Vec::new();
        for (_, _, ownership) in &unread {
            if !parents.contains(&&ownership.parent_run_id) {
                parents.push(&ownership.parent_run_id);
            }
        }
        for parent_run_id in parents {
            let filter = RecordFilter {
                run_ids: Some(vec![parent_run_id.clone()]),
                subagent_run_ids: Some(vec![parent_run_id.clone()]),
                ..Default::default()
            };
            let fields = [RecordField::Runs, RecordField::Subagents];
            let parent = records.of(thread_id, &fields, filter).await?;
            let Some(run) = parent.runs.first().filter(|run| is_open(run)) else {
                continue;
            };
            let out = outstanding(run).map(|delivery| &delivery.message_id);
            let own = { unread.iter() }.filter(|(.., owner)| owner.parent_run_id == *parent_run_id);
            // A wake that was not accepted is still the one that is out.
            let (waiting, accepted): (Vec<_>, Vec<_>) =
                own.partition(|(message, ..)| out == Some(&message.id));
            if !waiting.is_empty() {
                self.offer(thread_id, parent_run_id, None).await?;
            }
            let Some(owed) = cohort(run).filter(|_| !accepted.is_empty()) else {
                continue;
            };
            let named: HashSet<&NodeId> = { accepted.iter() }
                .flat_map(|(_, _, owner)| owner.task_ids.iter())
                .collect();
            let states: HashMap<_, _> = { parent.subagents.iter() }
                .filter(|task| {
                    task.origin == Origin::AppOwned
                        && named.contains(&task.id)
                        && delivery_state(task) == Some(DeliveryState::Delivered)
                })
                .map(|task| (task.id.clone(), DeliveryState::Pending))
                .collect();
            let now = records.env.now();
            // The mark says that the dropped wake was handed to a new one, so it
            // is reopened only once. It is written with the tasks.
            let marks = accepted.iter().filter_map(|(_, item, _)| {
                let TurnItem::Notification(item) = item else {
                    return None;
                };
                let mut scope = Scope::of_run(run, now);
                scope.run_id = Some(run_id.clone());
                scope.node_id = item.node_id.clone();
                let mut item = item.clone();
                item.status = ItemStatus::Interrupted;
                item.completed_at = Some(now);
                item.updated_at = now;
                let item = TurnItem::Notification(item);
                Some(scope.draft(EventBody::TurnItemUpdated(Box::new(item))))
            });
            let leading: Vec<EventDraft> = marks.collect();
            if states.is_empty() {
                self.write(thread_id, leading, false).await?;
                continue;
            }
            self.settle_tasks(Settle {
                thread: &parent.thread,
                run,
                cohort: owed.clone(),
                states,
                now,
                leading,
                delay: None,
                tasks: parent.subagents,
            })
            .await?;
        }
        Ok(())
    }

    /// Writes how the tasks stand and, when no wake is out, makes one for those
    /// that wait (`settleDelegatedCompletionTasks`).
    async fn settle_tasks(&self, settle: Settle<'_>) -> Result<(), DispatchError> {
        let Settle {
            thread,
            run,
            mut cohort,
            mut states,
            now,
            ..
        } = settle;
        let is_waiting = |task: &&Subagent| {
            let state = delivery_state(task);
            task.origin == Origin::AppOwned
                && rules::is_terminal_delegated_task_status(task.status)
                && (state == Some(DeliveryState::Pending)
                    || states.get(&task.id) == Some(&DeliveryState::Pending))
        };
        let waiting: Vec<NodeId> = { settle.tasks.iter() }
            .filter(is_waiting)
            .map(|task| task.id.clone())
            .collect();
        let is_open = cohort.disposition
            == talia_contracts::OrchestrationV2DelegatedCompletionCohortDisposition::Open;
        let makes_wake =
            cohort.delivery.is_none() && is_open && !is_away(thread) && !waiting.is_empty();
        if makes_wake {
            for task in &waiting {
                states.insert(task.clone(), DeliveryState::Claimed);
            }
            cohort.delivery = Some(Delivery {
                generation: cohort.next_generation,
                message_id: wake_message_id(&self.records(), &thread.id).await?,
                task_ids: waiting,
            });
            cohort.next_generation += 1;
        }
        let mut events = settle.leading;
        for task in settle.tasks {
            let Some(state) = states.get(&task.id) else {
                continue;
            };
            let task = Subagent {
                completion_delivery: in_state(*state),
                updated_at: now,
                ..task
            };
            let scope = Scope::of_task(&task, now);
            events.push(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
        }
        let updated = Run {
            delegated_completion: Some(Some(cohort)),
            ..run.clone()
        };
        let scope = Scope::of_run(run, now);
        events.push(scope.draft(EventBody::RunUpdated(Box::new(updated))));
        self.write(&thread.id, events, false).await?;
        match makes_wake {
            true => self.offer(&thread.id, &run.id, settle.delay).await,
            false => Ok(()),
        }
    }
}

/// `delegatedDeliveryFailedBeforePrompt`.
fn failed_before_prompt(run: &Run, turns: &[ProviderTurn]) -> bool {
    let mut own = { turns.iter() }.filter(|turn| turn.run_attempt_id == run.active_attempt_id);
    match run.status {
        RunStatus::Failed => !own.any(rules::is_delivered_provider_turn),
        RunStatus::Interrupted => own.any(|turn| !rules::is_delivered_provider_turn(turn)),
        _ => false,
    }
}
