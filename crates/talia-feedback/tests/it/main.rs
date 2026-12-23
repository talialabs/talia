//! The cards of feedback reports against what upstream did with the same
//! steps (`tests/upstream/TaliaFeedback.test.ts`), over a real store and engine.

#![allow(clippy::unwrap_used)]

use std::error::Error as _;
use std::sync::{Arc, Mutex};

use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Registry, RpcError, RpcRequest};
use talia_contracts::ServerSettings;
use talia_feedback::FeedbackFeature;
use talia_fold::Fold;
use talia_kernel::{Dispatcher, EventSink, SettingsReader, Write};
use talia_log::LogFeature;
use talia_model::{Command, Event, InternalCommand};
use talia_reads::ReadsFeature;
use talia_store::{Options, StateDir, Store, rusqlite};

const THREAD: &str = "t-running";

struct Settings(Mutex<Value>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        let settings = self.0.lock().unwrap().clone();
        Arc::new(serde_json::from_value(settings).unwrap())
    }
    fn changes(&self) -> BoxStream<'static, ()> {
        Box::pin(futures_util::stream::pending())
    }
}

type Services = (Need<dyn Dispatcher>, Need<dyn EventSink>);

struct World {
    store: Arc<Store>,
    settings: Arc<Settings>,
    services: Mutex<Option<Services>>,
}

impl Feature for World {
    fn name(&self) -> &'static str {
        "world"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn SettingsReader>(Arc::clone(&self.settings) as _);
        app.provides(Arc::new(talia_kernel::testing::env()));
        *self.services.lock().unwrap() = Some((app.needs(), app.needs()));
    }
}

/// Without the times of a run, as the recorder writes them.
fn scrub(value: &Value) -> Value {
    match value {
        Value::String(text)
            if text.len() == 24 && text.ends_with('Z') && text.as_bytes()[10] == b'T' =>
        {
            json!("<at>")
        }
        Value::Array(items) => items.iter().map(scrub).collect(),
        Value::Object(fields) => {
            let fields = fields
                .iter()
                .map(|(key, value)| (key.clone(), scrub(value)));
            Value::Object(fields.collect())
        }
        other => other.clone(),
    }
}

/// The events of the thread since `sequence`, as the recorder has them.
async fn events(store: &Store, sequence: &mut i64) -> Value {
    let since = *sequence;
    let read = store.read(move |conn| {
        let mut query = conn.prepare(
            "SELECT sequence, command_id, event_type, payload_json FROM orchestration_events
             WHERE stream_id = ?1 AND sequence > ?2 ORDER BY sequence",
        )?;
        let rows = query.query_map((THREAD, since), |row| {
            let payload: String = row.get(3)?;
            let event = json!({
                "type": row.get::<_, String>(2)?,
                "commandId": row.get::<_, Option<String>>(1)?,
                "payload": serde_json::from_str::<Value>(&payload).unwrap(),
            });
            Ok((row.get::<_, i64>(0)?, event))
        })?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
    });
    let rows = read.await.unwrap();
    *sequence = rows.last().map_or(since, |row| row.0);
    // Not those the test itself writes, which have no command.
    let of_commands = rows
        .iter()
        .filter(|(_, event)| !event["commandId"].is_null());
    of_commands.map(|(_, event)| scrub(event)).collect()
}

/// The newest report in the database.
async fn last_report(store: &Store) -> Value {
    let read = store.read(|conn| {
        let mut query = conn.prepare("SELECT * FROM agent_feedback ORDER BY rowid DESC LIMIT 1")?;
        let names: Vec<String> = query.column_names().map(str::to_owned).collect();
        let mut rows = query.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(Value::Null);
        };
        let mut report = serde_json::Map::new();
        for (index, name) in names.into_iter().enumerate() {
            let value = match row.get::<_, rusqlite::types::Value>(index)? {
                rusqlite::types::Value::Integer(number) => json!(number),
                rusqlite::types::Value::Text(text) => json!(text),
                _ => Value::Null,
            };
            report.insert(name, value);
        }
        Ok::<_, talia_store::Error>(Value::Object(report))
    });
    scrub(&read.await.unwrap())
}

async fn apply(sink: &dyn EventSink, event: &Value) {
    let event: Event = serde_json::from_value(event.clone()).unwrap();
    let write = Write {
        events: vec![event],
        ..Write::default()
    };
    sink.write(write).await.unwrap();
}

async fn insert(store: &Store, report: &Value) {
    let id = report["id"].as_str().unwrap().to_owned();
    let sent = report["sent"].as_i64().unwrap();
    let trace = (!report["trace"].is_null()).then(|| report["trace"].to_string());
    let written = store.write(move |tx| {
        tx.execute(
            "INSERT INTO agent_feedback VALUES
             (:id, :thread, 'run:t-running:1', '2026-01-01T00:00:00.000Z', 'bug', 's', 'e', 'a',
              '', 1, :trace, 'mcp', :sent, NULL)",
            rusqlite::named_params! { ":id": id, ":thread": THREAD, ":trace": trace, ":sent": sent },
        )?;
        Ok::<_, talia_store::Error>(())
    });
    written.await.unwrap();
}

/// The feature over the thread that upstream's recording starts from.
struct Server {
    app: App,
    world: World,
    dispatcher: Arc<dyn Dispatcher>,
    sink: Arc<dyn EventSink>,
    _directory: tempfile::TempDir,
}

impl Server {
    /// As upstream has it, with feedback offered.
    async fn new(recorded: &Value) -> Self {
        Self::offering(recorded, true).await
    }

    async fn offering(recorded: &Value, offered: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())));
        let world = World {
            store: Arc::new(store.await.unwrap()),
            settings: Arc::new(Settings(Mutex::new(json!({})))),
            services: Mutex::default(),
        };
        let engine = talia_engine::EngineFeature;
        let features: [&dyn Feature; 6] = [
            &world,
            &LogFeature,
            &ReadsFeature,
            &Fold,
            &engine,
            &FeedbackFeature { offered },
        ];
        let app = talia_app::assemble(&features).expect("they fit");
        let (dispatcher, sink) = world.services.lock().unwrap().take().unwrap();
        let (dispatcher, sink) = (Arc::clone(dispatcher.get()), Arc::clone(sink.get()));
        for event in recorded["seed"].as_array().unwrap() {
            apply(&*sink, event).await;
        }
        Self {
            app,
            world,
            dispatcher,
            sink,
            _directory: directory,
        }
    }
}

async fn answer(app: &App, input: &Value) -> Result<Value, RpcError> {
    let request = RpcRequest::local("agentFeedback.answerRequest", input.clone());
    app.rpc.call(request).await
}

#[tokio::test]
async fn cards_are_shown_and_answered_as_upstream_does() {
    let recorded: Value = serde_json::from_str(include_str!("../answers.json")).unwrap();
    let server = Server::new(&recorded).await;
    let mut sequence = 0;
    events(&server.world.store, &mut sequence).await;

    for step in recorded["steps"].as_array().unwrap() {
        let label = &step["label"];
        let expected = step.get("error");
        if let Some(mode) = step.get("mode") {
            *server.world.settings.0.lock().unwrap() = json!({ "agentFeedback": { "mode": mode } });
        } else if let Some(event) = step.get("event") {
            apply(&*server.sink, event).await;
        } else if let Some(command) = step.get("record") {
            let command: InternalCommand = serde_json::from_value(command.clone()).unwrap();
            let command = Command::from(command);
            let done = server
                .dispatcher
                .dispatch(command, Default::default())
                .await;
            let error = done.err().map(|error| error.source().unwrap().to_string());
            assert_eq!(
                error.as_deref(),
                expected.map(|e| e.as_str().unwrap()),
                "{label}"
            );
        } else if let Some(input) = step.get("answer") {
            let expected = match expected {
                None => Ok(Value::Null),
                Some(error) => Err(RpcError::Fail(error.clone())),
            };
            assert_eq!(answer(&server.app, input).await, expected, "{label}");
        } else {
            insert(&server.world.store, &step["report"]).await;
        }
        assert_eq!(
            events(&server.world.store, &mut sequence).await,
            step["events"],
            "{label}"
        );
        assert_eq!(
            last_report(&server.world.store).await,
            step["lastReport"],
            "{label}"
        );
    }
}

#[tokio::test]
async fn two_answers_at_once_settle_a_card_once() {
    let recorded: Value = serde_json::from_str(include_str!("../answers.json")).unwrap();
    let server = Server::new(&recorded).await;
    let card: InternalCommand =
        serde_json::from_value(recorded["steps"][1]["record"].clone()).unwrap();
    let shown = server
        .dispatcher
        .dispatch(Command::from(card), Default::default());
    shown.await.unwrap();
    let input = |given: &str| {
        let item = &recorded["steps"][1]["record"]["turnItemId"];
        json!({ "threadId": THREAD, "turnItemId": item, "answer": given })
    };
    let (send, decline) = (input("send"), input("decline"));
    let (sent, declined) = tokio::join!(answer(&server.app, &send), answer(&server.app, &decline));
    let late = json!({ "_tag": "AgentFeedbackRequestError", "reason": "already_answered" });
    let refused = Err(RpcError::Fail(late));
    assert!(
        (sent.is_ok() && declined == refused) || (declined.is_ok() && sent == refused),
        "{sent:?} {declined:?}"
    );
}

/// talia offers agents no feedback. A card that is still open in imported data
/// can be closed, and Send keeps the report whatever the setting says.
#[tokio::test]
async fn an_old_card_is_answered_while_feedback_is_not_offered() {
    let recorded: Value = serde_json::from_str(include_str!("../answers.json")).unwrap();
    let step = &recorded["steps"][1];
    for (given, kept, status) in [("send", true, "cancelled"), ("decline", false, "declined")] {
        let server = Server::offering(&recorded, false).await;
        let card: InternalCommand = serde_json::from_value(step["record"].clone()).unwrap();
        let shown = server
            .dispatcher
            .dispatch(Command::from(card), Default::default());
        shown.await.unwrap();
        *server.world.settings.0.lock().unwrap() = json!({ "agentFeedback": { "mode": "off" } });
        let item = &step["record"]["turnItemId"];
        let input = json!({ "threadId": THREAD, "turnItemId": item, "answer": given });
        assert_eq!(
            answer(&server.app, &input).await,
            Ok(Value::Null),
            "{given}"
        );
        let report = last_report(&server.world.store).await;
        assert_eq!(!report.is_null(), kept, "{given}: {report}");
        let mut sequence = 0;
        let told = events(&server.world.store, &mut sequence).await.to_string();
        assert!(told.contains(status), "{given}: {told}");
    }
}
