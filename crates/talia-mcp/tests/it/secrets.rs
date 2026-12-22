//! `request_secret` over the endpoint and the card's RPC, over a real store and
//! engine, against what upstream did (`tests/upstream/TaliaMcpSecrets.test.ts`).

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;
use talia_app::{Feature, Need, Registry, RpcError};
use talia_contracts::SecretReference;
use talia_fold::Fold;
use talia_kernel::McpLease;
use talia_kernel::{Dispatcher, EventSink, SecretReader, Sessions, Write};
use talia_log::LogFeature;
use talia_model::{Command, CommandId, Event, InternalCommand};
use talia_provider::{McpSession, Secret};
use talia_reads::ReadsFeature;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

use crate::support::{World, fixture};

const THREAD: &str = "t-running";
const RUN: &str = "run:t-running:1";

type Services = (Need<dyn Dispatcher>, Need<dyn EventSink>);

/// The log, the reads and the engine over one store.
struct Stack {
    store: Arc<Store>,
    services: Mutex<Option<Services>>,
    live: Option<Arc<dyn Sessions>>,
    reader: Option<Arc<dyn SecretReader>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        if let Some(live) = &self.live {
            app.provides::<dyn Sessions>(Arc::clone(live));
        }
        if let Some(reader) = &self.reader {
            app.provides::<dyn SecretReader>(Arc::clone(reader));
        }
        *self.services.lock().unwrap() = Some((app.needs(), app.needs()));
    }
}

pub(crate) struct Server {
    pub(crate) world: World,
    store: Arc<Store>,
    dispatcher: Arc<dyn Dispatcher>,
    sink: Arc<dyn EventSink>,
    directory: TempDir,
    /// One signed-in agent, so that a retry names the same commands.
    pub(crate) session: Arc<McpSession>,
    _lease: McpLease,
    /// The last event read.
    sequence: i64,
}

/// An event, a result or a card as both sides write it: without times, this
/// server's name for the caller, or the folders of the machine.
fn normal(value: &Value, directory: &Path) -> Value {
    let secrets = directory.join("secrets");
    match value {
        Value::String(text) if is_time(text) => json!("<at>"),
        Value::String(text) => {
            let text = text.replace(secrets.to_str().unwrap(), "<secrets>");
            json!(without_namespace(&text))
        }
        Value::Array(items) => items.iter().map(|item| normal(item, directory)).collect(),
        Value::Object(fields) => {
            let fields = fields.iter();
            let fields = fields.map(|(key, value)| (key.clone(), normal(value, directory)));
            Value::Object(fields.collect())
        }
        other => other.clone(),
    }
}

fn is_time(text: &str) -> bool {
    text.len() == 24 && text.ends_with('Z') && text.as_bytes()[10] == b'T'
}

/// A command id holds the caller's credential, which the recorder names.
fn without_namespace(text: &str) -> String {
    let Some(rest) = text.strip_prefix("command:mcp:") else {
        return text.to_owned();
    };
    let rest = rest.split_once(':').map_or("", |(_, rest)| rest);
    format!("command:mcp:namespace-talia:{rest}")
}

impl Server {
    async fn new() -> Self {
        Self::over(None).await
    }

    /// The server over the seeded thread, with these live agents.
    pub(crate) async fn over(live: Option<Arc<dyn Sessions>>) -> Self {
        Self::with(live, None).await
    }

    async fn with(live: Option<Arc<dyn Sessions>>, reader: Option<Arc<dyn SecretReader>>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("environment-id"), "here\n").unwrap();
        // The recorder's salt, so refs and file names are upstream's.
        let secrets = directory.path().join("secrets");
        fs::create_dir(&secrets).unwrap();
        let salt: Vec<u8> = (0..32).collect();
        fs::write(secrets.join("secret-request-salt.bin"), salt).unwrap();
        let store = Store::open(Options::new(StateDir::new(directory.path())));
        let stack = Stack {
            store: Arc::new(store.await.unwrap()),
            services: Mutex::default(),
            live,
            reader,
        };
        let world = World::stored(directory.path(), &stack);
        let (session, lease) = world.sign_in(THREAD).await;
        let (dispatcher, sink) = stack.services.lock().unwrap().take().unwrap();
        let mut server = Self {
            world,
            session,
            _lease: lease,
            store: stack.store,
            dispatcher: Arc::clone(dispatcher.get()),
            sink: Arc::clone(sink.get()),
            directory,
            sequence: 0,
        };
        for event in fixture("wire/secret-tools.json")["seed"]
            .as_array()
            .unwrap()
        {
            server.apply(event).await;
        }
        server.events().await;
        server
    }

    async fn apply(&self, event: &Value) {
        let event: Event = serde_json::from_value(event.clone()).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        self.sink.write(write).await.unwrap();
    }

    /// The events of the thread since the last look, as the recorder has them.
    async fn events(&mut self) -> Vec<Value> {
        let since = self.sequence;
        let read = self.store.read(move |connection| {
            let mut query = connection.prepare(
                "SELECT sequence, command_id, event_type, payload_json FROM orchestration_events \
                 WHERE stream_id = ?1 AND sequence > ?2 ORDER BY sequence",
            )?;
            let rows = query.query_map((THREAD, since), |row| {
                let sequence: i64 = row.get(0)?;
                let command: Option<String> = row.get(1)?;
                let kind: String = row.get(2)?;
                let payload: String = row.get(3)?;
                Ok((sequence, command, kind, payload))
            })?;
            Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
        });
        let rows = read.await.unwrap();
        self.sequence = rows.last().map_or(since, |row| row.0);
        let event = |(_, command, kind, payload): (i64, Option<String>, String, String)| {
            let payload: Value = serde_json::from_str(&payload).unwrap();
            json!({ "type": kind, "commandId": command, "payload": payload })
        };
        // Not the events the test itself writes, which have no command.
        let commands = rows.into_iter().filter(|row| row.1.is_some());
        commands.map(event).collect()
    }

    fn item(&self, arguments: &Value) -> String {
        let id = arguments["clientRequestId"].as_str().unwrap().trim();
        talia_prims::ids::join(
            "turn-item:secret-request",
            &[THREAD, &format!("{RUN}:{id}")],
        )
    }

    /// The card's status, if there is one.
    async fn status(&self, item: &str) -> Option<String> {
        let item = item.to_owned();
        let read = self.store.read(move |connection| {
            let mut query = connection.prepare(
                "SELECT payload_json FROM orchestration_v2_projection_turn_items \
                 WHERE turn_item_id = ?1",
            )?;
            let mut rows = query.query_map((item,), |row| row.get::<_, String>(0))?;
            Ok::<_, talia_store::Error>(rows.next().transpose()?)
        });
        let payload = read.await.unwrap()?;
        let payload: Value = serde_json::from_str(&payload).unwrap();
        payload["secretStatus"].as_str().map(str::to_owned)
    }

    /// The card a call opened, once it is there.
    async fn open_card(&self, item: &str) {
        for _ in 0..100_000 {
            if self.status(item).await.as_deref() == Some("pending") {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("no open card {item}");
    }

    async fn call(&self, arguments: Value) -> Value {
        let params = json!({ "name": "request_secret", "arguments": arguments });
        self.world.ask(&self.session, "tools/call", params).await
    }

    /// One call, with `meanwhile` done while it waits. Time passes a
    /// millisecond at a time until it returns.
    async fn call_while(&self, arguments: Value, meanwhile: impl Future<Output = ()>) -> Value {
        let done = AtomicBool::new(false);
        let call = async {
            let answer = self.call(arguments).await;
            done.store(true, Ordering::SeqCst);
            answer
        };
        let rest = async {
            meanwhile.await;
            while !done.load(Ordering::SeqCst) {
                if self.world.clock.sleepers() > 0 {
                    self.world.clock.advance(Duration::from_millis(1)).await;
                }
                tokio::task::yield_now().await;
            }
        };
        tokio::join!(call, rest).0
    }

    /// The card's RPC, checked against upstream's answer.
    async fn answer(&self, item: &str, recorded: &Value, label: &Value) {
        let payload = json!({
            "threadId": THREAD, "turnItemId": item, "answer": recorded["answer"],
        });
        let answered = self.world.rpc("secrets.answerRequest", payload).await;
        match recorded.get("error") {
            None => assert_eq!(answered.ok(), Some(Value::Null), "{label}"),
            Some(error) => {
                let RpcError::Fail(failure) = answered.unwrap_err() else {
                    panic!("{label}: not a declared failure");
                };
                assert_eq!(&failure, error, "{label}");
            }
        }
    }

    async fn record(&self, item: &str, command: &str, status: &str, label: &str, reason: &str) {
        let command: InternalCommand = serde_json::from_value(json!({
            "type": "secret_request.record", "commandId": CommandId::new(command.to_owned()).unwrap(),
            "threadId": THREAD, "runId": RUN, "nodeId": "node:t-running:root",
            "turnItemId": item, "label": label, "reason": reason, "secretStatus": status,
        }))
        .unwrap();
        let command = Command::from(command);
        self.dispatcher
            .dispatch(command, Default::default())
            .await
            .unwrap();
    }

    fn check_files(&self, files: &Value, label: &Value) {
        let secrets = self.directory.path().join("secrets");
        for file in files.as_array().unwrap() {
            let path = file["path"].as_str().unwrap();
            let path = path.replace("<secrets>", secrets.to_str().unwrap());
            let content = fs::read_to_string(&path).unwrap();
            assert_eq!(content, file["content"], "{label}");
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(json!(mode(Path::new(&path))), file["mode"], "{label}");
            let folder = Path::new(&path).parent().unwrap();
            assert_eq!(json!(mode(folder)), file["folderMode"], "{label}");
        }
    }
}

#[tokio::test]
async fn request_secret_does_what_upstream_does() {
    logs();
    let recorded = fixture("wire/secret-tools.json");
    let mut server = Server::new().await;
    let directory = server.directory.path().to_owned();
    let mut calls = 0;
    let mut pasted = None;
    for call in recorded["calls"].as_array().unwrap() {
        let label = &call["label"];
        let arguments = call["arguments"].clone();
        let item = match arguments["clientRequestId"].is_string() {
            true => server.item(&arguments),
            false => String::new(),
        };
        let meanwhile = async {
            if let Some(answers) = call.get("answers") {
                server.open_card(&item).await;
                if let Some(snooze) = call.get("snooze") {
                    server.apply(snooze).await;
                }
                for answer in answers.as_array().unwrap() {
                    server.answer(&item, answer, label).await;
                }
            } else if call.get("closeCard").is_some() {
                server.open_card(&item).await;
                let close = format!("close:{item}");
                let reason = arguments["reason"].as_str().unwrap();
                let title = arguments["label"].as_str().unwrap();
                server
                    .record(&item, &close, "cancelled", title, reason)
                    .await;
            } else if let Some(run) = call.get("run") {
                server.open_card(&item).await;
                server.apply(run).await;
            }
        };
        let answer = server.call_while(arguments.clone(), meanwhile).await;
        let mut expected = call.clone();
        // A pasted value's file is named after the caller's credential: it is
        // this server's own, and the same when the call is retried.
        if arguments.get("value").is_some()
            && let Some(file) = answer["result"]["structuredContent"]["file"].as_str()
        {
            let ours = normal(&json!(file), &directory);
            let theirs = &call["result"]["structuredContent"]["file"];
            let text = call
                .to_string()
                .replace(theirs.as_str().unwrap(), ours.as_str().unwrap());
            expected = serde_json::from_str(&text).unwrap();
            let first = pasted.get_or_insert_with(|| file.to_owned());
            assert_eq!(first, file, "{label}");
        }
        let call = &expected;
        match call.get("error") {
            Some(error) => assert_eq!(&answer["error"], error, "{label}"),
            None => {
                let result = normal(&answer["result"], &directory);
                assert_eq!(result, call["result"], "{label}");
            }
        }
        for answer in call
            .get("after")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            server.answer(&item, answer, label).await;
        }
        server.check_files(&call["files"], label);
        let events: Value = server.events().await.into();
        assert_eq!(
            normal(&events, &directory),
            normal(&call["events"], &directory),
            "{label}"
        );
        if let Some(restore) = call.get("restore") {
            server.apply(restore).await;
            server.events().await;
        }
        calls += 1;
    }
    assert_eq!(calls, 28);

    // A card nobody waits for, whose run then ends.
    let orphan = "turn-item:secret-request:t-running:orphan";
    let open = format!("open:{orphan}");
    server
        .record(orphan, &open, "pending", "Orphan", "Nobody waits.")
        .await;
    let events: Value = server.events().await.into();
    let expected = &recorded["orphan"]["opened"];
    assert_eq!(normal(&events, &directory), normal(expected, &directory));
    server.apply(&recorded["orphan"]["ended"]).await;
    let nothing = "turn-item:secret-request:nothing";
    let answers = &recorded["orphan"]["answers"];
    server.answer(orphan, &answers[0], &json!("orphan")).await;
    server.answer(nothing, &answers[1], &json!("nothing")).await;
    let arguments = json!({
        "label": "GitHub token", "reason": "Used as GH_TOKEN.", "clientRequestId": "afterwards",
    });
    let answer = server.call(arguments).await;
    assert_eq!(answer["result"], recorded["afterTheRun"]["result"]);
}

/// Everything the server logs while the tests of this binary run.
static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

#[derive(Clone)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn logs() -> Arc<Mutex<Vec<u8>>> {
    let logs = LOGS.get_or_init(|| {
        let logs = Arc::new(Mutex::default());
        let writer = Log(Arc::clone(&logs));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("nobody else logs");
        logs
    });
    Arc::clone(logs)
}

/// Every value in the database, as text.
async fn database(store: &Store) -> String {
    let read = store.read(|connection| {
        let mut tables =
            connection.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
        let tables: Vec<String> = tables
            .query_map((), |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut out = String::new();
        for table in tables {
            let mut query = connection.prepare(&format!("SELECT * FROM \"{table}\""))?;
            let columns = query.column_count();
            let mut rows = query.query(())?;
            while let Some(row) = rows.next()? {
                for column in 0..columns {
                    match row.get_ref(column)? {
                        talia_store::rusqlite::types::ValueRef::Text(bytes)
                        | talia_store::rusqlite::types::ValueRef::Blob(bytes) => {
                            out.push_str(&String::from_utf8_lossy(bytes));
                            out.push('\n');
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok::<_, talia_store::Error>(out)
    });
    read.await.unwrap()
}

#[tokio::test]
async fn a_secret_is_nowhere_but_where_it_was_put() {
    let logs = logs();
    let mut server = Server::new().await;
    let secrets = [
        "leak-ref-4f1c",
        "leak-file-92ab",
        "leak-field-7d30",
        "leak-pasted-55e8",
        "leak-rpc-pasted-0c2d",
        "leak-bad-payload-a9f4",
        "leak-bad-arguments-31b7",
    ];
    let mut said = Vec::new();

    for (id, extra, answer) in [
        (
            "r",
            json!({}),
            json!({ "type": "save", "secret": secrets[0] }),
        ),
        (
            "f",
            json!({ "delivery": "file" }),
            json!({ "type": "save", "secret": secrets[1] }),
        ),
        (
            "g",
            json!({ "fields": [{ "name": "key", "label": "Key" }] }),
            json!({ "type": "save", "values": { "key": secrets[2] } }),
        ),
    ] {
        let mut arguments = json!({ "label": "L", "reason": "R", "clientRequestId": id });
        for (key, value) in extra.as_object().unwrap() {
            arguments[key] = value.clone();
        }
        let item = server.item(&arguments);
        let meanwhile = async {
            server.open_card(&item).await;
            let payload = json!({ "threadId": THREAD, "turnItemId": item, "answer": answer });
            let answered = server.world.rpc("secrets.answerRequest", payload).await;
            assert_eq!(answered.ok(), Some(Value::Null));
        };
        said.push(server.call_while(arguments.clone(), meanwhile).await);
        // Answered twice: refused, and the value is not in the refusal.
        let payload = json!({ "threadId": THREAD, "turnItemId": item, "answer": answer });
        let again = server.world.rpc("secrets.answerRequest", payload).await;
        said.push(json!(again.unwrap_err().to_string()));
    }

    let pasted = json!({
        "label": "L", "reason": "R", "value": secrets[3], "clientRequestId": "p",
    });
    said.push(server.call(pasted).await);
    // With a ref asked for, it is refused.
    let refused =
        json!({ "label": "L", "reason": "R", "value": secrets[3], "delivery": "secretRef" });
    said.push(server.call(refused).await);
    let badly = json!({ "label": "L", "reason": "R", "value": secrets[6], "timeoutMs": "soon" });
    said.push(server.call(badly).await);

    let composer = json!({ "threadId": THREAD, "value": format!("  {}  ", secrets[4]) });
    let stored = server
        .world
        .rpc("secrets.storePasted", composer)
        .await
        .unwrap();
    let file = stored["file"].as_str().unwrap();
    assert_eq!(fs::read_to_string(file).unwrap(), secrets[4]);
    let mode = fs::metadata(file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    said.push(stored);

    // Payloads that do not decode are not quoted back.
    for (method, payload) in [
        (
            "secrets.answerRequest",
            json!({ "threadId": THREAD, "answer": { "type": "save", "secret": secrets[5] } }),
        ),
        (
            "secrets.answerRequest",
            json!({ "threadId": THREAD, "turnItemId": "x", "answer": secrets[5] }),
        ),
        (
            "secrets.storePasted",
            json!({ "threadId": 3, "value": secrets[5] }),
        ),
        (
            "secrets.storePasted",
            json!({ "threadId": THREAD, "value": secrets[5].repeat(300) }),
        ),
    ] {
        let failed = server.world.rpc(method, payload).await.unwrap_err();
        said.push(json!(failed.to_string()));
    }

    let database = database(&server.store).await;
    assert!(database.contains("secret_request"), "the cards are there");
    let events: Value = server.events().await.into();
    let said = format!("{}{events}", Value::from(said));
    let logged = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    for secret in secrets {
        assert!(!database.contains(secret), "{secret} is in the database");
        assert!(!said.contains(secret), "{secret} is in an answer");
        assert!(!logged.contains(secret), "{secret} is in the log");
    }
}

impl Server {
    async fn sql(&self, statement: String) {
        let write = self.store.write(move |tx| {
            tx.execute_batch(&statement)?;
            Ok::<_, talia_store::Error>(())
        });
        write.await.unwrap();
    }

    /// The values the store holds for cards.
    fn stored(&self) -> Vec<String> {
        let entries = fs::read_dir(self.directory.path().join("secrets")).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names
            .filter(|name| name.starts_with("secret-request-"))
            .filter(|name| name != "secret-request-salt.bin")
            .collect()
    }

    /// The user's answer; the reason when it is refused.
    async fn reply(&self, item: &str, answer: Value) -> Result<(), String> {
        let payload = json!({ "threadId": THREAD, "turnItemId": item, "answer": answer });
        match self.world.rpc("secrets.answerRequest", payload).await {
            Ok(_) => Ok(()),
            Err(RpcError::Fail(error)) => Err(error["reason"].as_str().unwrap().to_owned()),
            Err(other) => panic!("{other}"),
        }
    }

    async fn wait_for(&self, item: &str, status: &str) {
        for _ in 0..100_000 {
            if self.status(item).await.as_deref() == Some(status) {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("{item} never {status}");
    }
}

fn ask(id: &str) -> Value {
    json!({ "label": "L", "reason": "R", "clientRequestId": id })
}

fn save(secret: &str) -> Value {
    json!({ "type": "save", "secret": secret })
}

fn result(answer: &Value) -> &Value {
    &answer["result"]["structuredContent"]
}

#[tokio::test]
async fn an_answer_that_cannot_be_recorded_keeps_no_value() {
    let server = Server::new().await;
    server
        .sql(
            "CREATE TRIGGER no_record BEFORE INSERT ON orchestration_events \
             WHEN NEW.command_id LIKE 'secret-request:%' BEGIN SELECT RAISE(ABORT, 'no'); END"
                .to_owned(),
        )
        .await;
    let arguments = ask("broken");
    let item = server.item(&arguments);
    let meanwhile = async {
        server.open_card(&item).await;
        let failed = server.reply(&item, save("first")).await;
        assert_eq!(failed, Err("record_failed".to_owned()));
        assert_eq!(server.stored(), Vec::<String>::new());
        assert_eq!(server.status(&item).await.as_deref(), Some("pending"));
        server.sql("DROP TRIGGER no_record".to_owned()).await;
        // The card can be answered again.
        server.reply(&item, save("second")).await.unwrap();
    };
    let answer = server.call_while(arguments, meanwhile).await;
    assert_eq!(result(&answer)["status"], "saved", "{answer}");
}

#[tokio::test]
async fn a_value_nobody_recorded_is_deleted() {
    let server = Server::new().await;
    let arguments = ask("closed");
    let item = server.item(&arguments);
    let meanwhile = async {
        server.open_card(&item).await;
        // The id the answer's command will have is used up, so it records
        // nothing, as when the wait closed the card at the same moment.
        let used = format!("secret-request:{item}:saved");
        server.record(&item, &used, "pending", "L", "R").await;
        let refused = server.reply(&item, save("late")).await;
        assert_eq!(refused, Err("agent_stopped".to_owned()));
        assert_eq!(server.stored(), Vec::<String>::new());
        server
            .reply(&item, json!({ "type": "decline" }))
            .await
            .unwrap();
    };
    let answer = server.call_while(arguments, meanwhile).await;
    assert_eq!(result(&answer)["status"], "declined", "{answer}");
}

#[tokio::test]
async fn fields_are_saved_together_or_not_at_all() {
    let server = Server::new().await;
    let mut arguments = ask("two");
    arguments["fields"] = json!([{ "name": "a", "label": "A" }, { "name": "b", "label": "B" }]);
    let item = server.item(&arguments);
    let meanwhile = async {
        server.open_card(&item).await;
        // Something in the way of the second value.
        let salt: Vec<u8> = (0..32).collect();
        let key: String = salt.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).unwrap();
        mac.update(format!("{THREAD}\0{item}\0b").as_bytes());
        let tag = mac.finalize().into_bytes();
        let name: String = tag[..16].iter().map(|byte| format!("{byte:02x}")).collect();
        let secrets = server.directory.path().join("secrets");
        let blocked = secrets.join(format!("secret-request-{name}.bin"));
        fs::create_dir(&blocked).unwrap();
        let answer = json!({ "type": "save", "values": { "a": "one", "b": "two" } });
        let failed = server.reply(&item, answer.clone()).await;
        assert_eq!(failed, Err("store_failed".to_owned()));
        assert_eq!(server.stored(), [format!("secret-request-{name}.bin")]);
        fs::remove_dir(&blocked).unwrap();
        server.reply(&item, answer).await.unwrap();
    };
    let answer = server.call_while(arguments, meanwhile).await;
    assert_eq!(result(&answer)["status"], "saved", "{answer}");
    let files = result(&answer)["files"].as_object().unwrap();
    assert_eq!(files.keys().collect::<Vec<_>>(), ["a", "b"]);
}

#[tokio::test]
async fn a_thread_that_cannot_be_read_is_said_to() {
    let server = Server::new().await;
    let arguments = ask("unread");
    let item = server.item(&arguments);
    let meanwhile = async {
        server.open_card(&item).await;
        server
            .sql(format!(
                "UPDATE orchestration_v2_projection_turn_items SET payload_json = \
                 '{{\"type\":\"secret_request\"}}' WHERE turn_item_id = '{item}'"
            ))
            .await;
        let failed = server.reply(&item, save("x")).await;
        assert_eq!(failed, Err("load_failed".to_owned()));
    };
    let answer = server.call_while(arguments, meanwhile).await;
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("Unable to read the secret request: "),
        "{text}"
    );
}

#[tokio::test]
async fn a_call_that_is_dropped_closes_its_card() {
    let server = Server::new().await;
    let arguments = ask("dropped");
    let item = server.item(&arguments);
    tokio::select! {
        answer = server.call(arguments) => panic!("{answer}"),
        () = server.open_card(&item) => {}
    }
    server.wait_for(&item, "cancelled").await;
    let refused = server.reply(&item, save("x")).await;
    assert_eq!(refused, Err("already_answered".to_owned()));
}

#[tokio::test]
async fn a_card_waits_ten_minutes_unless_told_otherwise() {
    let server = Server::new().await;
    let arguments = ask("long");
    let item = server.item(&arguments);
    let done = AtomicBool::new(false);
    let clock = &server.world.clock;
    let before = clock.sleepers();
    let call = async {
        let answer = server.call(arguments).await;
        done.store(true, Ordering::SeqCst);
        answer
    };
    let time = async {
        server.open_card(&item).await;
        // The card can show before the call has set its timer and its first
        // wait for the answer.
        while clock.sleepers() < before + 2 {
            server.status(&item).await;
        }
        clock
            .advance(Duration::from_millis(10 * 60 * 1_000 - 1))
            .await;
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
        assert!(!done.load(Ordering::SeqCst), "it gave up too early");
        assert_eq!(server.status(&item).await.as_deref(), Some("pending"));
        clock.advance(Duration::from_millis(1)).await;
    };
    let answer = tokio::join!(call, time).0;
    assert_eq!(result(&answer)["status"], "timed_out", "{answer}");
    assert_eq!(server.status(&item).await.as_deref(), Some("cancelled"));
}

#[tokio::test]
async fn expired_secrets_go_when_the_server_starts_and_every_hour() {
    let server = Server::new().await;
    server.world.clock.set_millis(3_000_000_000_000).await;
    let files = server.directory.path().join("secrets/files");
    fs::create_dir(&files).unwrap();
    let old = files.join("a".repeat(32));
    // Written now, long before the server's clock.
    fs::write(&old, "old").unwrap();
    server.world.start_background().await;
    let gone = async |file: &Path| {
        for _ in 0..100_000 {
            if !file.exists() {
                return;
            }
            // The sweep works on a blocking thread, which a yield does not
            // wait for.
            tokio::task::spawn_blocking(|| ()).await.unwrap();
        }
        panic!("{} stays", file.display());
    };
    gone(&old).await;
    let later = files.join("b".repeat(32));
    fs::write(&later, "old").unwrap();
    while server.world.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    server
        .world
        .clock
        .advance(Duration::from_secs(60 * 60))
        .await;
    gone(&later).await;
    server.world.stop().await;
}

#[tokio::test]
async fn a_pasted_value_may_be_4096_long() {
    let server = Server::new().await;
    let pasted = async |length: usize| {
        let payload = json!({ "threadId": THREAD, "value": "a".repeat(length) });
        server.world.rpc("secrets.storePasted", payload).await
    };
    assert!(pasted(4096).await.is_ok());
    assert!(pasted(4097).await.is_err());
}

/// Holds one secret, and says which references it was told to forget.
#[derive(Default)]
struct OneSecret(Mutex<Vec<String>>);

const PROVIDED: &str = "value-from-the-provider-7Qx";

#[async_trait::async_trait]
impl SecretReader for OneSecret {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        references
            .iter()
            .map(|named| (named.reference.as_ref() == "op://v/i/f").then(|| Secret::new(PROVIDED)))
            .collect()
    }

    async fn invalidate(&self, references: Option<&[SecretReference]>) {
        let references = references.into_iter().flatten();
        let named = references.map(|named| named.reference.as_ref().to_owned());
        self.0.lock().unwrap().extend(named);
    }

    fn label(&self, _: &str) -> String {
        "Work vault".to_owned()
    }
}

fn named(reference: &str) -> Value {
    json!({ "provider": "vault", "reference": reference })
}

/// `readReference` of `SecretRequests.ts`: a card or a pasted key answered with
/// a reference gets the value it names, read anew.
#[tokio::test]
async fn a_reference_answers_with_the_secret_it_names() {
    let logs = logs();
    let reader = Arc::new(OneSecret::default());
    let server = Server::with(None, Some(Arc::clone(&reader) as _)).await;
    let arguments = ask("by-reference");
    let item = server.item(&arguments);
    let answered = server.call_while(arguments, async {
        server.open_card(&item).await;
        let answer = |reference| json!({ "type": "reference", "reference": named(reference) });
        let payload =
            json!({ "threadId": THREAD, "turnItemId": item, "answer": answer("op://v/i/gone") });
        let refused = server.world.rpc("secrets.answerRequest", payload).await;
        let Err(RpcError::Fail(error)) = refused else {
            panic!("not refused");
        };
        assert_eq!(error["reason"], "reference_unreadable");
        assert_eq!(error["provider"], "Work vault");
        assert_eq!(server.status(&item).await.as_deref(), Some("pending"));
        server.reply(&item, answer("op://v/i/f")).await.unwrap();
    });
    let answered = answered.await;
    assert_eq!(result(&answered)["status"], "saved", "{answered}");

    let payload = json!({ "threadId": THREAD, "reference": named("op://v/i/f") });
    let stored = server.world.rpc("secrets.storePasted", payload).await;
    let file = stored.unwrap()["file"].as_str().unwrap().to_owned();
    assert_eq!(fs::read_to_string(&file).unwrap(), PROVIDED);
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let payload = json!({ "threadId": THREAD, "reference": named("op://v/i/gone") });
    let refused = server.world.rpc("secrets.storePasted", payload).await;
    let Err(RpcError::Fail(error)) = refused else {
        panic!("not refused");
    };
    assert_eq!(error["provider"], "Work vault");

    // Each was forgotten before it was read, so that an unlock counts.
    let forgot = reader.0.lock().unwrap().clone();
    assert_eq!(
        forgot,
        ["op://v/i/gone", "op://v/i/f", "op://v/i/f", "op://v/i/gone"]
    );
    let database = database(&server.store).await;
    assert!(database.contains("secret_request"), "the card is there");
    let logged = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    for said in [database, logged, answered.to_string()] {
        assert!(!said.contains(PROVIDED));
    }
    server.world.stop().await;
}
