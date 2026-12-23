//! Launches into worktrees and into projects being cloned, compared with
//! upstream's server: the cases `launch-*` of `talia-vcs/tests/upstream`. Compared are the answers, the
//! setup a client sees, the stored events of each launch and what git and the
//! project's script left behind.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};
use talia_store::rusqlite::{Connection, OpenFlags};

use crate::client::Client;
use crate::server::{Home, Server, command};

const PATIENCE: Duration = Duration::from_secs(20);

/// Takes out what differs from run to run, as `steady` of `record.mjs` does.
fn steady(text: &str) -> String {
    static PATTERNS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        let patterns = [
            (r"-[0-9a-f]{16}\b", "-$$HASH"),
            (
                r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
                "$$UUID",
            ),
            (r"\b[0-9a-f]{8}\b", "$$HEX"),
            (r"\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "$$TIME"),
        ];
        let compiled = patterns.map(|(pattern, with)| (Regex::new(pattern).expect(pattern), with));
        compiled.into()
    });
    let mut text = text.to_owned();
    for (pattern, with) in &*PATTERNS {
        text = pattern.replace_all(&text, *with).into_owned();
    }
    text
}

struct Play {
    home: Home,
    server: Server,
    client: Client,
    root: PathBuf,
    /// The request and the newest item of each subscription.
    open: HashMap<String, (String, Option<Value>)>,
    worktrees: Vec<(String, String)>,
    commands: u32,
}

impl Play {
    /// `value` as the recording has it.
    fn recorded(&self, value: &Value) -> Value {
        let text = value.to_string();
        let text = text.replace(&self.root.display().to_string(), "$ROOT");
        let text = text.replace(&self.home.base_dir().display().to_string(), "$BASE");
        serde_json::from_str(&steady(&text)).expect("JSON")
    }

    fn sh(&self, line: &str) -> String {
        let done = Process::new("/bin/bash")
            .args(["-euc", line])
            .current_dir(&self.root)
            .env("HOME", self.home.path().join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .expect("bash");
        assert!(done.status.success(), "{line}: {done:?}");
        let said = String::from_utf8_lossy(&done.stdout);
        // A Mac's `wc` pads its count.
        let lines = said.split('\n').map(|line| {
            let count = line.trim_start();
            let is_count = !count.is_empty() && count.bytes().all(|it| it.is_ascii_digit());
            if is_count { count } else { line }
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Command, type and payload of what is stored, in order.
    fn stored(&self) -> Vec<(Option<String>, String, Value)> {
        let database = Connection::open_with_flags(
            self.home.state_dir().join("statev2.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("the database");
        let mut events = database
            .prepare(
                "SELECT command_id, event_type, payload_json FROM orchestration_events \
                 ORDER BY sequence",
            )
            .expect("the events");
        let rows = events.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
        });
        let rows = rows.expect("the events").map(|row| row.expect("an event"));
        rows.map(|(command, kind, payload)| {
            let payload = serde_json::from_str(&payload).expect("JSON");
            (command, kind, payload)
        })
        .collect()
    }

    fn events(&self, prefix: &str, sorted: bool) -> Value {
        let ours = |command: &Option<String>| {
            { command.as_deref() }.is_some_and(|it| it.starts_with(prefix))
        };
        let mut events: Vec<_> = self.stored();
        events.retain(|it| ours(&it.0));
        if sorted {
            events.sort_by(|a, b| a.0.cmp(&b.0));
        }
        events
            .into_iter()
            .map(|(command, kind, payload)| {
                json!({ "command": command, "type": kind, "payload": payload })
            })
            .collect()
    }

    fn notices(&self) -> Value {
        let payloads = self.stored().into_iter().map(|(_, _, payload)| payload);
        payloads
            .filter(|payload| payload["type"] == "system_notice")
            .collect()
    }

    async fn call(&mut self, method: &str, payload: Value) -> Value {
        let id = self.client.request(method, payload).await;
        self.client.next(&id).await["exit"].clone()
    }

    async fn dispatch(&mut self, mut command: Value) {
        self.commands += 1;
        command["commandId"] = json!(format!("step-{}", self.commands));
        command["createdBy"] = json!("user");
        command["creationSource"] = json!("web");
        let exit = self.call("orchestration.dispatchCommand", command).await;
        assert_eq!(exit["_tag"], "Success", "{exit}");
    }

    /// Sends a message and waits for its run to end.
    async fn say(&mut self, thread: &str, text: &Value) -> Value {
        let message = format!("message-{}", self.commands + 1);
        self.dispatch(json!({
            "type": "message.dispatch", "threadId": thread, "messageId": message,
            "text": text, "attachments": [], "dispatchMode": {"type": "start_immediately"},
        }))
        .await;
        let begun = Instant::now();
        loop {
            let payloads: Vec<Value> = self.stored().into_iter().map(|it| it.2).collect();
            let mut runs = payloads.iter().rev();
            let run = runs.find(|it| it["userMessageId"] == message.as_str());
            let ended = |run: &&Value| {
                ["completed", "failed", "interrupted", "cancelled"]
                    .contains(&run["status"].as_str().unwrap_or_default())
            };
            if let Some(run) = run.filter(ended) {
                let errors = payloads.iter();
                let errors = errors.filter(|it| it["type"] == "error" && it["runId"] == run["id"]);
                let errors: Vec<&Value> = errors.collect();
                return self.recorded(&json!({
                    "status": run["status"], "began": !run["startedAt"].is_null(),
                    "errors": errors,
                }));
            }
            let log = self.server.log.text();
            assert!(
                begun.elapsed() < PATIENCE,
                "{message} did not end: {run:?}\n{log}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Looks again until it is as expected: other processes are at work.
    async fn until(&self, expected: &Value, look: impl Fn() -> Value) -> Value {
        let begun = Instant::now();
        loop {
            let seen = self.recorded(&look());
            if seen == *expected || begun.elapsed() > PATIENCE {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The newest item once it is the expected one.
    async fn settle(&mut self, name: &str, expected: &Value) -> Value {
        let (id, mut newest) = self.open.remove(name).expect("it is open");
        let shown = |play: &Self, item: &Option<Value>| {
            let mut item = play.recorded(item.as_ref().unwrap_or(&json!("nothing")));
            without_counts(&mut item);
            item
        };
        let _ = tokio::time::timeout(PATIENCE, async {
            while shown(self, &newest) != *expected {
                let message = self.client.next(&id).await;
                newest = message["values"]
                    .as_array()
                    .and_then(|it| it.last().cloned());
            }
        })
        .await;
        let seen = shown(self, &newest);
        self.open.insert(name.to_owned(), (id, newest));
        seen
    }

    async fn step(&mut self, step: &Value, expected: &Value) -> Value {
        let mut text = step.to_string();
        for (name, path) in &self.worktrees {
            text = text.replace(name, path);
        }
        let step: Value = serde_json::from_str(&text).expect("JSON");
        let field = |name: &str| step[name].as_str();
        if let Some(line) = field("sh") {
            self.sh(line);
        } else if let Some(line) = field("out") {
            return self.until(expected, || self.sh(line).into()).await;
        } else if let Some(file) = field("await") {
            let made = self.until(&json!(true), || Path::new(file).exists().into());
            assert_eq!(made.await, true, "nobody made {file}");
        } else if let Some(command) = field("stored") {
            let is_stored = || {
                let mut events = self.stored().into_iter();
                events.any(|it| it.0.as_deref() == Some(command)).into()
            };
            let stored = self.until(&json!(true), is_stored).await;
            assert_eq!(stored, true, "{command} stored nothing");
        } else if let Some(prefix) = field("events") {
            // What runs side by side may be stored in another order.
            let sorted = step["sorted"] == true;
            return self.until(expected, || self.events(prefix, sorted)).await;
        } else if let Some(patch) = step.get("set") {
            let exit = self.call("server.updateSettings", json!({ "patch": patch }));
            let exit = exit.await;
            assert_eq!(exit["_tag"], "Success", "{exit}");
        } else if step["notices"] == true {
            return self.until(expected, || self.notices()).await;
        } else if let Some(thread) = field("say") {
            return self.say(thread, &step["text"]).await;
        } else if let Some(thread) = field("thread") {
            self.dispatch(json!({
                "type": "thread.create", "threadId": thread, "projectId": step["project"],
                "title": thread,
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-haiku-4-5"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": step["branch"], "worktreePath": step["worktree"],
            }))
            .await;
        } else if let Some(project) = field("project") {
            let folder = self.root.join(field("folder").expect("a folder"));
            let made = json!({
                "type": "project.create", "commandId": format!("create-{project}"),
                "projectId": project, "title": project, "workspaceRoot": folder,
                "scripts": step.get("scripts").cloned().unwrap_or(json!([])),
            });
            let exit = self.call("projects.mutate", made).await;
            assert_eq!(exit["_tag"], "Success", "{exit}");
        } else if let Some(method) = field("call") {
            let exit = self.call(method, step["payload"].clone()).await;
            if let (Some(name), Some(path)) = (
                field("worktree"),
                exit["value"]["worktree"]["path"].as_str(),
            ) {
                self.worktrees.push((name.to_owned(), path.to_owned()));
            }
            return self.recorded(&exit);
        } else if let (Some(name), Some(method)) = (field("open"), field("method")) {
            let id = self.client.request(method, step["payload"].clone()).await;
            self.open.insert(name.to_owned(), (id, None));
        } else if let Some(name) = field("settle") {
            return self.settle(name, expected).await;
        } else if let Some(name) = field("close") {
            self.open.remove(name);
        } else {
            panic!("unknown step {step}");
        }
        Value::Null
    }
}

/// How often a setup or a clone changed depends on how fast git is; a
/// terminal's process is another each time.
fn without_counts(setup: &mut Value) {
    if let Some(clones) = setup.as_array_mut() {
        clones.iter_mut().for_each(without_counts);
    }
    if let Some(setup) = setup.as_object_mut() {
        for name in ["sequence", "pid", "sessionGeneration"] {
            setup.remove(name);
        }
    }
}

/// The preparation runs beside the answer of a launch, on both sides, and may
/// have named its first step before the answer was read.
fn as_just_begun(answer: &mut Value) {
    match answer {
        Value::Object(fields) => {
            if fields.get("title") == Some(&json!("Preparing worktree")) {
                fields.insert("title".into(), json!("Preparing workspace"));
            }
            fields.values_mut().for_each(as_just_begun);
        }
        Value::Array(items) => items.iter_mut().for_each(as_just_begun),
        _ => {}
    }
}

/// The places where two values differ.
fn differences(at: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            let more = b.keys().filter(|key| !a.contains_key(*key));
            for key in a.keys().chain(more) {
                let missing = json!("(absent)");
                let (ours, theirs) = (a.get(key), b.get(key));
                differences(
                    &format!("{at}.{key}"),
                    ours.unwrap_or(&missing),
                    theirs.unwrap_or(&missing),
                    found,
                );
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (ours, theirs)) in a.iter().zip(b).enumerate() {
                differences(&format!("{at}[{index}]"), ours, theirs, found);
            }
        }
        _ if ours == theirs => {}
        _ => found.push(format!("{at}\n    talia    {ours}\n    upstream {theirs}")),
    }
}

async fn plays(name: &str) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../talia-vcs/tests/upstream");
    let read = |kind: &str| {
        let file = folder.join(kind).join(format!("{name}.json"));
        std::fs::read_to_string(&file).unwrap_or_else(|error| panic!("{file:?}: {error}"))
    };
    let home = Home::new();
    crate::first_turn::use_fake_claude(&home);
    let root = home.path().join("case");
    std::fs::create_dir(&root).expect("a folder");
    // As in the sandbox of the recording.
    let git =
        "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n";
    std::fs::write(home.path().join("home/.gitconfig"), git).expect("a file");
    // A Mac's bash is 3.2, whose line editor breaks an echoed line where it
    // wraps, so that pieces of what was typed count as output. Its dash has
    // no line editor.
    let shell = if cfg!(target_os = "macos") {
        "/bin/dash"
    } else {
        "/bin/bash"
    };
    let mut program = command(&home);
    program
        .env("SHELL", shell)
        .env("TERM", "xterm-256color")
        .env("LANG", "C.UTF-8")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let server = Server::spawn(program).await;
    let client = Client::connect(&server).await;
    let case = read("cases").replace("$ROOT", &root.display().to_string());
    let case = case.replace("$BASE", &home.base_dir().display().to_string());
    let case: Value = serde_json::from_str(&case).expect("JSON");
    let expected: Value = serde_json::from_str(&read("expected")).expect("JSON");
    let mut play = Play {
        home,
        server,
        client,
        root,
        open: HashMap::new(),
        worktrees: Vec::new(),
        commands: 0,
    };
    for line in case["setup"].as_array().expect("setup lines") {
        play.sh(line.as_str().expect("a line"));
    }
    let steps = case["steps"].as_array().expect("steps");
    let expected = expected.as_array().expect("answers");
    assert_eq!(steps.len(), expected.len(), "record it again");
    let mut found = Vec::new();
    for (index, (step, expected)) in steps.iter().zip(expected).enumerate() {
        let mut expected = expected.clone();
        if step["settle"].is_string() {
            expected = expected["state"].take();
            without_counts(&mut expected);
        }
        let seen = play.step(step, &expected).await;
        let mut seen = seen;
        if step["call"].is_string() {
            for answer in [&mut seen, &mut expected] {
                as_just_begun(answer);
            }
        }
        if !["launch-worktree", "launch-fails", "launch-cancelled"].contains(&name)
            && step["call"].is_string()
        {
            // Counts what the scripted `claude` of each side wrote before.
            for answer in [&mut seen, &mut expected] {
                without_counts(&mut answer["value"]);
            }
        }
        let before = found.len();
        differences("", &seen, &expected, &mut found);
        if found.len() > before {
            let mut what = step.to_string();
            what.truncate(160);
            found.insert(before, format!("step {index} {what}"));
        }
    }
    let log = play.server.log.clone();
    play.server.stop().await;
    assert!(found.is_empty(), "{}\n{}", found.join("\n"), log.text());
}

#[tokio::test]
async fn into_a_project_that_is_cloned() {
    plays("launch-clone").await;
}

#[tokio::test]
async fn into_a_project_whose_clone_fails_or_is_cancelled() {
    plays("launch-clone-fails").await;
}

#[tokio::test]
async fn into_a_new_worktree() {
    plays("launch-worktree").await;
}

#[tokio::test]
async fn that_fail() {
    plays("launch-fails").await;
}

#[tokio::test]
async fn that_are_cancelled() {
    plays("launch-cancelled").await;
}

#[tokio::test]
async fn whose_branch_gets_a_name() {
    plays("launch-names").await;
}

#[tokio::test]
async fn with_a_setup_script() {
    plays("launch-script").await;
}

#[tokio::test]
async fn whose_failed_setup_script_runs_again() {
    plays("launch-setup-retry").await;
}

#[tokio::test]
async fn that_find_a_temporary_branch_and_name_none() {
    plays("launch-keeps-branch").await;
}

#[tokio::test]
async fn whose_worktree_is_gone_later() {
    plays("launch-restored").await;
}

#[tokio::test]
async fn whose_worktree_cannot_come_back() {
    plays("launch-restored-refused").await;
}

#[tokio::test]
async fn whose_worktree_is_set_up_again() {
    plays("launch-restored-setup").await;
}
