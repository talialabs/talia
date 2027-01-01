//! The main path of the server through a real socket, a real process of the
//! scripted `claude` (`tests/programs/fake-claude.rs`) and a real database: create a
//! project and a thread, send messages, use a tool, stop a turn, and read the
//! same thread after a restart.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ThreadStreamItem;
use talia_contracts_rpc::{
    AssetsPersistChatAttachmentsRpc, AttachmentsCreateUploadUrlRpc,
    OrchestrationDispatchCommandRpc, OrchestrationGetFullThreadDiffRpc,
    OrchestrationGetTurnDiffRpc, OrchestrationLaunchThreadRpc, ProjectsMutateRpc,
    ServerRefreshProvidersRpc,
};
use talia_store::rusqlite::{Connection, OpenFlags};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::client::Client;
use crate::server::{Home, PATIENCE, SECRET, Server, command};

mod accounts;
mod agent_tools;
mod delegated;
mod done;
mod force_stop;
mod forks;
mod guests;
mod half_worktree;
mod import_app;
mod installed;
mod launch_slots;
mod limits;
mod provider_logs;
mod pull_request;
mod restarts;
mod resumes;
mod retries;
mod scheduled;
#[cfg(target_os = "linux")]
mod scopes;
mod scratch;
mod search;
mod secrets;
mod settlement;
mod several;
mod stops;
mod thread_groups;
mod tool_servers;
mod tools;
mod undo;
mod wakes;
mod worktree;

/// Shorter than the client's patience, to say what is stored instead.
const LONGEST_WAIT: Duration = Duration::from_secs(15);

/// How an answer says that nobody has built it.
const UNBUILT: &[&str] = &["not available on this server yet", "is not built yet"];

/// A sweep of settlement that met a change of its thread is refused, as
/// upstream's is, and a later one settles it.
const RACED: &str = "changed before automatic settlement.";

/// What is allowed to go wrong until its owner has built it.
const KNOWN_GAPS: &[&str] = &[];

const THREAD: &str = "thread-first-turn";
const PROJECT: &str = "project-first-turn";

/// The settings that make the server run the scripted `claude`.
pub fn use_fake_claude(home: &Home) {
    use_claude(home, Path::new(env!("CARGO_BIN_EXE_fake-claude")));
}

fn use_claude(home: &Home, program: &Path) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let settings = json!({
        "providerInstances": {"claudeAgent": {
            "driver": "claudeAgent", "enabled": true,
            "config": {"binaryPath": program.display().to_string()},
        }},
        // By default Codex writes the titles, and this one only fails.
        "textGenerationModelSelection": {
            "instanceId": "claudeAgent", "model": "claude-haiku-4-5",
        },
    });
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
            // Of the machine, which upstream warns of too: GitHub's Ubuntu
            // lets no browser use its sandbox until it is set up.
            .filter(|line| !line.contains("This host blocks the sandbox"))
            .map(str::to_owned);
        let all = events.chain(effects).chain(refused).chain(log);
        all.filter(|line| !line.contains(RACED))
            .filter(|line| !KNOWN_GAPS.iter().any(|gap| line.contains(gap)))
            .collect()
    }

    /// How many of the events were stored before the server itself went on
    /// with a turn that a restart cut off.
    fn before_the_continuation(home: &Home) -> usize {
        let database = Connection::open_with_flags(
            home.state_dir().join("statev2.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("the database");
        let count: i64 = database
            .query_row(
                "SELECT COUNT(*) FROM orchestration_events WHERE sequence < COALESCE(\
                     (SELECT MIN(sequence) FROM orchestration_events \
                      WHERE command_id LIKE 'command:restart-continuation:%'), \
                     9223372036854775807)",
                [],
                |row| row.get(0),
            )
            .expect("the events");
        usize::try_from(count).expect("a count")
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
        Self::open_thread(home, client, THREAD).await
    }

    async fn open_thread(home: &'a Home, client: &mut Client, thread: &str) -> Self {
        let id = client
            .request(
                "orchestration.subscribeThread",
                json!({"threadId": thread, "requestCompletionMarker": true}),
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
        self.launch_in(name, text, json!({"type": "root"})).await
    }

    async fn launch_in(&mut self, name: &str, text: &str, workspace: Value) -> String {
        let launched = self
            .client
            .call::<OrchestrationLaunchThreadRpc>(launch_input(name, text, workspace))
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

fn launch_input(name: &str, text: &str, workspace: Value) -> Value {
    json!({
        "commandId": format!("command-{name}"), "creationSource": "web",
        "threadId": THREAD, "projectId": PROJECT,
        "title": text, "generateTitle": true,
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "workspaceStrategy": workspace,
        "initialMessage": {
            "messageId": format!("message-{name}"), "text": text, "attachments": [],
        },
    })
}

/// A thread page as a browser on another origin asks for it. HTTP/1.0, so that
/// an answer without a length ends with the connection. It must have the CORS
/// header once and be compressed once.
async fn page(server: &Server, path: &str) -> Value {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let request = format!(
        "GET {path} HTTP/1.0\r\nHost: {host}\r\nAuthorization: Bearer {SECRET}\r\n\
         Origin: http://elsewhere.example\r\nAccept-Encoding: gzip\r\n\
         x-t3-orchestration-protocol: 2\r\n\r\n"
    );
    let mut socket = TcpStream::connect(host).await.expect("it listens");
    socket
        .write_all(request.as_bytes())
        .await
        .expect("it reads");
    let mut answer = Vec::new();
    tokio::time::timeout(PATIENCE, socket.read_to_end(&mut answer))
        .await
        .expect("an answer")
        .expect("bytes");
    let end = answer.windows(4).position(|four| four == b"\r\n\r\n");
    let (head, body) = answer.split_at(end.expect("a head") + 4);
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    assert!(head.starts_with("http/1.0 200"), "{path}: {head}");
    for name in ["access-control-allow-origin:", "content-encoding:", "vary:"] {
        assert_eq!(head.matches(name).count(), 1, "{path}: {name} in {head}");
    }
    let mut plain = String::new();
    flate2::read::GzDecoder::new(body)
        .read_to_string(&mut plain)
        .expect("gzip");
    talia_json::parse(&plain).unwrap_or_else(|error| panic!("{path}: {error}: {plain:.80}"))
}

/// Processes that have the folder in their command line or environment.
#[cfg(target_os = "linux")]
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

/// The same from `ps`, which shows the environment of one's own processes.
#[cfg(not(target_os = "linux"))]
fn processes_in(folder: &Path) -> Vec<String> {
    let needle = folder.display().to_string();
    let own = std::process::id().to_string();
    let listed = std::process::Command::new("ps")
        .args(["-A", "-ww", "-E", "-o", "pid=,command="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| line.contains(&needle))
        .filter(|line| line.split_whitespace().next() != Some(own.as_str()))
        .map(str::to_owned)
        .collect()
}

/// A program that records nothing and does `body`.
fn script(at: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(at, format!("#!/bin/sh\n{body}\n")).expect("a script");
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).expect("a program");
}

/// What a finished call answered.
async fn answer(client: &mut Client, method: &str, payload: Value) -> Value {
    let id = client.request(method, payload).await;
    let answer = client.next(&id).await;
    assert_eq!(answer["exit"]["_tag"], "Success", "{method}: {answer}");
    answer["exit"]["value"].clone()
}

/// Waits until the start's check has said there is no `claude`: a refresh that
/// comes while it runs takes its answer, which looked before the install.
async fn claude_missed(client: &mut Client) {
    let id = client.request("subscribeServerConfig", json!({})).await;
    let missing = "Claude Agent CLI (`claude`) was not found on PATH.";
    while !client.next(&id).await.to_string().contains(missing) {}
}

/// Installed while talia runs, into a folder that only the profile puts on
/// `PATH`: a `claude` is found by "Refresh providers" and runs a turn, a `gh` by
/// "Rescan", and a newer `git` is the one run afterwards.
#[tokio::test]
async fn what_was_installed_since_the_start_is_found_and_runs() {
    let home = Home::new();
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let settings = json!({
        // No `binaryPath`: `claude` is looked up.
        "providerInstances": {"claudeAgent": {"driver": "claudeAgent", "enabled": true, "config": {}}},
        "textGenerationModelSelection": {
            "instanceId": "claudeAgent", "model": "claude-haiku-4-5",
        },
    });
    let written = talia_json::stringify(&settings);
    std::fs::write(home.state_dir().join("settings.json"), written).expect("the settings");
    std::fs::create_dir_all(home.project()).expect("a project");
    git(&home, &["init", "-q"]);

    // Nothing of this machine's programs but what the test names.
    let real = |name: &str| {
        std::env::split_paths(&std::env::var_os("PATH").expect("a PATH"))
            .map(|folder| folder.join(name))
            .find(|program| program.is_file())
            .expect("the program")
    };
    let base = home.path().join("there-at-start");
    std::fs::create_dir(&base).expect("a folder");
    for name in ["git", "printenv"] {
        std::os::unix::fs::symlink(real(name), base.join(name)).expect("a link");
    }
    let added = home.path().join("added");
    let shell = home.path().join("bash");
    let profile = format!(
        "[ -d '{0}' ] && PATH=\"{0}:$PATH\"; export PATH\nfor last; do :; done\nexec /bin/sh -c \"$last\"",
        added.display()
    );
    script(&shell, &profile);
    let mut command = command(&home);
    command.env("PATH", &base).env("SHELL", &shell);
    let server = Server::spawn(command).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };

    claude_missed(&mut path.client).await;

    std::fs::create_dir(&added).expect("a folder");
    let fake = env!("CARGO_BIN_EXE_fake-claude");
    let claude = format!(
        "[ \"$1\" = --version ] && {{ echo '2.1.999 (Claude Code)'; exit 0; }}\nexec '{fake}' \"$@\""
    );
    script(&added.join("claude"), &claude);
    let gh = "[ \"$1\" = --version ] && { echo 'gh version 2.99.0 (2026-01-01)'; exit 0; }\nexit 1";
    script(&added.join("gh"), gh);
    let ran = home.path().join("git-ran");
    let wrapper = format!(
        "echo \"$@\" >> '{}'\nexec '{}' \"$@\"",
        ran.display(),
        real("git").display()
    );
    script(&added.join("git"), &wrapper);

    let refreshed = answer(&mut path.client, "server.refreshProviders", json!({})).await;
    let claude = refreshed["providers"]
        .as_array()
        .and_then(|all| all.iter().find(|it| it["instanceId"] == "claudeAgent"))
        .unwrap_or_else(|| panic!("{refreshed}"));
    assert_eq!(claude["installed"], true, "{claude}\n{}", path.trouble());
    assert_eq!(claude["version"], "2.1.999", "{claude}");

    let found = answer(&mut path.client, "server.discoverSourceControl", json!({})).await;
    let github = found["sourceControlProviders"]
        .as_array()
        .and_then(|all| all.iter().find(|it| it["kind"] == "github"))
        .unwrap_or_else(|| panic!("{found}"));
    assert_eq!(github["status"], "available", "{github}");

    path.create_project_and_thread().await;
    let cwd = json!({"cwd": home.project().display().to_string()});
    answer(&mut path.client, "vcs.refreshStatus", cwd).await;
    let ran = std::fs::read_to_string(ran).unwrap_or_default();
    assert!(
        !ran.is_empty(),
        "the new git was not run\n{}",
        path.trouble()
    );
    let mut watch = Watch::open(&home, &mut path.client).await;
    let hello = path.send("hello", "Hello").await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "completed", "{}", path.trouble());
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
    // The pages the web app reads over HTTP: one with a length, one without.
    for path in ["/bounded", ""] {
        let path = format!("/api/orchestration/threads/{THREAD}{path}");
        let shown = talia_json::stringify(&page(&server, &path).await);
        assert!(shown.contains("You said: Are you there?"), "{shown}");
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

/// What the server keeps of a downloaded manifest, here one that rates every
/// Claude Code broken.
fn keep_a_manifest_that_rates_claude_broken(home: &Home) {
    let bundled = include_str!("../../../talia-claude/data/model-manifest.json");
    let mut manifest: Value = serde_json::from_str(bundled).expect("JSON");
    manifest["updatedAt"] = "2027-01-02T00:00:00Z".into();
    manifest["compatibility"] = json!([{
        "driver": "claudeAgent",
        "t3CodeRange": ">=0.0.1",
        "recommendedRange": ">=9",
        "ranges": [{"range": ">=0.0.1", "status": "broken"}],
    }]);
    let kept = json!({"fetchedAtMs": 0, "manifest": manifest});
    let path = home.state_dir().join("model-manifest.json");
    std::fs::write(path, talia_json::stringify(&kept)).expect("the manifest");
}

#[tokio::test]
async fn a_message_to_a_broken_claude_code_says_to_update_it() {
    let home = Home::new();
    use_fake_claude(&home);
    keep_a_manifest_that_rates_claude_broken(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    // The version is known once the program has been asked.
    let checked = path
        .client
        .call::<ServerRefreshProvidersRpc>(json!({}))
        .await;
    assert!(checked.is_some(), "{}", path.client.report);
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let hello = path.send("hello", "Hello").await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    let trouble = path.trouble();
    assert!(
        trouble.contains("does not work with this T3 Code release. Update Claude to >=9"),
        "{trouble}"
    );
    drop(path);
    server.stop().await;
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

/// The browser's upload of one file to a signed address.
pub async fn upload(server: &Server, path: &str, bytes: &[u8]) {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let head = format!(
        "POST {path} HTTP/1.0\r\nHost: {host}\r\nAuthorization: Bearer {SECRET}\r\n\
         Content-Type: image/png\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    );
    let mut socket = TcpStream::connect(host).await.expect("it listens");
    socket.write_all(head.as_bytes()).await.expect("it reads");
    socket.write_all(bytes).await.expect("it reads");
    let mut answer = Vec::new();
    tokio::time::timeout(PATIENCE, socket.read_to_end(&mut answer))
        .await
        .expect("an answer")
        .expect("bytes");
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.starts_with("HTTP/1.0 204"), "{answer}");
}

/// The files of the server's attachment folder.
fn attachment_files(home: &Home) -> Vec<String> {
    fn find(folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.is_dir() {
                if folder.file_name().is_some_and(|name| name == "attachments") {
                    found.push(entry.file_name().to_string_lossy().into_owned());
                }
            } else {
                find(&path, found);
            }
        }
    }
    let mut found = Vec::new();
    find(home.path(), &mut found);
    found.sort();
    found
}

/// What the web app does with a picture: it uploads the file, then sends a
/// message that names the upload. The server makes the file the thread's own.
#[tokio::test]
async fn an_uploaded_image_on_a_later_message_reaches_the_agent() {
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
    let first = path.send("first", "Hello").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .expect("base64");
    let ticket = path
        .client
        .call::<AttachmentsCreateUploadUrlRpc>(json!({
            "name": "shot.png", "mimeType": "image/png", "sizeBytes": bytes.len(),
        }))
        .await;
    let ticket = ticket.unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let ticket = serde_json::to_value(ticket).expect("JSON");
    let pending = ticket["attachmentId"].as_str().expect("an id").to_owned();
    upload(
        &server,
        ticket["relativeUrl"].as_str().expect("a path"),
        &bytes,
    )
    .await;

    let message = json!({
        "text": "Look at ![shot.png](t3-context://v1/image/img_1) too.",
        "attachments": [{"type": "image", "id": pending, "name": "shot.png",
            "mimeType": "image/png", "sizeBytes": bytes.len()}],
        "context": {"version": 1, "records": [{
            "version": 1, "contextId": "img_1", "label": "shot.png", "kind": "image",
            "attachmentId": pending, "name": "shot.png", "mimeType": "image/png",
            "sizeBytes": bytes.len(),
        }]},
    });
    let second = path
        .send_message("second", message.clone(), "start_immediately")
        .await;
    let end = watch.ended(&mut path.client, &second).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    // Sent again, as after a lost answer, it is accepted once more and leaves
    // no second copy.
    path.send_message("second", message, "start_immediately")
        .await;
    let files = attachment_files(&home);
    let [upload_kept, claimed] = &files[..] else {
        panic!("the upload and one copy: {files:?}");
    };
    assert_eq!(upload_kept, &format!("{pending}.png"));
    assert!(claimed.starts_with("thread-first-turn-"), "{claimed}");

    // A message that names an upload that is not there is refused.
    let missing = "pending-00000000-0000-4000-8000-000000000000";
    let refused = path
        .client
        .call::<OrchestrationDispatchCommandRpc>(json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": "command-missing", "threadId": THREAD,
            "messageId": "message-missing", "dispatchMode": {"type": "start_immediately"},
            "text": "And this.",
            "attachments": [{"type": "image", "id": missing, "name": "gone.png",
                "mimeType": "image/png", "sizeBytes": 70}],
        }))
        .await;
    assert!(refused.is_none());
    let why = "Attachment 'gone.png' cannot be sent: attachment not found (removed or expired).";
    let report = path.client.report.to_string();
    assert!(report.contains(why), "{report}");

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    // The refused command is the one thing the log may complain about.
    let mut problems = Stored::read(&home).problems(&log.text());
    problems.retain(|problem| !problem.contains("command-missing"));
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());

    let prompts = prompts(&home);
    let contents: Vec<String> = prompts
        .iter()
        .map(|line| talia_json::stringify(&line["message"]["content"]))
        .collect();
    let [_, content] = &contents[..] else {
        panic!("two prompts: {contents:?}");
    };
    let claimed = format!("/attachments/{claimed}");
    for part in [
        "Look at [Image: shot.png; ref=img_1] too.",
        "[Attached image \\\"shot.png\\\" is saved at: ",
        claimed.as_str(),
        PNG,
    ] {
        assert!(content.contains(part), "{part} is not in {content}");
    }
    assert!(!content.contains("pending-"), "{content}");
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

/// The web app's normal send while Claude works: Claude reads the message in the
/// turn that runs, and it gets no turn of its own.
#[tokio::test]
async fn a_message_sent_into_a_running_turn_is_answered() {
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
    watch
        .until(&mut path.client, "running tool", |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution" && payload["status"] == "running"
            })
        })
        .await;
    path.dispatch(json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-during", "threadId": THREAD,
        "messageId": "message-during", "text": "And this", "attachments": [],
        "dispatchMode": {"type": "start_immediately"}, "deliveryIntent": "auto",
    }))
    .await;
    let end = watch.ended(&mut path.client, &wait).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let shown = talia_json::stringify(&json!(watch.items));
    assert!(shown.contains("You said: And this"), "{shown}");
    let log = server.log.clone();
    drop(path);
    server.stop().await;

    let stored = Stored::read(&home);
    let runs = { stored.events.iter() }.filter(|(kind, _)| kind == "run.created");
    assert_eq!(runs.count(), 1);
    let last = |wanted: &str, id: &str, field: &str| {
        let mut of_message = { stored.events.iter() }
            .filter(|(kind, payload)| kind == wanted && payload[id] == "message-during");
        of_message
            .next_back()
            .map(|(_, payload)| payload[field].clone())
    };
    let run = last("message.updated", "id", "runId");
    assert_eq!(run, Some(json!(wait)));
    let item = last("turn-item.updated", "messageId", "status");
    assert_eq!(item, Some(json!("completed")));
    let problems = stored.problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// Everything the web app offers on a queued message: send it now, delete it,
/// edit it, move it, and start one while the others are held.
#[tokio::test]
async fn what_a_person_does_with_queued_messages() {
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
    let is_working = |items: &[Value], times: usize| {
        let commands = items.iter().filter(|item| {
            let payload = &item["event"]["payload"];
            payload["type"] == "command_execution" && payload["status"] == "running"
        });
        let mut ids: Vec<&str> = commands
            .filter_map(|item| item["event"]["payload"]["id"].as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len() == times
    };

    let wait = path.send("wait", "Now wait").await;
    let mut runs = Vec::new();
    for name in ["edited", "deleted", "moved", "now"] {
        runs.push(path.send_as(name, name, "queue_after_active").await);
    }
    let [edited, deleted, moved, now] = &runs[..] else {
        unreachable!()
    };
    watch
        .until(&mut path.client, "running tool", |items| {
            is_working(items, 1)
        })
        .await;
    let of_run = |kind: &str, run: &str, more: Value| {
        let mut command = json!({
            "type": kind, "commandId": format!("command-{kind}-{run}"),
            "threadId": THREAD, "runId": run,
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            command[key] = value.clone();
        }
        command
    };
    path.dispatch(of_run("queued-run.edit", edited, json!({"text": "better"})))
        .await;
    path.dispatch(of_run("queued-run.cancel", deleted, json!({})))
        .await;
    let before = json!({"beforeRunId": edited});
    path.dispatch(of_run("queued-run.reorder", moved, before))
        .await;
    path.dispatch(json!({
        "type": "queued-message.promote-to-steer", "commandId": "command-now-joins",
        "threadId": THREAD, "queuedRunId": now, "targetRunId": wait,
    }))
    .await;
    // The message ends what the turn waited for.
    for run in [&wait, moved, edited] {
        let end = watch.ended(&mut path.client, run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }

    let wait = path.send("wait-again", "Now wait again").await;
    let first = path.send_as("first", "first", "queue_after_active").await;
    let chosen = path.send_as("chosen", "chosen", "queue_after_active").await;
    watch
        .until(&mut path.client, "second running tool", |items| {
            is_working(items, 2)
        })
        .await;
    path.dispatch(of_run("run.interrupt", &wait, json!({"holdQueue": true})))
        .await;
    let end = watch.ended(&mut path.client, &wait).await;
    assert_eq!(end, "interrupted", "{}", path.trouble());
    let stored = Stored::read(&home);
    for run in [&first, &chosen] {
        assert_eq!(stored.run(run), ["queued"], "{}", path.trouble());
    }
    path.dispatch(of_run("queued-run.start", &chosen, json!({})))
        .await;
    for run in [&chosen, &first] {
        let end = watch.ended(&mut path.client, run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    let log = server.log.clone();
    drop(path);
    server.stop().await;

    let stored = Stored::read(&home);
    for run in [deleted, now] {
        assert_eq!(stored.run(run), ["queued", "cancelled"]);
    }
    // What Claude was asked, in order.
    let said: Vec<String> = { stored.events.iter() }
        .filter(|(kind, item)| {
            kind == "turn-item.updated"
                && item["type"] == "assistant_message"
                && item["status"] == "completed"
        })
        .filter_map(|(_, item)| item["text"].as_str()?.strip_prefix("You said: "))
        .map(str::to_owned)
        .collect();
    assert_eq!(said, ["now", "moved", "better", "chosen", "first"]);
    let mut problems = stored.problems(&log.text());
    // The interrupted `claude` exits with 1, as the real one does, and is now and then seen to
    // before its session is closed.
    problems.retain(|line| !line.ends_with("Claude Code process exited with code 1"));
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// Ends the server while a command runs and a message waits, and looks at the
/// thread in the next one, which does not go on with the turn (see `restarts`).
async fn restart_in_the_middle_of_a_turn(killed: bool) {
    let home = Home::new();
    use_fake_claude(&home);
    let path = home.state_dir().join("settings.json");
    let settings = std::fs::read_to_string(&path).expect("the settings");
    let mut settings = talia_json::parse(&settings).expect("JSON");
    settings["continueThreadsAfterServerUpdate"] = false.into();
    std::fs::write(&path, talia_json::stringify(&settings)).expect("the settings");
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
    // The new server goes on with the turn in a run of its own, which may be
    // starting while this reads: what that run stores is not left over.
    let left_over = Stored::before_the_continuation(&home);
    let mut last: std::collections::BTreeMap<&str, (&str, &str)> = Default::default();
    for (kind, payload) in stored.events.iter().take(left_over) {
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

#[tokio::test]
async fn a_rewind_with_and_without_the_files() {
    let home = Home::new();
    use_fake_claude(&home);
    std::fs::write(home.project().join(".gitignore"), "*.log\n").expect("a file");
    git(&home, &["init", "-q", "-b", "main"]);
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-qm", "base"]);
    // Files go back only where no other thread works.
    let tree = home.path().join("tree");
    let folder = tree.display().to_string();
    git(&home, &["worktree", "add", "-q", "-b", "feature", &folder]);

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.dispatch(json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": "command-thread", "threadId": THREAD, "projectId": PROJECT,
        "title": "A thread",
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": "feature", "worktreePath": folder,
    }))
    .await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let mut runs = Vec::new();
    let mut checkpoints = Vec::new();
    for (name, text) in [
        ("first", "write first.txt"),
        ("second", "write second.txt"),
        ("third", "write third.log"),
    ] {
        let run = path.send(name, text).await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
        checkpoints.push(watch.captured(&mut path.client, &run).await);
        runs.push(run);
    }
    let there = |name: &str| tree.join(name).exists();
    let files = || ["first.txt", "second.txt", "third.log"].map(there);
    assert_eq!(files(), [true, true, true]);

    let rewind = |name: &str, to: &Value, restore_files: bool| {
        json!({
            "type": "checkpoint.rollback", "commandId": format!("command-{name}"),
            "threadId": THREAD, "scopeId": to["scopeId"], "checkpointId": to["id"],
            "restoreFiles": restore_files,
        })
    };
    let gone = |run: &str| {
        let run = run.to_owned();
        move |items: &[Value]| Watch::run_status(items, &run).as_deref() == Some("rolled_back")
    };
    path.dispatch(rewind("back", &checkpoints[0], true)).await;
    watch
        .until(&mut path.client, "rewind to the first turn", gone(&runs[2]))
        .await;
    // Ignored files are no part of a checkpoint.
    assert_eq!(files(), [true, false, true]);
    assert!(gone(&runs[1])(&watch.items), "{}", path.trouble());
    let after = path.send("after", "write second.txt").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let checkpoint = watch.captured(&mut path.client, &after).await;
    assert_eq!(checkpoint["files"][0]["path"], "second.txt");

    // To before the first message: Claude begins a new conversation.
    let stored = Stored::read(&home).events.into_iter();
    let start = stored
        .filter(|(kind, _)| kind == "checkpoint.captured")
        .map(|(_, checkpoint)| checkpoint)
        .find(|checkpoint| checkpoint["ordinalWithinScope"] == 0)
        .expect("the first baseline");
    path.dispatch(rewind("start", &start, false)).await;
    watch
        .until(&mut path.client, "rewind to the start", gone(&after))
        .await;
    assert_eq!(files(), [true, true, true]);
    assert_eq!(
        Watch::run_status(&watch.items, &runs[0]).as_deref(),
        Some("rolled_back")
    );
    let again = path.send("again", "hello").await;
    let end = watch.ended(&mut path.client, &again).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch.captured(&mut path.client, &again).await;

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    let stored = Stored::read(&home);
    // The new conversation has no transcript yet, so the turn cannot resume it
    // and opens one more: as upstream, which warns of it too.
    let problems = stored.problems(&log.text());
    let [problem] = problems.as_slice() else {
        panic!("{problems:?}\n{}", log.text());
    };
    assert!(problem.contains("the agent lost its session"), "{problem}");
    // It is told nothing of what was taken back.
    let told = stored.events.iter();
    let told = told.filter(|(kind, _)| kind.starts_with("context-handoff"));
    assert_eq!(told.count(), 0, "{}", stored.describe());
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
    held.env("PATH", format!("{HELD_GIT}:{}", crate::server::path()))
        .env("HOLD_GIT", &hold);
    let server = Server::spawn(held).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    git(&home, &["init", "-q"]);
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

/// What the web app does with the first message of a new thread: the thread has
/// the message's own words for a title until the model has written one.
#[tokio::test]
async fn a_new_thread_is_given_a_title() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    let launch = json!({
        "commandId": "command-launch", "projectId": PROJECT, "threadId": THREAD,
        "title": "Hello", "generateTitle": true,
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
    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = Stored::read(&home)
        .events
        .iter()
        .find(|(kind, _)| kind == "run.created")
        .and_then(|(_, payload)| payload["id"].as_str().map(str::to_owned))
        .expect("a run");
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch
        .until(&mut path.client, "title", |items| {
            talia_json::stringify(&json!(items)).contains("A title by the fake")
        })
        .await;
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    let none = Vec::<String>::new();
    assert_eq!(
        Stored::read(&home).problems(&log.text()),
        none,
        "{}",
        log.text()
    );
}
