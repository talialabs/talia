//! `subscribeShell`, against what upstream streams for the same changes.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest, RpcSink, SinkClosed};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::testing::FakeSink;
use talia_kernel::{Cause, EventSink as _, Write};
use talia_model::Event;
use talia_shell::{ProjectChange, ProjectShells};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::fixture::{Filled, load, projects, restored, same, shell_fixture};

const METHOD: &str = "orchestration.subscribeShell";

/// Projects whose changes the test makes.
struct Changing {
    listed: Arc<Mutex<Vec<OrchestrationProjectShell>>>,
    changes: Mutex<Option<mpsc::UnboundedReceiver<ProjectChange>>>,
}

#[async_trait]
impl ProjectShells for Changing {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        let listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(listed.clone())
    }

    fn changes(&self, _: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        let mut changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        match changes.take() {
            Some(mut changes) => stream::poll_fn(move |cx| changes.poll_recv(cx))
                .map(Ok)
                .boxed(),
            None => stream::pending().boxed(),
        }
    }
}

struct Channel(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Channel {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

/// One client following a database that holds upstream's first rows.
struct Client {
    filled: Filled,
    sink: FakeSink,
    projects: mpsc::UnboundedSender<ProjectChange>,
    /// What the database holds of the projects.
    listed: Arc<Mutex<Vec<OrchestrationProjectShell>>>,
    items: mpsc::UnboundedReceiver<Value>,
    task: JoinHandle<Result<(), RpcError>>,
}

impl Client {
    /// `log_length` is how many events upstream had already stored.
    async fn subscribe(
        shell: &Value,
        payload: Value,
        log_length: usize,
        any: &Value,
    ) -> Result<Self> {
        Self::subscribe_after(shell, payload, log_length, any, "").await
    }

    /// `sql` changes the database before.
    async fn subscribe_after(
        shell: &Value,
        payload: Value,
        log_length: usize,
        any: &Value,
        sql: &str,
    ) -> Result<Self> {
        let filled = Filled::new(&shell["tables"]).await?;
        Self::subscribe_to(filled, shell, payload, log_length, any, sql).await
    }

    async fn subscribe_to(
        filled: Filled,
        shell: &Value,
        payload: Value,
        log_length: usize,
        any: &Value,
        sql: &str,
    ) -> Result<Self> {
        let sql = sql.to_owned();
        let change = filled
            .store
            .write(move |tx| tx.execute_batch(&sql).map_err(talia_store::Error::from));
        change.await?;
        let sink = FakeSink::default();
        let any: Event = serde_json::from_value(any.clone())?;
        sink.write(Write {
            events: vec![any; log_length],
            ..Write::default()
        })
        .await?;
        let (projects_send, projects_receive) = mpsc::unbounded_channel();
        let listed = Arc::new(Mutex::new(projects(&shell["projects"])?));
        let changing = Changing {
            listed: Arc::clone(&listed),
            changes: Mutex::new(Some(projects_receive)),
        };
        let app: App = filled.app(&sink, Arc::new(changing))?;
        let (send, items) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let request = RpcRequest::local(METHOD, payload);
            app.rpc.stream(request, &mut Channel(send)).await
        });
        Ok(Self {
            filled,
            sink,
            projects: projects_send,
            listed,
            items,
            task,
        })
    }

    async fn next(&mut self) -> Result<Value> {
        self.items.recv().await.context("the stream ended")
    }

    /// Writes events and returns what the client is sent for them. A project
    /// removed after them all marks the end, also where nothing is sent.
    async fn write(&mut self, events: Vec<Event>) -> Result<Vec<Value>> {
        self.sink
            .write(Write {
                events,
                ..Write::default()
            })
            .await?;
        // Just after the last of them, where the next one written here will be: it
        // sorts behind all of them and leaves none older than the client.
        let last = self.sink.events().last().map_or(0, |event| event.sequence);
        self.projects.send(ProjectChange {
            sequence: last + 1,
            project_id: "marker".to_owned(),
            project: None,
        })?;
        let mut items = Vec::new();
        loop {
            let item = self.next().await?;
            if item["projectId"] == "marker" {
                return Ok(items);
            }
            items.push(item);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_stream_in_each_form() -> Result<()> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let batches = fixture["batches"].as_array().context("batches")?;
    for case in fixture["streams"].as_array().context("streams")? {
        let label = format!("deltas {} compact {}", case["deltas"], case["compact"]);
        let expected = case["expected"].as_array().context("items")?;
        let head = expected[0]["snapshot"]["snapshotSequence"]
            .as_u64()
            .context("sequence")?;
        let payload = json!({
            "requestCompletionMarker": true,
            "compactShell": case["compact"],
            "compactIds": case["compact"],
            "acceptShellDeltas": case["deltas"],
        });
        let any = &batches[0]["events"][0];
        let mut client = Client::subscribe(&shell, payload, head.try_into()?, any).await?;
        for theirs in &expected[..2] {
            same(&client.next().await?, theirs, &label);
        }

        let mut rest = &expected[2..];
        for batch in batches {
            let threads = serde_json::from_value(batch["threadIds"].clone())?;
            load(&client.filled.store, &batch["tables"], Some(threads)).await?;
            let events: Vec<Event> = serde_json::from_value(batch["events"].clone())?;
            let last = batch["sequences"].as_array().context("sequences")?;
            let last = last.iter().filter_map(Value::as_i64).max();
            let due = rest.partition_point(|item| item["sequence"].as_i64() <= last);
            let (theirs, later) = rest.split_at(due);
            rest = later;
            let ours = client.write(events).await?;
            same(
                &Value::Array(ours),
                &Value::Array(theirs.to_vec()),
                &format!("{label}, up to {last:?}"),
            );
        }
        assert!(rest.is_empty(), "{label}: {rest:?}");
        client.task.abort();
    }
    Ok(())
}

/// What a client gets when it comes back with the sequence it had.
#[tokio::test(start_paused = true)]
async fn resuming_from_a_cursor() -> Result<()> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let any = &fixture["batches"][0]["events"][0];
    let head = fixture["streams"][0]["expected"][0]["snapshot"]["snapshotSequence"]
        .as_u64()
        .context("sequence")?;
    let length = usize::try_from(head)?;

    let payload = json!({ "afterSequence": head, "requestCompletionMarker": true });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    let marker = client.next().await?;
    assert_eq!(
        marker,
        json!({ "kind": "synchronized", "throughSequence": head })
    );

    // Two events back: the rows of their two threads, then the marker.
    let payload = json!({ "afterSequence": head - 2, "requestCompletionMarker": true });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    for sequence in [head - 1, head] {
        let row = client.next().await?;
        assert_eq!(row["kind"], "thread.updated", "{row}");
        assert_eq!(row["sequence"], sequence, "{row}");
    }
    assert_eq!(client.next().await?["kind"], "synchronized");

    // A cursor this log never had.
    let payload = json!({ "afterSequence": head + 1, "httpSnapshotFallback": true });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    assert_eq!(client.next().await?, json!({ "kind": "snapshot-required" }));
    assert!(client.items.recv().await.is_none());
    client.task.await??;

    let payload = json!({ "afterSequence": head + 1 });
    let mut client = Client::subscribe(&shell, payload, length, any).await?;
    assert_eq!(client.next().await?["kind"], "snapshot");
    Ok(())
}

/// A number counts only with the run of the server that gave it: a log that was put back gives the same
/// ones for other events.
#[tokio::test(start_paused = true)]
async fn a_place_in_a_log_that_is_gone_gets_the_whole_list() -> Result<()> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let any = &fixture["batches"][0]["events"][0];
    let head = fixture["streams"][0]["expected"][0]["snapshot"]["snapshotSequence"]
        .as_i64()
        .context("sequence")?;
    let subscribe = async |after: i64, run: Value, is_fetched: bool| {
        let mut filled = Filled::new(&shell["tables"]).await?;
        filled.runs = Some(restored(head - 1));
        let mut payload = json!({ "afterSequence": after, "requestCompletionMarker": true });
        if !run.is_null() {
            payload["eventLogId"] = run;
        }
        if is_fetched {
            payload["httpSnapshotFallback"] = true.into();
        }
        let length = usize::try_from(head)?;
        Client::subscribe_to(filled, &shell, payload, length, any, "").await
    };
    let marker = |run: Option<&str>| {
        let mut marker = json!({ "kind": "synchronized", "throughSequence": head });
        if let Some(run) = run {
            marker["eventLogId"] = run.into();
        }
        marker
    };
    // Of this run, of the one that it goes on from, and of an app that names none.
    let mut client = subscribe(head, "now".into(), false).await?;
    assert_eq!(client.next().await?, marker(None));
    let mut client = subscribe(head - 1, "kept".into(), false).await?;
    assert_eq!(client.next().await?["sequence"], head);
    assert_eq!(client.next().await?, marker(Some("now")));
    let mut client = subscribe(head, Value::Null, false).await?;
    assert_eq!(client.next().await?, marker(Some("now")));

    // The first run ended before this one, and nobody knows the other.
    for (after, run) in [(head, "kept"), (head, "lost"), (1, "lost")] {
        let mut client = subscribe(after, run.into(), false).await?;
        let item = client.next().await?;
        assert_eq!(item["kind"], "snapshot", "{after} {run}");
        assert_eq!(item["snapshot"]["eventLogId"], "now");
        loop {
            let item = client.next().await?;
            if item["kind"] == "synchronized" {
                assert_eq!(item["eventLogId"], "now");
                break;
            }
        }
        let mut client = subscribe(after, run.into(), true).await?;
        assert_eq!(client.next().await?, json!({ "kind": "snapshot-required" }));
    }
    Ok(())
}

/// Stores one event of each, as `(aggregate kind, stream, type, payload)`.
fn stored(events: &[(&str, &str, &str, &str)]) -> String {
    let rows = events.iter().map(|(aggregate, stream, kind, payload)| {
        format!(
            "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version,
               event_type, occurred_at, actor_kind, payload_json, metadata_json,
               application_event_version)
             SELECT 'made:' || (SELECT MAX(sequence) FROM orchestration_events), '{aggregate}',
               '{stream}', (SELECT COUNT(*) + 100 FROM orchestration_events), '{kind}',
               '2026-01-03T00:00:00.000Z', 'server', '{payload}', '{{}}', 2;"
        )
    });
    rows.collect()
}

/// What the log deletes of what is older than a day: all but the newest event of
/// each thread and project.
const PRUNED: &str = "DELETE FROM orchestration_events AS event WHERE sequence < (
    SELECT MAX(sequence) FROM orchestration_events AS newer
    WHERE newer.aggregate_kind = event.aggregate_kind AND newer.stream_id = event.stream_id);
  INSERT INTO orchestration_v2_projection_metadata
    (projection_name, schema_version, last_sequence, updated_at)
  SELECT 'event-log-pruned-through', 2, MAX(sequence), '' FROM orchestration_events;";

/// The ids of the rows that a client gets which comes back with `after`, or the
/// first other kind of item.
async fn missed(after: u64, sql: &str) -> Result<Vec<String>> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let any = &fixture["batches"][0]["events"][0];
    let payload = json!({
        "afterSequence": after, "requestCompletionMarker": true, "httpSnapshotFallback": true,
    });
    let mut client = Client::subscribe_after(&shell, payload, 1, any, sql).await?;
    let (mut ids, mut last) = (Vec::new(), after);
    loop {
        let item = client.next().await?;
        let id = match item["kind"].as_str() {
            Some("thread.updated") => &item["thread"]["id"],
            Some("project.updated") => &item["project"]["id"],
            Some("synchronized") => {
                assert!(item["throughSequence"].as_u64() >= Some(last));
                return Ok(ids);
            }
            _ => &item["kind"],
        };
        ids.push(id.as_str().context("an id")?.to_owned());
        if let Some(sequence) = item["sequence"].as_u64() {
            assert!(sequence > last, "{item} after {last}");
            last = sequence;
        }
        if item["kind"] == "snapshot-required" {
            return Ok(ids);
        }
    }
}

/// The end of the fixture's log.
const HEAD: u64 = 108;

#[tokio::test(start_paused = true)]
async fn a_client_that_comes_back_gets_each_row_that_changed_once() -> Result<()> {
    let changed = stored(&[
        ("thread", "t-new", "thread.pinned", "{}"),
        ("project", "project:one", "project.updated", "{}"),
        ("thread", "t-parent", "thread.metadata-updated", "{}"),
        ("thread", "t-new", "thread.unpinned", "{}"),
    ]);
    let expected = ["project:one", "t-parent", "t-new"];
    assert_eq!(missed(HEAD, &changed).await?, expected);
    // Whatever the log deleted meanwhile.
    assert_eq!(missed(HEAD, &format!("{changed}{PRUNED}")).await?, expected);

    // Far more than are ever read again, of few threads.
    let many = vec![("thread", "t-new", "message.updated", "{}"); 1_200];
    let many = changed + &stored(&many);
    assert_eq!(missed(HEAD, &many).await?, expected);
    assert_eq!(missed(HEAD, &format!("{many}{PRUNED}")).await?, expected);
    // Of more threads than are worth it: the fixture has over fifty.
    assert_eq!(missed(1, &many).await?, ["snapshot-required"]);
    // Near, all of them.
    assert!(missed(1, "").await?.len() > 50);
    Ok(())
}

/// As upstream drops them from the live events (`isSubagentTranscriptEvent`).
#[tokio::test(start_paused = true)]
async fn what_a_subagents_row_does_not_show_is_not_sent() -> Result<()> {
    for (kind, payload, is_shown) in [
        ("message.updated", "{}", false),
        ("provider-turn.updated", "{}", false),
        (
            "turn-item.updated",
            r#"{"type":"assistant_message"}"#,
            false,
        ),
        ("turn-item.updated", r#"{"type":"user_message"}"#, true),
        ("turn-item.updated", r#"{"type":"secret_request"}"#, true),
        ("turn-item.updated", r#"{"type":"link_request"}"#, true),
        (
            "node.updated",
            r#"{"kind":"tool_call","runId":null}"#,
            false,
        ),
        (
            "node.updated",
            r#"{"kind":"root_turn","runId":"run:1"}"#,
            false,
        ),
        ("node.updated", r#"{"kind":"root_turn","runId":null}"#, true),
        ("run.updated", "{}", true),
    ] {
        let event = stored(&[("thread", "t-child", kind, payload)]);
        let expected: &[&str] = if is_shown { &["t-child"] } else { &[] };
        assert_eq!(missed(HEAD, &event).await?, expected, "{kind} {payload}");
        // Of any other thread all of them count.
        let event = stored(&[("thread", "t-new", kind, payload)]);
        assert_eq!(missed(HEAD, &event).await?, ["t-new"], "{kind} {payload}");
    }
    // One that is shown can be gone when a later one is not.
    let events = stored(&[
        ("thread", "t-child", "run.updated", "{}"),
        ("thread", "t-child", "message.updated", "{}"),
    ]);
    assert_eq!(
        missed(HEAD, &format!("{events}{PRUNED}")).await?,
        ["t-child"]
    );
    Ok(())
}

/// The project feed reads the log after a commit, while the threads' events are
/// handed over as they commit: either can be behind the other. The client
/// ignores what is not newer than what it has (`shellReducer.ts`:
/// `event.sequence <= snapshot.snapshotSequence`).
#[tokio::test(start_paused = true)]
async fn what_one_feed_reads_late_still_reaches_the_client() -> Result<()> {
    let shell = shell_fixture()?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/stream.json"))?;
    let any = &fixture["batches"][0]["events"][0];
    let thread = any["threadId"].as_str().context("a thread")?;
    for projects_late in [true, false] {
        let payload = json!({ "requestCompletionMarker": true });
        let head = usize::try_from(HEAD)?;
        let mut client = Client::subscribe(&shell, payload, head, any).await?;
        let mut cursor = 0;
        let mut apply = |item: &Value| {
            let identities = item.get("resolvedRepositoryIdentityRoots").is_some();
            match item["kind"].as_str() {
                Some("snapshot") if !identities => {
                    cursor = item["snapshot"]["snapshotSequence"].as_u64().unwrap_or(0);
                }
                Some("snapshot" | "synchronized") => {}
                _ => {
                    let sequence = item["sequence"].as_u64().unwrap_or(0);
                    assert!(sequence > cursor, "the client at {cursor} ignores {item}");
                    cursor = sequence;
                }
            }
        };
        loop {
            let item = client.next().await?;
            apply(&item);
            if item["kind"] == "synchronized" {
                break;
            }
        }

        // Two commits, the older one in the feed that is behind.
        let of_thread = ("thread", thread, "thread.metadata-updated", "{}");
        let of_project = ("project", "project:one", "project.updated", "{}");
        let commits = match projects_late {
            true => [of_project, of_thread],
            false => [of_thread, of_project],
        };
        let sql = stored(&commits);
        let write = client
            .filled
            .store
            .write(move |tx| tx.execute_batch(&sql).map_err(talia_store::Error::from));
        write.await?;
        let renamed = {
            let mut listed = client.listed.lock().unwrap_or_else(PoisonError::into_inner);
            listed[0].title = "Renamed".to_owned().try_into()?;
            listed[0].clone()
        };
        // Both events of a pair are of one thread: it is told of the later.
        let thread_event: Event = serde_json::from_value(any.clone())?;
        let thread_events = vec![thread_event; if projects_late { 2 } else { 1 }];
        let thread_write = Write {
            events: thread_events,
            ..Write::default()
        };
        let change = ProjectChange {
            sequence: i64::try_from(HEAD)? + if projects_late { 1 } else { 2 },
            project_id: renamed.id.as_str().to_owned(),
            project: Some(renamed),
        };
        if projects_late {
            client.sink.write(thread_write).await?;
            apply(&client.next().await?);
            client.projects.send(change)?;
        } else {
            client.projects.send(change)?;
            apply(&client.next().await?);
            client.sink.write(thread_write).await?;
        }
        let then = client.next().await?;
        apply(&then);
        assert_eq!(then["kind"], "snapshot", "{then}");
        let snapshot = &then["snapshot"];
        assert_eq!(snapshot["snapshotSequence"], HEAD + 2, "{then}");
        assert_eq!(snapshot["projects"][0]["title"], "Renamed", "{then}");
        client.task.abort();
    }
    Ok(())
}
