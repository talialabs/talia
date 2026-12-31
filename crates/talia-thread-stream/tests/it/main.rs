//! `subscribeThread`, `getThreadProjection` and the thread routes against what
//! upstream's own send for the same database (the scripts in `upstream/`):
//! equal values in equal key order.

mod command_output;
mod fold;
mod http;
mod projection;
mod slow;
mod support;
mod terminal;
mod turn_item;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_app::{RpcRequest, Streaming as _};
use talia_kernel::{
    CommandCommit, CommandReceipt, Committed, EventSink, EventStream, LogRuns, RejectedCommand,
    SinkError, Subscription, Write, Written,
};
use talia_model::{CommandId, StoredEvent, ThreadId};
use talia_thread_stream::ThreadStream;

use crate::support::{database, difference};

/// Serves the fixture's live events, one batch at a time, then ends.
struct Recorded(Vec<Arc<StoredEvent>>, Vec<usize>);

#[async_trait]
impl EventSink for Recorded {
    async fn commit_command(&self, _: CommandCommit) -> Result<Committed, SinkError> {
        unreachable!()
    }

    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        unreachable!()
    }

    async fn write(&self, _: Write) -> Result<Written, SinkError> {
        unreachable!()
    }

    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        unreachable!()
    }

    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        unreachable!()
    }

    fn subscribe(&self, wanted: Subscription) -> EventStream {
        let events: Vec<_> = self
            .0
            .iter()
            .filter(|stored| stored.sequence > wanted.after_sequence)
            .cloned()
            .collect();
        let starts = self.1.clone();
        futures_util::stream::iter(events)
            .then(move |stored| {
                let new_batch = starts
                    .iter()
                    .any(|start| *start == stored.sequence as usize);
                async move {
                    // Longer than the coalescing window.
                    if new_batch {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    Ok(stored)
                }
            })
            .boxed()
    }
}

async fn check(name: &str, fixture: &str) -> anyhow::Result<()> {
    let fixture: Value = talia_json::from_str(fixture)?;
    let mut failures = Vec::new();
    let (_directory, store) = database(&fixture["rows"]).await?;
    let store = Arc::new(store);
    for case in fixture["cases"].as_array().into_iter().flatten() {
        let mut live = Vec::new();
        let mut batches = Vec::new();
        for stored in case["live"].as_array().into_iter().flatten() {
            let stored = StoredEvent {
                sequence: stored["sequence"].as_i64().unwrap_or_default(),
                command_id: None,
                event: serde_json::from_value(stored["event"].clone())?,
            };
            live.push(Arc::new(stored));
        }
        for batch in case["batches"].as_array().into_iter().flatten() {
            batches.extend(batch.as_u64().and_then(|start| usize::try_from(start).ok()));
        }
        let stream = ThreadStream::new(Arc::clone(&store), Arc::new(Recorded(live, batches)));
        let request = RpcRequest::local("orchestration.subscribeThread", case["input"].clone());
        let mut sent: Vec<Value> = Vec::new();
        let case_name = format!(
            "{name} {} {}",
            case["name"].as_str().unwrap_or_default(),
            case["input"]["threadId"].as_str().unwrap_or_default()
        );
        if let Err(error) = stream.run(request, &mut sent).await {
            failures.push(format!("{case_name}: {error}"));
            continue;
        }
        let expected = case["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| talia_json::from_str::<Value>(item.as_str().unwrap_or_default()))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(found) = difference(&Value::Array(expected), &Value::Array(sent), "items") {
            failures.push(format!("{case_name}: {found}"));
        }
    }
    store.close().await;
    anyhow::ensure!(failures.is_empty(), "\n{}", failures.join("\n"));
    Ok(())
}

macro_rules! fixtures {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() -> anyhow::Result<()> {
                check(
                    stringify!($name),
                    include_str!(concat!("../fixtures/", stringify!($name), ".json")),
                )
                .await
            }
        )*
    };
}

fixtures!(
    acp_titled_multiselect,
    claude_auto_mode_unavailable,
    claude_compact_after_peer_turn,
    kiro_fork_from_turn,
    message_steering,
    queued_turn,
    stop_background_work_after_failed_turn,
    subagent_v2,
    syn_bulky,
    syn_long_turn,
    syn_many_turns,
    thread_rollback,
    todo_list,
    web_search,
);

/// The fixtures of folded work, which are packed.
macro_rules! packed_fixtures {
    ($($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() -> anyhow::Result<()> {
                if !talia_timeline::FOLDING {
                    return Ok(());
                }
                let file = include_bytes!(
                    concat!("../fixtures/", stringify!($name), ".json.gz")
                );
                check(stringify!($name), &http::packed(file)?).await
            }
        )*
    };
}

packed_fixtures!(
    folded_mixed,
    folded_attempts,
    folded_helpers,
    folded_live,
    folded_family,
    folded_changing,
    folded_kinds,
    folded_converted,
);

/// The log deletes old events. A client that missed one of them gets the
/// snapshot, never a part of what it missed; one that missed nothing resumes.
#[tokio::test]
async fn a_cursor_before_deleted_events_gets_a_snapshot() -> anyhow::Result<()> {
    let fixture = include_str!("../fixtures/thread_rollback.json");
    let fixture: Value = talia_json::from_str(fixture)?;
    let cases = fixture["cases"].as_array().cloned().unwrap_or_default();
    let find = |name: &str| { cases.iter() }.find(|case| case["name"] == name).cloned();
    let (Some(web), Some(resume), Some(idle)) = (find("web"), find("resume"), find("idle")) else {
        anyhow::bail!("a case is missing");
    };
    let cursor = resume["input"]["afterSequence"]
        .as_i64()
        .unwrap_or_default();
    for (pruned_through, asked, expected) in [
        (cursor, &resume, &resume),
        (cursor + 1, &resume, &web),
        (i64::MAX, &idle, &idle),
    ] {
        let mut rows = fixture["rows"].clone();
        let numbers = rows["orchestration_v2_projection_metadata"].as_array_mut();
        let row = json!(["event-log-pruned-through", 2, pruned_through, ""]);
        numbers
            .into_iter()
            .for_each(|numbers| numbers.push(row.clone()));
        let (_directory, store) = database(&rows).await?;
        let recorded = Recorded(Vec::new(), Vec::new());
        let stream = ThreadStream::new(Arc::new(store), Arc::new(recorded));
        let input = asked["input"].clone();
        let request = RpcRequest::local("orchestration.subscribeThread", input);
        let mut sent: Vec<Value> = Vec::new();
        stream.run(request, &mut sent).await?;
        let items = { expected["items"].as_array().into_iter().flatten() }
            .map(|item| talia_json::from_str::<Value>(item.as_str().unwrap_or_default()))
            .collect::<Result<Vec<_>, _>>()?;
        let difference = difference(&Value::Array(items), &Value::Array(sent), "items");
        anyhow::ensure!(difference.is_none(), "{pruned_through}: {difference:?}");
    }
    Ok(())
}

/// A number counts only with the run of the server that gave it: a log that was put back gives the same
/// ones for other events.
#[tokio::test]
async fn a_place_in_a_log_that_is_gone_gets_a_snapshot() -> anyhow::Result<()> {
    let fixture = include_str!("../fixtures/thread_rollback.json");
    let fixture: Value = talia_json::from_str(fixture)?;
    let cases = fixture["cases"].as_array().cloned().unwrap_or_default();
    let resume = cases.iter().find(|case| case["name"] == "resume");
    let Some(input) = resume.map(|case| &case["input"]) else {
        anyhow::bail!("the case is missing");
    };
    let cursor = input["afterSequence"].as_i64().unwrap_or_default();
    let (_directory, store) = database(&fixture["rows"]).await?;
    let store = Arc::new(store);
    for (run, ends, is_held) in [
        (Some("now"), cursor, true),
        (Some("kept"), cursor, true),
        (None, cursor, true),
        (Some("kept"), cursor - 1, false),
        (Some("lost"), cursor, false),
    ] {
        let runs = LogRuns::default();
        runs.begin(vec![("kept".to_owned(), 0)], ("now".to_owned(), ends));
        let recorded = Recorded(Vec::new(), Vec::new());
        let stream = ThreadStream::new(Arc::clone(&store), Arc::new(recorded));
        let stream = stream.with_runs(Arc::new(runs));
        let mut input = input.clone();
        input["requestCompletionMarker"] = true.into();
        if let Some(run) = run {
            input["eventLogId"] = run.into();
        }
        let request = RpcRequest::local("orchestration.subscribeThread", input);
        let mut sent: Vec<Value> = Vec::new();
        stream.run(request, &mut sent).await?;
        let is_whole = sent.iter().any(|item| item["kind"] == "snapshot");
        assert_eq!(is_whole, !is_held, "{run:?} {ends}");
        let marker = sent.iter().find(|item| item["kind"] == "synchronized");
        let told = marker.map(|marker| marker.get("eventLogId").and_then(Value::as_str));
        // One that has the name is not told it again.
        let expected = Some("now").filter(|_| run != Some("now"));
        assert_eq!(told, Some(expected), "{run:?} {ends}");
    }
    Ok(())
}
