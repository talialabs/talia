//! All that is run: `tar`, to look into the archive and take the program out of
//! it, and the programs themselves, to see that they are what was asked for.

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::error::{AcpError, METHOD_NOT_FOUND};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime};
use talia_acp::wire::Later;
use talia_antigravity::flavor::client_info;
use talia_antigravity::launch::Instance;
use talia_antigravity::spawner::Marked;
use talia_claude_cli::transport::{Connection, ProcessControl};
use talia_claude_cli::{Command, Spawner as _};
use talia_prims::{Clock, UuidSource, clock};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

use crate::Error;

/// Of what `tar` lists no more is kept.
const LISTING_BYTES: u64 = 16 * 1024 * 1024;

const EXTRACT: &str = "Could not extract the Antigravity executable.";
const UNFIT: &str =
    "The downloaded runtime did not identify as the expected Google Antigravity release.";
const NO_START: &str = "The downloaded Antigravity runtime could not start in this environment.";

fn tar(args: &[&str]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("tar");
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

/// What `tar` lists, without and with the kinds of the entries.
async fn listing(flags: &str, archive: &Path) -> Result<String, Error> {
    let mut command = tar(&[flags]);
    command.arg(archive);
    let output = command.output().await.map_err(|error| {
        tracing::warn!(%error, "tar did not start");
        Error::new("extract", EXTRACT)
    })?;
    if !output.status.success() {
        return Err(Error::new("extract", EXTRACT));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Takes the one program out of the archive into the new file `to`, when the
/// archive holds nothing else and that is a regular file of at most `limit`
/// bytes.
pub(crate) async fn unpack(archive: &Path, name: &str, to: &Path, limit: u64) -> Result<(), Error> {
    let list = listing("-tzf", archive).await?;
    let kinds = listing("-tvzf", archive).await?;
    if talia_prims::js::trim(&list) != name
        || talia_prims::js::trim(&kinds).lines().count() != 1
        || !kinds.starts_with('-')
    {
        return Err(Error::new(
            "extract",
            "The Antigravity archive must contain one regular executable.",
        ));
    }
    let failed = |_| Error::new("extract", EXTRACT);
    // Through a pipe, so that the file is made here and nowhere else.
    let mut command = tar(&["-xOzf"]);
    command.arg(archive).arg(name).stdout(Stdio::piped());
    let mut child = command.spawn().map_err(failed)?;
    let mut output = child
        .stdout
        .take()
        .ok_or_else(|| Error::new("extract", EXTRACT))?;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o700);
    let mut file = options.open(to).await.map_err(failed)?;
    let mut written = 0_u64;
    let mut chunk = vec![0; 1 << 16];
    loop {
        let read = output.read(&mut chunk).await.map_err(failed)?;
        if read == 0 {
            break;
        }
        written += read as u64;
        if written > limit {
            return Err(Error::new(
                "extract",
                "The Antigravity executable exceeded its size limit.",
            ));
        }
        file.write_all(&chunk[..read]).await.map_err(failed)?;
    }
    file.flush().await.map_err(failed)?;
    let status = child.wait().await.map_err(failed)?;
    if !status.success() || written == 0 {
        return Err(Error::new("extract", EXTRACT));
    }
    Ok(())
}

/// Why a program did not say what was asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unrun {
    NotStarted,
    /// It ended badly.
    Failed,
    TimedOut,
}

/// What a program that ended well printed.
pub(crate) struct Said {
    /// The first of its output, as much as was asked to be kept.
    pub printed: String,
    pub errors: String,
    /// Whether that was all of it.
    pub whole: bool,
}

/// The first `keep` bytes of the output, and whether that was all of it. The
/// rest is read and dropped, so that the program is not held up.
async fn read_some(from: impl AsyncRead + Unpin, keep: u64) -> (String, bool) {
    let mut out = Vec::new();
    let mut from = from.take(keep);
    let _ = from.read_to_end(&mut out).await;
    let rest = tokio::io::copy(&mut from.into_inner(), &mut tokio::io::sink()).await;
    let whole = rest.is_ok_and(|rest| rest == 0);
    (String::from_utf8_lossy(&out).into_owned(), whole)
}

/// Kills a program and what it started when it goes out of sight.
pub(crate) struct Kills(pub Arc<dyn ProcessControl>);

impl Drop for Kills {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// Starts `command`, its descendants marked so that what moved to a process
/// group of its own ends too.
pub(crate) fn spawn(command: &Command, uuids: &Arc<dyn UuidSource>) -> Option<Connection> {
    match Marked(Arc::clone(uuids)).spawn(command, None) {
        Ok(connection) => Some(connection),
        Err(error) => {
            tracing::warn!(%error, program = command.program, "could not start a program");
            None
        }
    }
}

/// What `command` prints and what it says of errors, if it ends well in `time`.
/// It is gone when this returns, and when the caller stops waiting.
pub(crate) async fn says(
    command: &Command,
    keep: u64,
    time: Duration,
    clock: &dyn Clock,
    uuids: &Arc<dyn UuidSource>,
) -> Result<Said, Unrun> {
    let Connection {
        stdin,
        stdout,
        control,
    } = spawn(command, uuids).ok_or(Unrun::NotStarted)?;
    drop(stdin);
    let _kills = Kills(Arc::clone(&control));
    let work = async {
        let ((printed, whole), status) = tokio::join!(read_some(stdout, keep), control.wait());
        let errors = control.stderr_tail().await;
        if !status.success() {
            return Err(Unrun::Failed);
        }
        Ok(Said {
            printed,
            errors,
            whole,
        })
    };
    clock::timeout(clock, time, work)
        .await
        .unwrap_or(Err(Unrun::TimedOut))
}

/// What `tar` lists of `archive`, one entry a line, with `flags` as `-tzf` or
/// `-tvzf`. `None` when `tar` cannot or says more than is kept.
pub(crate) async fn list(flags: &str, archive: &Path) -> io::Result<Option<String>> {
    let mut command = tar(&[flags]);
    command.arg(archive).stdout(Stdio::piped());
    let mut child = command.spawn()?;
    let Some(output) = child.stdout.take() else {
        return Ok(None);
    };
    let (text, whole) = read_some(output, LISTING_BYTES).await;
    let status = child.wait().await?;
    Ok((status.success() && whole).then_some(text))
}

/// Unpacks all of `archive` into the folder `into`; `false` when `tar` cannot.
/// A cancelled one leaves no `tar` behind.
pub(crate) async fn extract(
    archive: &Path,
    into: &Path,
    cancel: &CancellationToken,
) -> io::Result<Option<bool>> {
    let mut command = tar(&["-xzf"]);
    command
        .arg(archive)
        .arg("-C")
        .arg(into)
        .stdout(Stdio::null());
    let mut child = command.spawn()?;
    let ended = tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        status = child.wait() => Some(status?.success()),
    };
    if ended.is_none() {
        child.kill().await?;
    }
    Ok(ended)
}

/// Hears nothing of an agent that is only asked who it is.
struct Deaf;

impl Listener for Deaf {
    fn update(&self, _runtime: &Arc<Runtime>, _params: Object) -> Option<Later> {
        None
    }

    fn request(&self, runtime: &Arc<Runtime>, id: Value, method: &str, _params: Object) {
        let text = format!("Method not found: {method}");
        runtime.respond(id, Err(AcpError::request(METHOD_NOT_FOUND, text)));
    }

    fn closed(&self, _runtime: &Arc<Runtime>, _error: &AcpError) {}
}

fn why(error: &AcpError) -> &'static str {
    let AcpError::Exited { stderr, .. } = error else {
        return NO_START;
    };
    if stderr.contains("AF_INET6") || stderr.contains("enforce_kernel_ipv6_support") {
        "Antigravity requires IPv6 socket support. Enable IPv6 in this environment. On WSL, remove ipv6.disable=1 from .wslconfig and run wsl --shutdown."
    } else if stderr.contains("page-size.cc")
        || stderr.contains("Compile-time page size does not match")
    {
        "Google's linux-arm64 Antigravity runtime needs a kernel with 4 KiB memory pages, and this kernel uses larger pages (as on Asahi Linux or Raspberry Pi 5). Use a remote environment or a custom Antigravity executable."
    } else {
        NO_START
    }
}

/// Starts `program` as a session would, in the empty folder `profile`, and
/// checks what it says of itself.
pub(crate) async fn identify(
    program: &Path,
    version: &str,
    profile: &Path,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
) -> Result<(), Error> {
    let failed = |detail: &str| Error::new("verify", detail);
    let entry = json!({"config": {"binaryPath": program.to_str()}});
    let home = std::env::home_dir().unwrap_or_default();
    let env = talia_claude_cli::process_env();
    let instance =
        Instance::read("validate", &entry, &env, &home, profile).map_err(|_| failed(NO_START))?;
    let cwd = profile.to_owned();
    let command = tokio::task::spawn_blocking(move || instance.command(&cwd, &[], None));
    let (command, _lease) = command
        .await
        .map_err(|_| failed(NO_START))?
        .map_err(|detail| {
            tracing::warn!(%detail, "the downloaded runtime could not be prepared");
            failed(NO_START)
        })?;
    let launch = Launch {
        command,
        client_info: client_info(),
        client_capabilities: json!({
            "fs": {"readTextFile": false, "writeTextFile": false},
            "terminal": false,
            // As upstream tells every agent.
            "session": {"notices": {}, "compaction": {}},
        }),
        auth_method: None,
        authenticate_eagerly: false,
        prefer_resume: true,
        cwd: profile.display().to_string(),
        mcp_servers: Vec::new(),
        additional_directories: Vec::new(),
    };
    let spawner = Marked(uuids);
    let runtime = Runtime::start(&spawner, launch, clock, Arc::new(Deaf))
        .await
        .map_err(|error| {
            tracing::warn!(%error, "the downloaded runtime did not start");
            failed(why(&error))
        })?;
    let said = runtime.initialized();
    runtime.kill();
    // Before anything moves or removes what it runs from.
    runtime.gone().await;
    let agent = &said["agentCapabilities"];
    let truthy = |value: &Value| !matches!(value, Value::Null | Value::Bool(false));
    let signs_in = said["authMethods"]
        .as_array()
        .is_some_and(|it| it.iter().any(|method| method["id"] == "oauth-personal"));
    if said["agentInfo"]["name"] != "Antigravity ACP Server"
        || said["agentInfo"]["version"] != version
        || !matches!(said["protocolVersion"].as_i64(), Some(1 | 2))
        || agent["loadSession"] != true
        || !truthy(&agent["sessionCapabilities"]["resume"])
        || !truthy(&agent["auth"]["logout"])
        || !signs_in
    {
        return Err(failed(UNFIT));
    }
    Ok(())
}
