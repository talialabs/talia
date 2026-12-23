//! `talia app [folder]` (`cli/app.ts`, `shared/desktopAppControl.ts`): asks the
//! desktop app on this machine to open a folder, over the app's control socket.
//! One line of JSON goes there and one comes back.
//!
//! The socket is talia's own: `<tmp>/talia-<uid>/<hash of the state
//! folder>.sock`, so an installed T3 Code, whose sockets are under `t3code-`,
//! is never asked. A request goes only into a folder that is this user's alone.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_prims::js;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;

use crate::Around;
use crate::failure::Failure;
use crate::spec::Line;
use crate::{paths, server};

/// `DESKTOP_APP_ACTIVATION_PROTOCOL_VERSION`.
const PROTOCOL: u8 = 1;
/// How long the app has, from the connection to its whole line. It gives itself
/// 15 seconds.
const REPLY: Duration = Duration::from_secs(17);
const RETRY: Duration = Duration::from_millis(200);
/// How often an app on macOS looks whether its socket is still there.
const RECLAIM: Duration = Duration::from_secs(1);
const REPLY_BYTES: usize = 64 * 1024;
/// `DesktopAppActivationErrorCode`.
const CODES: &[&str] = &[
    "invalid-request",
    "renderer-unavailable",
    "environment-unavailable",
    "platform-mismatch",
    "project-create-failed",
    "thread-open-failed",
    "request-timeout",
    "internal-error",
];
/// What the socket's folder is named after, before the user's id.
const NAME: &str = "talia";
const NOT_PRIVATE: &str = "The desktop app socket directory is not private or owned by this user.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Linux,
    Darwin,
}

impl Platform {
    fn host() -> Result<Self, Failure> {
        match std::env::consts::OS {
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::Darwin),
            other => Err(Failure::new(format!(
                "`talia app` is not supported on {other}."
            ))),
        }
    }

    /// As Node names it.
    fn name(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Darwin => "darwin",
        }
    }

    /// The bytes a socket's path may have.
    fn longest_socket(self) -> usize {
        match self {
            Self::Linux => 107,
            Self::Darwin => 103,
        }
    }
}

type Variables = HashMap<OsString, OsString>;

#[derive(Debug)]
struct Address {
    socket: PathBuf,
    directory: PathBuf,
}

/// Node's `path.join` of two parts.
fn joined(folder: &Path, name: &str) -> PathBuf {
    let path = folder.join(name);
    if path.is_absolute() {
        paths::resolve(Path::new("/"), &path)
    } else {
        path.components().collect()
    }
}

/// `resolveDesktopAppControlAddress`: the state folder is hashed to keep the
/// path short enough for a socket.
fn address(name: &str, state_dir: &str, platform: Platform, temp: &Path, user: u32) -> Address {
    let mut file = String::new();
    for byte in Sha256::digest(state_dir.as_bytes()).iter().take(12) {
        let _ = write!(file, "{byte:02x}");
    }
    file.push_str(".sock");
    let folder = format!("{name}-{user}");
    let mut directory = joined(temp, &folder);
    if directory.join(&file).as_os_str().len() > platform.longest_socket() {
        directory = joined(Path::new("/tmp"), &folder);
    }
    Address {
        socket: directory.join(file),
        directory,
    }
}

/// Node's `os.tmpdir()`.
fn temp_dir(variables: &Variables) -> PathBuf {
    ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|name| variables.get(&OsString::from(name)))
        .find(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    version: u8,
    request_id: &'a str,
    r#type: &'static str,
    workspace_root: &'a str,
    platform: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Opened,
    Refused { code: String, message: String },
}

/// `DesktopAppActivationResponse`, for the request `id`.
fn reply(line: &[u8], id: &str) -> Result<Reply, &'static str> {
    let value: Value = talia_json::from_str(&String::from_utf8_lossy(line))
        .map_err(|_| "The desktop app response is not valid JSON.")?;
    // A string that is not blank.
    let text = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .filter(|text| !js::trim(text).is_empty())
    };
    let parsed = || {
        let version = value.get("version").and_then(Value::as_f64);
        if version != Some(f64::from(PROTOCOL)) {
            return None;
        }
        let answered = text("requestId")?;
        let reply = if value.get("ok")?.as_bool()? {
            text("projectId")?;
            text("threadId")?;
            Reply::Opened
        } else {
            let code = text("code").filter(|code| CODES.contains(code))?;
            Reply::Refused {
                code: code.to_owned(),
                message: text("message")?.to_owned(),
            }
        };
        Some((answered, reply))
    };
    let (answered, reply) = parsed().ok_or("The desktop app response is invalid.")?;
    if answered != id {
        return Err("The desktop app response did not match this request.");
    }
    Ok(reply)
}

/// Why there is no reply.
enum Unanswered {
    /// Nothing listens, and nothing was sent.
    Nobody(String),
    Failed(String),
}

/// One request to one socket. With `retrying`, a folder that is not there yet
/// counts as nothing listening.
async fn ask(
    address: &Address,
    user: u32,
    line: &str,
    id: &str,
    retrying: bool,
) -> Result<Reply, Unanswered> {
    let directory = &address.directory;
    let found = std::fs::symlink_metadata(directory).map_err(|error| {
        if error.kind() != ErrorKind::NotFound {
            return Unanswered::Failed(format!("lstat '{}': {error}", directory.display()));
        }
        let why = format!(
            "ENOENT: no such file or directory, lstat '{}'",
            directory.display()
        );
        if retrying {
            Unanswered::Nobody(why)
        } else {
            Unanswered::Failed(why)
        }
    })?;
    // Someone else's socket would read the request and answer what it likes.
    if !found.is_dir() || found.uid() != user || found.mode() & 0o077 != 0 {
        return Err(Unanswered::Failed(NOT_PRIVATE.to_owned()));
    }
    tokio::time::timeout(REPLY, exchange(&address.socket, user, line, id))
        .await
        .unwrap_or_else(|_| {
            Err(Unanswered::Failed(
                "The desktop app did not respond in time.".to_owned(),
            ))
        })
}

async fn exchange(socket: &Path, user: u32, line: &str, id: &str) -> Result<Reply, Unanswered> {
    let failed = |error: std::io::Error| Unanswered::Failed(error.to_string());
    let mut stream = UnixStream::connect(socket).await.map_err(|error| {
        let at = socket.display();
        match error.kind() {
            ErrorKind::NotFound => Unanswered::Nobody(format!("connect ENOENT {at}")),
            ErrorKind::ConnectionRefused => {
                Unanswered::Nobody(format!("connect ECONNREFUSED {at}"))
            }
            _ => Unanswered::Failed(format!("connect {at}: {error}")),
        }
    })?;
    // The folder may have been exchanged since it was looked at: nothing is
    // said to a process of another user.
    if stream.peer_cred().map_err(failed)?.uid() != user {
        return Err(Unanswered::Failed(NOT_PRIVATE.to_owned()));
    }
    stream.write_all(line.as_bytes()).await.map_err(failed)?;
    let mut received = Vec::new();
    let mut chunk = vec![0; 8192];
    loop {
        let read = stream.read(&mut chunk).await.map_err(failed)?;
        if read == 0 {
            return Err(Unanswered::Failed(
                "The desktop app closed the connection.".to_owned(),
            ));
        }
        received.extend_from_slice(chunk.get(..read).unwrap_or_default());
        if received.len() > REPLY_BYTES {
            return Err(Unanswered::Failed(
                "The desktop app response is too large.".to_owned(),
            ));
        }
        if let Some(end) = received.iter().position(|byte| *byte == b'\n') {
            let line = received.get(..end).unwrap_or_default();
            return reply(line, id).map_err(|why| Unanswered::Failed(why.to_owned()));
        }
    }
}

/// Asks `address`, and `other` when nothing listens there. A request that was
/// sent is never sent again.
async fn send(
    platform: Platform,
    address: &Address,
    mut other: Option<&Address>,
    user: u32,
    line: &str,
    id: &str,
) -> Result<Reply, String> {
    // An app on macOS may need one look to take its socket back.
    let mut patience = match platform {
        Platform::Darwin => RECLAIM + RETRY,
        Platform::Linux => Duration::ZERO,
    };
    let mut address = address;
    loop {
        match ask(address, user, line, id, !patience.is_zero()).await {
            Ok(reply) => return Ok(reply),
            Err(Unanswered::Failed(why)) => return Err(why),
            Err(Unanswered::Nobody(why)) => {
                if !patience.is_zero() {
                    tokio::time::sleep(RETRY).await;
                    patience = patience.saturating_sub(RETRY);
                } else if let Some(next) = other.take() {
                    address = next;
                } else {
                    return Err(why);
                }
            }
        }
    }
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let variables = std::env::vars_os().collect();
    let opened = open(line, around, &variables, Platform::host()).await?;
    crate::print(&opened);
    Ok(())
}

/// What the command says when the folder is open.
async fn open(
    line: &Line,
    around: &Around,
    variables: &Variables,
    platform: Result<Platform, Failure>,
) -> Result<String, Failure> {
    let over_ssh = ["SSH_CONNECTION", "SSH_TTY"].iter().any(|name| {
        variables
            .get(&OsString::from(name))
            .is_some_and(|value| !value.is_empty())
    });
    if over_ssh {
        return Err(Failure::new(
            "`talia app` only controls a desktop app on the same machine. It cannot run over SSH.",
        ));
    }
    let platform = platform?;
    let named = line.get("base-dir");
    let base_dir = server::data_dir(around, named)?;
    let folder = match line.arguments.first() {
        Some(given) => paths::expand_home(given, around.home.as_deref()),
        None => around.cwd.clone(),
    };
    let folder = paths::resolve(&around.cwd, &folder);
    // A name the request cannot carry would open another folder.
    let Some(root) = folder.to_str() else {
        return Err(Failure::new(format!(
            "The folder's name is not text: {}",
            folder.display()
        )));
    };
    let user = rustix::process::getuid().as_raw();
    let temp = temp_dir(variables);
    let socket_of = |state: &str| {
        let state_dir = base_dir.join(state);
        address(NAME, &state_dir.to_string_lossy(), platform, &temp, user)
    };
    let installed = socket_of("userdata");
    // Without a folder named, a development app will do.
    let development = named.is_none().then(|| socket_of("dev"));
    let id = around.env.uuids.v4();
    let request = Request {
        version: PROTOCOL,
        request_id: &id,
        r#type: "open-workspace",
        workspace_root: root,
        platform: platform.name(),
    };
    let request = talia_json::to_string(&request)
        .map_err(|error| Failure::new(format!("Could not write the request: {error}")))?;
    let request = format!("{request}\n");
    let other = development.as_ref();
    match send(platform, &installed, other, user, &request, &id).await {
        Ok(Reply::Opened) => Ok(format!("Opened {root} in talia.")),
        Ok(Reply::Refused { code, message }) => Err(Failure::new(format!(
            "talia could not open {root} ({code}).\n  [cause]: Error: {message}"
        ))),
        Err(why) => Err(Failure::new(format!(
            "Could not reach the talia desktop app. Start or update the desktop app on this \
             machine, then run `talia app` again. A running talia server is not enough.\n  \
             [cause]: Error: {why}"
        ))),
    }
}

#[cfg(test)]
mod tests;
