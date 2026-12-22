//! What Stop does to the results a thread waits for: they are not delivered any
//! more (`disposeDelegatedCompletionCohort`, `Orchestrator.ts:4708`, as
//! `disposeStoppedCompletionCohort` calls it, `:15727`). The tasks themselves
//! are stopped by the `delegated-tasks.stop` effect.

use talia_contracts::{
    OrchestrationV2DelegatedCompletionCohort as Cohort,
    OrchestrationV2DelegatedCompletionCohortDisposition as Disposition,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as DeliveryState,
    OrchestrationV2SubagentOrigin as Origin, PositiveInt,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, SettledSubagents};
use talia_model::*;

use crate::plan::{cohort, delivery_state, in_state, outstanding};
use crate::share;
use crate::support::{Scope, value};
use crate::wake::cancel_queued;

/// The runs whose results are dropped, in upstream's order.
#[derive(Default)]
struct Runs(Vec<RunId>);

impl Runs {
    fn add(&mut self, id: &RunId) {
        if !self.0.contains(id) {
            self.0.push(id.clone());
        }
    }
}

fn may_still_be_delivered(task: &Subagent) -> bool {
    let is_over = matches!(
        delivery_state(task),
        Some(DeliveryState::Acknowledged | DeliveryState::Delivered | DeliveryState::Disposed)
    );
    task.origin == Origin::AppOwned && !is_over
}

/// The thread of `command` is stopped: the results its runs wait for are
/// dropped. A Stop of one run that leaves the queue alone reaches only that
/// run's, and when the run is itself a wake, those it carried.
pub(crate) async fn parent_stopped(
    cx: &mut Decide<'_>,
    command: &Command,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id();
    let mut runs = Runs::default();
    let mut holds_queue = true;
    if let Command::Client(client) = command
        && let ClientCommand::RunInterrupt(interrupt) = client.as_ref()
    {
        holds_queue = value(&interrupt.hold_queue) == Some(&true);
        let wake = { carried_by(cx, thread_id, &interrupt.run_id) }.await?;
        let waiting = wake.as_ref().map(|(parent_run, _)| parent_run);
        runs.add(waiting.unwrap_or(&interrupt.run_id));
        if !holds_queue {
            if let Some((parent_run, tasks)) = &wake
                && *parent_run != interrupt.run_id
            {
                let stopped = Some((tasks.as_slice(), &interrupt.run_id));
                dispose(cx, thread_id, parent_run, stopped).await?;
                runs = Runs::default();
            }
            runs.add(&interrupt.run_id);
        }
    }
    if holds_queue {
        let filter = RecordFilter {
            stop_run_ids: Some(runs.0.clone()),
            omit_settled_subagents: SettledSubagents::Omit,
            ..Default::default()
        };
        let fields = [RecordField::Runs, RecordField::Subagents];
        let stored = cx.records(thread_id, &fields, filter).await?;
        for run in &stored.runs {
            if outstanding(run).is_some() {
                runs.add(&run.id);
            }
        }
        for task in &stored.subagents {
            if let Some(run_id) = &task.run_id
                && may_still_be_delivered(task)
            {
                runs.add(run_id);
            }
        }
    }
    for run_id in &runs.0 {
        dispose(cx, thread_id, run_id, None).await?;
    }
    Ok(())
}

/// The run and the tasks whose results the message of this run told of.
async fn carried_by(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> Result<Option<(RunId, Vec<NodeId>)>, DispatchError> {
    let filter = RecordFilter {
        run_ids: Some(vec![run_id.clone()]),
        ..Default::default()
    };
    let stored = cx.records(thread_id, &[RecordField::Runs], filter).await?;
    let Some(run) = stored.runs.first() else {
        return Ok(None);
    };
    let message = message(cx, thread_id, &run.user_message_id).await?;
    let wake = message
        .as_ref()
        .and_then(|it| value(&it.delegated_completion));
    Ok(wake.map(|wake| (wake.parent_run_id.clone(), wake.task_ids.clone())))
}

async fn message(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    id: &MessageId,
) -> Result<Option<Message>, DispatchError> {
    let filter = RecordFilter {
        message_ids: Some(vec![id.clone()]),
        ..Default::default()
    };
    let fields = [RecordField::Messages];
    let found = cx.records_with_pending(thread_id, &fields, filter).await?;
    Ok(found.messages.into_iter().find(|it| it.id == *id))
}

async fn run(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    id: &RunId,
) -> Result<Option<Run>, DispatchError> {
    let filter = RecordFilter {
        run_ids: Some(vec![id.clone()]),
        ..Default::default()
    };
    let fields = [RecordField::Runs];
    let found = cx.records_with_pending(thread_id, &fields, filter).await?;
    Ok(found.runs.into_iter().find(|it| it.id == *id))
}

/// Drops what the tasks of one run have not delivered. With `wake`, the tasks a
/// stopped wake carried and the run that Stop is aimed at, only what those
/// carried: while others are out, the run still waits, and the wake's end makes
/// their wake. An answer that a task shares moves on to that task.
async fn dispose(
    cx: &mut Decide<'_>,
    thread_id: &ThreadId,
    run_id: &RunId,
    wake: Option<(&[NodeId], &RunId)>,
) -> Result<(), DispatchError> {
    let now = cx.now();
    let Some(parent_run) = run(cx, thread_id, run_id).await? else {
        return Ok(());
    };
    let filter = RecordFilter {
        subagent_run_ids: Some(vec![run_id.clone()]),
        omit_settled_subagents: SettledSubagents::Omit,
        ..Default::default()
    };
    let fields = [RecordField::Subagents];
    let stored = cx.records_with_pending(thread_id, &fields, filter).await?;
    let is_of_run =
        |task: &Subagent| task.origin == Origin::AppOwned && task.run_id.as_ref() == Some(run_id);
    let mut tasks = stored.subagents;
    tasks.retain(is_of_run);
    let waiting = cohort(&parent_run).cloned();
    if waiting.is_none() && tasks.is_empty() {
        return Ok(());
    }
    let is_open = { waiting.as_ref() }.is_some_and(|it| it.disposition == Disposition::Open);
    let handed_on = match wake {
        Some((carried, stopped)) if is_open => {
            share::hand_on(cx, run_id, &tasks, carried, Some(stopped)).await?
        }
        _ => Vec::new(),
    };
    let stays = |task: &Subagent| {
        handed_on.contains(&task.id)
            || is_open
                && wake.is_some_and(|(carried, _)| !carried.contains(&task.id))
                && may_still_be_delivered(task)
    };
    // A task that takes an answer over was disposed of, and need not be read.
    let stays_open = !handed_on.is_empty() || tasks.iter().any(stays);
    let mut updated = parent_run.clone();
    if !stays_open {
        let was_disposed =
            { waiting.as_ref() }.is_some_and(|it| it.disposition == Disposition::Disposed);
        updated.delegated_completion = Some(Some(Cohort {
            disposition: if was_disposed {
                Disposition::Disposed
            } else {
                Disposition::Stopped
            },
            reopened_after_stop: None,
            next_generation: { waiting.as_ref() }
                .map_or_else(|| PositiveInt::from(1_u8), |it| it.next_generation),
            delivery: None,
        }));
    }
    let scope = Scope::of_run(&updated, now);
    cx.emit(scope.draft(EventBody::RunUpdated(Box::new(updated))));
    for mut task in tasks {
        if stays(&task) || !may_still_be_delivered(&task) {
            continue;
        }
        task.completion_delivery = in_state(DeliveryState::Disposed);
        task.updated_at = now;
        let scope = Scope::of_task(&task, now);
        cx.emit(scope.draft(EventBody::SubagentUpdated(Box::new(task))));
    }
    if stays_open {
        return Ok(());
    }
    let Some(delivery) = outstanding(&parent_run) else {
        return Ok(());
    };
    let wake = message(cx, thread_id, &delivery.message_id).await?;
    let Some(wake_run) = wake.and_then(|message| message.run_id) else {
        return Ok(());
    };
    match run(cx, thread_id, &wake_run).await? {
        Some(wake_run) if wake_run.status == RunStatus::Queued => {
            cancel_queued(cx, &wake_run, now).await
        }
        _ => Ok(()),
    }
}
