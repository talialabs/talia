//! A queued message moves (`dispatchQueuedRunReorder`,
//! `Orchestrator.ts:14406-14490`).

use talia_contracts::OrchestrationV2CommandQueuedRunReorder as Reorder;
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;
use talia_rules as rules;

use super::{is_automatic, message_of, queued};
use crate::queue::run_updated;
use crate::refuse::{failed, value};

pub(super) async fn run(
    cx: &mut Decide<'_>,
    command: &Command,
    reorder: &Reorder,
) -> Result<(), DispatchError> {
    let filter = RecordFilter {
        message_roles: Some(vec!["user"]),
        ..Default::default()
    };
    let fields = [RecordField::Runs, RecordField::Messages];
    let records = cx.records(&reorder.thread_id, &fields, filter).await?;
    let moving = queued(cx, command, &records, &reorder.run_id, "Run")?;
    if message_of(&records, moving).is_some_and(is_automatic) {
        let why = "Automatic completion deliveries cannot be reordered.";
        return Err(failed(cx, command, why));
    }
    let in_order = rules::queued_runs_in_delivery_order(&records);
    let (mut order, others): (Vec<&Run>, Vec<&Run>) = in_order
        .into_iter()
        .filter(|run| run.id != moving.id)
        .partition(|run| rules::is_automatic_completion_run(&records, run));
    let at = match &reorder.before_run_id {
        None => others.len(),
        Some(before) if order.iter().any(|run| run.id == *before) => {
            let why = "Queued messages cannot be reordered ahead of automatic completion delivery.";
            return Err(failed(cx, command, why));
        }
        Some(before) => {
            let found = others.iter().position(|run| run.id == *before);
            found.ok_or_else(|| {
                failed(cx, command, format!("Queue target {before} is not queued."))
            })?
        }
    };
    order.extend(&others[..at]);
    order.push(moving);
    order.extend(&others[at..]);
    let now = cx.now();
    for (run, position) in order.into_iter().zip(1..) {
        if value(&run.queue_position) == Some(&position) {
            continue;
        }
        let mut run = run.clone();
        run.queue_position = Some(Some(position));
        cx.emit(run_updated(run, now));
    }
    Ok(())
}
