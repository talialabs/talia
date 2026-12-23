//! `runAcpMcpStdioBridge`: each line of standard input is one JSON-RPC message,
//! posted as it is; what the endpoint answers is written out, a line each.
//! Schema decoding would reject other people's payloads, so there is none.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hyper::Method;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};

use crate::http::{Endpoint, Error, Payloads, SESSION, VERSION, header, version_of};

/// How this server is told to list its tools.
const EXPOSURE: &str = "t3-tool-exposure";
const CLAIM: &str = "io.modelcontextprotocol/protocolVersion";

pub struct Options {
    endpoint: Endpoint,
    exposure: Option<String>,
}

impl Options {
    /// `exposure` as [`crate::TOOL_EXPOSURE`] says it; any other word is none.
    pub fn new(endpoint: &str, authorization: &str, exposure: Option<&str>) -> Result<Self, Error> {
        let exposure = exposure
            .map(str::trim)
            .filter(|mode| matches!(*mode, "deferred" | "deferred-proxy"));
        Ok(Self {
            endpoint: Endpoint::new(endpoint, authorization)?,
            exposure: exposure.map(str::to_owned),
        })
    }
}

/// What the endpoint has said of the session.
#[derive(Default)]
struct Session {
    id: Option<String>,
    version: Option<String>,
    /// Counts `initialize`, so that an answer for an earlier session is not
    /// taken for the new one.
    generation: u64,
}

struct Relay {
    options: Options,
    session: Mutex<Session>,
    out: mpsc::UnboundedSender<String>,
}

/// The request names its protocol itself (MCP 2026-07-28) instead of
/// negotiating it with `initialize`.
fn claimed(message: &Value) -> Option<&str> {
    let version = message.get("params")?.get("_meta")?.get(CLAIM)?.as_str()?;
    (!version.is_empty()).then_some(version)
}

fn header_value(value: &str) -> String {
    let printable = value.bytes().all(|byte| (0x20..=0x7e).contains(&byte));
    let wrapped = value.starts_with("=?base64?") && value.ends_with("?=");
    if printable && value.trim() == value && !wrapped {
        return value.to_owned();
    }
    format!("=?base64?{}?=", STANDARD.encode(value.as_bytes()))
}

/// The 2026-07-28 transport wants `Mcp-Method`, and `Mcp-Name` for what has a
/// name.
fn routing(message: &Value) -> Vec<(&'static str, String)> {
    let Some(method) = message["method"].as_str() else {
        return Vec::new();
    };
    let mut headers = vec![("mcp-method", method.to_owned())];
    let key = match method {
        "resources/read" => "uri",
        "tools/call" | "prompts/get" => "name",
        _ => return headers,
    };
    if let Some(target) = message["params"][key].as_str() {
        headers.push(("mcp-name", header_value(target)));
    }
    headers
}

impl Relay {
    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, message: &Value) {
        let _ = self.out.send(talia_json::stringify(message));
    }

    fn fail(&self, id: &Value, message: &str, code: i64) {
        let error = json!({"code": code, "message": message});
        self.write(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
    }

    async fn forward(&self, line: String, message: &Value) {
        let id = message.get("id");
        if let Err(error) = self.exchange(line, message).await
            && let Some(id) = id
        {
            let text = format!("T3 Code MCP bridge request failed: {error}");
            self.fail(id, &text, -32603);
        }
    }

    async fn exchange(&self, line: String, message: &Value) -> Result<(), Error> {
        let (generation, headers) = {
            let mut session = self.session();
            // A new session; MCP refuses `initialize` with an earlier id.
            if message["method"] == "initialize" {
                session.generation += 1;
                session.id = None;
                session.version = None;
            }
            let version = claimed(message)
                .map(str::to_owned)
                .or_else(|| session.version.clone());
            let mut headers = routing(message);
            headers.extend(self.options.exposure.clone().map(|mode| (EXPOSURE, mode)));
            headers.extend(session.id.clone().map(|id| (SESSION, id)));
            headers.extend(version.map(|version| (VERSION, version)));
            (session.generation, headers)
        };
        let headers: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let response = self
            .options
            .endpoint
            .send(Method::POST, &headers, Some(line))
            .await?;
        {
            let mut session = self.session();
            if session.generation == generation
                && let Some(id) = header(&response, SESSION)
            {
                session.id = Some(id);
            }
        }
        if !response.status().is_success() {
            if let Some(id) = message.get("id") {
                let status = response.status().as_u16();
                let text = format!("T3 Code MCP endpoint responded with HTTP {status}.");
                self.fail(id, &text, -32603);
            }
            return Ok(());
        }
        let mut payloads = Payloads::of(response);
        while let Some(payload) = payloads.next().await? {
            let entries = match payload {
                Value::Array(entries) => entries,
                payload => vec![payload],
            };
            for entry in entries {
                if let Some(version) = version_of(&entry) {
                    let mut session = self.session();
                    if session.generation == generation {
                        session.version = Some(version.to_owned());
                    }
                }
                self.write(&entry);
            }
        }
        Ok(())
    }
}

/// Waits until the task that holds the other end is over.
async fn passed(barrier: Option<watch::Receiver<()>>) {
    if let Some(mut barrier) = barrier {
        while barrier.changed().await.is_ok() {}
    }
}

struct Dispatch {
    relay: Arc<Relay>,
    running: JoinSet<()>,
    /// Over when the last message of the handshake is answered; what follows
    /// waits for it. Calls run side by side after that.
    handshake: Option<watch::Receiver<()>>,
    /// The requests that a cancel ends by closing their HTTP request, as
    /// 2026-07-28 wants; the endpoint ignores the notification.
    sessionless: HashMap<String, AbortHandle>,
}

impl Dispatch {
    fn launch(
        &mut self,
        line: String,
        message: Value,
        after: Option<watch::Receiver<()>>,
    ) -> AbortHandle {
        let relay = Arc::clone(&self.relay);
        self.running.spawn(async move {
            passed(after).await;
            relay.forward(line, &message).await;
        })
    }

    fn line(&mut self, line: String) {
        if line.trim().is_empty() {
            return;
        }
        let Ok(message) = talia_json::parse(&line) else {
            self.relay.fail(&Value::Null, "Parse error", -32700);
            return;
        };
        if !message.is_object() && !message.is_array() {
            return;
        }
        let id = message.get("id");
        let answer = message.get("result").is_some() || message.get("error").is_some();
        if id.is_some() && answer {
            self.launch(line, message, None);
            return;
        }
        let method = message["method"].as_str().unwrap_or_default();
        if matches!(method, "initialize" | "notifications/initialized") {
            let after = self.handshake.take();
            let (over, barrier) = watch::channel(());
            let relay = Arc::clone(&self.relay);
            self.running.spawn(async move {
                passed(after).await;
                relay.forward(line, &message).await;
                drop(over);
            });
            self.handshake = Some(barrier);
            return;
        }
        if method == "notifications/cancelled"
            && let Some(target) = message["params"].get("requestId")
            && let Some(request) = self.sessionless.remove(&target.to_string())
            && !request.is_finished()
        {
            request.abort();
            return;
        }
        let key = claimed(&message).and(id).map(Value::to_string);
        let after = self.handshake.clone();
        let task = self.launch(line, message, after);
        if let Some(key) = key {
            self.sessionless.insert(key, task);
        }
    }
}

/// Relays until `input` ends and every request is answered, or until `output`
/// is broken: then what is still running is dropped.
pub async fn run<I, O>(options: Options, input: I, mut output: O)
where
    I: AsyncBufRead + Unpin,
    O: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut written) = mpsc::unbounded_channel::<String>();
    let mut writer = tokio::spawn(async move {
        while let Some(mut line) = written.recv().await {
            line.push('\n');
            if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
                break;
            }
        }
    });
    let relay = Arc::new(Relay {
        options,
        session: Mutex::default(),
        out,
    });
    let mut dispatch = Dispatch {
        relay,
        running: JoinSet::new(),
        handshake: None,
        sessionless: HashMap::new(),
    };
    let relaying = async {
        let mut lines = input.split(b'\n');
        while let Ok(Some(mut line)) = lines.next_segment().await {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            dispatch.line(String::from_utf8_lossy(&line).into_owned());
            // What is over is let go of.
            while dispatch.running.try_join_next().is_some() {}
            dispatch.sessionless.retain(|_, task| !task.is_finished());
        }
        while dispatch.running.join_next().await.is_some() {}
    };
    // The writer ends by itself only when nobody can be written to.
    let heard = tokio::select! {
        () = relaying => true,
        _ = &mut writer => false,
    };
    // The last sender of the writer's channel. A request that still runs, such
    // as an open stream, is aborted with its set.
    drop(dispatch);
    if heard {
        let _ = writer.await;
    }
}
