//! `talia thread`, `project`, `browser` and `trace` against a real server, compared with
//! what upstream's own commands printed against one (`tests/commands/record.mjs`).

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_store::rusqlite::{Connection, OpenFlags};
use talia_store::{StateDir, Store};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;

use crate::client::Client;
use crate::first_turn::use_fake_claude;
use crate::server::{Home, PATIENCE, Server, path};
use crate::sign_in::{http, start};

pub(crate) struct Ran {
    pub(crate) code: i32,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// A browser for this machine, which only writes down what it was asked.
fn opener(home: &Home) -> PathBuf {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    let opened = home.path().join("opened");
    for name in ["xdg-open", "open"] {
        let script = format!(
            "#!/bin/sh\ncut -d' ' -f5 /proc/$$/stat >>'{}'\necho \"$1 BROWSER=$BROWSER\" >>'{}'\n",
            home.path().join("opener-group").display(),
            opened.display()
        );
        let file = bin.join(name);
        std::fs::write(&file, script).expect("a script");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("a program");
    }
    bin
}

pub(crate) fn command(home: &Home, cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
    command
        .env_clear()
        .env("PATH", format!("{}:{}", opener(home).display(), path()))
        .env("HOME", home.path().join("home"))
        .env(talia_agent_scope::SWITCH, "")
        // What `browser open` must take away from the machine's opener.
        .env("BROWSER", "talia browser open")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn run(mut command: Command, stdin: &str) -> Ran {
    let mut child = command.spawn().expect("talia runs");
    let mut input = child.stdin.take().expect("a pipe");
    input.write_all(stdin.as_bytes()).await.expect("it reads");
    drop(input);
    let output = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap_or_else(|_| panic!("{command:?} does not end"))
        .expect("an output");
    Ran {
        code: output.status.code().expect("an exit code"),
        stdout: String::from_utf8(output.stdout).expect("text"),
        stderr: String::from_utf8(output.stderr).expect("text"),
    }
}

/// `talia <args>` on the data of `home`, from its project's folder.
pub(crate) async fn talia(home: &Home, args: &[&str]) -> Ran {
    let base = home.base_dir().display().to_string();
    let mut all = args.to_vec();
    all.extend(["--base-dir", &base]);
    run(command(home, &home.project(), &all), "").await
}

/// What the commands are run on, as the recording made it.
fn folders(home: &Home) {
    let project = home.project();
    for dir in ["src", "one/a", "two", "repos/inner"] {
        std::fs::create_dir_all(project.join(dir)).expect("a folder");
    }
    worktree_container(&project.join("box"));
    std::fs::write(project.join("file.txt"), "").expect("a file");
    std::os::unix::fs::symlink("one", project.join("link")).expect("a link");
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(project.join("repos/inner"))
        .status()
        .expect("git runs");
    assert!(made.success());
}

/// A folder that holds only a repository's worktrees, as `record.mjs` makes it.
fn worktree_container(container: &Path) {
    let metadata = container.join(".bare");
    std::fs::create_dir_all(&metadata).expect("a folder");
    let git = |args: &[&str]| {
        let ran = std::process::Command::new("git")
            .arg("-C")
            .arg(&metadata)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("git runs");
        assert!(ran.status.success(), "git {args:?}");
        String::from_utf8(ran.stdout)
            .expect("text")
            .trim()
            .to_owned()
    };
    git(&["init", "-q", "--bare", "."]);
    let tree = git(&["mktree"]);
    let commit = git(&["commit-tree", &tree, "-m", "first"]);
    git(&["update-ref", "HEAD", &commit]);
    std::fs::write(container.join(".git"), "gitdir: ./.bare\n").expect("a pointer");
    let main = container.join("main").display().to_string();
    git(&["worktree", "add", "-q", &main, "-b", "main-tree"]);
}

/// A server with real sign-in, the scripted `claude` and one project; and the
/// cookie of who signed in.
async fn server(home: &Home) -> (Server, String) {
    server_with(home, json!({})).await
}

/// [`server`] with more in its settings.
async fn server_with(home: &Home, more: Value) -> (Server, String) {
    use_fake_claude(home);
    let file = home.state_dir().join("settings.json");
    let mut settings: Value =
        serde_json::from_slice(&std::fs::read(&file).expect("the settings")).expect("JSON");
    for (key, value) in more.as_object().expect("keys") {
        settings[key] = value.clone();
    }
    std::fs::write(&file, settings.to_string()).expect("the settings");
    started(home).await
}

/// [`server`] with the settings as they are.
async fn started(home: &Home) -> (Server, String) {
    let (server, token) = start(home, "0").await;
    let paired = http(
        &server,
        "POST /api/auth/browser-session",
        None,
        Some(&json!({ "credential": token })),
    )
    .await;
    let cookie = paired
        .head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            let cookie = name.eq_ignore_ascii_case("set-cookie").then_some(value)?;
            Some(cookie.split(';').next()?.to_owned())
        })
        .expect("a cookie");
    let project = json!({
        "type": "project.create",
        "commandId": "command-commands",
        "projectId": "project-commands",
        "title": "Commands",
        "workspaceRoot": home.project(),
        "defaultModelSelection": { "instanceId": "claudeAgent", "model": "claude-haiku-4-5" },
    });
    mutate(&server, &cookie, &project).await;
    (server, cookie)
}

async fn mutate(server: &Server, cookie: &str, mutation: &Value) {
    let made = http(
        server,
        "POST /api/projects/mutate",
        Some(cookie),
        Some(mutation),
    )
    .await;
    assert_eq!(made.status, 200, "{}", made.body);
}

fn normalize(home: &Home, text: &str) -> String {
    let patterns = [
        (
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            "<uuid>",
        ),
        (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "<time>"),
        (r"trace [0-9a-f]{32}", "trace <id>"),
        // A workflow run's id.
        (r"\b[0-9a-f]{32}\b", "<run>"),
        (r#""(hostId|volumeId|revision)":"[^"]*""#, r#""$1":"<$1>""#),
        (r#""scanDurationMs":\d+"#, r#""scanDurationMs":0"#),
        (r"\d+(\.\d+)? (KiB|MiB|GiB)", "<size>"),
        (
            r"(?m)^.+ \(the machine name\)$",
            "<machine> (the machine name)",
        ),
        (r"127\.0\.0\.1:\d+", "<address>"),
    ];
    let mut text = text.replace(&home.path().display().to_string(), "<TOP>");
    // Not on the `PATH`, so a hint has its full path.
    let program = Path::new(env!("CARGO_BIN_EXE_talia")).canonicalize();
    let program = program.expect("the program").display().to_string();
    text = text.replace(&format!("`{program} "), "`talia ");
    for (pattern, name) in patterns {
        let pattern = regex::Regex::new(pattern).expect("a pattern");
        text = pattern.replace_all(&text, name).into_owned();
    }
    text
}

/// What `doctor` finds, as `record.mjs` makes it.
fn prepare(home: &Home, what: &str) {
    let state = StateDir::new(home.state_dir());
    if what == "bad-settings" {
        let settings = home.state_dir().join("settings.json");
        std::fs::write(settings, r#"{"providers":5}"#).expect("settings");
        return;
    }
    Connection::open(state.database())
        .expect("the database")
        .execute_batch("PRAGMA auto_vacuum = NONE; VACUUM")
        .expect("a rewrite");
    let _ = std::fs::remove_file(state.legacy_database());
    let legacy = Connection::open(state.legacy_database()).expect("a database");
    legacy
        .execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT, deleted_at TEXT);\
             CREATE TABLE projection_threads (thread_id TEXT, deleted_at TEXT);\
             CREATE TABLE projection_thread_messages \
             (message_id TEXT, thread_id TEXT, updated_at TEXT)",
        )
        .expect("the old tables");
    if what == "legacy-behind" {
        legacy
            .execute_batch("INSERT INTO projection_projects VALUES ('only-old', NULL)")
            .expect("a project");
    }
}

/// One answer of Claude's in a transcript, a price list saved just now and the
/// leave to read both, as `record.mjs` makes them.
fn made_up_usage(home: &Home) {
    let folder = home.path().join("home/.claude/projects/-work");
    std::fs::create_dir_all(&folder).expect("a folder");
    let answer = |id: u8, input: u32, output: u32, read: u32, written: u32| {
        json!({
            "type": "assistant",
            "timestamp": "2026-02-02T10:00:00.000Z",
            "requestId": format!("request-{id}"),
            "sessionId": "session",
            "cwd": "/work",
            "message": {
                "id": format!("message-{id}"),
                "model": "claude-haiku-4-5",
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cache_read_input_tokens": read,
                    "cache_creation_input_tokens": written,
                },
            },
        })
    };
    let lines = format!(
        "{}\n{}\n",
        answer(1, 100, 50, 1000, 10),
        answer(2, 7, 3, 333, 0)
    );
    std::fs::write(folder.join("session.jsonl"), lines).expect("a transcript");
    let fetched = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a time")
        .as_millis();
    let prices = json!({
        "fetchedAtMs": u64::try_from(fetched).expect("a time"),
        "document": { "claude-haiku-4-5": {
            "litellm_provider": "anthropic",
            "input_cost_per_token": 1e-6,
            "output_cost_per_token": 5e-6,
            "cache_read_input_token_cost": 1e-7,
            "cache_creation_input_token_cost": 1.25e-6,
        } },
    });
    let rates = home.state_dir().join("usage-model-rates.json");
    std::fs::write(rates, prices.to_string()).expect("a price list");
    let settings = home.state_dir().join("settings.json");
    let text = std::fs::read_to_string(&settings).expect("settings");
    let mut kept: Value = serde_json::from_str(&text).expect("JSON");
    kept["providerInstances"]["claudeAgent"]["usageAccess"] = json!("allowed");
    std::fs::write(settings, kept.to_string()).expect("settings");
}

fn json_file(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/commands")
        .join(name);
    let text = std::fs::read_to_string(path).expect("the file");
    serde_json::from_str(&text).expect("a list")
}

/// A second talia, on data of its own, for the first to link.
struct Peer {
    home: Home,
    /// `None` once it was stopped.
    server: Option<Server>,
}

impl Peer {
    async fn stop(mut self) {
        self.server.take().expect("it runs").stop().await;
    }

    async fn start() -> Self {
        Self::called("Peer box").await
    }

    async fn called(label: &str) -> Self {
        let home = Home::new();
        name(&home, label);
        let (server, _) = start(&home, "0").await;
        let server = Some(server);
        Self { home, server }
    }

    /// The address and the code of a fresh `talia pair`.
    async fn pair(&self) -> (String, String) {
        let ran = talia(&self.home, &["pair"]).await;
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        let line = |start: &str| {
            let found = ran.stdout.lines().find_map(|line| line.strip_prefix(start));
            found.expect("a line of `pair`")
        };
        let address = line("Pairing with ")
            .rsplit_once('(')
            .expect("an address")
            .1;
        (
            address.trim_end_matches(").").to_owned(),
            line("Token: ").to_owned(),
        )
    }
}

/// Gives the environment of `home` a name, beside what its settings say.
fn name(home: &Home, name: &str) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let path = home.state_dir().join("settings.json");
    let kept = std::fs::read_to_string(&path).unwrap_or_else(|_| "{}".to_owned());
    let mut settings: Value = serde_json::from_str(&kept).expect("JSON");
    settings["environmentName"] = name.into();
    std::fs::write(path, settings.to_string()).expect("the settings");
}

/// Runs the steps of `scenario` and compares each with the recording.
async fn compare(home: &Home, server: Option<&(Server, String)>, scenario: &str, expected: &str) {
    compare_with(home, server, None, scenario, expected).await;
}

async fn compare_with(
    home: &Home,
    server: Option<&(Server, String)>,
    mut peer: Option<&mut Peer>,
    scenario: &str,
    expected: &str,
) {
    let expected = json_file(expected);
    let mut expected = expected.iter();
    let mut saved: HashMap<String, String> = HashMap::new();
    for step in &json_file(scenario) {
        // The other environment: a code from it, or the end of it.
        if let Some(code) = step.get("pair") {
            let other = peer.as_deref().expect("a second talia");
            let (address, token) = other.pair().await;
            saved.insert("peer".to_owned(), address);
            saved.insert(code.as_str().expect("a name").to_owned(), token);
            continue;
        }
        if step.get("stopPeer").is_some() {
            let other = peer.as_deref_mut().expect("a second talia");
            other.server.take().expect("it runs").stop().await;
            continue;
        }
        let fill = |arg: &str| {
            let word = regex::Regex::new(r"\$(\w+)").expect("a pattern");
            word.replace_all(arg, |found: &regex::Captures<'_>| {
                saved.get(&found[1]).cloned().unwrap_or(found[0].to_owned())
            })
            .into_owned()
        };
        if let Some(what) = step.get("prepare") {
            prepare(home, what.as_str().expect("a name"));
            continue;
        }
        if let Some(mutation) = step.get("mutate") {
            if let Some((server, cookie)) = server {
                let mut mutation = mutation.clone();
                let id = fill(mutation["projectId"].as_str().expect("a project"));
                mutation["projectId"] = id.into();
                mutate(server, cookie, &mutation).await;
            }
            continue;
        }
        let file = ["write", "read", "list"]
            .iter()
            .find_map(|kind| Some((*kind, step.get(*kind)?.as_str()?)));
        if let Some((kind, named)) = file {
            let path = match named.strip_prefix("base:") {
                Some(rest) => home.base_dir().join(rest),
                None => home.project().join(named),
            };
            if kind == "write" {
                std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
                std::fs::write(path, step["text"].as_str().expect("a text")).expect("a file");
                continue;
            }
            let found = if kind == "read" {
                std::fs::read_to_string(&path).expect("a file")
            } else {
                let entries = std::fs::read_dir(&path).expect("a folder");
                let mut names: Vec<String> = entries
                    .map(|entry| entry.expect("an entry").file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect();
                names.sort();
                names.join("\n")
            };
            let expected = expected.next().expect("record.mjs was not run");
            assert_eq!(expected["found"], named, "record.mjs was not run");
            assert_eq!(expected["is"], normalize(home, &found), "{named}");
            continue;
        }
        let expected = expected.next().expect("record.mjs was not run");
        assert_eq!(step["args"], expected["args"], "record.mjs was not run");
        let mut args: Vec<String> = step["args"]
            .as_array()
            .expect("arguments")
            .iter()
            .map(|arg| fill(arg.as_str().expect("an argument")))
            .collect();
        args.extend([
            "--base-dir".to_owned(),
            home.base_dir().display().to_string(),
        ]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdin = fill(step["stdin"].as_str().unwrap_or_default());
        let ran = run(command(home, &home.project(), &args), &stdin).await;
        let told = format!(
            "{}\n--- stdout\n{}--- stderr\n{}--- server\n{}",
            step["args"],
            ran.stdout,
            ran.stderr,
            server
                .map(|(server, _)| server.log.text())
                .unwrap_or_default()
        );
        assert_eq!(i64::from(ran.code), expected["code"], "{told}");
        // The help above an error is not compared: see `record.mjs`.
        let stdout = if ran.stdout.starts_with("DESCRIPTION\n") {
            "<help>\n".to_owned()
        } else {
            normalize(home, &ran.stdout)
        };
        // A run that has just started may or may not have got to its step.
        if step["unsettled"] != true {
            assert_eq!(stdout, expected["stdout"], "{told}");
        }
        assert_eq!(normalize(home, &ran.stderr), expected["stderr"], "{told}");

        for (name, from) in step["save"].as_object().into_iter().flatten() {
            let after = |text: &str, start: &str| {
                text.lines()
                    .find_map(|line| line.strip_prefix(start)?.split(' ').next())
                    .map(str::to_owned)
            };
            let value = match from.as_str() {
                Some("stderr-thread") => after(&ran.stderr, "Thread "),
                Some("added") => after(&ran.stdout, "Added project "),
                Some("linked") => ran
                    .stdout
                    .split_once('(')
                    .and_then(|(_, rest)| Some(rest.split_once(')')?.0.to_owned())),
                Some(path) => serde_json::from_str::<Value>(&ran.stdout)
                    .ok()
                    .and_then(|printed| {
                        let pointer = format!("/{}", path.replace('.', "/"));
                        Some(printed.pointer(&pointer)?.as_str()?.to_owned())
                    }),
                None => None,
            };
            saved.insert(name.clone(), value.expect("what the step saves"));
        }
    }
    assert_eq!(expected.next(), None, "record.mjs was not run");
    // Without a server there may be no database, and so no sessions either.
    if home.state_dir().join("statev2.sqlite").exists() {
        assert_eq!(open_sessions(home), Vec::<String>::new());
    }
}

pub(crate) fn database(home: &Home) -> Connection {
    Connection::open_with_flags(
        home.state_dir().join("statev2.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("the database")
}

/// The sessions that commands made and did not end.
fn open_sessions(home: &Home) -> Vec<String> {
    let database = database(home);
    let mut open = database
        .prepare(
            "SELECT subject FROM auth_sessions \
             WHERE subject IN ('mcp-client', 'cli') AND revoked_at IS NULL",
        )
        .expect("the sessions");
    open.query_map([], |row| row.get(0))
        .expect("the sessions")
        .map(|row| row.expect("a subject"))
        .collect()
}

pub(crate) fn count(home: &Home, query: &str) -> i64 {
    database(home)
        .query_row(query, [], |row| row.get(0))
        .expect("a count")
}

#[tokio::test]
async fn thread_and_browser_commands_print_what_upstreams_print() {
    let home = Home::new();
    folders(&home);
    let server = server(&home).await;
    compare(&home, Some(&server), "scenario.json", "expected.json").await;
    let opened = std::fs::read_to_string(home.path().join("opened")).expect("the browser ran");
    assert!(
        opened.contains("https://example.test/page BROWSER=\n"),
        "{opened}"
    );
    server.0.stop().await;
}

#[tokio::test]
async fn workflow_commands_print_what_upstreams_print() {
    let home = Home::new();
    folders(&home);
    let definitions = home.base_dir().join("workflows");
    std::fs::create_dir_all(&definitions).expect("a folder");
    std::fs::write(
        definitions.join("idle.ts"),
        include_str!("../commands/workflow.ts"),
    )
    .expect("the definition");
    let server = server_with(&home, json!({ "workflowsEnabled": true })).await;
    // The definitions are read beside the start.
    let read = async {
        while talia(&home, &["workflow", "store", "set", "ready", "1"])
            .await
            .code
            != 0
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(crate::server::PATIENCE, read)
        .await
        .expect("the workflow is read");
    let deleted = talia(&home, &["workflow", "store", "delete", "ready"]).await;
    assert_eq!(deleted.code, 0, "{}", deleted.stderr);
    compare(
        &home,
        Some(&server),
        "workflow.json",
        "workflow.expected.json",
    )
    .await;
    server.0.stop().await;
}

#[tokio::test]
async fn project_commands_print_what_upstreams_print() {
    let home = Home::new();
    folders(&home);
    let server = server(&home).await;
    compare(
        &home,
        Some(&server),
        "project.json",
        "project.expected.json",
    )
    .await;
    server.0.stop().await;
}

#[tokio::test]
async fn project_commands_without_a_server_print_what_upstreams_print() {
    let home = Home::new();
    folders(&home);
    let expected = "project-offline.expected.json";
    compare(&home, None, "project.json", expected).await;
}

#[tokio::test]
async fn usage_commands_print_what_upstreams_print() {
    let home = Home::new();
    folders(&home);
    use_fake_claude(&home);
    made_up_usage(&home);
    let server = started(&home).await;
    compare(&home, Some(&server), "usage.json", "usage.expected.json").await;
    server.0.stop().await;
}

#[tokio::test]
async fn doctor_prints_what_upstreams_prints() {
    let home = Home::new();
    folders(&home);
    compare(&home, None, "doctor.json", "doctor.expected.json").await;
}

#[tokio::test]
async fn doctor_repairs_the_database_and_deletes_the_old_one_only_when_asked() {
    let home = Home::new();
    folders(&home);
    let added = talia(&home, &["project", "add", "."]).await;
    assert_eq!(added.code, 0, "{}", added.stderr);
    let state = StateDir::new(home.state_dir());
    let shrinks = || count(&home, "SELECT auto_vacuum FROM pragma_auto_vacuum");

    prepare(&home, "legacy-complete");
    let fixed = talia(&home, &["doctor", "--fix"]).await;
    assert_eq!(fixed.code, 0, "{}", fixed.stderr);
    assert!(fixed.stdout.contains("Done in 0:0"), "{}", fixed.stdout);
    assert_eq!(shrinks(), 2);
    // Not recommended, so `--fix` keeps it.
    assert!(state.legacy_database().exists());

    let store = talia_store::inspect(&state).expect("an inspection");
    assert!(store.legacy_bytes.is_some());

    talia_store::remove_legacy_database(&state).expect("nothing is missing from the new one");
    assert!(!state.legacy_database().exists());

    prepare(&home, "legacy-behind");
    let refused = talia_store::remove_legacy_database(&state);
    assert!(
        matches!(
            refused,
            Err(talia_store::DoctorError::Unmigrated(
                talia_store::LegacyOnly { projects: 1, .. }
            ))
        ),
        "{refused:?}"
    );
    assert!(state.legacy_database().exists());
}

#[tokio::test]
async fn doctor_does_not_rewrite_under_a_running_server() {
    let home = Home::new();
    folders(&home);
    let (running, _) = server(&home).await;
    let state = StateDir::new(home.state_dir());
    Connection::open(state.legacy_database())
        .expect("a database")
        .execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT, deleted_at TEXT);\
             CREATE TABLE projection_threads (thread_id TEXT, deleted_at TEXT);\
             CREATE TABLE projection_thread_messages \
             (message_id TEXT, thread_id TEXT, updated_at TEXT)",
        )
        .expect("the old tables");
    let refused = talia_store::compact(&state);
    assert!(
        matches!(refused, Err(talia_store::DoctorError::InUse)),
        "{refused:?}"
    );
    // Something else has the old database open, in the mode a server leaves it.
    let held = Connection::open(state.legacy_database()).expect("a database");
    held.execute_batch("PRAGMA journal_mode = WAL; SELECT COUNT(*) FROM projection_projects")
        .expect("a read");
    let refused = talia_store::remove_legacy_database(&state);
    assert!(
        matches!(refused, Err(talia_store::DoctorError::LegacyInUse)),
        "{refused:?}"
    );
    assert!(state.legacy_database().exists());
    drop(held);
    // As upstream, the current database may stay in use.
    talia_store::remove_legacy_database(&state).expect("nobody has the old one open");
    assert!(!state.legacy_database().exists());
    let looked = talia(&home, &["doctor", "--dry-run"]).await;
    assert_eq!(looked.code, 0, "{}", looked.stderr);
    running.stop().await;
}

#[tokio::test]
async fn feedback_commands_print_what_upstreams_print() {
    for (mode, name) in [
        ("auto", "feedback"),
        ("on-request", "feedback-asks"),
        ("off", "feedback-off"),
    ] {
        let home = Home::new();
        folders(&home);
        let settings = json!({ "agentFeedback": { "mode": mode } });
        let server = server_with(&home, settings).await;
        let scenario = format!("{name}.json");
        let expected = format!("{name}.expected.json");
        compare(&home, Some(&server), &scenario, &expected).await;
        // Unlike upstream's: the web app hides the setting while agents are
        // offered no feedback, so the kept reports are listed whatever it says.
        if mode == "off" {
            let listed = talia(&home, &["feedback", "list"]).await;
            assert_eq!(listed.code, 0, "{}", listed.stderr);
            assert!(
                listed.stdout.contains("\n  expected: a\n"),
                "{}",
                listed.stdout
            );
        }
        server.0.stop().await;
    }
}

/// talia's own command: no server runs, and nothing leaves the folder.
#[tokio::test]
async fn reports_are_kept_listed_and_switched_on_for_agents() {
    let home = Home::new();
    folders(&home);
    let filed = ["report", "--kind", "bug", "--place", "server"];
    let filed = [&filed[..], &["--expected", "It starts."]].concat();
    let said = "It ended after /home/quentin/plans/engine.txt was read.";
    let filed = talia(&home, &[&filed[..], &["--actual", said]].concat()).await;
    assert_eq!(filed.code, 0, "{}", filed.stderr);
    assert!(filed.stdout.contains("Nothing was sent."));
    let listed = talia(&home, &["report", "list"]).await;
    assert!(
        listed
            .stdout
            .contains("\n  actual: It ended after [redacted]")
    );
    assert!(!listed.stdout.contains("quentin"), "{}", listed.stdout);
    for (set, says) in [("on", "On:"), ("off", "Off:")] {
        let switched = talia(&home, &["report", "agents", "--set", set]).await;
        assert!(switched.stdout.starts_with(says), "{}", switched.stdout);
        let asked = talia(&home, &["report", "agents"]).await;
        assert!(asked.stdout.starts_with(says), "{}", asked.stdout);
    }
}

#[tokio::test]
async fn theme_commands_print_and_write_what_upstreams_do() {
    let home = Home::new();
    folders(&home);
    compare(&home, None, "theme.json", "theme.expected.json").await;
}

#[tokio::test]
async fn environment_name_prints_and_writes_what_upstreams_does() {
    let home = Home::new();
    folders(&home);
    compare(&home, None, "environment.json", "environment.expected.json").await;
}

/// The token files of the links of `home`, with their permissions.
fn link_tokens(home: &Home) -> Vec<u32> {
    let secrets = home.state_dir().join("secrets");
    let entries = std::fs::read_dir(secrets).expect("the secrets");
    entries
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with("peer-link-")
        })
        .map(|entry| entry.metadata().expect("a file").permissions().mode() & 0o777)
        .collect()
}

/// The names the server gives the web app for its links.
async fn link_names(client: &mut Client) -> Vec<String> {
    let id = client.request("peerLinks.names", json!({})).await;
    let exit = client.next(&id).await["exit"].take();
    assert_eq!(exit["_tag"], "Success", "{exit}");
    let links = exit["value"]["links"].as_array().expect("links");
    links
        .iter()
        .map(|link| link["label"].as_str().expect("a label").to_owned())
        .collect()
}

/// Links `peer` from `home` with a fresh code; the id of the link.
async fn link_to(home: &Home, peer: &Peer) -> String {
    let (address, code) = peer.pair().await;
    let args = ["environment", "link", &address, "--pairing-code", &code];
    let linked = talia(home, &args).await;
    assert_eq!(linked.code, 0, "{}", linked.stderr);
    let (_, rest) = linked.stdout.split_once('(').expect("an id");
    rest.split_once(')').expect("an id").0.to_owned()
}

/// A data folder that a server ran on and no longer does.
async fn served_once(home: &Home) {
    let (server, _) = start(home, "0").await;
    server.stop().await;
}

/// `routes` on a port of its own; the address.
async fn listening(routes: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move { axum::serve(listener, routes).await });
    address
}

/// Sessions that are still good, of everyone.
fn good_sessions(home: &Home) -> u32 {
    let query = "SELECT COUNT(*) FROM auth_sessions WHERE revoked_at IS NULL";
    database(home)
        .query_row(query, [], |row| row.get(0))
        .expect("the sessions")
}

#[tokio::test]
async fn a_link_that_is_refused_or_broken_is_told_and_can_be_forgotten() {
    let home = Home::new();
    served_once(&home).await;
    let peer = Peer::start().await;

    // Nothing is made of a mistyped folder, and the code is not spent on it.
    let missing = home.path().join("nowhere");
    let base = missing.display().to_string();
    let (address, code) = peer.pair().await;
    let link = ["environment", "link", &address, "--pairing-code", &code];
    for args in [
        &link[..],
        &["environment", "list"],
        &["environment", "unlink", "x"],
    ] {
        let mut args = args.to_vec();
        args.extend(["--base-dir", &base]);
        let refused = run(command(&home, &home.project(), &args), "").await;
        assert_eq!(refused.code, 1, "{}", refused.stdout);
        let said = "Could not sign in to the server's data: there is no signing key in ";
        assert!(refused.stderr.starts_with(said), "{}", refused.stderr);
        assert!(!missing.exists());
    }
    let linked = talia(&home, &link).await;
    assert_eq!(linked.code, 0, "{}", linked.stderr);

    // An address does not move a link that is good.
    let (address, code) = peer.pair().await;
    let other = address.replace("127.0.0.1", "localhost");
    let args = ["environment", "link", &other, "--pairing-code", &code];
    let moved = talia(&home, &args).await;
    let said = format!(
        "\nERROR\n  {other} answers as Peer box, which is already linked at another address. If \
         Peer box moved, forget that link first.\n"
    );
    assert_eq!((moved.code, moved.stderr), (1, said));

    // One that answers as an environment that keeps no limits, and one that
    // sends the question elsewhere. What it calls itself does not draw.
    let route = "GET /.well-known/t3/environment";
    let running = peer.server.as_ref().expect("it runs");
    let mut old = http(running, route, None, None).await.body;
    old["environmentId"] = "an-old-one".into();
    old["label"] = "Old\u{1b}[2Jbox".into();
    old["capabilities"] = json!({ "repositoryIdentity": true });
    let old = listening(axum::Router::new().route(
        "/.well-known/t3/environment",
        axum::routing::get(move || std::future::ready(axum::Json(old.clone()))),
    ))
    .await;
    let elsewhere = listening(axum::Router::new().route(
        "/.well-known/t3/environment",
        axum::routing::get(|| async { axum::response::Redirect::temporary("/elsewhere") }),
    ))
    .await;
    let limits = "Old\u{fffd}[2Jbox runs a T3 Code version that cannot keep a linked agent's \
                  limits. Update it, then link again.";
    let not_one =
        format!("{elsewhere} answered, but not as a T3 Code environment this version understands.");
    for (address, said) in [(&old, limits), (&elsewhere, not_one.as_str())] {
        let args = ["environment", "link", address, "--pairing-code", "CODE"];
        let refused = talia(&home, &args).await;
        let said = format!("\nERROR\n  {said}\n");
        assert_eq!((refused.code, refused.stderr), (1, said));
    }

    let change = |sql: &str| {
        let data = StateDir::new(home.state_dir()).database();
        let done = Connection::open(data)
            .expect("the database")
            .execute(sql, []);
        assert_eq!(done.expect("a change"), 1, "{sql}");
    };
    change("UPDATE peer_environment_links SET expires_at = '2000-01-01T00:00:00.000Z'");
    let listed = talia(&home, &["environment", "list"]).await;
    let line = "\n  expired, access approval-required, expires 2000-01-01T00:00:00.000Z\n";
    assert!(listed.stdout.contains(line), "{}", listed.stdout);
    let (_, rest) = listed.stdout.split_once('(').expect("an id");
    let id = rest.split_once(')').expect("an id").0.to_owned();

    // A row that cannot be read can still be forgotten, and its session ended.
    change("UPDATE peer_environment_links SET access = 'something newer'");
    let unlinked = talia(&home, &["environment", "unlink", &id]).await;
    let forgot = format!("Forgot {id} and ended its session there.\n\n");
    assert_eq!(unlinked.stdout, forgot, "{}", unlinked.stderr);
    assert_eq!(link_tokens(&home), Vec::<u32>::new());

    // A token that cannot be removed: the other one is asked to end it all the
    // same, and the command says what stays.
    let secrets = home.state_dir().join("secrets");
    let mode = |mode: u32| {
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&secrets, permissions).expect("the secrets");
    };
    let good = good_sessions(&peer.home);
    let id = link_to(&home, &peer).await;
    mode(0o500);
    let stuck = talia(&home, &["environment", "unlink", &id]).await;
    mode(0o700);
    assert_eq!(stuck.code, 1, "{}", stuck.stdout);
    let start =
        format!("\nERROR\n  Forgot {id}, but the file with its token could not be removed: ");
    let end = ". Its session there was ended.\n";
    assert!(stuck.stderr.starts_with(&start), "{}", stuck.stderr);
    assert!(stuck.stderr.ends_with(end), "{}", stuck.stderr);
    assert_eq!(good_sessions(&peer.home), good);

    // Saving fails after the other one accepted: its session is ended.
    std::fs::remove_dir_all(&secrets).expect("the secrets");
    std::fs::write(&secrets, "not a folder").expect("a file");
    let good = good_sessions(&peer.home);
    let (address, code) = peer.pair().await;
    let args = ["environment", "link", &address, "--pairing-code", &code];
    let failed = talia(&home, &args).await;
    assert_eq!(failed.code, 1, "{}", failed.stdout);
    let start = "\nERROR\n  Linked environments could not be read or saved here: ";
    let end = ". The session on the other machine was ended.\n";
    assert!(failed.stderr.starts_with(start), "{}", failed.stderr);
    assert!(failed.stderr.ends_with(end), "{}", failed.stderr);
    assert_eq!(good_sessions(&peer.home), good);
    peer.stop().await;
}

#[tokio::test]
async fn a_server_starts_while_a_link_waits_for_the_other_machine() {
    let home = Home::new();
    served_once(&home).await;
    // What a killed server leaves.
    let record = home.state_dir().join("server-runtime.json");
    std::fs::write(&record, "{}").expect("a record");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let base = home.base_dir().display().to_string();
    let mut args = vec!["environment", "link", &address];
    args.extend(["--pairing-code", "CODE", "--base-dir", &base]);
    let mut waiting = command(&home, &home.project(), &args)
        .spawn()
        .expect("talia runs");
    let _asked = tokio::time::timeout(PATIENCE, listener.accept())
        .await
        .expect("it asks")
        .expect("a connection");
    assert!(!record.exists());
    let server = Server::start(&home).await;
    server.stop().await;
    waiting.kill().await.expect("it ends");
}

#[tokio::test]
async fn link_commands_beside_a_server_print_what_upstreams_do() {
    let home = Home::new();
    folders(&home);
    use_fake_claude(&home);
    name(&home, "Home box");
    let running = started(&home).await;
    let mut peer = Peer::start().await;
    compare_with(
        &home,
        Some(&running),
        Some(&mut peer),
        "links.json",
        "links.expected.json",
    )
    .await;
    assert_eq!(link_tokens(&home), Vec::<u32>::new());

    // A link to itself is told by the id of the data.
    let ran = talia(&home, &["pair"]).await;
    let token = ran
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("Token: "));
    let token = token.expect("a code");
    let own = running.0.origin.clone();
    let args = ["environment", "link", &own, "--pairing-code", token];
    let itself = talia(&home, &args).await;
    assert_eq!(
        itself.stderr,
        "\nERROR\n  That address is this environment.\n"
    );

    // The server reads the rows and the tokens for each call, so it has a new
    // link at once, and no removed one.
    let issued = talia(&home, &["auth", "session", "issue", "--token-only"]).await;
    assert_eq!(issued.code, 0, "{}", issued.stderr);
    let mut client = Client::connect_bearer(&running.0, issued.stdout.trim()).await;
    let peer = Peer::start().await;
    let id = link_to(&home, &peer).await;
    assert_eq!(link_names(&mut client).await, ["Peer box"]);
    let unlinked = talia(&home, &["environment", "unlink", &id]).await;
    assert_eq!(unlinked.code, 0, "{}", unlinked.stderr);
    assert_eq!(link_names(&mut client).await, Vec::<String>::new());
    drop(client);
    peer.stop().await;
    running.0.stop().await;
}

#[tokio::test]
async fn link_commands_without_a_server_print_what_upstreams_do() {
    let home = Home::new();
    folders(&home);
    name(&home, "Home box");
    // Upstream's commands make the data where there is none; talia's refuse.
    served_once(&home).await;
    let mut peer = Peer::start().await;
    compare_with(
        &home,
        None,
        Some(&mut peer),
        "links.json",
        "links-offline.expected.json",
    )
    .await;

    // The token is a file only its owner reads, and a name that would draw on
    // the terminal does not get to.
    let peer = Peer::called("Peer\u{1b}[2Jbox").await;
    let (address, code) = peer.pair().await;
    let args = ["environment", "link", &address, "--pairing-code", &code];
    let linked = talia(&home, &args).await;
    assert_eq!(linked.code, 0, "{}", linked.stderr);
    assert!(!linked.stdout.contains(&code));
    assert_eq!(link_tokens(&home), vec![0o600]);
    let listed = talia(&home, &["environment", "list"]).await;
    for told in [linked.stdout, listed.stdout] {
        assert!(told.contains("Peer\u{fffd}[2Jbox"), "{told:?}");
        assert!(!told.contains('\u{1b}'), "{told:?}");
    }
    peer.stop().await;
}

#[tokio::test]
async fn trace_summary_prints_what_upstreams_prints() {
    let home = Home::new();
    let logs = home.state_dir().join("logs");
    std::fs::create_dir_all(&logs).expect("a folder");
    let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/commands");
    for (from, to) in [
        ("trace.ndjson", "server.trace.ndjson"),
        ("trace.ndjson.1", "server.trace.ndjson.1"),
    ] {
        std::fs::copy(recorded.join(from), logs.join(to)).expect("a trace file");
    }
    compare(&home, None, "trace.json", "trace.expected.json").await;
}

#[tokio::test]
async fn without_a_server_a_project_goes_only_with_force_and_takes_its_threads() {
    let home = Home::new();
    folders(&home);
    let (server, _) = server(&home).await;
    let added = talia(&home, &["project", "add", "two"]).await;
    assert_eq!(added.code, 0, "{}", added.stderr);
    let model = ["--provider", "claudeAgent", "--model", "claude-haiku-4-5"];
    let mut args = vec!["thread", "start", "two", "keep me", "--wait"];
    args.extend(model);
    let started = talia(&home, &args).await;
    assert_eq!(started.code, 0, "{}", started.stderr);
    server.stop().await;

    let threads = "SELECT COUNT(*) FROM orchestration_v2_projection_threads \
                   WHERE deleted_at IS NULL";
    let kept = talia(&home, &["project", "remove", "two"]).await;
    assert_eq!(kept.code, 1);
    assert!(
        kept.stderr
            .ends_with("(two) is not empty. Pass --force to remove it and its threads.\n"),
        "{}",
        kept.stderr
    );
    assert_eq!(count(&home, threads), 1);

    let gone = talia(&home, &["project", "remove", "two", "--force"]).await;
    assert_eq!(gone.code, 0, "{}", gone.stderr);
    assert_eq!(count(&home, threads), 0);
    assert_eq!(open_sessions(&home), Vec::<String>::new());
    // The data is free for a server again.
    let lock = talia_store::is_owner_lock_held(&StateDir::new(home.state_dir()));
    assert!(!lock.expect("the lock"));
}

#[tokio::test]
async fn a_command_that_is_told_to_end_ends_its_session() {
    let home = Home::new();
    folders(&home);
    let (server, _) = server(&home).await;
    let signals = [
        (rustix::process::Signal::INT, 130),
        (rustix::process::Signal::TERM, 130),
        (rustix::process::Signal::HUP, 129),
    ];
    for (signal, code) in signals {
        let base = home.base_dir().display().to_string();
        let args = [
            "thread",
            "start",
            ".",
            "wait",
            "--wait",
            "--base-dir",
            &base,
        ];
        let mut child = command(&home, &home.project(), &args)
            .spawn()
            .expect("talia runs");
        let stderr = child.stderr.take().expect("a pipe");
        let mut lines = BufReader::new(stderr).lines();
        let line = tokio::time::timeout(PATIENCE, lines.next_line())
            .await
            .expect("it says the thread")
            .expect("text");
        assert!(line.is_some_and(|line| line.starts_with("Thread ")));
        assert_eq!(open_sessions(&home), ["mcp-client"]);
        let pid = i32::try_from(child.id().expect("it runs")).expect("a pid");
        let pid = rustix::process::Pid::from_raw(pid).expect("a pid");
        rustix::process::kill_process(pid, signal).expect("a signal");
        let ended = tokio::time::timeout(PATIENCE, child.wait())
            .await
            .expect("it ends")
            .expect("a status");
        assert_eq!(ended.code(), Some(code));
        assert_eq!(open_sessions(&home), Vec::<String>::new());
    }
    server.stop().await;
}

/// A server is only its record, its owner lock and `/api/preview/open`.
#[tokio::test]
async fn a_link_from_a_threads_terminal_is_asked_of_the_server() {
    let home = Home::new();
    let state = home.state_dir();
    std::fs::create_dir_all(state.join("secrets")).expect("a folder");
    std::fs::write(state.join("secrets/server-signing-key.bin"), "a key").expect("a key");
    let owner = Store::open(talia_store::Options::new(StateDir::new(&state)))
        .await
        .expect("a database");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let routes = axum::Router::new().route(
        "/api/preview/open",
        axum::routing::post({
            let asked = Arc::clone(&asked);
            move |headers: axum::http::HeaderMap, body: String| async move {
                let bearer = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.starts_with("Bearer "));
                let body: Value = serde_json::from_str(&body).expect("JSON");
                let target = if body["url"].as_str().is_some_and(|url| url.contains("here")) {
                    "system"
                } else {
                    "app"
                };
                asked.lock().expect("the list").push((bearer, body));
                axum::Json(json!({ "target": target }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let serving = tokio::spawn(async move { axum::serve(listener, routes).await });
    let record = json!({
        "version": 1,
        "pid": std::process::id(),
        "origin": format!("http://127.0.0.1:{port}"),
    });
    std::fs::write(state.join("server-runtime.json"), record.to_string()).expect("a record");

    let base = home.base_dir().display().to_string();
    let open = async |url: &str| {
        let args = ["browser", "open", url, "--base-dir", &base];
        let mut command = command(&home, &home.project(), &args);
        command.env("T3CODE_THREAD_ID", "thread-1");
        run(command, "").await
    };
    let ran = open("https://example.test/a").await;
    assert_eq!(ran.code, 0);
    assert_eq!(
        ran.stderr,
        "Opened in talia's browser. If the page does not load, use this URL: \
         https://example.test/a\n"
    );
    assert!(!home.path().join("opened").exists());
    let ran = open("https://example.test/here").await;
    assert_eq!(
        ran.stderr,
        "Opened in this host's default browser. If no page opens, use this URL: \
         https://example.test/here\n"
    );
    let body = json!({ "threadId": "thread-1", "url": "https://example.test/a" });
    assert_eq!(asked.lock().expect("the list")[0], (true, body));
    assert_eq!(open_sessions(&home), Vec::<String>::new());
    serving.abort();
    owner.close().await;
}

#[tokio::test]
async fn a_command_says_so_when_no_server_runs_and_never_opens_t3_codes_data() {
    let home = Home::new();
    let base = home.base_dir().display().to_string();
    let ran = talia(&home, &["thread", "list"]).await;
    assert_eq!(ran.code, 1);
    assert_eq!(
        ran.stderr,
        format!("No running talia server uses {base}. Start talia, then retry.\n")
    );

    let theirs = home.path().join("home/.t3").display().to_string();
    let args = ["thread", "list", "--base-dir", &theirs];
    let ran = run(command(&home, &home.project(), &args), "").await;
    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr.contains("is the data of T3 Code"),
        "{}",
        ran.stderr
    );
    assert!(!home.path().join("home/.t3").exists());

    // A server that was killed leaves its record. Another program may have its
    // pid and its port by now: nothing is sent to it. The port is one that this
    // test has: the server's own is anybody's from the moment it ended.
    let (server, _) = server(&home).await;
    server.kill().await;
    let record = home.state_dir().join("server-runtime.json");
    let text = std::fs::read_to_string(&record).expect("the record");
    let mut left: Value = serde_json::from_str(&text).expect("JSON");
    let other = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = other.local_addr().expect("its address").port();
    assert!(
        left["port"].is_u64() && left["origin"].is_string(),
        "{left}"
    );
    left["pid"] = std::process::id().into();
    left["port"] = port.into();
    left["origin"] = format!("http://127.0.0.1:{port}").into();
    std::fs::write(&record, left.to_string()).expect("the record");
    other.set_nonblocking(true).expect("a listener");
    let ran = talia(&home, &["thread", "list"]).await;
    assert_eq!(ran.code, 1);
    assert!(ran.stderr.starts_with("No running talia server uses "));
    assert!(other.accept().is_err(), "the command connected to it");
    assert_eq!(open_sessions(&home), Vec::<String>::new());
}

const PROJECTS: &str = "SELECT COUNT(*) FROM projection_projects WHERE deleted_at IS NULL";
const THREADS: &str = "SELECT COUNT(*) FROM orchestration_v2_projection_threads \
                       WHERE deleted_at IS NULL";

fn lock_is_held(home: &Home) -> bool {
    talia_store::is_owner_lock_held(&StateDir::new(home.state_dir())).expect("the lock")
}

/// The file a server leaves, with this process as the server.
fn write_record(home: &Home, port: u16) {
    let record = json!({
        "version": 1,
        "pid": std::process::id(),
        "origin": format!("http://127.0.0.1:{port}"),
    });
    let file = home.state_dir().join("server-runtime.json");
    std::fs::write(file, record.to_string()).expect("a record");
}

/// A port that nothing listens on.
fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    listener.local_addr().expect("an address").port()
}

/// Waits for `found`, as the server's own `exit_code` does.
async fn until<T>(what: &str, found: impl Fn() -> Option<T>) -> T {
    let waited = async {
        loop {
            if let Some(found) = found() {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waited)
        .await
        .unwrap_or_else(|_| panic!("no {what}"))
}

fn send(child: &tokio::process::Child, signal: rustix::process::Signal) {
    let pid = i32::try_from(child.id().expect("it runs")).expect("a pid");
    let pid = rustix::process::Pid::from_raw(pid).expect("a pid");
    rustix::process::kill_process(pid, signal).expect("a signal");
}

#[tokio::test]
async fn data_that_something_else_holds_is_left_alone() {
    let home = Home::new();
    folders(&home);
    let owner = Store::open(talia_store::Options::new(StateDir::new(home.state_dir())))
        .await
        .expect("a database");
    let record = home.state_dir().join("server-runtime.json");

    // A second command, or a server that is starting: a retry may work.
    let busy = talia(&home, &["project", "add", "two"]).await;
    assert_eq!(busy.code, 78, "{}", busy.stderr);
    assert!(!busy.stderr.is_empty());

    write_record(&home, closed_port());
    let refused = talia(&home, &["project", "add", "two"]).await;
    assert_eq!(refused.code, 1);
    assert!(
        refused
            .stderr
            .contains("is running but refused the connection, so nothing was changed."),
        "{}",
        refused.stderr
    );
    assert_eq!(count(&home, PROJECTS), 0);
    assert!(record.exists());
    owner.close().await;

    // Its server is gone: the record goes, also when the change then fails.
    let missing = talia(&home, &["project", "rename", "nosuch", "x"]).await;
    assert_eq!(missing.code, 1);
    assert_eq!(missing.stderr, "No active project found for 'nosuch'.\n");
    assert!(!record.exists());

    write_record(&home, closed_port());
    let added = talia(&home, &["project", "add", "two"]).await;
    assert_eq!(added.code, 0, "{}", added.stderr);
    assert_eq!(count(&home, PROJECTS), 1);
    assert!(!record.exists());
    // Only a server says which machine the data is on.
    assert!(!home.state_dir().join("server-owner-machines").exists());

    let spaced = format!("  {}", home.project().join("two").display());
    let removed = talia(&home, &["project", "remove", &spaced]).await;
    assert_eq!(removed.code, 0, "{}", removed.stderr);
    assert_eq!(count(&home, PROJECTS), 0);
}

#[tokio::test]
async fn a_newer_database_is_refused_and_not_touched() {
    let home = Home::new();
    folders(&home);
    let added = talia(&home, &["project", "add", "two"]).await;
    assert_eq!(added.code, 0, "{}", added.stderr);
    let file = home.state_dir().join("statev2.sqlite");
    Connection::open(&file)
        .expect("the database")
        .execute(
            "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (9999, 'Future')",
            [],
        )
        .expect("a row");
    let before = std::fs::read(&file).expect("the database");

    let refused = talia(&home, &["project", "add", "src"]).await;
    assert_eq!(refused.code, 1);
    assert!(
        refused
            .stderr
            .contains("does not support database migration 9999_Future"),
        "{}",
        refused.stderr
    );
    assert_eq!(std::fs::read(&file).expect("the database"), before);
}

#[tokio::test]
async fn a_removal_without_a_server_that_is_told_to_end_can_be_repeated() {
    let home = Home::new();
    folders(&home);
    let (server, _) = server(&home).await;
    let added = talia(&home, &["project", "add", "two"]).await;
    assert_eq!(added.code, 0, "{}", added.stderr);
    let model = ["--provider", "claudeAgent", "--model", "claude-haiku-4-5"];
    let mut args = vec!["thread", "start", "two", "keep me", "--wait"];
    args.extend(model);
    let started = talia(&home, &args).await;
    assert_eq!(started.code, 0, "{}", started.stderr);
    server.stop().await;

    // The command takes the lock and then waits for the database, so the signal
    // is there before anything is removed.
    let held = Connection::open(home.state_dir().join("statev2.sqlite")).expect("the database");
    held.execute_batch("BEGIN IMMEDIATE").expect("the writer");
    let base = home.base_dir().display().to_string();
    let args = ["project", "remove", "two", "--force", "--base-dir", &base];
    let mut child = command(&home, &home.project(), &args)
        .spawn()
        .expect("talia runs");
    until("lock", || lock_is_held(&home).then_some(())).await;
    send(&child, rustix::process::Signal::INT);
    held.execute_batch("COMMIT").expect("the writer");
    let ended = tokio::time::timeout(PATIENCE, child.wait())
        .await
        .expect("it ends")
        .expect("a status");
    assert_eq!(ended.code(), Some(130));
    assert_eq!(count(&home, THREADS), 1);
    assert_eq!(open_sessions(&home), Vec::<String>::new());
    assert!(!lock_is_held(&home));

    let gone = talia(&home, &["project", "remove", "two", "--force"]).await;
    assert_eq!(gone.code, 0, "{}", gone.stderr);
    assert_eq!(count(&home, THREADS), 0);
}

#[tokio::test]
async fn a_forced_removal_leaves_the_folder_and_the_worktrees() {
    let home = Home::new();
    folders(&home);
    let repo = home.project().join("repos/inner");
    let git = |args: &[&str]| {
        let ran = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
            .args(args)
            .output()
            .expect("git runs");
        assert!(ran.status.success(), "git {args:?}");
        String::from_utf8(ran.stdout).expect("text")
    };
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let (server, _) = server(&home).await;
    let added = talia(&home, &["project", "add", "repos/inner"]).await;
    assert_eq!(added.code, 0, "{}", added.stderr);
    let model = ["--provider", "claudeAgent", "--model", "claude-haiku-4-5"];
    let mut args = vec!["thread", "start", "repos/inner", "keep me", "--wait"];
    args.extend(["--worktree", "HEAD"]);
    args.extend(model);
    let started = talia(&home, &args).await;
    assert_eq!(started.code, 0, "{}", started.stderr);
    server.stop().await;
    let listed = git(&["worktree", "list", "--porcelain"]);
    let worktrees: Vec<PathBuf> = listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .collect();
    assert_eq!(worktrees.len(), 2, "{listed}");

    let gone = talia(&home, &["project", "remove", "repos/inner", "--force"]).await;
    assert_eq!(gone.code, 0, "{}", gone.stderr);
    assert_eq!(count(&home, THREADS), 0);
    for folder in worktrees {
        assert!(folder.is_dir(), "{} is gone", folder.display());
    }
}

#[tokio::test]
async fn a_link_is_not_opened_twice_over_when_the_command_is_told_to_end() {
    let home = Home::new();
    let state = home.state_dir();
    std::fs::create_dir_all(state.join("secrets")).expect("a folder");
    std::fs::write(state.join("secrets/server-signing-key.bin"), "a key").expect("a key");
    let owner = Store::open(talia_store::Options::new(StateDir::new(&state)))
        .await
        .expect("a database");
    // A server that takes its time.
    let (asked, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let routes = axum::Router::new().route(
        "/api/preview/open",
        axum::routing::post(move || {
            let asked = asked.clone();
            async move {
                asked.send(()).expect("the test listens");
                std::future::pending::<()>().await;
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    write_record(&home, listener.local_addr().expect("an address").port());
    let serving = tokio::spawn(async move { axum::serve(listener, routes).await });

    let base = home.base_dir().display().to_string();
    let args = [
        "browser",
        "open",
        "https://example.test/a",
        "--base-dir",
        &base,
    ];
    let mut opening = command(&home, &home.project(), &args);
    opening.env("T3CODE_THREAD_ID", "thread-1");
    let child = opening.spawn().expect("talia runs");
    tokio::time::timeout(PATIENCE, heard.recv())
        .await
        .expect("it asks");
    send(&child, rustix::process::Signal::INT);
    let ended = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .expect("it ends")
        .expect("an output");
    assert_eq!(ended.status.code(), Some(130));
    assert_eq!(String::from_utf8_lossy(&ended.stderr), "");
    assert!(!home.path().join("opened").exists());
    assert_eq!(open_sessions(&home), Vec::<String>::new());
    serving.abort();
    owner.close().await;
}

#[tokio::test]
async fn this_machines_opener_gets_the_link_in_a_group_of_its_own() {
    let home = Home::new();
    let opened = home.path().join("opened");
    let lines = |file: &Path| {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    // As upstream: what is no web page is the opener's to read, options too.
    for (number, link) in ["file:///etc/hosts", "-x"].iter().enumerate() {
        let ran = talia(&home, &["browser", "open", link]).await;
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        let got = until("opener", || lines(&opened).get(number).cloned()).await;
        assert_eq!(got, format!("{link} BROWSER="));
    }
    let ours = rustix::process::getpgrp().as_raw_nonzero().to_string();
    for group in lines(&home.path().join("opener-group")) {
        assert_ne!(group, ours);
    }
    // An option of talia's is read as one, and opens nothing.
    let ran = talia(&home, &["browser", "open", "--base-dir=/x"]).await;
    assert_eq!(ran.code, 1);
    assert_eq!(lines(&opened).len(), 2);
}

#[tokio::test]
async fn a_link_goes_to_the_servers_own_browser_route() {
    let home = Home::new();
    // Where the server looks for its browser, so that it downloads none.
    let platform = talia_preview::chrome::platform().expect("a platform with a browser");
    let browser = talia_preview::chrome::install_path(&home.base_dir(), platform);
    std::fs::create_dir_all(browser.parent().expect("a folder")).expect("a folder");
    std::fs::write(&browser, "#!/bin/sh\nexit 1\n").expect("a script");
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).expect("a program");
    let (server, _) = server(&home).await;

    let base = home.base_dir().display().to_string();
    let args = [
        "browser",
        "open",
        "https://example.test/a",
        "--base-dir",
        &base,
    ];
    let mut opening = command(&home, &home.project(), &args);
    opening.env("T3CODE_THREAD_ID", "thread-1");
    let ran = run(opening, "").await;
    assert_eq!(ran.code, 0);
    assert_eq!(
        ran.stderr,
        "Opened in talia's browser. If the page does not load, use this URL: \
         https://example.test/a\n"
    );
    assert!(!home.path().join("opened").exists());
    assert_eq!(open_sessions(&home), Vec::<String>::new());
    server.stop().await;
}
