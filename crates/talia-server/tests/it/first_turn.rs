//! The main path of the server through a real socket, a real process of the
//! scripted `claude` (`tests/programs/fake-claude.rs`) and a real database: create a
//! project and a thread, send messages, use a tool, stop a turn, and read the
//! same thread after a restart.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ThreadStreamItem;
use talia_contracts_rpc::{
    AssetsPersistChatAttachmentsRpc, OrchestrationDispatchCommandRpc,
    OrchestrationGetFullThreadDiffRpc, OrchestrationGetTurnDiffRpc, OrchestrationLaunchThreadRpc,
    ProjectsMutateRpc,
};
use talia_store::rusqlite::{Connection, OpenFlags};

use crate::client::Client;
use crate::server::{Home, Server, command};

/// Shorter than the client's patience, to say what is stored instead.
const LONGEST_WAIT: Duration = Duration::from_secs(15);

/// How an answer says that nobody has built it.
const UNBUILT: &[&str] = &["not available on this server yet", "is not built yet"];

/// What is allowed to go wrong until its owner has built it.
const KNOWN_GAPS: &[&str] = &["thread-title.generate"];

const THREAD: &str = "thread-first-turn";
const PROJECT: &str = "project-first-turn";

/// The settings that make the server run the scripted `claude`.
fn use_fake_claude(home: &Home) {
    use_claude(home, Path::new(env!("CARGO_BIN_EXE_fake-claude")));
}

fn use_claude(home: &Home, program: &Path) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let settings = json!({"providerInstances": {"claudeAgent": {
        "driver": "claudeAgent", "enabled": true,
        "config": {"binaryPath": program.display().to_string()},
    }}});
    let path = home.state_dir().join("settings.json");
    std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
}

/// What the test checks against: the log and the effects as stored.
struct Stored {
    /// Type and payload, in order.
    events: Vec<(String, Value)>,
    /// Type, status and error.
    effects: Vec<(String, String, Option<String>)>,
    /// Commands that were refused: type and reason.
    refused: Vec<(String, Option<String>)>,
}

impl Stored {
    fn read(home: &Home) -> Self {
        let database = Connection::open_with_flags(
            home.state_dir().join("statev2.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("the database");
        let mut events = database
            .prepare("SELECT event_type, payload_json FROM orchestration_events ORDER BY sequence")
            .expect("the events");
        let events = events
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .expect("the events")
            .map(|row| {
                let (kind, payload) = row.expect("an event");
                (kind, talia_json::parse(&payload).expect("JSON"))
            })
            .collect();
        let mut effects = database
            .prepare(
                "SELECT effect_type, status, last_error FROM orchestration_v2_effect_outbox \
                 ORDER BY rowid",
            )
            .expect("the effects");
        let effects = effects
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("the effects")
            .map(|row| row.expect("an effect"))
            .collect();
        let mut refused = database
            .prepare(
                "SELECT command_type, error FROM orchestration_command_receipts \
                 WHERE status = 'rejected'",
            )
            .expect("the receipts");
        let refused = refused
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("the receipts")
            .map(|row| row.expect("a receipt"))
            .collect();
        Self {
            events,
            effects,
            refused,
        }
    }

    /// Everything that failed or was not there, except [`KNOWN_GAPS`].
    fn problems(&self, log: &str) -> Vec<String> {
        let events = self
            .events
            .iter()
            .map(|(kind, payload)| format!("{kind} {}", talia_json::stringify(payload)))
            .filter(|line| UNBUILT.iter().any(|sign| line.contains(sign)));
        let effects = self
            .effects
            .iter()
            .filter(|(_, status, _)| status != "succeeded")
            // Cut off by the stop, and done by the next server.
            .filter(|(_, status, error)| {
                let requeued = "Requeued after the previous server process ended.";
                status != "pending" || error.as_deref() != Some(requeued)
            })
            .map(|(kind, status, error)| format!("effect {kind} {status} {error:?}"));
        let refused = self
            .refused
            .iter()
            .map(|(kind, why)| format!("refused {kind} {why:?}"));
        let log = log
            .lines()
            .filter(|line| {
                line.contains(" WARN ")
                    || line.contains(" ERROR ")
                    || UNBUILT.iter().any(|sign| line.contains(sign))
            })
            .filter(|line| !line.contains("this server has a test session"))
            .map(str::to_owned);
        let all = events.chain(effects).chain(refused).chain(log);
        all.filter(|line| !KNOWN_GAPS.iter().any(|gap| line.contains(gap)))
            .collect()
    }

    /// The statuses a run went through.
    fn run(&self, run: &str) -> Vec<String> {
        let runs = self
            .events
            .iter()
            .filter(|(kind, _)| matches!(kind.as_str(), "run.created" | "run.updated"));
        let mut statuses: Vec<String> = runs
            .filter(|(_, payload)| payload["id"] == run)
            .map(|(_, payload)| payload["status"].as_str().unwrap_or("?").to_owned())
            .collect();
        statuses.dedup();
        statuses
    }

    fn describe(&self) -> String {
        let events = self.events.iter().map(|(kind, payload)| {
            let mut text = talia_json::stringify(payload);
            if let Some((end, _)) = text.char_indices().nth(240) {
                text.truncate(end);
            }
            format!("{kind} {text}\n")
        });
        let effects = self
            .effects
            .iter()
            .map(|(kind, status, error)| format!("effect {kind} {status} {error:?}\n"));
        events.chain(effects).collect()
    }
}

/// One subscription to the thread, and what it has shown.
struct Watch<'a> {
    home: &'a Home,
    id: String,
    items: Vec<Value>,
    patience: Duration,
}

impl<'a> Watch<'a> {
    /// Opens the thread and reads up to the end of what is stored.
    async fn open(home: &'a Home, client: &mut Client) -> Self {
        let id = client
            .request(
                "orchestration.subscribeThread",
                json!({"threadId": THREAD, "requestCompletionMarker": true}),
            )
            .await;
        let mut watch = Self {
            home,
            id,
            items: Vec::new(),
            patience: LONGEST_WAIT,
        };
        watch
            .until(client, "the marker", |items| {
                items.iter().any(|item| item["kind"] == "synchronized")
            })
            .await;
        watch
    }

    async fn until(&mut self, client: &mut Client, what: &str, done: impl Fn(&[Value]) -> bool) {
        let wait = async {
            while !done(&self.items) {
                let message = client.next(&self.id).await;
                let Some(items) = message["values"].as_array() else {
                    panic!("the thread's stream ended: {message}");
                };
                for item in items {
                    let typed =
                        serde_json::from_value::<OrchestrationV2ThreadStreamItem>(item.clone());
                    if let Err(error) = typed {
                        panic!("not a stream item: {error}: {item}");
                    }
                    self.items.push(item.clone());
                }
            }
        };
        if tokio::time::timeout(self.patience, wait).await.is_err() {
            panic!(
                "no {what}:\n{}\n--- the server's log\n{}",
                Stored::read(self.home).describe(),
                client.log.text()
            );
        }
    }

    /// The last stored form of each run.
    fn run_status(items: &[Value], run: &str) -> Option<String> {
        let payloads = items.iter().map(|item| &item["event"]["payload"]);
        payloads
            .filter(|payload| payload["id"] == run)
            .filter_map(|payload| payload["status"].as_str())
            .next_back()
            .map(str::to_owned)
    }

    /// Waits until the run has ended and nothing more is to come of it.
    async fn ended(&mut self, client: &mut Client, run: &str) -> String {
        let over = |items: &[Value]| {
            Self::run_status(items, run).filter(|status| {
                matches!(
                    status.as_str(),
                    "completed" | "failed" | "interrupted" | "cancelled"
                )
            })
        };
        self.until(client, &format!("end of {run}"), |items| {
            over(items).is_some()
        })
        .await;
        over(&self.items).expect("an end")
    }

    /// Waits until the checkpoint of a run that has ended is stored.
    async fn captured(&mut self, client: &mut Client, run: &str) -> Value {
        let checkpoint = |items: &[Value]| {
            // Stored records come first, later ones as events.
            let sent = items.iter().map(|item| match &item["event"]["type"] {
                Value::String(kind) if kind == "checkpoint.captured" => {
                    vec![item["event"]["payload"].clone()]
                }
                _ => match find(item, "checkpoints") {
                    Some(Value::Array(stored)) => stored.clone(),
                    _ => Vec::new(),
                },
            });
            sent.flatten().find(|checkpoint| checkpoint["runId"] == run)
        };
        self.until(client, &format!("checkpoint of {run}"), |items| {
            checkpoint(items).is_some()
        })
        .await;
        checkpoint(&self.items).expect("a checkpoint")
    }
}

/// The first value of that name anywhere in a JSON value.
fn find<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields
            .get(name)
            .or_else(|| fields.values().find_map(|value| find(value, name))),
        Value::Array(items) => items.iter().find_map(|value| find(value, name)),
        _ => None,
    }
}

struct Steps<'a> {
    home: &'a Home,
    server: &'a Server,
    client: Client,
}

impl Steps<'_> {
    fn trouble(&self) -> String {
        format!(
            "{}\n--- the server's log\n{}",
            Stored::read(self.home).describe(),
            self.server.log.text()
        )
    }

    async fn dispatch(&mut self, command: Value) {
        let kind = command["type"].clone();
        let done = self
            .client
            .call::<OrchestrationDispatchCommandRpc>(command)
            .await;
        if done.is_none() {
            panic!(
                "{kind} is refused:\n{}\n{}",
                self.client.report,
                self.trouble()
            );
        }
    }

    async fn create_project_and_thread(&mut self) {
        self.create_with("claude-sonnet-4-6").await;
    }

    async fn create_with(&mut self, model: &str) {
        self.create_project().await;
        self.create_thread(model).await;
    }

    async fn create_project(&mut self) {
        let project = self
            .client
            .call::<ProjectsMutateRpc>(json!({
                "type": "project.create", "commandId": "command-project",
                "projectId": PROJECT, "title": "A project",
                "workspaceRoot": self.home.project().display().to_string(),
            }))
            .await;
        assert!(
            project.is_some(),
            "{}\n{}",
            self.client.report,
            self.trouble()
        );
    }

    async fn create_thread(&mut self, model: &str) {
        self.dispatch(json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": "command-thread", "threadId": THREAD, "projectId": PROJECT,
            "title": "A thread",
            "modelSelection": {"instanceId": "claudeAgent", "model": model},
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": null,
        }))
        .await;
    }

    /// Sends a message and returns the id of the run it started.
    async fn send(&mut self, name: &str, text: &str) -> String {
        self.send_as(name, text, "start_immediately").await
    }

    async fn send_as(&mut self, name: &str, text: &str, mode: &str) -> String {
        let message = json!({"text": text, "attachments": []});
        self.send_message(name, message, mode).await
    }

    /// `message` holds the words, the attachments and, if any, the context.
    async fn send_message(&mut self, name: &str, message: Value, mode: &str) -> String {
        let mut command = json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{name}"), "threadId": THREAD,
            "messageId": format!("message-{name}"),
            "dispatchMode": {"type": mode},
        });
        for (key, value) in message.as_object().into_iter().flatten() {
            command[key] = value.clone();
        }
        self.dispatch(command).await;
        self.run_of(name)
    }

    /// Starts the thread as the web app's new-thread page does.
    async fn launch(&mut self, name: &str, text: &str) -> String {
        let launched = self
            .client
            .call::<OrchestrationLaunchThreadRpc>(json!({
                "commandId": format!("command-{name}"), "creationSource": "web",
                "threadId": THREAD, "projectId": PROJECT,
                "title": text, "generateTitle": true,
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "workspaceStrategy": {"type": "root"},
                "initialMessage": {
                    "messageId": format!("message-{name}"), "text": text, "attachments": [],
                },
            }))
            .await;
        assert!(
            launched.is_some(),
            "{}\n{}",
            self.client.report,
            self.trouble()
        );
        self.run_of(name)
    }

    /// The run that a message started.
    fn run_of(&self, name: &str) -> String {
        let stored = Stored::read(self.home);
        let message = format!("message-{name}");
        let run = stored
            .events
            .iter()
            .find(|(kind, payload)| {
                kind == "run.created" && payload["userMessageId"] == message.as_str()
            })
            .and_then(|(_, payload)| payload["id"].as_str());
        run.unwrap_or_else(|| panic!("no run for {name}:\n{}", self.trouble()))
            .to_owned()
    }
}

/// Processes that have the folder in their command line or environment.
fn processes_in(folder: &Path) -> Vec<String> {
    let needle = folder.display().to_string();
    let own = std::process::id().to_string();
    let entries = std::fs::read_dir("/proc").expect("/proc");
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy() != own.as_str())
        .filter_map(|entry| {
            let read = |name: &str| std::fs::read(entry.path().join(name)).unwrap_or_default();
            let command = String::from_utf8_lossy(&read("cmdline")).replace('\0', " ");
            let environment = read("environ");
            let environment = String::from_utf8_lossy(&environment);
            (command.contains(&needle) || environment.contains(&needle))
                .then(|| format!("{} {command}", entry.file_name().to_string_lossy()))
        })
        .collect()
}

#[tokio::test]
async fn a_thread_from_the_first_message_to_a_restart() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let hello = path.send("hello", "Hello").await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let tool = path.send("tool", "Use a tool").await;
    let end = watch.ended(&mut path.client, &tool).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let wait = path.send("wait", "Now wait").await;
    watch
        .until(&mut path.client, "running tool", |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution"
                    && payload["status"] == "running"
                    && payload["runId"] == wait.as_str()
            })
        })
        .await;
    path.dispatch(json!({
        "type": "run.interrupt", "commandId": "command-stop",
        "threadId": THREAD, "runId": wait,
    }))
    .await;
    let end = watch.ended(&mut path.client, &wait).await;
    assert_eq!(end, "interrupted", "{}", path.trouble());

    let after = path.send("after", "Are you there?").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());

    let first = Stored::read(&home);
    let none = Vec::<String>::new();
    assert_eq!(first.problems(&log.text()), none, "{}", log.text());
    for run in [&hello, &tool, &after] {
        assert_eq!(first.run(run).last().map(String::as_str), Some("completed"));
    }
    assert_eq!(
        first.run(&wait).last().map(String::as_str),
        Some("interrupted")
    );

    // The same folder again.
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let mut watch = Watch::open(&home, &mut path.client).await;
    let shown = talia_json::stringify(&json!(watch.items));
    for text in ["You said: Hello", "It said hi.", "You said: Are you there?"] {
        assert!(shown.contains(text), "{text} is not in {shown}");
    }
    for run in [&hello, &tool, &wait, &after] {
        // The project is not a repository.
        let checkpoint = watch.captured(&mut path.client, run).await;
        assert_eq!(checkpoint["status"], "missing", "{checkpoint}");
    }
    let again = path.send("again", "After the restart").await;
    let end = watch.ended(&mut path.client, &again).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let shown = talia_json::stringify(&json!(watch.items));
    assert!(shown.contains("You said: After the restart"), "{shown}");
    watch.captured(&mut path.client, &again).await;
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, none, "{}", log.text());
}

/// The web app creates a thread together with its first message. The run waits
/// as "preparing" until the launch has looked at the folder.
#[tokio::test]
async fn a_thread_launched_with_its_first_message() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    let hello = path.launch("hello", "Hello").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let after = path.send("after", "And again").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    assert_eq!(
        stored.problems(&log.text()),
        Vec::<String>::new(),
        "{}",
        log.text()
    );
    // `prepared-run.release` took it from "preparing".
    assert_eq!(
        stored.run(&hello),
        ["preparing", "starting", "running", "completed"]
    );
}

/// A 1x1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// The prompts the scripted `claude` was given, as it wrote them down.
fn prompts(home: &Home) -> Vec<Value> {
    let projects = home.path().join("home/.claude/projects");
    let folders = std::fs::read_dir(projects).expect("the transcripts");
    let files = folders
        .filter_map(Result::ok)
        .filter_map(|folder| std::fs::read_dir(folder.path()).ok())
        .flatten()
        .filter_map(Result::ok);
    files
        .filter_map(|file| std::fs::read_to_string(file.path()).ok())
        .flat_map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>())
        .map(|line| talia_json::parse(&line).expect("JSON"))
        .filter(|line| line["type"] == "user")
        .collect()
}

#[tokio::test]
async fn a_message_with_an_image_or_a_file_mention_reaches_the_agent() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let kept = path
        .client
        .call::<AssetsPersistChatAttachmentsRpc>(json!({
            "threadId": THREAD, "messageId": "message-image",
            "attachments": [{"type": "image", "name": "shot.png", "mimeType": "image/png",
                "sizeBytes": 70, "dataUrl": format!("data:image/png;base64,{PNG}")}],
        }))
        .await;
    let kept = kept.unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let kept = serde_json::to_value(kept).expect("JSON")["attachments"].take();
    let message = json!({
        "text": "Look at ![shot.png](t3-context://v1/image/img_1) first.",
        "attachments": kept,
        "context": {"version": 1, "records": [{
            "version": 1, "contextId": "img_1", "label": "shot.png", "kind": "image",
            "attachmentId": kept[0]["id"], "name": "shot.png", "mimeType": "image/png",
            "sizeBytes": 70,
        }]},
    });
    let image = path
        .send_message("image", message, "start_immediately")
        .await;
    let end = watch.ended(&mut path.client, &image).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let message = json!({
        "text": "Now read [queue.rs](t3-context://v1/mention/mention_1).",
        "attachments": [],
        "context": {"version": 1, "records": [{
            "version": 1, "contextId": "mention_1", "label": "queue.rs", "kind": "mention",
            "path": "src/queue.rs",
        }]},
    });
    let mention = path
        .send_message("mention", message, "start_immediately")
        .await;
    let end = watch.ended(&mut path.client, &mention).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());

    let prompts = prompts(&home);
    let contents: Vec<String> = prompts
        .iter()
        .map(|line| talia_json::stringify(&line["message"]["content"]))
        .collect();
    let [first, second] = &contents[..] else {
        panic!("two prompts: {contents:?}");
    };
    for part in [
        "Look at [Image: shot.png; ref=img_1] first.",
        "<t3_context version=",
        "[Attached image \\\"shot.png\\\" is saved at: ",
        PNG,
    ] {
        assert!(first.contains(part), "{part} is not in {first}");
    }
    for part in [
        "Now read [Mention: queue.rs; ref=mention_1].",
        "path: src/queue.rs",
    ] {
        assert!(second.contains(part), "{part} is not in {second}");
    }
    assert!(!second.contains("t3-context://"), "{second}");
}

#[tokio::test]
async fn a_queued_message_starts_when_the_turn_before_it_ends() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let wait = path.send("wait", "Now wait").await;
    let second = path.send_as("second", "Second", "queue_after_active").await;
    let third = path.send_as("third", "Third", "queue_after_active").await;
    watch
        .until(&mut path.client, "running tool", |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution" && payload["status"] == "running"
            })
        })
        .await;
    assert_eq!(Stored::read(&home).run(&second), ["queued"]);
    path.dispatch(json!({
        "type": "run.interrupt", "commandId": "command-stop",
        "threadId": THREAD, "runId": wait,
    }))
    .await;
    // The second starts after a stopped turn, the third after a completed one.
    for run in [&second, &third] {
        let end = watch.ended(&mut path.client, run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    let shown = talia_json::stringify(&json!(watch.items));
    for text in ["You said: Second", "You said: Third"] {
        assert!(shown.contains(text), "{text} is not in {shown}");
    }
    drop(path);
    server.stop().await;
    let stored = Stored::read(&home);
    assert_eq!(
        stored.run(&third),
        ["queued", "starting", "running", "completed"]
    );
}

/// The variable that names the folder with the login the installed `claude` may
/// use, as `CLAUDE_CONFIG_DIR`. There is no default: whoever runs the test
/// decides whose account it is.
const LOGIN: &str = "TALIA_TEST_CLAUDE_CONFIG_DIR";

/// The installed `claude` with a login and nothing else of its owner: no hooks,
/// plugins or MCP servers, which could act on the owner's behalf. What talia
/// itself says about settings and plugins is dropped.
fn use_installed_claude(home: &Home) -> PathBuf {
    let login = std::env::var_os(LOGIN).unwrap_or_else(|| panic!("{LOGIN} is not set"));
    let login = PathBuf::from(login);
    assert!(login.is_dir(), "{LOGIN} is not a folder");
    let path = std::env::var_os("PATH").expect("a PATH");
    let claude = std::env::split_paths(&path)
        .map(|folder| folder.join("claude"))
        .find(|file| file.is_file())
        .expect("an installed claude");
    let wrapper = home.path().join("claude");
    let script = format!(
        r#"#!/bin/sh
skip=
for arg do
  shift
  if [ -n "$skip" ]; then skip=; continue; fi
  case "$arg" in
    --setting-sources|--plugin-dir) skip=1 ;;
    --setting-sources=*|--plugin-dir=*) ;;
    *) set -- "$@" "$arg" ;;
  esac
done
exec '{}' "$@" --strict-mcp-config --setting-sources project
"#,
        claude.display()
    );
    std::fs::write(&wrapper, script).expect("the wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    assert_nothing_else_is_loaded(home, &wrapper, &login);
    use_claude(home, &wrapper);
    login
}

/// Asks for the `init` message with a command that no model answers. The CLI
/// always names the plugins it is built with.
fn assert_nothing_else_is_loaded(home: &Home, program: &Path, login: &Path) {
    let output = std::process::Command::new(program)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path().join("home"))
        .env("CLAUDE_CONFIG_DIR", login)
        .current_dir(home.project())
        .args(["-p", "--output-format", "stream-json", "--verbose"])
        .args(["--setting-sources=user,project,local", "/cost"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("claude runs");
    let output = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<Value> = output
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let init = lines.iter().find(|line| line["subtype"] == "init");
    let init = init.expect("an init message");
    assert_eq!(init["mcp_servers"], json!([]), "MCP servers are loaded");
    let plugins = init["plugins"].as_array().expect("a list of plugins");
    let foreign: Vec<&Value> = plugins
        .iter()
        .filter(|plugin| {
            let source = plugin["source"].as_str().unwrap_or_default();
            !source.ends_with("@builtin")
        })
        .collect();
    assert!(foreign.is_empty(), "plugins are loaded: {foreign:?}");
    let hooks = lines.iter().any(|line| {
        line["subtype"]
            .as_str()
            .is_some_and(|kind| kind.starts_with("hook_"))
    });
    assert!(!hooks, "hooks ran");
}

async fn start_with_login(home: &Home, login: &Path) -> Server {
    let mut command = command(home);
    command.env("CLAUDE_CONFIG_DIR", login);
    Server::spawn(command).await
}

/// What the agent said in a run, as stored.
fn said(home: &Home, run: &str) -> String {
    let events = Stored::read(home).events;
    let mut texts: Vec<(String, String)> = Vec::new();
    for (_, payload) in &events {
        if payload["type"] == "assistant_message" && payload["runId"] == run {
            let text = |key: &str| payload[key].as_str().unwrap_or_default().to_owned();
            texts.retain(|(id, _)| *id != text("id"));
            texts.push((text("id"), text("text")));
        }
    }
    let texts: Vec<String> = texts.into_iter().map(|(_, text)| text).collect();
    texts.join("\n")
}

/// The same way with the installed `claude`. It uses a real account, so it only
/// runs by hand:
///
/// `TALIA_TEST_CLAUDE_CONFIG_DIR=<folder> cargo test -p talia-server --test it
/// installed_claude -- --ignored --nocapture`
#[tokio::test]
#[ignore = "asks the real Claude, with the login the runner names"]
async fn a_thread_with_the_installed_claude() {
    let home = Home::new();
    let login = use_installed_claude(&home);
    let server = start_with_login(&home, &login).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_with("claude-haiku-4-5").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch.patience = Duration::from_secs(120);

    let first = path.send("first", "Reply with one word: pineapple").await;
    let end = watch.ended(&mut path.client, &first).await;
    println!("answer: {end}: {}", said(&home, &first));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &first).to_lowercase().contains("pineapple"));

    let tool = "Run `echo talia-$((40+2))` with the Bash tool and reply with its output only.";
    let tool = path.send("tool", tool).await;
    let end = watch.ended(&mut path.client, &tool).await;
    println!("tool: {end}: {}", said(&home, &tool));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &tool).contains("talia-42"));
    let ran = watch.items.iter().any(|item| {
        let payload = &item["event"]["payload"];
        payload["type"] == "command_execution" && payload["status"] == "completed"
    });
    assert!(ran, "no tool call: {}", path.trouble());

    let wait = "Run this with the Bash tool, in the foreground: \
                python3 -c 'import time; time.sleep(100)'";
    let wait = path.send("wait", wait).await;
    watch
        .until(&mut path.client, "running tool", |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution"
                    && payload["status"] == "running"
                    && payload["runId"] == wait.as_str()
            })
        })
        .await;
    path.dispatch(json!({
        "type": "thread.stop", "commandId": "command-stop", "threadId": THREAD,
    }))
    .await;
    let end = watch.ended(&mut path.client, &wait).await;
    println!("stop: {end}");
    assert_eq!(end, "interrupted", "{}", path.trouble());

    let after = "Without running anything: what did the first command print? Only that.";
    let after = path.send("after", after).await;
    let end = watch.ended(&mut path.client, &after).await;
    println!("after the Stop: {end}: {}", said(&home, &after));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &after).contains("talia-42"));

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    println!("problems: {:#?}", Stored::read(&home).problems(&log.text()));

    let server = start_with_login(&home, &login).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch.patience = Duration::from_secs(120);
    let shown = talia_json::stringify(&json!(watch.items));
    assert!(shown.contains("talia-42"), "{shown}");
    let again = "Which fruit did I ask you for at the start? One word.";
    let again = path.send("again", again).await;
    let end = watch.ended(&mut path.client, &again).await;
    println!("after the restart: {end}: {}", said(&home, &again));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &again).to_lowercase().contains("pineapple"));
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// Ends the server while a command runs and a message waits, and looks at the
/// thread in the next one.
async fn restart_in_the_middle_of_a_turn(killed: bool) {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let wait = path.send("wait", "Now wait").await;
    let queued = path
        .send_as("queued", "Then this", "queue_after_active")
        .await;
    watch
        .until(&mut path.client, "running tool", |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution" && payload["status"] == "running"
            })
        })
        .await;
    drop(path);
    if killed {
        server.kill().await;
    } else {
        server.stop().await;
    }

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let trouble = path.trouble();
    let stored = Stored::read(&home);
    assert_eq!(
        stored.run(&wait).last().map(String::as_str),
        Some("cancelled"),
        "{trouble}"
    );
    assert_eq!(stored.run(&queued), ["queued"], "{trouble}");
    let mut last: std::collections::BTreeMap<&str, (&str, &str)> = Default::default();
    for (kind, payload) in &stored.events {
        if payload["runId"] == queued.as_str() {
            continue;
        }
        if let (Some(id), Some(status)) = (payload["id"].as_str(), payload["status"].as_str()) {
            last.insert(id, (kind, status));
        }
    }
    for (id, (kind, status)) in last {
        let live = [
            "running", "starting", "waiting", "pending", "active", "ready",
        ];
        assert!(
            !live.contains(&status),
            "{kind} {id} is {status}:\n{trouble}"
        );
    }

    let mut watch = Watch::open(&home, &mut path.client).await;
    let after = path.send("after", "Are you there?").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let shown = talia_json::stringify(&json!(watch.items));
    assert!(shown.contains("Are you there?"), "{shown}");
    drop(path);
    server.stop().await;
    // What watches over the agent of a killed server gives it five seconds.
    if !killed {
        assert_eq!(processes_in(home.path()), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_turn_cut_off_by_a_killed_server() {
    restart_in_the_middle_of_a_turn(true).await;
}

#[tokio::test]
async fn a_turn_cut_off_by_an_orderly_stop() {
    restart_in_the_middle_of_a_turn(false).await;
}

/// Runs git as its user would, with nothing of the machine's configuration.
fn git(home: &Home, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(home.project())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path().join("home"))
        .output()
        .expect("git");
    assert!(
        done.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).expect("text")
}

#[tokio::test]
async fn what_a_turn_changed_in_a_repository() {
    let home = Home::new();
    use_fake_claude(&home);
    let project = home.project();
    std::fs::write(project.join("mine.txt"), "mine\n").expect("a file");
    std::fs::write(project.join(".gitignore"), "*.log\n").expect("a file");
    git(&home, &["init", "-q", "-b", "main"]);
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-qm", "base"]);
    // The user's own work, not committed and staged in part.
    std::fs::write(project.join("mine.txt"), "mine\nmore\n").expect("a file");
    git(&home, &["add", "mine.txt"]);
    let status = git(&home, &["status", "--porcelain=v2"]);

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let files = |checkpoint: &Value| {
        assert_eq!(checkpoint["status"], "ready", "{checkpoint}");
        let files = checkpoint["files"].as_array().expect("files").iter();
        files
            .map(|file| {
                format!(
                    "{} +{} -{}",
                    file["path"].as_str().unwrap_or("?"),
                    file["additions"],
                    file["deletions"]
                )
            })
            .collect::<Vec<_>>()
    };

    // The second is sent while the first may still be captured.
    let first = path.send("first", "write first.txt").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let second = path.send("second", "write second.txt").await;
    let end = watch.ended(&mut path.client, &second).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let ignored = path.send("ignored", "write noise.log").await;
    let checkpoint = watch.captured(&mut path.client, &first).await;
    assert_eq!(files(&checkpoint), ["first.txt +1 -0"]);
    let checkpoint = watch.captured(&mut path.client, &second).await;
    assert_eq!(files(&checkpoint), ["second.txt +1 -0"]);
    let checkpoint = watch.captured(&mut path.client, &ignored).await;
    assert_eq!(files(&checkpoint), Vec::<String>::new());

    for (from, to, wanted) in [
        (0, 1, vec!["first.txt"]),
        (1, 2, vec!["second.txt"]),
        (2, 3, vec![]),
    ] {
        let input = json!({"threadId": THREAD, "fromTurnCount": from, "toTurnCount": to});
        let answer = path.client.call::<OrchestrationGetTurnDiffRpc>(input).await;
        let diff = answer.unwrap_or_else(|| panic!("no diff:\n{}", path.trouble()));
        assert_eq!(changed(&diff.diff), wanted);
    }
    let input = json!({"threadId": THREAD, "toTurnCount": 3});
    let answer = path
        .client
        .call::<OrchestrationGetFullThreadDiffRpc>(input)
        .await;
    let diff = answer.unwrap_or_else(|| panic!("no diff:\n{}", path.trouble()));
    assert_eq!(changed(&diff.diff), ["first.txt", "second.txt"]);

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
    // The user's index, branch and files are as they were.
    let after = git(&home, &["status", "--porcelain=v2"]);
    let added = "? first.txt\n? second.txt\n";
    assert_eq!(after, format!("{status}{added}"));
    assert_eq!(git(&home, &["stash", "list"]), "");
    assert_eq!(git(&home, &["branch", "-a"]), "* main\n");
}

/// The files a patch names.
fn changed(patch: &str) -> Vec<&str> {
    patch
        .lines()
        .filter_map(|line| line.strip_prefix("diff --git a/")?.split(" b/").next())
        .collect()
}

/// A `git` that does not name the branch while the file `HOLD_GIT` names
/// exists, so that a workspace stays in preparation.
const HELD_GIT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/held-git");

/// Ends the server while a new thread's first run is being prepared, and looks
/// at the thread in the next one.
async fn restart_during_preparation(killed: bool) {
    let home = Home::new();
    use_fake_claude(&home);
    let hold = home.path().join("hold-git");
    let reached = home.path().join("hold-git.reached");
    let mut held = command(&home);
    let real = std::env::var("PATH").unwrap_or_default();
    held.env("PATH", format!("{HELD_GIT}:{real}"))
        .env("HOLD_GIT", &hold);
    let server = Server::spawn(held).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    let repository = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(home.project())
        .status();
    assert!(repository.is_ok_and(|status| status.success()));
    std::fs::write(&hold, "").expect("the hold");
    let launch = json!({
        "commandId": "command-launch", "projectId": PROJECT, "threadId": THREAD,
        "title": "A thread",
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "workspaceStrategy": {"type": "root"},
        "initialMessage": {"messageId": "message-first", "text": "Hello", "attachments": []},
    });
    let id = path
        .client
        .request("orchestration.launchThread", launch)
        .await;
    let answer = path.client.next(&id).await;
    assert_eq!(answer["exit"]["_tag"], "Success", "{answer}");
    let waited = tokio::time::timeout(LONGEST_WAIT, async {
        while !reached.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    assert!(waited.await.is_ok(), "no git:\n{}", path.trouble());
    let run = Stored::read(&home)
        .events
        .iter()
        .find(|(kind, _)| kind == "run.created")
        .and_then(|(_, payload)| payload["id"].as_str().map(str::to_owned))
        .expect("a run");

    drop(path);
    if killed {
        server.kill().await;
        assert_eq!(Stored::read(&home).run(&run), ["preparing"]);
    } else {
        server.stop().await;
    }
    // The held `git` of a killed server ends by itself once nothing holds it.
    std::fs::remove_file(&hold).expect("the hold");

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let stored = Stored::read(&home);
    assert_eq!(
        stored.run(&run),
        ["preparing", "cancelled"],
        "{}",
        path.trouble()
    );
    let mut watch = Watch::open(&home, &mut path.client).await;
    let after = path.send("after", "Are you there?").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    drop(path);
    server.stop().await;
}

#[tokio::test]
async fn a_preparation_cut_off_by_a_killed_server() {
    restart_during_preparation(true).await;
}

#[tokio::test]
async fn a_preparation_cut_off_by_an_orderly_stop() {
    restart_during_preparation(false).await;
}
