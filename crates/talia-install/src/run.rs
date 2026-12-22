//! All that is run: `tar`, to look into the archive and take the program out of
//! it, and the downloaded program itself, to see that it is what was asked for.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::error::{AcpError, METHOD_NOT_FOUND};
use talia_acp::js::Object;
use talia_acp::runtime::{Launch, Listener, Runtime};
use talia_acp::wire::Later;
use talia_antigravity::flavor::client_info;
use talia_antigravity::launch::Instance;
use talia_antigravity::spawner::Marked;
use talia_prims::{Clock, UuidSource};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::Error;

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
