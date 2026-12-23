//! Real processes: the fake CLI binary and small shell scripts.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude_cli::executable::{VersionError, version};
use talia_claude_cli::fake::{Script, Step};
use talia_claude_cli::{
    Env, Error, Messages, Options, ProcessSpawner, Query, SequentialIds, UserMessage,
};

use crate::support::drain;

const FAKE: &str = env!("CARGO_BIN_EXE_talia-claude-fake-cli");

struct Sandbox {
    directory: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().expect("a directory"),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn env(&self) -> Env {
        Env::from([
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), self.directory.path().into()),
            ("TALIA_FAKE_CLAUDE_LOG".into(), self.path("log").into()),
            (
                "TALIA_FAKE_CLAUDE_GATES".into(),
                self.directory.path().into(),
            ),
        ])
    }

    fn options(&self) -> Options {
        let mut options = Options::new(FAKE);
        options.cwd = Some(self.directory.path().to_owned());
        options.env = Some(self.env());
        options
    }

    fn script(&self, script: &Script) -> Options {
        let path = self.path("script.json");
        std::fs::write(&path, serde_json::to_vec(script).expect("serializes")).expect("written");
        let mut options = self.options();
        options
            .env
            .get_or_insert_default()
            .insert("TALIA_FAKE_CLAUDE_SCRIPT".into(), path.into());
        options
    }

    /// An executable shell script, for behaviour the fake cannot show.
    fn shell(&self, body: &str) -> String {
        let path = self.path("claude.sh");
        // Written by a child, so that this process never holds it open for
        // writing while another test forks.
        let status = std::process::Command::new("sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$1" > "$2" && chmod 755 "$2""#,
                "-",
            ])
            .arg(body)
            .arg(&path)
            .status()
            .expect("sh runs");
        assert!(status.success());
        path.to_string_lossy().into_owned()
    }

    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.path("log"))
            .expect("a log")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect()
    }
}

fn start(options: Options, spawner: &ProcessSpawner) -> (Query, Messages) {
    Query::start(options, spawner, Arc::new(SequentialIds::default())).expect("starts")
}

fn pid_in(pid_file: &Path) -> u32 {
    std::fs::read_to_string(pid_file)
        .expect("a pid file")
        .trim()
        .parse()
        .expect("a pid")
}

/// Whether the process still runs; a zombie has stopped.
fn alive(pid: u32) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// Waits for a process that has been signalled to stop.
async fn exited(pid: u32) {
    let started = std::time::Instant::now();
    while alive(pid) {
        assert!(started.elapsed().as_secs() < 10, "process {pid} still runs");
        tokio::task::yield_now().await;
    }
}

/// A script that leaves a sleeper behind and then says it is ready.
fn with_sleeper() -> Script {
    Script::new()
        .initialize()
        .step(Step::SpawnSleeper("sleeper.pid".to_owned()))
        .send(json!({"type": "ready"}))
}

async fn ready(messages: &mut Messages) {
    let message = messages.next().await.expect("a message").expect("ok");
    assert_eq!(message.kind(), "ready");
}

#[tokio::test]
async fn a_turn_through_a_real_process() {
    let sandbox = Sandbox::new();
    let mut options = sandbox.options();
    options.model = Some("m".to_owned());
    let (query, mut messages) = start(options, &ProcessSpawner::default());
    query.initialization_result().await.expect("initialized");
    query.send(UserMessage::text("hi")).expect("sent");
    loop {
        let message = messages.next().await.expect("a message").expect("ok");
        if message.kind() == "result" {
            break;
        }
    }
    query.end_input();
    assert!(drain(&mut messages).await.1.is_none());
    assert!(query.wait_exit().await.success());

    let log = sandbox.log();
    let args: Vec<&str> = log[0]["argv"]
        .as_array()
        .expect("argv")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(args.last(), Some(&"--model=m"));
    let env = log[0]["env"].as_object().expect("env");
    assert_eq!(env["CLAUDE_CODE_ENTRYPOINT"], "sdk-ts");
    // Only what was given, not this process's environment.
    assert!(!env.contains_key("CARGO_MANIFEST_DIR"));
}

#[tokio::test]
async fn an_exit_code_comes_with_the_end_of_stderr() {
    let sandbox = Sandbox::new();
    let script = Script::new()
        .initialize()
        .step(Step::Stderr(format!("{}tail\n", "x".repeat(5000))))
        .step(Step::Exit(3));
    let (query, mut messages) = start(sandbox.script(&script), &ProcessSpawner::default());
    let (_, failure) = drain(&mut messages).await;
    let failure = failure.expect("a failure");
    assert_eq!(
        failure.to_string(),
        "Claude Code process exited with code 3"
    );
    let Error::Exited { stderr, .. } = failure else {
        panic!("{failure:?}");
    };
    assert_eq!(stderr.len(), 2048);
    assert!(stderr.ends_with("tail\n"));
    assert_eq!(query.wait_exit().await.code, Some(3));
}

#[tokio::test]
async fn a_crash_takes_what_the_cli_started_with_it() {
    let sandbox = Sandbox::new();
    let script = with_sleeper()
        .step(Step::Wait("crash".to_owned()))
        .step(Step::Crash(9));
    let (_query, mut messages) = start(sandbox.script(&script), &ProcessSpawner::default());
    ready(&mut messages).await;
    let sleeper = pid_in(&sandbox.path("sleeper.pid"));
    assert!(alive(sleeper));
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(sandbox.path("crash"))
        .and_then(|mut gate| gate.write_all(b"go"))
        .expect("the gate opens");

    let (_, failure) = drain(&mut messages).await;
    assert_eq!(
        failure.expect("the crash").to_string(),
        "Claude Code process terminated by signal SIGKILL"
    );
    exited(sleeper).await;
}

#[tokio::test]
async fn closing_a_cli_that_does_not_leave_stops_its_whole_group() {
    let sandbox = Sandbox::new();
    let script = with_sleeper().step(Step::Wait("never".to_owned()));
    let (query, mut messages) = start(sandbox.script(&script), &ProcessSpawner::default());
    ready(&mut messages).await;
    let sleeper = pid_in(&sandbox.path("sleeper.pid"));
    assert!(alive(sleeper));

    // With the clock paused the grace period passes at once.
    tokio::time::pause();
    query.close();
    let status = query.wait_exit().await;
    assert_eq!(status.signal, Some(15));
    exited(sleeper).await;
}

#[tokio::test]
async fn a_runtime_that_goes_away_leaves_no_processes() {
    let sandbox = Sandbox::new();
    let script = with_sleeper().step(Step::Wait("never".to_owned()));
    let options = sandbox.script(&script);
    let pid_file = sandbox.path("sleeper.pid");
    let other = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            let (query, mut messages) = start(options, &ProcessSpawner::default());
            ready(&mut messages).await;
            let sleeper = pid_in(&pid_file);
            assert!(alive(sleeper));
            // Neither closed nor dropped before the runtime ends.
            std::mem::forget((query, messages));
            sleeper
        })
    });
    let sleeper = other.join().expect("the thread");
    // The pipes closed with the runtime; the group's watchdog does the rest.
    exited(sleeper).await;
}

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

#[tokio::test]
async fn the_marker_finds_children_that_left_the_group() {
    let sandbox = Sandbox::new();
    let executable = sandbox.shell(&format!(
        "{SETSID}{}",
        r#"setsid sh -c 'echo $$ > "$HOME/escaped.pid.partial"; mv "$HOME/escaped.pid.partial" "$HOME/escaped.pid"; echo "{\"type\":\"ready\"}"; exec sleep 600 >/dev/null 2>&1' &
read -r _
read -r _ <"$HOME/leave""#,
    ));
    let status = std::process::Command::new("mkfifo")
        .arg(sandbox.path("leave"))
        .status()
        .expect("mkfifo runs");
    assert!(status.success());
    let mut options = sandbox.options();
    options.executable = executable;
    let spawner = ProcessSpawner {
        marker: Some("test-marker".to_owned()),
        ..ProcessSpawner::default()
    };
    let (query, mut messages) = start(options, &spawner);
    ready(&mut messages).await;
    let escaped = pid_in(&sandbox.path("escaped.pid"));
    assert!(alive(escaped));
    let leave = sandbox.path("leave");
    tokio::task::spawn_blocking(move || std::fs::write(leave, "\n"))
        .await
        .expect("joins")
        .expect("written");
    assert!(query.wait_exit().await.success());
    exited(escaped).await;
}

#[tokio::test]
async fn a_spawn_hook_that_fails_keeps_the_cli_from_starting() {
    let sandbox = Sandbox::new();
    let spawner = ProcessSpawner {
        on_spawn: Some(Arc::new(|_| Err(std::io::Error::other("no register")))),
        ..ProcessSpawner::default()
    };
    let failure = Query::start(
        sandbox.options(),
        &spawner,
        Arc::new(SequentialIds::default()),
    )
    .err()
    .expect("refused");
    assert!(failure.to_string().contains("no register"), "{failure}");
    assert!(!sandbox.path("log").exists());
}

#[tokio::test]
async fn a_missing_executable_or_directory_is_a_spawn_error() {
    let sandbox = Sandbox::new();
    let mut missing = sandbox.options();
    missing.executable = sandbox.path("no-claude").to_string_lossy().into_owned();
    let mut unnamed = sandbox.options();
    unnamed.executable = "no-such-claude".to_owned();
    let mut nowhere = sandbox.options();
    nowhere.cwd = Some(sandbox.path("no-directory"));
    for options in [missing, unnamed, nowhere] {
        let failure = Query::start(
            options,
            &ProcessSpawner::default(),
            Arc::new(SequentialIds::default()),
        )
        .err()
        .expect("refused");
        assert!(matches!(failure, Error::Spawn(_)), "{failure}");
    }
}

#[tokio::test]
async fn the_version_is_read_from_the_executable() {
    let sandbox = Sandbox::new();
    let mut env = sandbox.env();
    assert_eq!(
        version(FAKE, &env).await.expect("runs").as_deref(),
        Some("2.1.353")
    );
    env.insert("TALIA_FAKE_CLAUDE_VERSION".into(), "unknown".into());
    assert_eq!(version(FAKE, &env).await.expect("runs"), None);

    let broken = sandbox.shell("echo 'bad install 1.2.3' >&2; exit 1");
    assert!(matches!(
        version(&broken, &env).await,
        Err(VersionError::Failed { code: Some(1), output }) if output == "bad install 1.2.3"
    ));
}

#[tokio::test]
async fn a_version_check_that_hangs_times_out() {
    let sandbox = Sandbox::new();
    let hangs = sandbox.shell("exec sleep 600");
    tokio::time::pause();
    assert!(matches!(
        version(&hangs, &sandbox.env()).await,
        Err(VersionError::Timeout)
    ));
}
