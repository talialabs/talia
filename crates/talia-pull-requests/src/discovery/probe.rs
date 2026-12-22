//! One command-line tool asked about itself: whether it is on `PATH`, what it
//! calls its version and what it says about its login. Upstream
//! `source-control-core/src/server/discovery.ts`.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::Clock;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

pub(super) const PROBE: &str = "source-control.discovery.probe";
pub(super) const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_OUTPUT: usize = 8_000;
const TRUNCATED: &str = "\n\n[truncated]";

/// What a tool printed and how it ended.
pub(super) struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    /// `combinedAuthOutput`.
    pub(super) fn combined(&self) -> String {
        [&self.stdout, &self.stderr]
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug)]
pub(super) enum Failure {
    /// There is no such program.
    Missing,
    Spawn,
    Timeout(Duration),
    Exit(i32),
}

/// What `provider.auth` is made of.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Auth {
    pub status: &'static str,
    pub account: Option<String>,
    pub host: Option<String>,
    pub detail: Option<String>,
    /// Every login the tool holds, where it says.
    pub accounts: Option<Value>,
}

impl Auth {
    pub(super) fn new(status: &'static str) -> Self {
        Self {
            status,
            account: None,
            host: None,
            detail: None,
            accounts: None,
        }
    }

    pub(super) fn account(mut self, account: impl AsRef<str>) -> Self {
        self.account = trimmed(account.as_ref());
        self
    }

    pub(super) fn host(mut self, host: impl AsRef<str>) -> Self {
        self.host = trimmed(host.as_ref());
        self
    }

    pub(super) fn detail(mut self, detail: impl AsRef<str>) -> Self {
        self.detail = trimmed(detail.as_ref());
        self
    }

    pub(super) fn wire(&self) -> Value {
        let mut auth = json!({
            "status": self.status,
            "account": option(self.account.as_deref()),
            "host": option(self.host.as_deref()),
            "detail": option(self.detail.as_deref()),
        });
        if let Some(accounts) = &self.accounts {
            auth["accounts"] = accounts.clone();
        }
        auth
    }
}

fn trimmed(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Effect's `Option` on the wire.
pub(super) fn option(value: Option<&str>) -> Value {
    match value {
        Some(value) => json!({ "_tag": "Some", "value": value }),
        None => json!({ "_tag": "None" }),
    }
}

/// How one tool is asked.
pub(super) struct Cli {
    pub executable: &'static str,
    pub version_args: &'static [&'static str],
    pub install_hint: &'static str,
    /// Another program of this name rejects the version command.
    pub rejected_version_means_missing: bool,
    pub timeout: Duration,
}

/// What asking for the version found.
pub(super) struct Probed {
    pub available: bool,
    pub version: Option<String>,
    pub install_hint: String,
    pub detail: Option<String>,
}

impl Probed {
    pub(super) fn absent(cli: &Cli) -> Self {
        Self {
            available: false,
            version: None,
            install_hint: cli.install_hint.to_owned(),
            detail: None,
        }
    }
}

/// Where and with what the tools run.
pub(super) struct Runner {
    pub env: Vec<(OsString, OsString)>,
    pub clock: Arc<dyn Clock>,
}

impl Runner {
    pub(super) fn variable(&self, name: &str) -> Option<&str> {
        self.env
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.to_str())
    }

    /// `isExecutableOnPath`, as the server's own `PATH` has it.
    pub(super) fn found(&self, executable: &str) -> bool {
        let path = self.variable("PATH").unwrap_or_default();
        std::env::split_paths(path).any(|folder| {
            let file: PathBuf = folder.join(executable);
            std::fs::metadata(file)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
    }

    pub(super) async fn run(
        &self,
        executable: &str,
        args: &[&str],
        cwd: &Path,
        env: &[(&str, &str)],
        limit: Duration,
    ) -> Result<Ran, Failure> {
        // Looked up here, so that `PATH` is this server's and not the one the
        // process was started with.
        let path = self.variable("PATH").unwrap_or_default();
        let program = std::env::split_paths(path)
            .map(|folder| folder.join(executable))
            .find(|file| file.is_file())
            .ok_or(Failure::Missing)?;
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Failure::Missing,
            _ => Failure::Spawn,
        })?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let work = async {
            let (stdout, stderr, status) = tokio::join!(read(stdout), read(stderr), child.wait());
            let status = status.map_err(|_| Failure::Spawn)?;
            Ok(Ran {
                // A process ended by a signal has no code.
                code: status.code().unwrap_or(1),
                stdout,
                stderr,
            })
        };
        talia_prims::timeout(self.clock.as_ref(), limit, work)
            .await
            .unwrap_or(Err(Failure::Timeout(limit)))
    }

    /// Asks a tool that is on `PATH` for its version.
    pub(super) async fn version(&self, cli: &Cli, cwd: &Path) -> Probed {
        let ran = self
            .run(cli.executable, cli.version_args, cwd, &[], cli.timeout)
            .await
            .and_then(|ran| match ran.code {
                0 => Ok(ran),
                code => Err(Failure::Exit(code)),
            });
        match ran {
            Ok(ran) => Probed {
                available: true,
                version: first_line(&ran.stdout).or_else(|| first_line(&ran.stderr)),
                install_hint: cli.install_hint.to_owned(),
                detail: None,
            },
            Err(failure) => Probed {
                available: false,
                version: None,
                install_hint: failed_hint(cli, &failure),
                detail: Some(describe(&failure, PROBE, cli.executable, cwd)),
            },
        }
    }
}

async fn read(pipe: Option<impl AsyncRead + Unpin>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut kept = Vec::new();
    let mut truncated = false;
    // On the heap: many of these are awaited at once, in one future.
    let mut chunk = vec![0; 4096];
    // The rest is read and dropped, so that the tool is not stopped on a full
    // pipe.
    while let Ok(count) = pipe.read(&mut chunk).await {
        if count == 0 {
            break;
        }
        let room = MAX_OUTPUT - kept.len();
        kept.extend_from_slice(&chunk[..count.min(room)]);
        truncated |= count > room;
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if truncated {
        text.push_str(TRUNCATED);
    }
    text
}

/// The first line that says anything, without terminal colours.
fn first_line(text: &str) -> Option<String> {
    plain(text)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// `stripVTControlCharacters`, for the sequences tools print.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(next) = chars.next() {
        if next != '\u{1b}' {
            out.push(next);
            continue;
        }
        if chars.next() == Some('[') {
            // Parameters, then the letter that ends the sequence.
            for part in chars.by_ref() {
                if ('@'..='~').contains(&part) {
                    break;
                }
            }
        }
    }
    out
}

/// The message of upstream's process error.
pub(super) fn describe(failure: &Failure, operation: &str, command: &str, cwd: &Path) -> String {
    let at = cwd.to_string_lossy();
    match failure {
        Failure::Missing | Failure::Spawn => {
            format!("VCS process failed to spawn in {operation}: {command} ({at})")
        }
        Failure::Timeout(limit) => format!(
            "VCS process timed out in {operation}: {command} ({at}) after {}ms",
            limit.as_millis()
        ),
        Failure::Exit(code) => format!(
            "VCS process failed in {operation}: {command} ({at}) exited with {code} - Process exited with a non-zero status."
        ),
    }
}

/// `failedProbeHint`.
fn failed_hint(cli: &Cli, failure: &Failure) -> String {
    let rejected = cli.rejected_version_means_missing && matches!(failure, Failure::Exit(_));
    if matches!(failure, Failure::Missing) || rejected {
        return cli.install_hint.to_owned();
    }
    let command = format!("{} {}", cli.executable, cli.version_args.join(" "));
    let outcome = match failure {
        Failure::Timeout(limit) => format!("timed out after {}ms", limit.as_millis()),
        Failure::Exit(code) => format!("exited with status {code}"),
        Failure::Missing | Failure::Spawn => "failed".to_owned(),
    };
    format!(
        "`{command}` {outcome}. Check the `{}` that the server's PATH resolves.",
        cli.executable
    )
}
