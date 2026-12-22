//! Calls the tools of a linked environment (`PeerMcpClient.ts`).
//!
//! Every call carries the modes of the agent it is made for, and the other
//! environment keeps to the narrower of those and the link's access.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use hyper::Method;
use hyper::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_json::utf16::to_well_formed;
use talia_kernel::AgentToolFailure;
use talia_model::{ProviderInteractionMode, RuntimeMode};
use talia_prims::js::encode_uri_component;

use crate::links::{CLIENT_NAME_PREFIX, Failure, PeerLinks, Reason, Resolved, probe_timeout};
use crate::threads::EXPIRES_AT;
use crate::transport::{Body, Reply, bearer, read_unless_silent};

/// The version both ends of a link speak.
const PROTOCOL: &str = "2025-06-18";
/// How long Node's `fetch` waits for an answer to begin, and then for more of
/// it. Without it a machine that lost power is waited for without end.
const FETCH_SILENCE: Duration = Duration::from_secs(300);
/// A title can be any length, headers cannot.
const TITLE_MAX: usize = 200;
const SESSION: HeaderName = HeaderName::from_static("mcp-session-id");
const VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");

const NOTHING_SENT: &str = "The call did not run there. Retry once in a moment; if it fails again, tell the user instead of retrying.";
const OUTCOME_UNKNOWN: &str = "The call may still have run there. Retry a read once. Do not repeat a send or launch unless reading there shows it did not arrive; if you cannot tell, tell the user the outcome is unknown.";
const NOT_ACCEPTED: &str = "The linked environment no longer accepts this link. It may have been revoked there; link it again.";
const LINKS_OFF_THERE: &str = "The linked environment has linked environments turned off, by its organization's policy or, on an older version, in its Settings → Labs.";

const CODES: [&str; 16] = [
    "capability_denied",
    "parent_not_active",
    "provider_unavailable",
    "model_unavailable",
    "runtime_mode_escalation_denied",
    "interaction_mode_escalation_denied",
    "task_not_found",
    "task_not_cancellable",
    "thread_not_found",
    "run_not_found",
    "thread_not_sendable",
    "thread_not_interruptible",
    "invalid_request",
    "orchestration_error",
    "thread_credential_required",
    "target_required",
];

pub(crate) fn failure(code: &'static str, message: impl Into<String>) -> AgentToolFailure {
    AgentToolFailure {
        code,
        message: message.into(),
    }
}

/// One call.
#[derive(Clone, Debug)]
pub(crate) struct Call<'a> {
    pub environment: &'a str,
    pub tool: &'a str,
    pub arguments: Map<String, Value>,
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
    /// The thread here it is made for, an `OrchestrationV2LinkedSender`.
    pub sender: Option<&'a Value>,
    /// Ends a wait when the open questions there are others than these.
    pub question_cursor: Option<&'a str>,
}

/// Why no tool answered.
enum Lost {
    Link(Failure),
    /// It answered the reachability check, then no session started.
    NoSession,
    /// The call left and no answer came.
    NoReply,
    /// A 5xx, mostly from a proxy in front of it.
    Gateway {
        status: u16,
        call_sent: bool,
    },
    Refused(AgentToolFailure),
}

impl From<Failure> for Lost {
    fn from(failure: Failure) -> Self {
        Self::Link(failure)
    }
}

impl Lost {
    fn error(message: impl Into<String>) -> Self {
        Self::Refused(failure("orchestration_error", message))
    }

    /// Kept with the link for the list. That it did not answer is not: the
    /// list asks again itself.
    fn lasting(&self) -> Option<&str> {
        match self {
            Self::Link(failure) if failure.reason != Reason::Unreachable => Some(&failure.message),
            Self::Refused(failure) => Some(&failure.message),
            _ => None,
        }
    }

    /// As the agent that asked hears it: whether the call can have run, and
    /// whether to try again.
    fn told(self) -> AgentToolFailure {
        let error = |message| failure("orchestration_error", message);
        match self {
            Self::Refused(failure) => failure,
            Self::Link(link) => match link.reason {
                Reason::Unreachable => error(format!(
                    "{} It may be offline or asleep, or its address may have changed, and the call did not run there. Retrying right away rarely helps: go on with other work and try again later, or tell the user it is unreachable.",
                    link.message
                )),
                Reason::UnknownLink => failure("invalid_request", link.message),
                Reason::Expired | Reason::Incompatible => {
                    failure("capability_denied", link.message)
                }
                _ => error(link.message),
            },
            Self::NoSession => error(format!(
                "The linked environment answered a reachability check, then did not start a session. It may be waking up or restarting. {NOTHING_SENT}"
            )),
            Self::NoReply => error(format!(
                "The connection to the linked environment dropped before its reply arrived. {OUTCOME_UNKNOWN}"
            )),
            Self::Gateway { status, call_sent } => {
                let next = if call_sent {
                    OUTCOME_UNKNOWN
                } else {
                    NOTHING_SENT
                };
                error(format!(
                    "The linked environment's address answered HTTP {status} instead of T3 Code. That is usually a tunnel or proxy in front of it reporting that T3 Code there is down, restarting, or took too long. {next}"
                ))
            }
        }
    }
}

#[derive(Deserialize)]
struct Answer {
    result: Option<CallResult>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    #[expect(dead_code, reason = "an answer without one is not understood")]
    code: f64,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallResult {
    content: Vec<Part>,
    is_error: Option<bool>,
}

#[derive(Deserialize)]
struct Part {
    #[expect(dead_code, reason = "an answer without one is not understood")]
    r#type: String,
    text: Option<String>,
}

/// JSON, or server-sent events that carry it.
fn answer_of(reply: &Reply) -> Option<Answer> {
    let kind = reply.headers.get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok());
    let text = String::from_utf8_lossy(&reply.body);
    if !kind.is_some_and(|kind| kind.contains("text/event-stream")) {
        return talia_json::from_str(&text).ok();
    }
    let data = text
        .split('\n')
        .filter_map(|line| line.strip_prefix("data:"));
    let data: String = data.map(talia_prims::js::trim).collect();
    talia_json::from_str(&data).ok()
}

/// A refusal keeps the code it was given there.
fn refusal(text: String) -> AgentToolFailure {
    let named = talia_json::parse(&text).ok().and_then(|refusal| {
        let code = refusal["code"].as_str()?;
        let code = CODES.into_iter().find(|known| *known == code)?;
        Some(failure(code, refusal["message"].as_str()?))
    });
    named.unwrap_or_else(|| {
        let message = if text.is_empty() {
            "The linked environment refused the call.".to_owned()
        } else {
            text
        };
        failure("orchestration_error", message)
    })
}

/// `encodeURIComponent` of a text that may hold half an emoji.
fn encoded(text: &str) -> String {
    encode_uri_component(&to_well_formed(text)).unwrap_or_default()
}

fn header(name: &'static str, value: &str) -> Option<(HeaderName, HeaderValue)> {
    Some((
        HeaderName::from_static(name),
        HeaderValue::from_str(value).ok()?,
    ))
}

/// See the module.
pub(crate) struct Client {
    pub(super) links: PeerLinks,
    /// One session per environment and address. A restart there forgets them.
    sessions: Mutex<HashMap<String, String>>,
}

impl Client {
    pub(crate) fn new(links: PeerLinks) -> Self {
        Self {
            links,
            sessions: Mutex::default(),
        }
    }

    fn known_session(&self, key: &str) -> Option<String> {
        let sessions = self.sessions.lock();
        let sessions = sessions.unwrap_or_else(PoisonError::into_inner);
        sessions.get(key).cloned()
    }

    /// `None` when no whole answer came.
    async fn post(&self, link: &Resolved, headers: &HeaderMap, body: Value) -> Option<Reply> {
        let mut all = bearer(&link.token)?;
        all.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        all.extend(headers.clone());
        let url = format!("{}/mcp", link.url);
        let transport = self.links.transport();
        let opened = transport.open(Method::POST, &url, all, Body::Json(body));
        let response = self.links.within(FETCH_SILENCE, opened).await?.ok()?;
        let clock = self.links.clock();
        let reply = read_unless_silent(response, clock, FETCH_SILENCE);
        reply.await.ok()
    }

    /// The other environment keeps a link that is used, and says until when.
    async fn note_expiry(&self, link: &Resolved, reply: &Reply) {
        let until = reply.headers.get(EXPIRES_AT);
        let until =
            until.and_then(|until| serde_json::from_value(until.to_str().ok()?.into()).ok());
        if let Some(until) = until
            && until != link.link.expires_at
        {
            let environment = link.link.environment_id.as_str();
            self.links.record_expiry(environment, until).await;
        }
    }

    async fn handshake(&self, link: &Resolved, limits: &HeaderMap) -> Result<String, Lost> {
        let hello = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "t3code-peer", "version": "1" },
            },
        });
        let reply = self.post(link, limits, hello).await;
        let reply = reply.ok_or(Lost::NoSession)?;
        let status = reply.status;
        let session = reply.headers.get(SESSION).cloned();
        let session = match (status, session) {
            (403, _) => return Err(Lost::error(LINKS_OFF_THERE)),
            (500.., _) => {
                let call_sent = false;
                return Err(Lost::Gateway { status, call_sent });
            }
            (401, _) => return Err(Lost::Refused(failure("capability_denied", NOT_ACCEPTED))),
            (200, Some(session)) => session,
            _ => {
                return Err(Lost::error(format!(
                    "The linked environment refused to start an MCP session (HTTP {status})."
                )));
            }
        };
        self.note_expiry(link, &reply).await;
        let mut headers = limits.clone();
        headers.insert(SESSION, session.clone());
        headers.insert(VERSION, HeaderValue::from_static(PROTOCOL));
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let reply = self.post(link, &headers, ready).await;
        let status = reply.ok_or(Lost::NoSession)?.status;
        if status >= 500 {
            let call_sent = false;
            return Err(Lost::Gateway { status, call_sent });
        }
        let session = session.to_str().map_err(|_| Lost::NoSession)?;
        Ok(session.to_owned())
    }

    /// Only the handshake as a whole is bounded: a call may wait for minutes.
    async fn open(&self, key: &str, link: &Resolved, limits: &HeaderMap) -> Result<String, Lost> {
        let handshake = self.handshake(link, limits);
        let session = self.links.within(probe_timeout(&link.url), handshake).await;
        let session = session.unwrap_or(Err(Lost::NoSession))?;
        let sessions = self.sessions.lock();
        let mut sessions = sessions.unwrap_or_else(PoisonError::into_inner);
        sessions.insert(key.to_owned(), session.clone());
        Ok(session)
    }

    /// What the tool answered; the inner error is its refusal.
    async fn run(&self, call: &Call<'_>) -> Result<Result<Value, AgentToolFailure>, Lost> {
        let link = self.links.resolve(call.environment).await?;
        let modes = format!(
            "{}/{}",
            call.runtime_mode.as_str(),
            call.interaction_mode.as_str()
        );
        let limits: HeaderMap = header("t3-mode-limit", &modes).into_iter().collect();
        let mut headers = limits.clone();
        if let Some(sender) = call.sender {
            let text = |key: &str| sender[key].as_str().unwrap_or_default();
            let title: String = text("title").chars().take(TITLE_MAX).collect();
            let parts = [text("environmentId"), text("threadId"), &title].map(encoded);
            headers.extend(header("t3-sender-thread", &parts.join("/")));
        }
        if let Some(cursor) = call.question_cursor {
            headers.extend(header("t3-question-cursor", cursor));
        }
        // The other side stored the name of when it was linked; this follows a rename.
        let label = self.links.own_label().await?;
        let label = encoded(&format!("{CLIENT_NAME_PREFIX}{label}"));
        headers.extend(header("t3-link-label", &label));
        headers.insert(VERSION, HeaderValue::from_static(PROTOCOL));

        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": call.tool, "arguments": call.arguments },
        });
        let once = async |session: &str| {
            let mut headers = headers.clone();
            headers.extend(header("mcp-session-id", session));
            let reply = self.post(&link, &headers, body.clone()).await;
            reply.ok_or(Lost::NoReply)
        };
        let key = format!("{} {}", call.environment, link.url);
        let session = match self.known_session(&key) {
            Some(session) => session,
            None => self.open(&key, &link, &limits).await?,
        };
        let mut reply = once(&session).await?;
        if reply.status == 404 {
            reply = once(&self.open(&key, &link, &limits).await?).await?;
        }
        match reply.status {
            200 => {}
            401 => return Err(Lost::Refused(failure("capability_denied", NOT_ACCEPTED))),
            403 => return Err(Lost::error(LINKS_OFF_THERE)),
            status @ 500.. => {
                let call_sent = true;
                return Err(Lost::Gateway { status, call_sent });
            }
            status => {
                return Err(Lost::error(format!(
                    "The linked environment answered HTTP {status}."
                )));
            }
        }
        self.note_expiry(&link, &reply).await;
        let answer = answer_of(&reply).ok_or_else(|| {
            Lost::error("The linked environment answered in an unexpected shape.")
        })?;
        if let Some(error) = answer.error {
            return Ok(Err(failure("invalid_request", error.message)));
        }
        let Some(result) = answer.result else {
            return Err(Lost::error("The linked environment returned no result."));
        };
        let text: String = { result.content.into_iter() }
            .filter_map(|part| part.text)
            .collect();
        if result.is_error == Some(true) {
            return Ok(Err(refusal(text)));
        }
        let result = talia_json::parse(&text).ok().filter(Value::is_object);
        result.map(Ok).ok_or_else(|| {
            Lost::error(
                "The linked environment's answer did not match this version. Update both environments.",
            )
        })
    }

    /// Runs a tool there and gives its result.
    pub(crate) async fn call(&self, call: Call<'_>) -> Result<Value, AgentToolFailure> {
        match self.run(&call).await {
            // A refusal is still an answer: the link works.
            Ok(answered) => {
                self.links.record_outcome(call.environment, None).await;
                answered
            }
            Err(lost) => {
                if let Some(message) = lost.lasting() {
                    let noted = self.links.record_outcome(call.environment, Some(message));
                    noted.await;
                }
                Err(lost.told())
            }
        }
    }
}
