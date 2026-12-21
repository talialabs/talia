//! A stand-in for `claude` that plays a script; see [`talia_claude_cli::fake`].
//!
//! - `TALIA_FAKE_CLAUDE_SCRIPT`: the script file. Without it every prompt gets
//!   one short turn.
//! - `TALIA_FAKE_CLAUDE_LOG`: a file to append to, one JSON line for the
//!   arguments and environment, then one per line read from stdin.
//! - `TALIA_FAKE_CLAUDE_GATES`: the directory where a `wait` step's gate is a
//!   file of that name, and where `spawn_sleeper` writes pid files.
//! - `TALIA_FAKE_CLAUDE_VERSION`: what `--version` prints.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_claude_cli::fake::{Host, Outcome, Script, play, play_default};

struct ProcessHost {
    log: Option<std::fs::File>,
    gates: PathBuf,
}

impl ProcessHost {
    fn record(&mut self, entry: &Value) {
        if let Some(log) = &mut self.log {
            let _ = writeln!(log, "{entry}");
        }
    }
}

#[async_trait]
impl Host for ProcessHost {
    async fn stderr(&mut self, text: &str) {
        let _ = std::io::stderr().write_all(text.as_bytes());
    }

    async fn wait(&mut self, gate: &str) {
        let file = self.gates.join(gate);
        while !file.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn spawn_sleeper(&mut self, pid_file: &str) {
        let child = std::process::Command::new("sleep")
            .arg("600")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(child) = child {
            // Written whole, so that a reader never sees half a pid.
            let target = self.gates.join(pid_file);
            let partial = self.gates.join(format!("{pid_file}.partial"));
            if std::fs::write(&partial, child.id().to_string()).is_ok() {
                let _ = std::fs::rename(partial, target);
            }
        }
    }

    fn received(&mut self, line: &str) {
        self.record(&json!({"stdin": line}));
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version" || arg == "-v") {
        let version = std::env::var("TALIA_FAKE_CLAUDE_VERSION")
            .unwrap_or_else(|_| "2.1.353 (Claude Code)".to_owned());
        println!("{version}");
        return Ok(ExitCode::SUCCESS);
    }

    let log = match std::env::var_os("TALIA_FAKE_CLAUDE_LOG") {
        Some(path) => Some(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?,
        ),
        None => None,
    };
    let gates =
        std::env::var_os("TALIA_FAKE_CLAUDE_GATES").map_or_else(PathBuf::new, PathBuf::from);
    let mut host = ProcessHost { log, gates };
    let env: Map<String, Value> = std::env::vars_os()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                Value::String(value.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let cwd = std::env::current_dir()?;
    host.record(&json!({"argv": args, "env": env, "cwd": cwd}));

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let outcome = match std::env::var_os("TALIA_FAKE_CLAUDE_SCRIPT") {
        Some(path) => {
            let script = Script::from_json(&std::fs::read_to_string(path)?)?;
            play(&script, stdin, stdout, &mut host).await
        }
        None => play_default(stdin, stdout, &mut host).await,
    };
    match outcome {
        // `exit` rather than a return: tokio's stdin thread may still be
        // blocked in a read, and returning would wait for it.
        Outcome::Exit(code) => std::process::exit(code),
        Outcome::Signal(signal) => {
            if let Some(signal) = rustix::process::Signal::from_named_raw(signal) {
                rustix::process::kill_process(rustix::process::getpid(), signal)?;
            }
            std::process::exit(EXIT_SIGNAL_FAILED)
        }
    }
}

/// Reached only if the signal did not end the process.
const EXIT_SIGNAL_FAILED: i32 = 71;
