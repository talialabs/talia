//! How a parent hears of a finished task: the wake that names it, at most one at
//! a time for the tasks of one run (`planDelegatedCompletionDelivery`,
//! `Orchestrator.ts:17468`).

use talia_contracts::{
    OrchestrationV2ConversationMessageDelegatedCompletion as MessageWake,
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionDelivery as Delivery,
    OrchestrationV2DelegatedCompletionTaskDelivery as TaskDelivery,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2SubagentCompletionWake as Wake,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules::{delegated_completion_wake_detail, is_live_run};

use crate::support::{Records, Scope, value};

pub(crate) fn delivery_state(task: &Subagent) -> Option<DeliveryState> {
    value(&task.completion_delivery).map(|delivery| delivery.state)
}

/// The task's delivery in this state, with no run that observed it.
pub(crate) fn in_state(state: DeliveryState) -> Option<Option<TaskDelivery>> {
    Some(Some(TaskDelivery {
        state,
        observed_by_run_id: None,
        shared_remote_result: None,
    }))
}

pub(crate) fn cohort(run: &Run) -> Option<&Cohort> {
    value(&run.delegated_completion)
}

/// The wake that is out for the tasks of a run.
pub(crate) fn outstanding(run: &Run) -> Option<&Delivery> {
    cohort(run)?.delivery.as_ref()
}

pub(crate) fn is_open(run: &Run) -> bool {
    cohort(run).is_some_and(|cohort| cohort.disposition == Disposition::Open)
}

pub(crate) fn is_away(thread: &Thread) -> bool {
    thread.archived_at.is_some() || thread.deleted_at.is_some()
}

/// The parent's records that [`plan`] needs for one task: its run, and the
/// message, run and tasks of the wake that is out
/// (`readDelegatedCompletionPlanRecords`).
pub(crate) struct ParentRecords {
    pub run: Option<Run>,
    /// `runs`, `messages` and `subagents` of the wake.
    pub wake: ThreadRecords,
}

impl ParentRecords {
    pub async fn read(
        records: &Records<'_>,
        thread_id: &ThreadId,
        task: &Subagent,
    ) -> Result<Self, DispatchError> {
        Self::read_from(Source::Stored(records), thread_id, task).await
    }

    /// [`ParentRecords::read`] with the events of the command's own plan.
    pub async fn with_pending(
        cx: &Decide<'_>,
        thread_id: &ThreadId,
        task: &Subagent,
    ) -> Result<Self, DispatchError> {
        Self::read_from(Source::Pending(cx), thread_id, task).await
    }

    async fn read_from(
        records: Source<'_, '_>,
        thread_id: &ThreadId,
        task: &Subagent,
    ) -> Result<Self, DispatchError> {
        let filter = RecordFilter {
            run_ids: Some(task.run_id.iter().cloned().collect()),
            ..Default::default()
        };
        let mut wake = { records.of(thread_id, &[RecordField::Runs], filter) }.await?;
        let run = { wake.runs.iter() }
            .find(|run| Some(&run.id) == task.run_id.as_ref())
            .cloned();
        let Some(delivery) = run.as_ref().and_then(outstanding) else {
            return Ok(Self { run, wake });
        };
        let filter = RecordFilter {
            message_ids: Some(vec![delivery.message_id.clone()]),
            message_roles: Some(vec!["user"]),
            ..Default::default()
        };
        let messages = records.of(thread_id, &[RecordField::Messages], filter);
        wake.messages = messages.await?.messages;
        let wake_run = { wake.messages.iter() }
            .find(|message| message.id == delivery.message_id)
            .and_then(|message| message.run_id.clone());
        let mut tasks = delivery.task_ids.clone();
        tasks.push(task.id.clone());
        let filter = RecordFilter {
            run_ids: Some(wake_run.into_iter().collect()),
            subagent_ids: Some(tasks),
            ..Default::default()
        };
        let fields = [RecordField::Runs, RecordField::Subagents];
        let found = records.of(thread_id, &fields, filter).await?;
        (wake.runs, wake.subagents) = (found.runs, found.subagents);
        Ok(Self { run, wake })
    }
}

#[derive(Clone, Copy)]
enum Source<'a, 'b> {
    Stored(&'a Records<'b>),
    Pending(&'a Decide<'b>),
}

impl Source<'_, '_> {
    async fn of(
        self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, DispatchError> {
        match self {
            Source::Stored(records) => records.of(thread_id, fields, filter).await,
            Source::Pending(cx) => cx.records_with_pending(thread_id, fields, filter).await,
        }
    }
}

pub(crate) struct Planned {
    pub task: Subagent,
    pub parent_run: Option<Run>,
    pub message: Option<Message>,
    /// Someone has to send the parent its wake.
    pub offer: bool,
}

impl Planned {
    /// Only the task changes.
    pub fn unchanged(task: Subagent) -> Self {
        Self {
            task,
            parent_run: None,
            message: None,
            offer: false,
        }
    }
}

/// A message id for a wake that is not sent yet.
pub(crate) async fn wake_message_id(
    records: &Records<'_>,
    thread_id: &ThreadId,
) -> Result<MessageId, DispatchError> {
    let ordinal = records.message_count(thread_id).await? + 1;
    let uuid = records.env.uuids.v4();
    let id = talia_prims::ids::message(thread_id.as_str(), ordinal, &uuid);
    Ok(MessageId::new(id).expect("the id has a prefix"))
}

/// `updated` is the task as it ended. `task` is the task before.
pub(crate) async fn plan(
    records: &Records<'_>,
    parent: &ParentRecords,
    task: &Subagent,
    mut updated: Subagent,
    now: Timestamp,
) -> Result<Planned, DispatchError> {
    if matches!(
        delivery_state(&updated),
        Some(DeliveryState::Acknowledged | DeliveryState::Delivered | DeliveryState::Disposed)
    ) {
        return Ok(Planned::unchanged(updated));
    }
    let run = parent.run.as_ref();
    let run =
        run.filter(|run| !is_away(&parent.wake.thread) && (cohort(run).is_none() || is_open(run)));
    let Some(run) = run else {
        updated.completion_delivery = in_state(DeliveryState::Disposed);
        return Ok(Planned::unchanged(updated));
    };
    // `settled_only` relies on a wait that ends with the turn that delegated;
    // what comes later needs a wake.
    let wake = value(&task.completion_wake).copied();
    if wake.unwrap_or(Wake::SettledOnly) == Wake::SettledOnly && is_live_run(run) {
        return Ok(Planned::unchanged(updated));
    }

    let mut run = run.clone();
    let cohort = cohort(&run).cloned();
    let Some((cohort, delivery)) = cohort.clone().and_then(|cohort| {
        let delivery = cohort.delivery.clone()?;
        Some((cohort, delivery))
    }) else {
        let generation = cohort.as_ref().map_or(1, |cohort| cohort.next_generation);
        run.delegated_completion = Some(Some(Cohort {
            disposition: Disposition::Open,
            next_generation: generation + 1,
            delivery: Some(Delivery {
                generation,
                message_id: wake_message_id(records, &run.thread_id).await?,
                task_ids: vec![task.id.clone()],
            }),
            ..cohort.unwrap_or(NEW_COHORT)
        }));
        updated.completion_delivery = in_state(DeliveryState::Claimed);
        return Ok(Planned {
            task: updated,
            parent_run: Some(run),
            message: None,
            offer: true,
        });
    };

    let message = { parent.wake.messages.iter() }.find(|found| found.id == delivery.message_id);
    let wake_run = message.and_then(|message| message.run_id.as_ref());
    let wake_run = { parent.wake.runs.iter() }.find(|found| Some(&found.id) == wake_run);
    let is_queued = wake_run.is_some_and(|wake| {
        wake.status == RunStatus::Queued && wake.user_message_id == delivery.message_id
    });
    if wake_run.is_some() && !is_queued {
        // The end of that run sends the next wake; until then the task waits, so
        // that no two wakes compete.
        updated.completion_delivery = in_state(DeliveryState::Pending);
        return Ok(Planned::unchanged(updated));
    }
    let mut task_ids = delivery.task_ids.clone();
    if !task_ids.contains(&task.id) {
        task_ids.push(task.id.clone());
    }
    updated.completion_delivery = in_state(DeliveryState::Claimed);
    let message = message.filter(|_| is_queued).map(|message| {
        let mut message = message.clone();
        let mut tasks = parent.wake.subagents.clone();
        for task in tasks.iter_mut().filter(|task| task.id == updated.id) {
            *task = updated.clone();
        }
        message.text = delegated_completion_wake_detail(&task_ids, &tasks);
        message.delegated_completion = Some(Some(MessageWake {
            parent_run_id: run.id.clone(),
            generation: delivery.generation,
            task_ids: task_ids.clone(),
        }));
        message.updated_at = now;
        message
    });
    run.delegated_completion = Some(Some(Cohort {
        delivery: Some(Delivery {
            task_ids,
            ..delivery
        }),
        ..cohort
    }));
    Ok(Planned {
        task: updated,
        parent_run: Some(run),
        message,
        offer: !is_queued,
    })
}

const NEW_COHORT: Cohort = Cohort {
    disposition: Disposition::Open,
    reopened_after_stop: None,
    next_generation: 1,
    delivery: None,
};

/// The parent's run and the wake's message as a plan leaves them
/// (`delegatedCompletionPlanEvents`).
pub(crate) fn plan_events(
    planned: &Planned,
    thread_instance: &ProviderInstanceId,
    now: Timestamp,
) -> Vec<EventDraft> {
    let mut events = Vec::new();
    if let Some(run) = &planned.parent_run {
        let scope = Scope::of_run(run, now);
        events.push(scope.draft(EventBody::RunUpdated(Box::new(run.clone()))));
    }
    if let Some(message) = &planned.message {
        let run = planned.parent_run.as_ref();
        let mut scope = Scope::new(&message.thread_id, now);
        scope.run_id = message.run_id.clone();
        scope.node_id = message.node_id.clone();
        let instance = run.map_or(thread_instance, |run| &run.provider_instance_id);
        scope.instance = Some(instance.clone());
        events.push(scope.draft(EventBody::MessageUpdated(Box::new(message.clone()))));
    }
    events
}
