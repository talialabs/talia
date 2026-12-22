//! A turn's declared result: who owes one (`dispatchMessage`'s `outputSchema`)
//! and the command that keeps what was handed in (`run.output.submit`,
//! `Orchestrator.ts:dispatchRunOutputSubmit`).

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2CommandMessageDispatch as MessageCommand, OrchestrationV2RunOutput as RunOutput,
};
use talia_kernel::{Decide, DispatchError, RecordFilter};
use talia_model::*;

use crate::ask;
use crate::refuse::{failed, value};

/// Why this message cannot be asked for the result it declares.
pub(crate) fn request_problem(message: &MessageCommand) -> Option<&'static str> {
    let schema = value(&message.output_schema)?;
    let schema = Value::Object(schema.clone().into_iter().collect());
    talia_run_output::request_problem(&schema, &message.text, !message.attachments.is_empty())
}

/// What the run a message starts owes: what the message declares, and otherwise
/// what the run it goes on with still owed.
pub(crate) fn owe(run: &mut Run, message: &MessageCommand, runs: &[Run]) {
    if let Some(schema) = value(&message.output_schema) {
        run.output_schema = Some(Some(schema.clone()));
        return;
    }
    let continued = value(&message.restart_continuation_of_run_id)
        .or_else(|| value(&message.usage_limit_continuation_of_run_id))
        .or_else(|| value(&message.manual_continuation_of_run_id));
    if let Some(continued) = continued {
        let source = runs.iter().find(|run| &run.id == continued);
        run.output_schema = source
            .and_then(|run| value(&run.output_schema))
            .map(|schema| Some(schema.clone()));
    }
}

pub(crate) async fn submit(
    cx: &mut Decide<'_>,
    command: &Command,
    run_id: &RunId,
    output: &Value,
) -> Result<(), DispatchError> {
    let filter = RecordFilter {
        run_ids: Some(vec![run_id.clone()]),
        ..Default::default()
    };
    let records = ask::read(cx, command, &[RecordField::Runs], filter).await?;
    let thread_id = command.thread_id();
    if records.thread.deleted_at.is_some() {
        let why = format!("Thread {thread_id} is deleted.");
        return Err(failed(cx, command, why));
    }
    if records.thread.archived_at.is_some() {
        let why = format!("Thread {thread_id} is archived.");
        return Err(failed(cx, command, why));
    }
    let run = records.runs.iter().find(|run| &run.id == run_id);
    let Some(run) = run.filter(|run| value(&run.output_schema).is_some()) else {
        let why = format!("Run {run_id} was not asked for a result.");
        return Err(failed(cx, command, why));
    };
    // The service picks the active run, but the run can end before this command
    // is its turn. A turn that completed without its result still owes it.
    let owes = run.status == RunStatus::Completed && value(&run.output).is_none();
    if !talia_rules::is_active_run(run) && !owes {
        let status = serde_json::to_value(run.status).unwrap_or_default();
        let why = format!(
            "Run {run_id} is {} and takes no result.",
            status.as_str().unwrap_or_default()
        );
        return Err(failed(cx, command, why));
    }
    // A stopped run stays active until its provider settles; what it submits
    // then is not kept.
    if ask::stop_reached(cx, command, run_id).await? {
        let why = format!("Run {run_id} was stopped and takes no result.");
        return Err(failed(cx, command, why));
    }
    let now = cx.now();
    let submitted = RunOutputSubmitted {
        run_id: run.id.clone(),
        output: RunOutput {
            value: output.clone(),
            submitted_at: talia_prims::DateTimeUtc::from(now).format_iso(),
        },
    };
    let body = EventBody::RunOutputSubmitted(Box::new(submitted));
    let mut event = EventDraft::new(thread_id.clone(), now, body)
        .run(run.id.clone())
        .instance(run.provider_instance_id.clone());
    if let Some(node) = &run.root_node_id {
        event = event.node(node.clone());
    }
    cx.emit(event);
    Ok(())
}
