//! Persistent terminals go from a service to the one that replaces it
//! (`pty-handoff.ts` of `@opencode/client`): the old one gives a ticket, which
//! is kept beside the registration file and given to the new one.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::AUTHORIZATION;
use hyper::{Method, Request};
use serde_json::{Map, Value, json};
use talia_prims::timeout;
use tokio::io::AsyncWriteExt as _;

use super::client::{Info, REQUEST, Service};
use crate::process::Env;

const VARIABLE: &str = "OPENCODE_PTY_HANDOFF";
/// How long a record without a ticket holds.
const WITHOUT_TICKET: i64 = 30_000;

fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(ending);
    path.into()
}

struct Record {
    /// `id`, `pid` and `url` of the service it was taken from.
    source: Value,
    /// The ticket, `null` when there is none.
    handoff: Value,
    expires_at: f64,
}

fn is_ticket(value: &Value) -> bool {
    value["directory"].is_string()
        && value["instanceID"].is_string()
        && value["ticket"].is_string()
        && value["expiresAt"].as_f64().is_some_and(f64::is_finite)
}

async fn read(file: &Path) -> Option<Record> {
    let text = tokio::fs::read(beside(file, ".pty-handoff")).await.ok()?;
    let value: Value = serde_json::from_slice(&text).ok()?;
    let source = value.get("source")?;
    let handoff = value.get("handoff")?;
    source["pid"].as_f64()?;
    source["url"].as_str()?;
    if source.get("id").is_some_and(|id| !id.is_string()) {
        return None;
    }
    if !handoff.is_null() && !is_ticket(handoff) {
        return None;
    }
    Some(Record {
        source: source.clone(),
        handoff: handoff.clone(),
        expires_at: value["expiresAt"].as_f64().filter(|at| at.is_finite())?,
    })
}

/// Whether `source` is the service `other` names.
fn is_of(source: &Value, other: &Value) -> bool {
    source.get("id") == other.get("id")
        && source["pid"].as_f64() == other["pid"].as_f64()
        && source["url"] == other["url"]
}

fn source(info: &Info) -> Value {
    let mut source = Map::new();
    if let Some(id) = &info.id {
        source.insert("id".into(), id.as_str().into());
    }
    source.insert("pid".into(), info.pid.into());
    source.insert("url".into(), info.url.as_str().into());
    source.into()
}

impl Record {
    fn holds(&self, now: i64) -> bool {
        #[allow(clippy::cast_precision_loss)]
        let now = now as f64;
        self.expires_at > now
    }
}

/// One `POST` to the service; `None` when no answer came in time.
async fn post(service: &Service, info: &Info, path: &str) -> Option<(u16, Bytes)> {
    let url = url::Url::parse(&info.url).ok()?;
    let url = format!("{}{path}", url.as_str().trim_end_matches('/'));
    let mut request = Request::builder().method(Method::POST).uri(url);
    if let Some(authorization) = info.authorization() {
        request = request.header(AUTHORIZATION, authorization);
    }
    let request = request.body(Full::new(Bytes::new())).ok()?;
    let answer = timeout(&*service.clock, REQUEST, service.http.fetch(request)).await;
    answer.flatten().map(|(status, _, body)| (status, body))
}

/// The ticket the service gives, `null` when it has no terminals to give.
async fn ticket(service: &Service, info: &Info) -> Result<Value, String> {
    let answer = post(service, info, "/api/experimental/persistent-pty/handoff").await;
    let (status, body) = answer.ok_or("no answer")?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let mut body: Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    let handoff = body
        .as_object_mut()
        .and_then(|body| body.remove("handoff"))
        .ok_or("Invalid persistent terminal handoff response")?;
    #[allow(clippy::cast_precision_loss)]
    let now = service.clock.now_millis() as f64;
    let good = is_ticket(&handoff) && handoff["expiresAt"].as_f64().is_some_and(|at| at > now);
    if handoff.is_null() || good {
        return Ok(handoff);
    }
    Err("Invalid or expired persistent terminal handoff".into())
}

/// Before the service is stopped. One that cannot hand its terminals over is
/// told to end them.
pub(super) async fn prepare(service: &Service, info: &Info) -> Result<(), String> {
    let file = &service.file;
    let held = |record: Option<Record>| {
        record.is_some_and(|record| {
            record.holds(service.clock.now_millis()) && is_of(&record.source, &source(info))
        })
    };
    if held(read(file).await) {
        return Ok(());
    }
    let handoff = match ticket(service, info).await {
        Ok(handoff) => handoff,
        Err(error) => {
            // Another replacement got one meanwhile.
            if held(read(file).await) {
                return Ok(());
            }
            tracing::warn!(
                %error,
                "Background service cannot hand off persistent terminals; shutting them down before replacement"
            );
            post(service, info, "/api/experimental/persistent-pty/shutdown").await;
            Value::Null
        }
    };
    if let Err(error) = publish(service, info, handoff).await {
        tracing::warn!(%error, "Failed to publish persistent terminal handoff");
    }
    Ok(())
}

async fn publish(service: &Service, info: &Info, handoff: Value) -> std::io::Result<()> {
    let expires_at = match handoff.get("expiresAt") {
        Some(at) => at.clone(),
        None => (service.clock.now_millis() + WITHOUT_TICKET).into(),
    };
    let record = json!({ "source": source(info), "handoff": handoff, "expiresAt": expires_at });
    let random = service.uuids.v4();
    let temporary = beside(&service.file, &format!(".pty-handoff.{random}.tmp"));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .await?;
    let written = async {
        file.write_all(talia_json::stringify(&record).as_bytes())
            .await?;
        file.flush().await?;
        tokio::fs::rename(&temporary, beside(&service.file, ".pty-handoff")).await
    }
    .await;
    let _ = tokio::fs::remove_file(&temporary).await;
    written
}

/// What a service that is started gets: the ticket, while it holds and the
/// registration names no other service.
pub(super) async fn environment(service: &Service, env: &Env) -> Env {
    let record = read(&service.file).await;
    let current = tokio::fs::read(&service.file).await.ok();
    let current: Option<Value> = current.and_then(|text| serde_json::from_slice(&text).ok());
    let mut env = env.clone();
    env.remove(OsStr::new(VARIABLE));
    let handoff = record.filter(|record| {
        record.holds(service.clock.now_millis())
            && current.is_none_or(|current| is_of(&record.source, &current))
    });
    if let Some(record) = handoff
        && !record.handoff.is_null()
    {
        env.insert(
            VARIABLE.into(),
            talia_json::stringify(&record.handoff).into(),
        );
    }
    env
}

/// The record of another service than the ready one is of no use.
pub(super) async fn complete(file: &Path, info: &Info) -> Result<(), String> {
    match read(file).await {
        Some(record) if !is_of(&record.source, &source(info)) => clear(file).await,
        _ => Ok(()),
    }
}

pub(super) async fn clear(file: &Path) -> Result<(), String> {
    match tokio::fs::remove_file(beside(file, ".pty-handoff")).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}
