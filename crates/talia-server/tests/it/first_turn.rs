//! The main path of the server through a real socket, a real process of the
//! scripted `claude` (`examples/fake-claude.rs`) and a real database: create a
//! project and a thread, send messages, use a tool, stop a turn, and read the
//! same thread after a restart.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ThreadStreamItem;
use talia_contracts_rpc::{OrchestrationDispatchCommandRpc, ProjectsMutateRpc};
use talia_store::rusqlite::{Connection, OpenFlags};

use crate::client::Client;
use crate::server::{Home, Server};

/// Shorter than the client's patience, to say what is stored instead.
const LONGEST_WAIT: Duration = Duration::from_secs(15);

/// How an answer says that nobody has built it.
const UNBUILT: &[&str] = &["not available on this server yet", "is not built yet"];

/// What is allowed to go wrong until its owner has built it.
const KNOWN_GAPS: &[&str] = &[];

const THREAD: &str = "thread-first-turn";
const PROJECT: &str = "project-first-turn";

/// Built here, because a run limited to this test leaves the examples out or
/// uses old ones.
fn fake_claude() -> PathBuf {
    let built = std::process::Command::new(env!("CARGO"))
        .args(["build", "--quiet", "--example", "fake-claude"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status();
    assert!(built.is_ok_and(|status| status.success()), "it builds");
    let test = std::env::current_exe().expect("a path");
    // Cargo has moved the test binaries before, so this looks upwards.
    test.ancestors()
        .map(|folder| folder.join("examples/fake-claude"))
        .find(|path| path.exists())
        .expect("the example")
}

/// The settings that make the server run the scripted `claude`.
fn use_fake_claude(home: &Home) {
    use_claude(home, &fake_claude());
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
        self.dispatch(json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{name}"), "threadId": THREAD,
            "messageId": format!("message-{name}"), "text": text, "attachments": [],
            "dispatchMode": {"type": mode},
        }))
        .await;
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
    let again = path.send("again", "After the restart").await;
    let end = watch.ended(&mut path.client, &again).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let shown = talia_json::stringify(&json!(watch.items));
    assert!(shown.contains("You said: After the restart"), "{shown}");
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, none, "{}", log.text());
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

/// A `claude` that runs the installed one with the login of whoever runs this,
/// while talia itself keeps its temporary `HOME`. The conversations are found
/// through a link, as talia reads them too.
fn use_installed_claude(home: &Home) {
    let real_home = std::env::home_dir().expect("a home");
    let path = std::env::var_os("PATH").expect("a PATH");
    let claude = std::env::split_paths(&path)
        .map(|folder| folder.join("claude"))
        .find(|file| file.is_file())
        .expect("an installed claude");
    let wrapper = home.path().join("claude");
    let script = format!(
        "#!/bin/sh\nHOME='{}' exec '{}' \"$@\"\n",
        real_home.display(),
        claude.display()
    );
    std::fs::write(&wrapper, script).expect("the wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    let config = home.path().join("home/.claude");
    std::fs::create_dir_all(&config).expect("a folder");
    let conversations = real_home.join(".claude/projects");
    std::os::unix::fs::symlink(conversations, config.join("projects")).expect("a link");
    use_claude(home, &wrapper);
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
/// `cargo test -p talia-server --test it installed_claude -- --ignored --nocapture`
#[tokio::test]
#[ignore = "asks the real Claude, with the login of whoever runs it"]
async fn a_thread_with_the_installed_claude() {
    let home = Home::new();
    use_installed_claude(&home);
    let server = Server::start(&home).await;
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

    let server = Server::start(&home).await;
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
