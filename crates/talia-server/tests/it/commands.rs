//! `talia thread …` against a real server, compared with what upstream's own
//! commands printed against one (`tests/commands/record.mjs`).

use std::path::Path;
use std::process::Stdio;

use serde_json::{Value, json};
use talia_store::rusqlite::{Connection, OpenFlags};
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

use crate::first_turn::use_fake_claude;
use crate::server::{Home, PATIENCE, Server, path};
use crate::sign_in::{http, start};

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

async fn talia(home: &Home, cwd: &Path, args: &[&str], stdin: &str) -> Ran {
    let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
    command
        .env_clear()
        .env("PATH", path())
        .env("HOME", home.path().join("home"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().expect("talia runs");
    let mut input = child.stdin.take().expect("a pipe");
    input.write_all(stdin.as_bytes()).await.expect("it reads");
    drop(input);
    let output = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap_or_else(|_| panic!("talia {args:?} does not end"))
        .expect("an output");
    Ran {
        code: output.status.code().expect("an exit code"),
        stdout: String::from_utf8(output.stdout).expect("text"),
        stderr: String::from_utf8(output.stderr).expect("text"),
    }
}

/// A server with real sign-in, the scripted `claude` and one project.
async fn server(home: &Home) -> Server {
    use_fake_claude(home);
    std::fs::create_dir(home.project().join("src")).expect("a folder");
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
    let made = http(
        &server,
        "POST /api/projects/mutate",
        Some(&cookie),
        Some(&project),
    )
    .await;
    assert_eq!(made.status, 200, "{}", made.body);
    server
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

/// The sessions that commands made and did not end.
fn open_sessions(home: &Home) -> Vec<String> {
    let database = Connection::open_with_flags(
        home.state_dir().join("statev2.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("the database");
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

#[tokio::test]
async fn thread_commands_print_what_upstreams_print() {
    let home = Home::new();
    let server = server(&home).await;
    let base = home.base_dir().display().to_string();
    let scenario = json_file("scenario.json");
    let expected = json_file("expected.json");
    assert_eq!(scenario.len(), expected.len(), "record.mjs was not run");

    let mut saved = std::collections::HashMap::new();
    for (step, expected) in scenario.iter().zip(&expected) {
        assert_eq!(step["args"], expected["args"], "record.mjs was not run");
        let mut args: Vec<String> = step["args"]
            .as_array()
            .expect("arguments")
            .iter()
            .map(|arg| {
                let arg = arg.as_str().expect("an argument");
                match arg.strip_prefix('$') {
                    Some(name) => String::clone(&saved[name]),
                    None => arg.to_owned(),
                }
            })
            .collect();
        args.extend(["--base-dir".to_owned(), base.clone()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdin = step["stdin"].as_str().unwrap_or_default();
        let ran = talia(&home, &home.project(), &args, stdin).await;
        let told = format!(
            "{}\n--- stdout\n{}--- stderr\n{}--- server\n{}",
            step["args"],
            ran.stdout,
            ran.stderr,
            server.log.text()
        );
        assert_eq!(i64::from(ran.code), expected["code"], "{told}");
        assert_eq!(normalize(&home, &ran.stdout), expected["stdout"], "{told}");
        assert_eq!(normalize(&home, &ran.stderr), expected["stderr"], "{told}");

        for (name, from) in step["save"].as_object().into_iter().flatten() {
            let value = match from.as_str() {
                Some("stderr-thread") => ran
                    .stderr
                    .lines()
                    .find_map(|line| line.strip_prefix("Thread "))
                    .map(str::to_owned),
                Some(field) => serde_json::from_str::<Value>(&ran.stdout)
                    .ok()
                    .and_then(|printed| Some(printed.get(field)?.as_str()?.to_owned())),
                None => None,
            };
            saved.insert(name.clone(), value.expect("what the step saves"));
        }
    }
    assert_eq!(open_sessions(&home), Vec::<String>::new());
    server.stop().await;
}

#[tokio::test]
async fn a_command_says_so_when_no_server_runs_and_never_opens_t3_codes_data() {
    let home = Home::new();
    let base = home.base_dir().display().to_string();
    let args = ["thread", "list", "--base-dir", &base];
    let ran = talia(&home, &home.project(), &args, "").await;
    assert_eq!(ran.code, 1);
    assert_eq!(
        ran.stderr,
        format!("No running talia server uses {base}. Start talia, then retry.\n")
    );

    let theirs = home.path().join("home/.t3").display().to_string();
    let args = ["thread", "list", "--base-dir", &theirs];
    let ran = talia(&home, &home.project(), &args, "").await;
    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr.contains("is the data of T3 Code"),
        "{}",
        ran.stderr
    );
    assert!(!home.path().join("home/.t3").exists());

    // A server that was killed leaves its record; nothing is sent to it.
    let server = server(&home).await;
    server.kill().await;
    let args = ["thread", "list", "--base-dir", &base];
    let ran = talia(&home, &home.project(), &args, "").await;
    assert_eq!(ran.code, 1);
    assert!(ran.stderr.starts_with("No running talia server uses "));
    assert_eq!(open_sessions(&home), Vec::<String>::new());
}
