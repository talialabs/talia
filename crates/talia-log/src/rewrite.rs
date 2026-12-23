//! What a write changes in its events before it stores them, from what the read
//! tables hold (`EventSink.ts`, `normalizeEvents` and the steps before it).
//! Each caller of a sink reports from its own copy of a record, which can be
//! older than the stored one.

use serde::de::DeserializeOwned;
use talia_contracts::{
    ContextBreakdownEntry, ContextBreakdownKind, OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherKind,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2TurnItemStatus as ItemStatus, ProviderUserInputAnswers,
};
use talia_model::*;
use talia_store::WriteTx;
use talia_store::rusqlite::{OptionalExtension, Params, Row};

use crate::error::Failure;

fn row<T>(
    tx: &WriteTx<'_>,
    sql: &str,
    params: impl Params,
    read: impl FnOnce(&Row<'_>) -> talia_store::rusqlite::Result<T>,
) -> Result<Option<T>, Failure> {
    Ok(tx.prepare_cached(sql)?.query_row(params, read).optional()?)
}

/// The record in the first row's `payload_json`.
fn record<T: DeserializeOwned>(
    tx: &WriteTx<'_>,
    sql: &str,
    params: impl Params,
) -> Result<Option<T>, Failure> {
    let payload: Option<String> = row(tx, sql, params, |row| row.get(0))?;
    Ok(payload
        .map(|payload| talia_json::from_str(&payload))
        .transpose()?)
}

/// Rebuilds each `run.updated` from the stored run, with only its
/// `delegatedCompletion` replaced, so that a writer that read the run before it
/// completed does not undo that. `only` limits it to one run.
pub(crate) fn delegated_completion_only(
    tx: &WriteTx<'_>,
    events: &mut [Event],
    only: Option<&RunId>,
) -> Result<(), Failure> {
    for event in events {
        let thread_id = event.thread_id.clone();
        let EventBody::RunUpdated(run) = &mut event.draft.body else {
            continue;
        };
        if only.is_some_and(|only| *only != run.id) {
            continue;
        }
        let stored: Option<Run> = record(
            tx,
            "SELECT payload_json FROM orchestration_v2_projection_runs \
             WHERE thread_id = ?1 AND run_id = ?2",
            (thread_id.as_str(), run.id.as_str()),
        )?;
        if let Some(mut stored) = stored {
            stored.delegated_completion = run.delegated_completion.take();
            **run = stored;
        }
    }
    Ok(())
}

/// Leaves out the cancellation of a request that was answered in the meantime,
/// with that of its node and of its item in the timeline.
pub(crate) fn drop_stale_cancellations(
    tx: &WriteTx<'_>,
    events: &mut Vec<Event>,
) -> Result<(), Failure> {
    let mut requests = Vec::new();
    let mut nodes = Vec::new();
    for event in events.iter() {
        let EventBody::RuntimeRequestUpdated(request) = &event.body else {
            continue;
        };
        if request.status != RequestStatus::Cancelled {
            continue;
        }
        let current: Option<RuntimeRequest> = record(
            tx,
            "SELECT payload_json FROM orchestration_v2_projection_runtime_requests \
             WHERE thread_id = ?1 AND runtime_request_id = ?2",
            (event.thread_id.as_str(), request.id.as_str()),
        )?;
        let still_waits = current.is_some_and(|current| {
            current.status == RequestStatus::Pending
                && current.kind == request.kind
                && current.provider_turn_id == request.provider_turn_id
                && !matches!(current.response_capability, Capability::Message(_))
        });
        if !still_waits {
            requests.push(request.id.clone());
            nodes.push(request.node_id.clone());
        }
    }
    if requests.is_empty() {
        return Ok(());
    }
    events.retain(|event| match &event.body {
        EventBody::RuntimeRequestUpdated(request) => {
            request.status != RequestStatus::Cancelled || !requests.contains(&request.id)
        }
        EventBody::NodeUpdated(node) => {
            node.status != NodeStatus::Cancelled || !nodes.contains(&node.id)
        }
        EventBody::TurnItemUpdated(item) => match item.as_ref() {
            TurnItem::UserInputRequest(item) => {
                item.status != ItemStatus::Cancelled || !requests.contains(&item.request_id)
            }
            TurnItem::ApprovalRequest(item) => {
                item.status != ItemStatus::Cancelled || !requests.contains(&item.request_id)
            }
            _ => true,
        },
        _ => true,
    });
    Ok(())
}

/// Live adapters report a resolved question from their own pending copy, which
/// never carries the user's answer. Keeps the answer that was recorded.
fn keep_recorded_answer(tx: &WriteTx<'_>, event: &mut Event) -> Result<(), Failure> {
    let thread_id = event.thread_id.clone();
    match &mut event.draft.body {
        EventBody::RuntimeRequestUpdated(request)
            if request.kind == RequestKind::Variant1(OtherKind::UserInput)
                && !matches!(request.answers, Some(Some(_))) =>
        {
            let answers: Option<Option<String>> = row(
                tx,
                "SELECT json_extract(payload_json, '$.answers') \
                 FROM orchestration_v2_projection_runtime_requests \
                 WHERE thread_id = ?1 AND runtime_request_id = ?2",
                (thread_id.as_str(), request.id.as_str()),
                |row| row.get(0),
            )?;
            if let Some(answers) = answers.flatten() {
                let answers: ProviderUserInputAnswers = talia_json::from_str(&answers)?;
                request.answers = Some(Some(answers));
            }
        }
        EventBody::TurnItemUpdated(item) => {
            let TurnItem::UserInputRequest(item) = item.as_mut() else {
                return Ok(());
            };
            if matches!(item.question_answer, Some(Some(_))) {
                return Ok(());
            }
            let current: Option<TurnItem> = record(
                tx,
                "SELECT payload_json FROM orchestration_v2_projection_turn_items \
                 WHERE turn_item_id = ?1 AND thread_id = ?2",
                (item.id.as_str(), item.thread_id.as_str()),
            )?;
            if let Some(TurnItem::UserInputRequest(current)) = current
                && let Some(Some(answer)) = current.question_answer
                && answer.request_id.as_str() == item.request_id.as_str()
            {
                item.question_answer = Some(Some(answer));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Some agents report usage after their turn settled, while the run's own older
/// snapshots of the thread are still queued. A run's snapshot never replaces
/// usage stored from a newer report; `keep_stored` keeps it in any case.
fn keep_newer_context_usage(
    tx: &WriteTx<'_>,
    event: &mut Event,
    keep_stored: bool,
) -> Result<(), Failure> {
    let of_a_run = event.run_id.is_some();
    let EventBody::ProviderThreadUpdated(thread) = &mut event.draft.body else {
        return Ok(());
    };
    if !keep_stored && !of_a_run {
        return Ok(());
    }
    let stored: Option<(Option<String>, Option<String>)> = row(
        tx,
        "SELECT json_extract(payload_json, '$.contextUsage'), \
         json_extract(payload_json, '$.updatedAt') \
         FROM orchestration_v2_projection_provider_threads WHERE provider_thread_id = ?1",
        [thread.id.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let Some((usage, updated_at)) = stored else {
        return Ok(());
    };
    let updated_at = updated_at.as_deref().map(Timestamp::parse).transpose()?;
    let newer = updated_at.filter(|stored| *stored > thread.updated_at);
    if !keep_stored && newer.is_none() {
        return Ok(());
    }
    let usage = usage
        .map(|usage| talia_json::from_str(&usage))
        .transpose()?;
    thread.context_usage = usage.into();
    // With the older time, the next older snapshot would look newer.
    if let Some(updated_at) = newer {
        thread.updated_at = updated_at;
    }
    Ok(())
}

/// Claude says what fills its window only when a turn ends; in between, the
/// rest stays and the conversation grows (`carryProviderTurnContextUsage`).
fn carry_context_breakdown(tx: &WriteTx<'_>, event: &mut Event) -> Result<(), Failure> {
    if event.driver.as_ref().map(|driver| driver.as_str()) != Some("claudeAgent") {
        return Ok(());
    }
    let thread_id = event.thread_id.clone();
    let EventBody::ProviderTurnUpdated(turn) = &mut event.draft.body else {
        return Ok(());
    };
    let provider_thread_id = turn.provider_thread_id.clone();
    let Some(Some(usage)) = &mut turn.token_usage else {
        return Ok(());
    };
    let last = match &usage.breakdown {
        Some(Some(breakdown)) => breakdown.clone(),
        _ => {
            let stored: Option<Option<String>> = row(
                tx,
                "SELECT json_extract(payload_json, '$.tokenUsage.breakdown') \
                 FROM orchestration_v2_projection_provider_turns \
                 WHERE thread_id = ?1 AND provider_thread_id = ?2 \
                 AND json_extract(payload_json, '$.tokenUsage') IS NOT NULL \
                 ORDER BY (CASE \
                   WHEN lower(json_extract(payload_json, '$.tokenUsage.updatedAt')) = 'now' THEN NULL \
                   ELSE julianday(json_extract(payload_json, '$.tokenUsage.updatedAt')) \
                 END) DESC, ordinal DESC LIMIT 1",
                [thread_id.as_str(), provider_thread_id.as_str()],
                |row| row.get(0),
            )?;
            let stored = stored.flatten();
            stored
                .map(|json| talia_json::from_str(&json))
                .transpose()?
                .unwrap_or_default()
        }
    };
    if last.is_empty() {
        return Ok(());
    }
    let mut breakdown: Vec<ContextBreakdownEntry> = last
        .into_iter()
        .filter(|entry| entry.kind != ContextBreakdownKind::Messages)
        .collect();
    let fixed: u64 = breakdown.iter().map(|entry| entry.tokens).sum();
    if fixed > usage.used_tokens {
        breakdown.clear();
    } else {
        breakdown.push(ContextBreakdownEntry {
            kind: ContextBreakdownKind::Messages,
            tokens: usage.used_tokens - fixed,
        });
    }
    usage.breakdown = Some(Some(breakdown));
    Ok(())
}

/// What every write and command does to its events before they get their
/// positions.
pub(crate) fn keep_recorded(
    tx: &WriteTx<'_>,
    events: &mut [Event],
    keep_stored_context_usage: bool,
) -> Result<(), Failure> {
    for event in events {
        keep_recorded_answer(tx, event)?;
        keep_newer_context_usage(tx, event, keep_stored_context_usage)?;
        carry_context_breakdown(tx, event)?;
    }
    Ok(())
}
