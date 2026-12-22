//! What points `agent-device` at a host's daemon (`AgentDeviceTarget.ts`): a
//! private config file per host, a session name per thread and device, and the
//! call that ends a session.

use std::io;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::directory;
use crate::error::{DeviceError, OperationReason, defect};
use crate::host::AgentRelease;
use crate::http::Http;

fn key(value: &str) -> String {
    let hash = Sha256::digest(value.as_bytes());
    hash.iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[allow(dead_code, reason = "the agents' tools write these")]
/// A stable file per host, so forwarded endpoints can change without
/// retargeting other commands. Hosts with a daemon per device get one each.
pub fn config_path(state_dir: &Path, host_id: &str, device_id: Option<&str>) -> PathBuf {
    let name = match device_id {
        None => key(host_id),
        Some(device) => key(&talia_json::stringify(&json!([host_id, device]))),
    };
    state_dir
        .join("device")
        .join("hosts")
        .join(format!("{name}.json"))
}

pub fn session_name(thread_id: &str, host_id: &str, device_id: &str) -> String {
    format!(
        "t3-{}",
        key(&talia_json::stringify(&json!([
            thread_id, host_id, device_id
        ])))
    )
}

#[allow(dead_code, reason = "the agents' tools write these")]
pub fn write_config(
    state_dir: &Path,
    file: &Path,
    base_url: &str,
    token: &str,
    daemon_state_dir: Option<&str>,
) -> io::Result<()> {
    let parent = file
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    directory::ensure(state_dir, parent)?;
    let mut content = json!({ "daemonBaseUrl": base_url, "daemonAuthToken": token });
    if let Some(dir) = daemon_state_dir {
        content["stateDir"] = json!(dir);
    }
    let content = talia_json::stringify(&content);
    if std::fs::read_to_string(file).is_ok_and(|old| old == content) {
        return Ok(());
    }
    let temp = tempfile::Builder::new()
        .prefix(".endpoint-")
        .tempdir_in(parent)?;
    let temporary = temp.path().join("config.tmp");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?
        .write_all(content.as_bytes())?;
    std::fs::rename(temporary, file)
}

/// Ends an agent-device session on a running daemon; an already released one
/// counts as ended.
pub struct DaemonRelease {
    pub http: Http,
    pub base_url: String,
    pub token: String,
}

#[async_trait]
impl AgentRelease for DaemonRelease {
    async fn release(&self, session: &str, _device_id: &str) -> Result<(), DeviceError> {
        let failed = |name: &str, message: &str| {
            DeviceError::operation(
                "close",
                OperationReason::RequestFailed,
                defect(name, message),
            )
        };
        let body = talia_json::stringify(&json!({
            "jsonrpc": "2.0",
            "id": session,
            "method": "agent_device.command",
            "params": { "command": "close", "session": session, "positionals": [], "flags": {} },
        }));
        let authorization = format!("Bearer {}", self.token);
        let url = format!("{}/rpc", self.base_url);
        let headers = [
            ("authorization", authorization.as_str()),
            ("content-type", "application/json"),
        ];
        let sent = self
            .http
            .send(Method::POST, &url, &headers, Some(body.into_bytes()));
        let reply = tokio::time::timeout(Duration::from_secs(15), sent)
            .await
            .map_err(|_| failed("TimeoutError", "Operation timed out"))?
            .map_err(|error| failed("HttpClientError", &error.0))?;
        // agent-device reports an already released session as HTTP 404.
        if reply.status != 404 && !reply.ok() {
            return Err(failed(
                "HttpClientError",
                &format!("StatusCode: non 2xx status code ({})", reply.status),
            ));
        }
        let value: Value = serde_json::from_slice(&reply.body)
            .map_err(|error| failed("HttpClientError", &format!("Decode: {error}")))?;
        let closed = value["result"]["ok"] == json!(true)
            || value["error"]["data"]["code"] == json!("SESSION_NOT_FOUND");
        if closed {
            Ok(())
        } else {
            Err(failed(
                "SchemaError",
                "Unexpected agent-device close result",
            ))
        }
    }
}
