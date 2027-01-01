//! The list of every session on the machine, and bringing in the chosen ones:
//! made-up histories of Claude Code and Codex, the home of a T3 Code that has a
//! thread of one of them, and what released versions of both really wrote.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use talia_store::rusqlite::params;
use talia_store::{Options, StateDir, Store};

use crate::client::Client;
use crate::server::{Home, Server};

const SHORT: &str = "11111111-2222-4333-8444-555555555555";
const LONG: &str = "22222222-3333-4444-8555-666666666666";
const OLD: &str = "33333333-3333-4444-8555-666666666666";
const THEIRS: &str = "44444444-3333-4444-8555-666666666666";
const EARLIER: &str = "88888888-3333-4444-8555-666666666666";
const CODEX: &str = "66666666-7777-4888-9999-000000000000";
/// More than upstream's import takes of one session.
const MESSAGES: usize = 450;

struct Machine {
    home: Home,
}

fn at(second: usize) -> String {
    format!(
        "2026-01-02T{:02}:{:02}:{:02}.000Z",
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

fn write(path: &Path, lines: &[Value], days_ago: u64) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(path, text).expect("a session");
    let then = SystemTime::now() - Duration::from_secs(days_ago * 24 * 60 * 60);
    let file = std::fs::File::options().write(true).open(path);
    file.and_then(|file| file.set_modified(then))
        .expect("its time");
}

impl Machine {
    fn user(&self) -> PathBuf {
        self.home.path().join("home")
    }

    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.home.path().join(name);
        std::fs::create_dir_all(&folder).expect("a folder");
        folder
    }

    fn claude_file(&self, session: &str) -> PathBuf {
        self.user()
            .join(format!(".claude/projects/any/{session}.jsonl"))
    }

    /// A Claude session in which `said` was said, the user first.
    fn claude(&self, session: &str, folder: &Path, said: &[&str], days_ago: u64) {
        let line = |(at_line, words): (usize, &&str)| {
            let user = at_line % 2 == 0;
            let message = match user {
                true => json!({"role": "user", "content": words}),
                false => json!({"role": "assistant", "model": "claude-sonnet-5-5",
                    "content": [{"type": "text", "text": words}]}),
            };
            json!({"type": if user { "user" } else { "assistant" }, "sessionId": session,
                "cwd": folder, "timestamp": at(at_line), "message": message})
        };
        let lines: Vec<Value> = said.iter().enumerate().map(line).collect();
        write(&self.claude_file(session), &lines, days_ago);
    }

    fn codex(&self, folder: &Path) {
        let said = |kind: &str, payload: Value| json!({"type": kind, "timestamp": at(0), "payload": payload});
        let text = |kind: &str, role: &str, words: &str| json!({"type": "message", "role": role, "content": [{"type": kind, "text": words}]});
        let lines = [
            said("session_meta", json!({"id": CODEX, "cwd": folder})),
            said("turn_context", json!({"model": "gpt-6.3-astra"})),
            said(
                "response_item",
                text(
                    "input_text",
                    "user",
                    "<environment_context>\n  <cwd>/a</cwd>\n</environment_context>",
                ),
            ),
            said(
                "event_msg",
                json!({"type": "user_message", "message": "Add a test"}),
            ),
            said(
                "response_item",
                text("output_text", "assistant", "Added one."),
            ),
        ];
        let name = format!(".codex/sessions/2026/01/02/rollout-2026-01-02T00-00-00-{CODEX}.jsonl");
        write(&self.user().join(name), &lines, 3);
        let names = [json!({"id": CODEX, "thread_name": "A test for prices", "updated_at": at(0)})];
        write(&self.user().join(".codex/session_index.jsonl"), &names, 3);
    }

    /// A T3 Code that runs the session [`THEIRS`] in a thread of its own, and
    /// had [`EARLIER`] in one of its old format.
    async fn t3_code(&self) {
        let state = StateDir::new(self.user().join(".t3/userdata"));
        let store = Store::open(Options::new(state)).await.expect("a database");
        let held = json!({"id": "provider-thread:1", "driver": "claudeAgent",
            "nativeThreadRef": {"driver": "claudeAgent", "nativeId": THEIRS, "strength": "strong"}});
        let written = store.write(move |tx| {
            tx.execute(
                "INSERT INTO orchestration_v2_projection_provider_threads (provider_thread_id,
                   thread_id, provider, status, updated_at, payload_json)
                 VALUES ('provider-thread:1', 'thread-1', 'claudeAgent', 'idle', ?1, ?2)",
                params![at(0), held.to_string()],
            )?;
            let cursor = json!({"threadId": "thread-2", "resume": EARLIER});
            tx.execute(
                "INSERT INTO provider_session_runtime (thread_id, provider_name, adapter_key,
                   status, last_seen_at, resume_cursor_json)
                 VALUES ('thread-2', 'claudeAgent', 'claudeAgent', 'stopped', ?1, ?2)",
                params![at(0), cursor.to_string()],
            )?;
            Ok::<_, talia_store::Error>(())
        });
        written.await.expect("a thread");
        store.close().await;
    }
}

async fn list(client: &mut Client) -> Value {
    let id = client.request("agentSessions.list", json!({})).await;
    let exit = client.next(&id).await["exit"].take();
    assert_eq!(exit["_tag"], "Success", "{exit}");
    exit["value"].clone()
}

/// The sessions of a project as `(title, first message, state)`.
fn shown<'a>(list: &'a Value, folder: &Path) -> Vec<(&'a str, &'a str, &'a str)> {
    let text = |value: &'a Value| value.as_str().unwrap_or("-");
    let mut projects = list["projects"].as_array().expect("projects").iter();
    let project = projects.find(|one| one["path"] == json!(folder));
    let sessions = project.map(|one| one["sessions"].as_array().expect("sessions"));
    { sessions.into_iter().flatten() }
        .map(|one| {
            (
                text(&one["title"]),
                text(&one["firstMessage"]),
                text(&one["state"]),
            )
        })
        .collect()
}

/// Brings in the sessions; the last item is the answer.
async fn bring(client: &mut Client, project: &str, sessions: &[PathBuf]) -> Value {
    let payload = json!({"projectId": project, "sessions": sessions});
    let id = client.request("agentSessions.importChosen", payload).await;
    let mut last = Value::Null;
    loop {
        let message = client.next(&id).await;
        let Some(values) = message["values"].as_array() else {
            assert_eq!(message["exit"]["_tag"], "Success", "{message}");
            break;
        };
        last = values.last().expect("an item").clone();
    }
    assert_eq!(last["type"], "complete");
    last["result"].take()
}

fn counts(result: &Value) -> [u64; 4] {
    let skipped = result["skipped"].as_array().expect("a list").len() as u64;
    let count = |name: &str| result[name].as_u64().expect("a number");
    [
        count("importedCount"),
        count("continuedCount"),
        count("hereCount"),
        skipped,
    ]
}

/// The texts of a thread's messages, in order.
async fn said(server_state: PathBuf, thread: String) -> Vec<String> {
    let file = server_state.join("statev2.sqlite");
    let conn = talia_store::rusqlite::Connection::open(file).expect("the database");
    let mut statement = conn
        .prepare(
            "SELECT json_extract(payload_json, '$.text') FROM orchestration_v2_projection_messages
             WHERE thread_id = ?1 ORDER BY message_id",
        )
        .expect("a statement");
    let rows = statement
        .query_map([thread], |row| row.get(0))
        .expect("rows");
    rows.collect::<Result<_, _>>().expect("texts")
}

#[tokio::test]
async fn every_session_is_listed_and_the_chosen_ones_come_whole() {
    let machine = Machine { home: Home::new() };
    let shop = machine.folder("shop");
    let notes = machine.folder("notes");
    let gone = machine.home.path().join("gone");
    let long: Vec<String> = (0..MESSAGES).map(|at| format!("message {at}")).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    machine.claude(SHORT, &shop, &["Fix the tax\nsoon", "Fixed."], 1);
    machine.claude(LONG, &shop, &long, 2);
    machine.claude(OLD, &shop, &["From long ago", "Yes."], 400);
    machine.claude(THEIRS, &shop, &["Said in T3 Code", "Yes."], 4);
    machine.claude(EARLIER, &shop, &["Said there before", "Yes."], 5);
    machine.codex(&notes);
    let nothing = "55555555-3333-4444-8555-666666666666";
    machine.claude(nothing, &notes, &["<command-name>/clear</command-name>"], 1);
    let lost = "77777777-3333-4444-8555-666666666666";
    machine.claude(lost, &gone, &["In a folder that is gone", "Yes."], 1);
    machine.t3_code().await;

    let server = Server::start(&machine.home).await;
    let mut client = Client::connect(&server).await;
    // The app asks for the list only where the server says that it has one.
    let id = client.request("server.getConfig", json!({})).await;
    let config = client.next(&id).await["exit"]["value"].take();
    let told = &config["environment"]["capabilities"];
    for name in talia_contracts::ADDED_CAPABILITIES {
        // A server with a test's session lets nobody sign in, has no Talia Connect and calls no phone.
        let has = !name.starts_with("connect") && !["ownKeyPairing", "phoneNotices"].contains(name);
        assert_eq!(told[name] == true, has, "{name}: {told}");
    }
    let first = list(&mut client).await;
    assert_eq!(
        shown(&first, &shop),
        [
            ("Fix the tax", "Fix the tax", "new"),
            ("message 0", "message 0", "new"),
            ("Said in T3 Code", "Said in T3 Code", "elsewhere"),
            ("Said there before", "Said there before", "elsewhere"),
            ("From long ago", "From long ago", "new"),
        ]
    );
    assert_eq!(
        shown(&first, &notes),
        [("A test for prices", "Add a test", "new")]
    );
    assert_eq!(first["folderGone"], 1);
    assert_eq!(first["truncated"], false);

    let project = "project-of-the-list";
    let made = client
        .request(
            "projects.mutate",
            json!({"type": "project.create", "commandId": "create", "projectId": project,
                "title": "Shop", "workspaceRoot": shop}),
        )
        .await;
    assert_eq!(client.next(&made).await["exit"]["_tag"], "Success");

    let file = |session: &str| machine.claude_file(session);
    let missing = file("99999999-3333-4444-8555-666666666666");
    let chosen = [file(SHORT), file(LONG), file(OLD), missing.clone()];
    let result = bring(&mut client, project, &chosen).await;
    assert_eq!(counts(&result), [3, 0, 0, 1], "{result}");
    assert_eq!(result["skipped"][0]["id"], json!(missing));
    let state = machine.home.state_dir();
    let thread = |session: &str| format!("import:claudeAgent:{session}");
    assert_eq!(said(state.clone(), thread(LONG)).await, long);
    assert_eq!(
        said(state.clone(), thread(OLD)).await,
        ["From long ago", "Yes."]
    );
    // What was not chosen is not there.
    assert!(said(state.clone(), thread(THEIRS)).await.is_empty());

    // The session goes on in Claude Code: the list says so, and only that comes.
    machine.claude(SHORT, &shop, &["Fix the tax\nsoon", "Fixed.", "Thanks"], 0);
    let second = list(&mut client).await;
    let states: Vec<&str> = shown(&second, &shop).iter().map(|one| one.2).collect();
    assert_eq!(
        states,
        ["changed", "here", "elsewhere", "elsewhere", "here"]
    );
    let result = bring(&mut client, project, &[file(SHORT), file(LONG)]).await;
    assert_eq!(counts(&result), [0, 1, 1, 0], "{result}");
    assert_eq!(
        said(state, thread(SHORT)).await,
        ["Fix the tax\nsoon", "Fixed.", "Thanks"]
    );
    server.stop().await;
}

/// What a release of Claude Code or Codex left behind when it was made to say
/// four things (talia-projects' tests/agents).
#[derive(serde::Deserialize)]
struct Release {
    agent: String,
    version: String,
    project: String,
    said: Vec<String>,
    files: std::collections::BTreeMap<String, Vec<String>>,
}

fn releases() -> Vec<Release> {
    let homes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../talia-projects/tests/agents/homes");
    let files = std::fs::read_dir(homes).expect("the releases");
    let read = |file: std::io::Result<std::fs::DirEntry>| {
        let text = std::fs::read_to_string(file.expect("a file").path()).expect("a release");
        serde_json::from_str(&text).expect("a release")
    };
    files.map(read).collect()
}

#[tokio::test]
async fn sessions_of_every_release_of_the_agents_come_whole() {
    let machine = Machine { home: Home::new() };
    let harbour = machine.folder("harbour");
    let releases = releases();
    for agent in ["claude", "codex"] {
        let count = releases.iter().filter(|one| one.agent == agent).count();
        assert!(count >= 5, "only {count} of {agent}");
    }
    let mut sessions = Vec::new();
    for release in &releases {
        for (name, lines) in &release.files {
            let here = harbour.to_str().expect("a path");
            let text = lines.join("\n").replace(&release.project, here) + "\n";
            let path = machine.user().join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            std::fs::write(&path, text).expect("a session");
            sessions.push((release, path));
        }
    }

    let server = Server::start(&machine.home).await;
    let mut client = Client::connect(&server).await;
    let listed = list(&mut client).await;
    let shown = shown(&listed, &harbour);
    assert_eq!(shown.len(), releases.len(), "{listed}");
    for (_, first, state) in shown {
        assert_eq!((first, state), (releases[0].said[0].as_str(), "new"));
    }

    let project = "project-of-the-releases";
    let made = client
        .request(
            "projects.mutate",
            json!({"type": "project.create", "commandId": "create", "projectId": project,
                "title": "Harbour", "workspaceRoot": harbour}),
        )
        .await;
    assert_eq!(client.next(&made).await["exit"]["_tag"], "Success");
    let chosen: Vec<PathBuf> = sessions.iter().map(|(_, path)| path.clone()).collect();
    let result = bring(&mut client, project, &chosen).await;
    let all = releases.len() as u64;
    assert_eq!(counts(&result), [all, 0, 0, 0], "{result}");
    for (release, path) in sessions {
        // Codex puts the time before the id.
        let name = path.file_stem().and_then(|name| name.to_str());
        let name = name.expect("a name");
        let (instance, id) = match release.agent.as_str() {
            "claude" => ("claudeAgent", name),
            _ => ("codex", &name[name.len() - 36..]),
        };
        let thread = format!("import:{instance}:{id}");
        let came = said(machine.home.state_dir(), thread).await;
        assert_eq!(came, release.said, "{} {}", release.agent, release.version);
    }
    server.stop().await;
}
