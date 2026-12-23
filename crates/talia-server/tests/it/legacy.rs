//! A thread that T3 Code had not converted from its old format, after
//! `talia import`: a person opens it, or writes in it before the background
//! work came to it.

use std::process::Stdio;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Need;
use talia_contracts_rpc::{
    OrchestrationDispatchCommandRpc, OrchestrationSubscribeShellRpc,
    OrchestrationSubscribeThreadRpc, SubscribeServerLifecycleRpc,
};
use talia_import::LegacyImporter;
use talia_kernel::{Env, EventSink};
use talia_log::Log;
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_store::rusqlite::{Connection, params};
use talia_store::{Options, StateDir, Store};

use crate::client::Client;
use crate::first_turn::use_fake_claude;
use crate::server::{Home, Server, path};

const THREAD: &str = "thread-of-old";
/// More than the two batches the server converts at a time.
const MESSAGES: usize = 120;

fn text(index: usize) -> String {
    format!("Old message {index}")
}

/// How far T3 Code got with the old thread before it was quit.
#[derive(Clone, Copy)]
enum Shells {
    /// The thread is listed, with its latest messages only.
    Made,
    Not,
}

/// The first step of the conversion, which makes what upstream's makes
/// (`talia-import`, `tests/it/legacy.rs`).
async fn make_shells(store: &Store) {
    let env = Env {
        uuids: Arc::new(Uuids::new(
            Arc::new(SystemRandom),
            Arc::new(SystemClock::new()),
        )),
        clock: Arc::new(SystemClock::new()),
    };
    let sink: Arc<dyn EventSink> = Arc::new(Log::new(store.clone(), env.clone()));
    let importer = LegacyImporter::new(
        Need::ready(Arc::new(store.clone())),
        Need::ready(sink),
        Need::ready(Arc::new(env)),
    );
    importer.reconcile_shells().await.expect("the shells");
}

/// The home of a T3 Code whose database is new enough and still has a thread of
/// the old format.
async fn old_home(home: &Home, shells: Shells) -> std::path::PathBuf {
    let source = home.path().join("source");
    let state = StateDir::new(source.join("userdata"));
    let store = Store::open(Options::new(state)).await.expect("a database");
    let project = home.project().display().to_string();
    store
        .exclusive(move |database| -> Result<(), talia_store::Error> {
            let at =
                |minute: usize| format!("2026-01-02T{:02}:{:02}:00.000Z", minute / 60, minute % 60);
            database.execute(
                "INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json,
                   created_at, updated_at) VALUES ('project-old', 'Old project', ?1, '[]', ?2, ?2)",
                params![project, at(0)],
            )?;
            // Pinned, so that the sweep of settlement leaves it alone.
            database.execute(
                "INSERT INTO projection_threads (thread_id, project_id, title,
                   model_selection_json, runtime_mode, interaction_mode, created_at, updated_at,
                   pinned_at)
                 VALUES (?1, 'project-old', 'From before',
                   '{\"instanceId\":\"claudeAgent\",\"model\":\"claude-sonnet-4-6\"}',
                   'full-access', 'default', ?2, ?3, ?2)",
                params![THREAD, at(0), at(MESSAGES)],
            )?;
            for index in 0..MESSAGES {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                database.execute(
                    "INSERT INTO projection_thread_messages (message_id, thread_id, role, text,
                       is_streaming, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
                    params![
                        format!("old-{index:03}"),
                        THREAD,
                        role,
                        text(index),
                        at(index + 1)
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .expect("the old rows");
    if let Shells::Made = shells {
        make_shells(&store).await;
    }
    store.close().await;
    source
}

async fn import(home: &Home, shells: Shells) {
    let source = old_home(home, shells).await;
    import_from(home, source).await;
}

async fn import_from(home: &Home, source: std::path::PathBuf) {
    let imported = tokio::process::Command::new(env!("CARGO_BIN_EXE_talia"))
        .env_clear()
        .env("PATH", path())
        .env("HOME", home.path().join("home"))
        .env(talia_agent_scope::SWITCH, "")
        .arg("import")
        .arg("--from")
        .arg(source)
        .arg("--to")
        .arg(home.base_dir())
        .stdin(Stdio::null())
        .output()
        .await
        .expect("the import runs");
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    use_fake_claude(home);
}

fn database(home: &Home) -> Connection {
    Connection::open(home.state_dir().join("statev2.sqlite")).expect("the database")
}

/// The words of the thread's messages, as a client that opens it gets them.
async fn opened(client: &mut Client) -> Vec<String> {
    let input = json!({ "threadId": THREAD, "requestCompletionMarker": true });
    let (_, items) = client
        .open::<OrchestrationSubscribeThreadRpc>(input)
        .await
        .expect("the thread opens");
    let first = serde_json::to_value(&items[0]).expect("JSON");
    let messages = first["projection"]["messages"].as_array();
    let messages = messages.unwrap_or_else(|| panic!("no messages in {first}"));
    messages
        .iter()
        .map(|message| message["text"].as_str().expect("a text").to_owned())
        .collect()
}

/// What the clients' toast is told last.
async fn migration(client: &mut Client) -> Value {
    let (id, mut items) = client
        .open::<SubscribeServerLifecycleRpc>(json!({}))
        .await
        .expect("the lifecycle");
    loop {
        for item in items {
            let item = serde_json::to_value(item).expect("JSON");
            if item["type"] == "legacyThreadMigration" && item["payload"]["status"] == "complete" {
                return item["payload"].clone();
            }
        }
        items = client.items::<SubscribeServerLifecycleRpc>(&id).await;
    }
}

#[tokio::test]
async fn an_old_thread_has_its_messages_after_an_import() {
    let home = Home::new();
    import(&home, Shells::Made).await;
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;

    let expected: Vec<String> = (0..MESSAGES).map(text).collect();
    assert_eq!(opened(&mut client).await, expected);
    assert_eq!(
        migration(&mut client).await,
        json!({"status": "complete", "totalThreadCount": 1})
    );
    drop(client);
    server.stop().await;

    // And again, from what is stored now.
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    assert_eq!(opened(&mut client).await, expected);
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn what_is_written_before_the_conversion_comes_after_the_old_messages() {
    let home = Home::new();
    import(&home, Shells::Not).await;
    // The background work cannot finish this thread.
    database(&home)
        .execute_batch(
            "CREATE TRIGGER held BEFORE INSERT ON orchestration_v2_projection_turn_items
             WHEN NEW.ordinal = 60 BEGIN SELECT RAISE(ABORT, 'held'); END",
        )
        .expect("a trigger");
    let server = Server::start(&home).await;
    let mut log = server.log.clone();
    let gave_up = "could not convert the transcript of an old thread";
    log.wait(|line| line.contains(gave_up).then_some(()))
        .await
        .expect("the conversion fails");
    database(&home)
        .execute_batch("DROP TRIGGER held")
        .expect("the trigger is gone");

    let mut client = Client::connect(&server).await;
    let sent = client
        .call::<OrchestrationDispatchCommandRpc>(json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": "command-new", "threadId": THREAD, "messageId": "message-new",
            "dispatchMode": {"type": "start_immediately"},
            "text": "A new message", "attachments": [],
        }))
        .await;
    assert!(sent.is_some(), "{}\n{}", client.report, server.log.text());
    // All of them were there before the command added to the thread.
    let before: i64 = database(&home)
        .query_row(
            "SELECT COUNT(*) FROM orchestration_events
             WHERE event_id LIKE 'migration:v1:message:%' AND sequence < (
               SELECT MIN(sequence) FROM orchestration_events
               WHERE event_type = 'message.updated'
                 AND json_extract(payload_json, '$.id') = 'message-new')",
            [],
            |row| row.get(0),
        )
        .expect("a count");
    assert_eq!(usize::try_from(before), Ok(MESSAGES));

    let words = opened(&mut client).await;
    let old: Vec<String> = (0..MESSAGES).map(text).collect();
    assert_eq!(words[..MESSAGES], old[..]);
    assert_eq!(words[MESSAGES], "A new message");
    // The new message has its place after all of them.
    let misplaced: i64 = database(&home)
        .query_row(
            "SELECT COUNT(*) FROM orchestration_v2_projection_turn_items AS new
             JOIN orchestration_v2_projection_turn_items AS old USING (thread_id)
             WHERE new.thread_id = ?1
               AND json_extract(new.payload_json, '$.messageId') = 'message-new'
               AND old.turn_item_id LIKE 'migration:v1:%' AND old.ordinal >= new.ordinal",
            [THREAD],
            |row| row.get(0),
        )
        .expect("a count");
    assert_eq!(misplaced, 0);
    drop(client);
    server.stop().await;
}

/// Returns once the thread list shows all of `threads` as settled.
async fn settled(client: &mut Client, threads: &[&String]) {
    let input = json!({"requestCompletionMarker": true});
    let (id, mut items) = client
        .open::<OrchestrationSubscribeShellRpc>(input)
        .await
        .expect("the thread list");
    let mut left: Vec<&str> = threads.iter().map(|id| id.as_str()).collect();
    loop {
        for item in items {
            let item = serde_json::to_value(item).expect("JSON");
            let listed = item["snapshot"]["threads"].as_array();
            let upserted = item.get("thread");
            for thread in listed.into_iter().flatten().chain(upserted) {
                if thread["settledOverride"] == "settled" {
                    left.retain(|id| thread["id"] != *id);
                }
            }
        }
        if left.is_empty() {
            return;
        }
        items = client.items::<OrchestrationSubscribeShellRpc>(&id).await;
    }
}

/// Old threads that settle by themselves at the first start keep the times
/// upstream's server leaves on them (`upstream/old_settle.mjs`, which writes
/// the old rows too).
#[tokio::test]
async fn old_threads_that_settle_at_the_first_start_keep_their_times() {
    let recorded: Value =
        serde_json::from_str(include_str!("../upstream/old_settle.expected.json"))
            .expect("the recording");
    let expected = recorded["threads"].as_object().expect("the threads");

    let home = Home::new();
    let source = home.path().join("source");
    let state = StateDir::new(source.join("userdata"));
    let store = Store::open(Options::new(state)).await.expect("a database");
    let seed = recorded["seed"].as_str().expect("the rows").to_owned();
    store
        .exclusive(move |database| -> Result<(), talia_store::Error> {
            Ok(database.execute_batch(&seed)?)
        })
        .await
        .expect("the old rows");
    store.close().await;
    std::fs::write(
        source.join("userdata/settings.json"),
        recorded["settings"].to_string(),
    )
    .expect("the settings");
    import_from(&home, source).await;

    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    migration(&mut client).await;
    let settling: Vec<&String> = expected
        .iter()
        .filter(|(_, thread)| thread["settledOverride"] == "settled")
        .map(|(id, _)| id)
        .collect();
    settled(&mut client, &settling).await;
    drop(client);
    server.stop().await;

    let database = database(&home);
    for (id, thread) in expected {
        let stored: String = database
            .query_row(
                "SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
                [id],
                |row| row.get(0),
            )
            .expect("the thread");
        let stored: Value = serde_json::from_str(&stored).expect("JSON");
        for key in ["settledOverride", "settledAt", "updatedAt"] {
            match thread[key].as_str() {
                // A time of the run: after the old ones.
                Some("now") => assert!(
                    stored[key].as_str().is_some_and(|at| at > "2026-01-03"),
                    "{id} {key}: {}",
                    stored[key]
                ),
                _ => assert_eq!(stored[key], thread[key], "{id} {key}"),
            }
        }
    }
}
