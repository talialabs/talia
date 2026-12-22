//! `projects.readFile`: `workspace/WorkspaceFileSystem.ts`.
//!
//! A workspace-relative path may follow a link out of the project, and an
//! absolute or `~/` path reads a host file in place: the scope covers the whole
//! account. A network path must stay inside the project.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;
use std::time::Duration;

use rustix::fs::OFlags;
use serde_json::{Value, json};
use talia_prims::Clock;
use tokio::sync::Semaphore;

use crate::errno::{NodeError, defect, realpath};
use crate::file_errors::{Failed, FileError};
use crate::host::{expand_home, is_network_path, is_within};
use crate::internal_paths::Internal;
use crate::node_path;
use crate::workspace_paths::within_root;

const MAX_BYTES: u64 = 1024 * 1024;
/// Reads at once. One the caller stopped waiting for keeps its place until the
/// system call returns.
pub(crate) const LANES: usize = 2;
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub cwd: String,
    /// As the client sent it.
    pub path: String,
    pub allow_missing: bool,
}

/// What the request names on disk.
#[derive(Debug)]
struct Target {
    /// The path of the answer.
    shown: String,
    /// `None` when the file is allowed to be absent and is.
    real: Option<String>,
    /// A link takes a workspace path out of the project, where writes are
    /// refused.
    outside_root: bool,
}

fn operation(operation: &'static str, resolved: &str, at: &str, error: &NodeError) -> FileError {
    FileError::Operation(Box::new(Failed {
        operation,
        resolved: resolved.to_owned(),
        at: at.to_owned(),
        cause: error.defect(),
    }))
}

/// `resolveReadTarget`. `host` is the request's path after `~` and drive
/// letters. Blocks.
fn resolve(request: &Request, host: &str, process_cwd: &str) -> Result<Target, FileError> {
    let network = is_network_path(host);
    if network
        && !is_within(
            &node_path::resolve(process_cwd, host),
            &node_path::resolve(process_cwd, &request.cwd),
        )
    {
        return Err(FileError::OutsideRoot);
    }
    if host.starts_with('/') {
        let absolute = if network {
            node_path::resolve(process_cwd, host)
        } else {
            host.to_owned()
        };
        let real = match realpath(&absolute) {
            Ok(real) => Some(real),
            Err(error) if request.allow_missing && error.is_missing() => None,
            Err(error) => return Err(operation("realpath-target", &absolute, &absolute, &error)),
        };
        return Ok(Target {
            shown: request.path.clone(),
            real,
            outside_root: false,
        });
    }

    let target =
        within_root(&request.cwd, &request.path, process_cwd).ok_or(FileError::OutsideRoot)?;
    let root = match realpath(&node_path::resolve(process_cwd, &request.cwd)) {
        Ok(root) => root,
        // Storage cleanup removes idle worktrees but keeps their path.
        Err(error) if request.allow_missing && error.is_missing() => {
            return Ok(Target {
                shown: target.relative,
                real: None,
                outside_root: false,
            });
        }
        Err(error) => {
            return Err(operation(
                "realpath-workspace-root",
                &target.absolute,
                &request.cwd,
                &error,
            ));
        }
    };

    // The nearest existing ancestor of a missing file decides where it would be.
    let failed =
        |error: &NodeError| operation("realpath-target", &target.absolute, &target.absolute, error);
    let mut candidate = target.absolute.clone();
    let real = loop {
        match realpath(&candidate) {
            Ok(real) => {
                break node_path::join(&real, &node_path::relative(&candidate, &target.absolute));
            }
            Err(error) => {
                if !request.allow_missing || !error.is_missing() {
                    return Err(failed(&error));
                }
                // An entry that exists and does not resolve is a dangling link.
                let exists = match std::fs::symlink_metadata(&candidate) {
                    Ok(_) => true,
                    Err(found) if found.kind() == ErrorKind::NotFound => false,
                    Err(found) => {
                        return Err(failed(&NodeError::new(&found, "lstat", &candidate)));
                    }
                };
                let parent = node_path::dirname(&candidate).to_owned();
                if exists || parent == candidate {
                    return Err(failed(&error));
                }
                candidate = parent;
            }
        }
    };
    let outside_root = !is_within(&real, &root);
    if outside_root && is_network_path(&real) {
        return Err(FileError::Escape {
            resolved_root: root,
            resolved: real,
        });
    }
    Ok(Target {
        shown: target.relative,
        real: (candidate == target.absolute).then_some(real),
        outside_root,
    })
}

fn absent(shown: &str) -> Value {
    json!({
        "relativePath": shown,
        "contents": "",
        "byteLength": 0,
        "truncated": false,
        "exists": false,
    })
}

/// A file opened for reading that cannot hang on a pipe without a writer.
pub(crate) fn open_without_blocking(path: &str) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(path)
}

/// `TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: truncated })`.
fn decode(mut bytes: &[u8], truncated: bool) -> Option<&str> {
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        bytes = rest;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        // A character the size limit split is dropped, not refused.
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

/// Blocks.
fn contents(request: &Request, target: &Target, real: &str) -> Result<Value, FileError> {
    let failed = |name: &'static str, error: &std::io::Error| {
        operation(name, real, real, &NodeError::new(error, name, real))
    };
    let file = match open_without_blocking(real) {
        Ok(file) => file,
        Err(error) if request.allow_missing && error.kind() == ErrorKind::NotFound => {
            return Ok(absent(&target.shown));
        }
        Err(error) => return Err(failed("open", &error)),
    };
    let found = file.metadata().map_err(|error| failed("stat", &error))?;
    if !found.is_file() {
        return Err(FileError::NotFile {
            resolved: real.to_owned(),
        });
    }
    let mut bytes = Vec::new();
    file.take(found.len().min(MAX_BYTES))
        .read_to_end(&mut bytes)
        .map_err(|error| failed("read", &error))?;
    let truncated = found.len() > MAX_BYTES;
    let binary = || FileError::Binary {
        resolved: real.to_owned(),
    };
    if bytes.contains(&0) {
        return Err(binary());
    }
    let text = decode(&bytes, truncated).ok_or_else(binary)?;
    let length = if truncated {
        found.len()
    } else {
        bytes.len() as u64
    };
    let mut answer = json!({
        "relativePath": target.shown,
        "contents": text,
        "byteLength": length,
        "truncated": truncated,
    });
    if target.outside_root {
        answer["readOnly"] = Value::Bool(true);
    }
    Ok(answer)
}

/// What `read_file` needs of the server.
#[derive(Clone)]
pub(crate) struct Reader {
    pub clock: Arc<dyn Clock>,
    pub home: String,
    pub internal: Internal,
    pub lanes: Arc<Semaphore>,
}

/// A thread that did not finish: it panicked or the server is stopping.
pub(crate) fn joined<T>(result: Result<T, tokio::task::JoinError>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

pub(crate) async fn read_file(reader: Reader, request: Request) -> Result<Value, FileError> {
    let home_path = request.path.starts_with("~/") || request.path.starts_with("~\\");
    let host = if home_path {
        expand_home(&request.path, &reader.home)
    } else {
        crate::host::to_host_path(reader.clock.as_ref(), &request.path).await
    };
    let internal = reader.internal.clone();
    let asked = request.clone();
    let found = tokio::task::spawn_blocking(move || {
        let target = resolve(&asked, &host, &internal.process_cwd)?;
        let internal_file = target
            .real
            .as_deref()
            .is_some_and(|real| internal.holds(real));
        if internal_file {
            return Err(FileError::OutsideRoot);
        }
        Ok(target)
    });
    let target = joined(found.await)?;
    let Some(real) = target.real.clone() else {
        return Ok(absent(&target.shown));
    };

    let lanes = Arc::clone(&reader.lanes);
    let at = real.clone();
    let read = async move {
        // The semaphore is never closed.
        let permit = lanes.acquire_owned().await;
        let work = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            contents(&request, &target, &real)
        });
        joined(work.await)
    };
    talia_prims::clock::timeout(reader.clock.as_ref(), TIMEOUT, read)
        .await
        .unwrap_or_else(|| {
            Err(FileError::Operation(Box::new(Failed {
                operation: "read",
                resolved: at.clone(),
                at,
                cause: defect("TimeoutError", "Operation timed out after '10s'", None),
            })))
        })
}
