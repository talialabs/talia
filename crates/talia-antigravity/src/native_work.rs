//! `orchestration.getNativeChildWork` (`NativeChildWorkQuery.ts`): the view of a
//! subagent's thread asks what the helpers of that subagent did. Only
//! Antigravity keeps that where no thread of talia's own is; every other
//! provider runs a subagent as a thread, so the answer is that there are none.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::flavor::{SiblingLaunch, TranscriptQuery};
use talia_app::{RpcError, RpcRequest};
use talia_contracts::OrchestrationV2AppThreadForkedFrom as ForkedFrom;
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
use talia_contracts::OrchestrationV2CreationSource as Source;
use talia_contracts::OrchestrationV2SubagentOrigin as Origin;
use talia_kernel::{ReadError, Reads, RecordFilter};
use talia_model::*;

use crate::child_work::child_work;
use crate::flavor::DRIVER;
use crate::launch::profile_of;

pub(crate) async fn answer(
    reads: Option<Arc<dyn Reads>>,
    state_dir: &Path,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let asked = request.payload.get("threadId").and_then(Value::as_str);
    let Some(asked) = asked else {
        return Err(RpcError::Die("threadId is missing".to_owned()));
    };
    let thread_id = ThreadId::new(asked).map_err(|error| RpcError::Die(error.to_string()))?;
    let Some(reads) = reads else {
        return Err(RpcError::Die("there are no reads".to_owned()));
    };
    let children = children(&*reads, state_dir, &thread_id).await;
    let children = children.map_err(|error| failed(asked, &error))?;
    Ok(json!({ "children": children }))
}

fn failed(thread: &str, error: &ReadError) -> RpcError {
    let name = match error {
        ReadError::NotFound(_) => "ProjectionStoreThreadNotFoundError",
        _ => "ProjectionStoreReadError",
    };
    RpcError::Fail(json!({
        "_tag": "OrchestrationV2GetNativeChildWorkError",
        "threadId": thread,
        "cause": {
            "name": "OrchestratorProjectionError",
            "message": format!("Failed to load orchestration projection for thread {thread}."),
            "cause": {"name": name, "message": error.to_string()},
        },
    }))
}

/// The session a run's work was recorded in. A rollback moves the provider
/// thread to a new session; what a batch recorded stays where it ran.
fn session_of(records: &ThreadRecords, run: &RunId) -> Option<String> {
    let run = records.runs.iter().find(|it| &it.id == run)?;
    let attempt = run.active_attempt_id.as_ref().and_then(|id| {
        let attempt = records.attempts.iter().find(|it| &it.id == id)?;
        attempt.native_thread_id.clone().flatten()
    });
    attempt.or_else(|| {
        let thread = provider_thread(records, run)?;
        let native = thread.native_thread_ref.as_ref()?.native_id.as_deref();
        native.map(str::to_owned)
    })
}

fn provider_thread<'a>(records: &'a ThreadRecords, run: &Run) -> Option<&'a ProviderThread> {
    let id = run.provider_thread_id.as_ref()?;
    records.provider_threads.iter().find(|it| &it.id == id)
}

fn native(subagent: &Subagent) -> Option<&str> {
    let native = subagent.native_task_ref.as_ref()?.native_id.as_deref()?;
    (!native.is_empty()).then_some(native)
}

async fn children(
    reads: &dyn Reads,
    state_dir: &Path,
    thread_id: &ThreadId,
) -> Result<Vec<Value>, ReadError> {
    let none = Ok(Vec::new());
    let thread = reads.find_thread(thread_id).await?;
    let thread = thread.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
    let lineage = &thread.lineage;
    // `isProviderNativeSubagentThread`
    if lineage.relationship_to_parent != Some(Relationship::Subagent)
        || thread.creation_source != Source::Provider
    {
        return none;
    }
    let (Some(parent), Some(ForkedFrom::Node(node))) =
        (&lineage.parent_thread_id, &thread.forked_from)
    else {
        return none;
    };
    let records = reads.thread_records(parent, &[RecordField::Subagents], RecordFilter::default());
    let subagents = records.await?.subagents;
    let antigravity =
        |it: &&Subagent| it.driver.as_str() == DRIVER && it.origin == Origin::ProviderNative;
    let subagent = subagents
        .iter()
        .find(|it| it.id == node.node_id && it.child_thread_id.as_ref() == Some(thread_id));
    let Some(subagent) = subagent.filter(antigravity) else {
        return none;
    };
    let (Some(run_id), Some(task)) = (&subagent.run_id, native(subagent)) else {
        return none;
    };
    let others: Vec<&Subagent> = subagents
        .iter()
        .filter(antigravity)
        .filter(|it| {
            it.id != subagent.id && it.provider_instance_id == subagent.provider_instance_id
        })
        .collect();
    let mut run_ids = vec![run_id.clone()];
    run_ids.extend(others.iter().filter_map(|it| it.run_id.clone()));
    let filter = RecordFilter {
        run_ids: Some(run_ids),
        ..RecordFilter::default()
    };
    let fields = [RecordField::Runs, RecordField::ProviderThreads];
    let mut records = reads.thread_records(parent, &fields, filter).await?;
    let attempts = records.runs.iter();
    let filter = RecordFilter {
        attempt_ids: Some(
            attempts
                .filter_map(|it| it.active_attempt_id.clone())
                .collect(),
        ),
        ..RecordFilter::default()
    };
    let attempts = reads.thread_records(parent, &[RecordField::Attempts], filter);
    records.attempts = attempts.await?.attempts;
    let run = records.runs.iter().find(|it| &it.id == run_id);
    let same_instance = run
        .and_then(|run| provider_thread(&records, run))
        .is_some_and(|it| it.provider_instance_id == subagent.provider_instance_id);
    let Some(session) = session_of(&records, run_id).filter(|_| same_instance) else {
        return none;
    };
    // Only batches from the same agent session can share its records.
    let siblings = others
        .iter()
        .filter_map(|other| {
            let task = native(other)?;
            let same = session_of(&records, other.run_id.as_ref()?).as_ref() == Some(&session);
            same.then(|| SiblingLaunch {
                task: task.to_owned(),
                title: other.title.clone(),
                prompt: other.prompt.clone(),
            })
        })
        .collect();
    let query = TranscriptQuery {
        session,
        task: task.to_owned(),
        child_session: None,
        title: subagent.title.clone(),
        prompt: subagent.prompt.clone(),
        instance: subagent.provider_instance_id.clone(),
        siblings,
        finalize: false,
    };
    let profile = profile_of(state_dir, subagent.provider_instance_id.as_str());
    let read = tokio::task::spawn_blocking(move || child_work(&profile, &query));
    read.await.map_err(|error| ReadError::Failed {
        cause: talia_kernel::cause(error),
    })
}
