//! `server.getNpmRelease` (`cloud/npmRelease.ts`): what upstream's package
//! calls a release, asked of the machine's `npm`, so that its configured
//! registry counts, and of the public registry where there is no `npm`.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use regex::Regex;
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_prims::{Clock, timeout};
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::http::client;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_OUTPUT: usize = 256 * 1024;
const CACHE_TTL: i64 = 60_000;
const CACHE_SIZE: usize = 32;

const VERSION: &str = r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?";

static VERSION_ONLY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!("^{VERSION}$")).ok());

fn is_version(text: &str) -> bool {
    VERSION_ONLY
        .as_ref()
        .is_some_and(|version| version.is_match(text))
}

/// A release named by its version or by a track. It goes into `npm`'s
/// arguments and a URL, so nothing else does.
fn is_spec(spec: &str) -> bool {
    spec.len() <= 64 && (matches!(spec, "latest" | "nightly") || is_version(spec))
}

fn failed(reason: &str) -> RpcError {
    RpcError::Fail(json!({"_tag": "ServerNpmReleaseError", "reason": reason}))
}

/// The release in what `npm view` or the registry printed.
fn to_release(spec: &str, text: &str) -> Result<Value, RpcError> {
    let invalid = || failed("npm returned invalid release metadata.");
    let decoded: Value = serde_json::from_str(text).map_err(|_| invalid())?;
    let manifest = match &decoded {
        Value::Array(all) if all.len() == 1 => &all[0],
        other => other,
    };
    let version = match &decoded {
        Value::String(version) => Some(version.as_str()),
        _ => manifest.get("version").and_then(Value::as_str),
    };
    let version = version
        .filter(|version| is_version(version))
        .filter(|version| matches!(spec, "latest" | "nightly") || *version == spec)
        .ok_or_else(invalid)?;
    let migration = manifest
        .pointer("/t3code/databaseMigration")
        .and_then(Value::as_f64)
        .filter(|number| number.fract() == 0.0);
    Ok(match migration {
        Some(migration) => {
            json!({"version": version, "databaseMigration": migration as i64})
        }
        None => json!({"version": version}),
    })
}

fn find_npm(path: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    std::env::split_paths(path)
        .map(|folder| folder.join("npm"))
        .find(|file| {
            std::fs::metadata(file)
                .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
        })
}

/// One release's answer, and until when it holds. Held while it is looked up,
/// so that it is looked up once.
type Held = Arc<tokio::sync::Mutex<Option<(i64, Value)>>>;

pub(crate) struct Releases {
    /// The `PATH` to find `npm` on.
    path: OsString,
    registry: String,
    held: Mutex<HashMap<String, Held>>,
    /// `npm` loads a package's whole history for each lookup.
    running: Semaphore,
}

impl Releases {
    pub(crate) fn new(path: OsString, registry: String) -> Self {
        Self {
            path,
            registry,
            held: Mutex::default(),
            running: Semaphore::new(2),
        }
    }

    fn held(&self, spec: &str) -> Held {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.len() >= CACHE_SIZE && !held.contains_key(spec) {
            held.clear();
        }
        Arc::clone(held.entry(spec.to_owned()).or_default())
    }

    pub(crate) async fn get(&self, clock: &dyn Clock, spec: &str) -> Result<Value, RpcError> {
        if !is_spec(spec) {
            return Err(failed("Invalid release version or track."));
        }
        let held = self.held(spec);
        let mut held = held.lock().await;
        if let Some((until, release)) = held.as_ref()
            && clock.now_millis() < *until
        {
            return Ok(release.clone());
        }
        let release = match find_npm(&self.path) {
            Some(npm) => self.ask_npm(clock, npm, spec).await?,
            None => self.ask_registry(clock, spec).await?,
        };
        *held = Some((clock.now_millis() + CACHE_TTL, release.clone()));
        Ok(release)
    }

    async fn ask_npm(
        &self,
        clock: &dyn Clock,
        npm: PathBuf,
        spec: &str,
    ) -> Result<Value, RpcError> {
        let incomplete = || failed("npm could not complete the lookup.");
        let _permit = self.running.acquire().await.map_err(|_| incomplete())?;
        let mut command = Command::new(npm);
        command
            .args(["view", "--global", "--json"])
            .arg(format!("t3@{spec}"))
            .args(["version", "t3code"])
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let run = async {
            let mut child = command.spawn()?;
            let mut output = Vec::new();
            if let Some(stdout) = child.stdout.take() {
                let limit = MAX_OUTPUT as u64 + 1;
                stdout.take(limit).read_to_end(&mut output).await?;
            }
            if output.len() > MAX_OUTPUT {
                return Ok(None);
            }
            Ok::<_, std::io::Error>(Some((child.wait().await?, output)))
        };
        let (status, output) = match timeout(clock, TIMEOUT, run).await {
            Some(Ok(Some(done))) => done,
            _ => return Err(incomplete()),
        };
        let output = String::from_utf8(output)
            .map_err(|_| failed("npm returned an incomplete response."))?;
        if !status.success() {
            let error: Value = serde_json::from_str(&output).unwrap_or_default();
            if error.pointer("/error/code").and_then(Value::as_str) == Some("E404") {
                return Ok(Value::Null);
            }
            tracing::info!(code = ?status.code(), "npm release lookup failed");
            return Err(failed("npm could not read release metadata."));
        }
        to_release(spec, &output)
    }

    async fn ask_registry(&self, clock: &dyn Clock, spec: &str) -> Result<Value, RpcError> {
        let unreachable =
            || failed("npm is not installed and the public npm registry could not be reached.");
        let request = hyper::Request::get(format!("{}/t3/{spec}", self.registry))
            .body(Full::default())
            .map_err(|_| unreachable())?;
        let client = client().ok_or_else(unreachable)?;
        let ask = async {
            let response = client.request(request).await.ok()?;
            let status = response.status();
            if status.as_u16() == 404 {
                return Some(None);
            }
            if !status.is_success() {
                return None;
            }
            let body = Limited::new(response.into_body(), MAX_OUTPUT);
            Some(Some(body.collect().await.ok()?.to_bytes()))
        };
        match timeout(clock, TIMEOUT, ask).await {
            Some(Some(None)) => Ok(Value::Null),
            Some(Some(Some(body))) => to_release(spec, &String::from_utf8_lossy(&body)),
            _ => Err(unreachable()),
        }
    }
}
