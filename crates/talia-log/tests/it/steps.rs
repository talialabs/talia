//! The deletion of old tool calls. The cases are those of upstream's own tests
//! (`ProjectionMaintenance.test.ts`, 82b9c8121 and 3d573831ac), and that nothing
//! goes unless the setting says so.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, EventSink, SettingsReader, Write};
use talia_log::{Log, Steps};
use talia_model::{Event, Timestamp};
use talia_prims::ManualClock;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

use crate::records::*;

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The settings as a file would give them; it counts how often it is asked.
struct Settings {
    file: Mutex<Value>,
    asked: Mutex<u32>,
    /// Off from this question on.
    off_after: Mutex<Option<u32>>,
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        let mut asked = self.asked.lock().unwrap();
        *asked += 1;
        if self
            .off_after
            .lock()
            .unwrap()
            .is_some_and(|last| *asked > last)
        {
            return Arc::new(typed(&json!({ "deleteOldToolCalls": false })));
        }
        Arc::new(typed(&self.file.lock().unwrap()))
    }
}

struct World {
    log: Log,
    store: Store,
    clock: ManualClock,
    settings: Arc<Settings>,
    _directory: TempDir,
}

fn at(minutes: i64) -> Value {
    let start: Timestamp = typed(&json!(AT));
    let at = Timestamp::from_epoch_millis(start.epoch_millis() + minutes * 60_000);
    json!(at.unwrap())
}

impl World {
    async fn new() -> Self {
        let directory = TempDir::new().unwrap();
        let options = Options::new(StateDir::new(directory.path()));
        let store = Store::open(options).await.unwrap();
        let start: Timestamp = typed(&json!(AT));
        let clock = ManualClock::at(start.epoch_millis());
        let env = Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        };
        let settings = Arc::new(Settings {
            file: Mutex::new(json!({ "deleteOldToolCalls": true })),
            asked: Mutex::default(),
            off_after: Mutex::default(),
        });
        Self {
            log: Log::with_settings(store.clone(), env, settings.clone()),
            store,
            clock,
            settings,
            _directory: directory,
        }
    }

    async fn write(&self, events: Vec<Event>) {
        let write = Write {
            events,
            ..Write::default()
        };
        assert!(self.log.write(write).await.unwrap().committed);
    }

    async fn thread(&self, id: &str, more: Value) {
        let mut thread = thread(&format!("thread:{id}"));
        merge(&mut thread, more);
        let of = format!("thread:{id}");
        self.write(vec![about(
            &of,
            &format!("event:{id}"),
            "thread.created",
            &thread,
        )])
        .await;
    }

    async fn items(&self, id: &str, items: Vec<Value>) {
        let of = format!("thread:{id}");
        let events = items.into_iter().map(|mut item| {
            let name = format!("{id}/{}", item["id"].as_str().unwrap());
            item["id"] = json!(name);
            item["threadId"] = json!(of);
            about(&of, &format!("event:{name}"), "turn-item.updated", &item)
        });
        self.write(events.collect()).await;
    }

    /// The items of a thread by their place, each by its name in it.
    async fn left(&self, id: &str) -> Vec<String> {
        let skip = id.len() + 1;
        let rows = self.payloads(id).await.into_iter();
        rows.map(|item| item["id"].as_str().unwrap()[skip..].to_owned())
            .collect()
    }

    async fn payloads(&self, id: &str) -> Vec<Value> {
        let thread = format!("thread:{id}");
        let read = self.store.read(move |conn| {
            let sql = "SELECT payload_json FROM orchestration_v2_projection_turn_items
                WHERE thread_id = ?1 ORDER BY ordinal";
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([thread], |row| row.get::<_, String>(0))?;
            let rows = rows.collect::<Result<Vec<_>, _>>()?;
            Ok::<_, talia_store::Error>(rows)
        });
        let rows = read.await.unwrap().into_iter();
        rows.map(|text| serde_json::from_str(&text).unwrap())
            .collect()
    }

    /// The threads with the mark that steps of them were deleted.
    async fn marked(&self) -> Vec<String> {
        let read = self.store.read(|conn| {
            let sql = "SELECT substr(projection_name, length(?1) + 1)
                FROM orchestration_v2_projection_metadata
                WHERE projection_name LIKE ?1 || '%' ORDER BY 1";
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([talia_timeline::DELETED_STEPS], |row| row.get(0))?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<String>, _>>()?)
        });
        read.await.unwrap()
    }

    async fn pass(&self) -> Steps {
        self.log.prune_steps().await.unwrap()
    }

    async fn run(&self, sql: &'static str) {
        let write = self
            .store
            .write(move |tx| Ok::<_, talia_store::Error>(tx.execute(sql, [])?));
        assert!(write.await.unwrap() > 0);
    }
}

fn merge(record: &mut Value, more: Value) {
    let Value::Object(more) = more else { return };
    for (key, value) in more {
        record[key] = value;
    }
}

fn item(name: &str, ordinal: u32, more: Value) -> Value {
    let mut item = json!({
        "id": name, "threadId": "", "runId": null, "nodeId": null, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": ordinal,
        "status": "completed", "title": null, "startedAt": AT, "completedAt": AT, "updatedAt": AT,
        "type": "dynamic_tool", "toolName": "Read", "input": {}, "output": "text",
    });
    merge(&mut item, more);
    item
}

fn command(name: &str, ordinal: u32, output: &str, more: Value) -> Value {
    let mut item = item(
        name,
        ordinal,
        json!({ "type": "command_execution", "input": "make" }),
    );
    item.as_object_mut().unwrap().remove("toolName");
    item["output"] = json!(output);
    merge(&mut item, more);
    item
}

fn compaction(name: &str, ordinal: u32) -> Value {
    let mut item = item(
        name,
        ordinal,
        json!({ "type": "compaction", "driver": "claudeAgent" }),
    );
    for key in ["toolName", "input", "output"] {
        item.as_object_mut().unwrap().remove(key);
    }
    item
}

const ALL: [&str; 7] = [
    "read",
    "unnamed",
    "thinking",
    "failed",
    "page",
    "recording",
    "answer",
];

/// Two calls and a thought that go, and all that stays.
fn steps() -> Vec<Value> {
    let mut thinking = item("thinking", 3, json!({ "type": "reasoning", "text": "Hm" }));
    let mut answer = item(
        "answer",
        7,
        json!({
            "type": "assistant_message", "messageId": "message:1", "text": "Done",
            "attachments": [], "streaming": false,
        }),
    );
    thinking["streaming"] = json!(false);
    for item in [&mut thinking, &mut answer] {
        for key in ["toolName", "input", "output"] {
            item.as_object_mut().unwrap().remove(key);
        }
    }
    vec![
        item("read", 1, json!({})),
        item("unnamed", 2, json!({ "toolName": null })),
        thinking,
        item("failed", 4, json!({ "status": "failed" })),
        item(
            "page",
            5,
            json!({ "output": { "htmlRender": { "attachmentId": "page" } } }),
        ),
        item(
            "recording",
            6,
            json!({ "toolName": "mcp__t3-code__preview_recording_stop" }),
        ),
        answer,
    ]
}

fn lineage(parent: &str, relation: &str, side: bool) -> Value {
    let mut lineage = json!({
        "parentThreadId": parent, "rootThreadId": parent, "relationshipToParent": relation,
    });
    if side {
        lineage["sideChat"] = json!(true);
    }
    json!({ "lineage": lineage })
}

fn fork_of(source: &str, more: Value) -> Value {
    let source = format!("thread:{source}");
    let mut fork = json!({
        "forkedFrom": { "type": "run", "threadId": source, "runId": "run:1" },
    });
    merge(&mut fork, more);
    fork
}

#[tokio::test]
async fn steps_of_idle_threads_go_and_what_a_person_reads_stays() {
    let world = World::new().await;
    let subagent = lineage("thread:main", "subagent", false);
    let threads = [
        ("child", subagent.clone()),
        ("main", json!({})),
        ("side", lineage("thread:main", "fork", true)),
        ("working", subagent.clone()),
        ("forked", json!({})),
        ("native", subagent),
        ("damaged", json!({})),
    ];
    for (id, more) in &threads {
        world.thread(id, more.clone()).await;
        world.items(id, steps()).await;
    }
    // A live fork of a deleted fork still shows the first thread's steps.
    world
        .thread("fork", fork_of("forked", json!({ "deletedAt": AT })))
        .await;
    world
        .thread("fork-of-fork", fork_of("fork", json!({})))
        .await;
    let run = run("run:working", "thread:working", "running", "attempt:1");
    let mut root = node("node:native", "thread:native", "running");
    root["runId"] = Value::Null;
    world
        .write(vec![
            about("thread:working", "event:run", "run.created", &run),
            about("thread:native", "event:root", "node.updated", &root),
        ])
        .await;
    world
        .run(
            "UPDATE orchestration_v2_projection_threads SET payload_json = ''
             WHERE thread_id = 'thread:damaged'",
        )
        .await;

    let kept = &ALL[3..];
    let left = || async {
        let mut left = Vec::new();
        for (id, _) in &threads {
            left.push(world.left(id).await);
        }
        left
    };
    world.clock.advance(47 * HOUR).await;
    assert_eq!(world.pass().await, Steps::default());
    assert!(left().await.iter().all(|items| items[..] == ALL));

    world.clock.advance(HOUR).await;
    assert_eq!(world.pass().await.deleted, 3);
    let now = left().await;
    assert_eq!(now[0], kept);
    assert!(now[1..].iter().all(|items| items[..] == ALL));

    world.clock.advance(28 * 24 * HOUR).await;
    assert_eq!(world.pass().await.deleted, 3);
    let now = left().await;
    assert_eq!(now[..2], [kept, kept]);
    assert!(now[2..].iter().all(|items| items[..] == ALL));

    // Those two say so, for the folds that a client still shows of them.
    assert_eq!(world.marked().await, ["thread:child", "thread:main"]);

    // Nothing is left to do.
    assert_eq!(world.pass().await, Steps::default());
}

/// Nobody can say what a damaged row was.
#[tokio::test]
async fn a_damaged_step_stays() {
    let world = World::new().await;
    world.thread("main", json!({})).await;
    let mut items = steps();
    items.push(command("command", 8, "text", json!({})));
    world.items("main", items).await;
    world
        .run(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = substr(payload_json, 1, 40)
             WHERE type IN ('command_execution', 'reasoning', 'dynamic_tool')
               AND turn_item_id NOT LIKE '%/read'",
        )
        .await;
    world.clock.advance(400 * 24 * HOUR).await;
    // The one that is whole.
    assert_eq!(world.pass().await.deleted, 1);
    assert_eq!(world.pass().await, Steps::default());
}

#[tokio::test]
async fn output_from_before_a_compaction_goes_two_days_later() {
    let world = World::new().await;
    let log = format!("{}exited with exit code 2", "line\n".repeat(4_000));
    let items = || {
        vec![
            command("command", 1, &log, json!({})),
            item(
                "tool",
                2,
                json!({
                    "input": { "path": "a.ts", "content": "x".repeat(20_000) },
                    "output": { "threadId": "thread:linked", "text": log },
                }),
            ),
            item(
                "recording",
                3,
                json!({
                    "toolName": "mcp__t3-code__preview_recording_stop",
                    "output": { "id": "recording", "note": log },
                }),
            ),
            item(
                "other-conversation",
                4,
                json!({ "providerThreadId": "provider-thread:other", "output": log }),
            ),
            command("finished-after", 5, &log, json!({ "updatedAt": at(1) })),
            command("failed", 6, &log, json!({ "status": "failed" })),
            compaction("compaction", 7),
            command("later", 8, &log, json!({})),
        ]
    };
    world.thread("compacted", json!({})).await;
    world.items("compacted", items()).await;
    world
        .thread("side", lineage("thread:compacted", "fork", true))
        .await;
    world.items("side", items()).await;
    world.thread("forked", json!({})).await;
    world.items("forked", items()).await;
    world.thread("fork", fork_of("forked", json!({}))).await;
    let before = world.payloads("compacted").await;
    let (side, forked) = (world.payloads("side").await, world.payloads("forked").await);

    world.clock.advance(47 * HOUR).await;
    assert_eq!(world.pass().await, Steps::default());
    world.clock.advance(HOUR).await;
    let steps = world.pass().await;
    assert_eq!((steps.deleted, steps.shortened), (0, 2));

    let after = world.payloads("compacted").await;
    assert_eq!(after[2..], before[2..]);
    assert_eq!(world.payloads("side").await, side);
    assert_eq!(world.payloads("forked").await, forked);
    let (command, tool) = (&after[0], &after[1]);
    let output = command["output"].as_str().unwrap();
    assert!(output.starts_with("[truncated]\n") && output.ends_with("exited with exit code 2"));
    // The red mark outlives the output it was read from.
    assert_eq!(command["outputIndicatesFailure"], true);
    assert_eq!(tool["output"], json!({ "threadId": "thread:linked" }));
    assert_eq!(tool["outputExpired"], true);
    assert_eq!(tool["input"]["path"], "a.ts");
    let content = tool["input"]["content"].as_str().unwrap();
    assert!(
        content.contains("\n[15968 characters removed]\n"),
        "{content}"
    );

    assert_eq!(world.pass().await, Steps::default());
}

#[tokio::test]
async fn nothing_goes_unless_the_setting_is_on() {
    let world = World::new().await;
    world.thread("main", json!({})).await;
    let mut items = steps();
    items.push(command("long", 8, &"x".repeat(9_000), json!({})));
    items.push(compaction("compaction", 9));
    world.items("main", items).await;
    let before = world.payloads("main").await;
    world.clock.advance(400 * 24 * HOUR).await;

    for file in [json!({}), json!({ "deleteOldToolCalls": false })] {
        *world.settings.file.lock().unwrap() = file;
        assert_eq!(world.pass().await, Steps::default());
    }
    // Without anything that knows the settings.
    let env = Env {
        clock: Arc::new(world.clock.clone()),
        uuids: Arc::new(CountingUuids::default()),
    };
    let log = Log::new(world.store.clone(), env);
    assert_eq!(log.prune_steps().await.unwrap(), Steps::default());
    assert_eq!(world.payloads("main").await, before);
    assert!(world.marked().await.is_empty());
}

/// However far a pass is, no write begins once the setting is off.
#[tokio::test]
async fn turning_it_off_stops_a_pass() {
    let world = World::new().await;
    world.thread("main", json!({})).await;
    let items = (1..=120).map(|at| item(&format!("{at}"), at, json!({})));
    world.items("main", items.collect()).await;
    world.clock.advance(31 * 24 * HOUR).await;

    let asked = *world.settings.asked.lock().unwrap();
    // For the page of threads, and for the first write.
    *world.settings.off_after.lock().unwrap() = Some(asked + 2);
    assert_eq!(world.pass().await.deleted, 50);
    assert_eq!(world.left("main").await.len(), 70);
    *world.settings.off_after.lock().unwrap() = None;
    assert_eq!(world.pass().await.deleted, 70);
}

/// The nodes of the calls go with them, and no other.
#[tokio::test]
async fn a_step_takes_its_own_node_along() {
    let world = World::new().await;
    world.thread("main", json!({})).await;
    let mut call = node("node:call", "thread:main", "completed");
    call["kind"] = json!("tool_call");
    let root = node("node:root", "thread:main", "completed");
    let calls = vec![
        about("thread:main", "event:call", "node.updated", &call),
        about("thread:main", "event:root", "node.updated", &root),
    ];
    world.write(calls).await;
    let of = |name: &str, ordinal, node: &str| item(name, ordinal, json!({ "nodeId": node }));
    world
        .items(
            "main",
            vec![of("a", 1, "node:call"), of("b", 2, "node:root")],
        )
        .await;
    world.clock.advance(31 * 24 * HOUR).await;
    assert_eq!(world.pass().await.deleted, 2);
    let nodes = world.store.read(|conn| {
        let sql = "SELECT group_concat(node_id) FROM orchestration_v2_projection_nodes";
        Ok::<String, talia_store::Error>(conn.query_row(sql, [], |row| row.get(0))?)
    });
    assert_eq!(nodes.await.unwrap(), "node:root");
}
