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

use crate::first_turn::use_fake_claude;
use crate::server::{Home, PATIENCE, Server, path};
use crate::sign_in::{http, start};

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A browser for this machine, which only writes down what it was asked.
fn opener(home: &Home) -> PathBuf {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    let opened = home.path().join("opened");
    for name in ["xdg-open", "open"] {
        let script = format!(
            "#!/bin/sh\necho \"$1 BROWSER=$BROWSER\" >>'{}'\n",
            opened.display()
        );
        let file = bin.join(name);
        std::fs::write(&file, script).expect("a script");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("a program");
    }
    bin
}

fn command(home: &Home, cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
    command
        .env_clear()
        .env("PATH", format!("{}:{}", opener(home).display(), path()))
        .env("HOME", home.path().join("home"))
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
async fn talia(home: &Home, args: &[&str]) -> Ran {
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
    std::fs::write(project.join("file.txt"), "").expect("a file");
    std::os::unix::fs::symlink("one", project.join("link")).expect("a link");
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(project.join("repos/inner"))
        .status()
        .expect("git runs");
    assert!(made.success());
}

/// A server with real sign-in, the scripted `claude` and one project; and the
/// cookie of who signed in.
async fn server(home: &Home) -> (Server, String) {
    use_fake_claude(home);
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
        (r"127\.0\.0\.1:\d+", "<address>"),
    ];
    let mut text = text.replace(&home.path().display().to_string(), "<TOP>");
    for (pattern, name) in patterns {
        let pattern = regex::Regex::new(pattern).expect("a pattern");
        text = pattern.replace_all(&text, name).into_owned();
    }
    text
}

fn json_file(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/commands")
        .join(name);
    let text = std::fs::read_to_string(path).expect("the file");
    serde_json::from_str(&text).expect("a list")
}

/// Runs the steps of `scenario` and compares each with the recording.
async fn compare(home: &Home, server: Option<&(Server, String)>, scenario: &str, expected: &str) {
    let expected = json_file(expected);
    let mut expected = expected.iter();
    let mut saved: HashMap<String, String> = HashMap::new();
    for step in &json_file(scenario) {
        let fill = |arg: &str| match arg.strip_prefix('$') {
            Some(name) => String::clone(&saved[name]),
            None => arg.to_owned(),
        };
        if let Some(mutation) = step.get("mutate") {
            if let Some((server, cookie)) = server {
                let mut mutation = mutation.clone();
                let id = fill(mutation["projectId"].as_str().expect("a project"));
                mutation["projectId"] = id.into();
                mutate(server, cookie, &mutation).await;
            }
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
        let stdin = step["stdin"].as_str().unwrap_or_default();
        let ran = run(command(home, &home.project(), &args), stdin).await;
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
        assert_eq!(stdout, expected["stdout"], "{told}");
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
                Some(field) => serde_json::from_str::<Value>(&ran.stdout)
                    .ok()
                    .and_then(|printed| Some(printed.get(field)?.as_str()?.to_owned())),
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

fn database(home: &Home) -> Connection {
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

fn count(home: &Home, query: &str) -> i64 {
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
    // pid and its port by now: nothing is sent to it.
    let (server, _) = server(&home).await;
    server.kill().await;
    let record = home.state_dir().join("server-runtime.json");
    let text = std::fs::read_to_string(&record).expect("the record");
    let mut left: Value = serde_json::from_str(&text).expect("JSON");
    left["pid"] = std::process::id().into();
    std::fs::write(&record, left.to_string()).expect("the record");
    let port = left["origin"]
        .as_str()
        .and_then(|origin| origin.rsplit(':').next()?.parse::<u16>().ok())
        .expect("a port");
    let other = std::net::TcpListener::bind(("127.0.0.1", port)).expect("the port is free");
    other.set_nonblocking(true).expect("a listener");
    let ran = talia(&home, &["thread", "list"]).await;
    assert_eq!(ran.code, 1);
    assert!(ran.stderr.starts_with("No running talia server uses "));
    assert!(other.accept().is_err(), "the command connected to it");
    assert_eq!(open_sessions(&home), Vec::<String>::new());
}
