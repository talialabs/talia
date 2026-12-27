//! The `/mcp` endpoint: who may ask, and MCP's HTTP transport in both protocol
//! versions (`McpHttpServer.ts` and Effect's `mcpRuntime.ts`). The order of the
//! checks is upstream's, since only the first that fails is answered.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header, request};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::BoxFuture;
use futures_util::{FutureExt as _, StreamExt as _, stream};
use http_body_util::LengthLimitError;
use serde_json::{Map, Value, json};
use talia_app::{BodyDeadline, Need, Want};
use talia_auth::LinkSessions;
use talia_kernel::{AgentFeedback, Env, SettingsReader};
use talia_milestones::Hub;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::caller::{Caller, FEEDBACK_COMMAND, Who};
use crate::client_input::{self, Ask, ClientInput, Requests};
use crate::credentials::Credentials;
use crate::events;
use crate::exposure::{Exposure, Loaded};
use crate::linked;
use crate::methods::{self, Methods, Protocol, VERSIONS};
use crate::rpc::{self, HEADER_MISMATCH, INVALID_PARAMS, RpcFailure};
use crate::sessions::{Post, Sessions};
use crate::tool::Tools;
use crate::webhooks::Webhooks;

/// Keeps proxies from closing a silent stream.
const KEEPALIVE: Duration = Duration::from_secs(15);
/// Upstream reads a request of any size.
const MAX_BODY: usize = 64 * 1024 * 1024;
const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";
const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_META: &str = "io.modelcontextprotocol/clientCapabilities";
const CANCELLED: &str = "notifications/cancelled";
const LIST_CHANGED: &str =
    r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed","params":{}}"#;

pub struct Endpoint {
    pub env: Need<Env>,
    pub settings: Want<dyn SettingsReader>,
    pub tools: Need<Tools>,
    pub credentials: Arc<Credentials>,
    pub feedback: Want<dyn AgentFeedback>,
    /// Lets linked environments and other signed-in clients in. Without it only
    /// agents here may call.
    pub links: Want<dyn LinkSessions>,
    pub sessions: Arc<Sessions>,
    pub loaded: Loaded,
    /// Tells the open subscriptions that somebody's list of tools changed.
    pub list_changed: broadcast::Sender<()>,
    pub server_version: &'static str,
    /// What `events/*` reads.
    pub hub: Want<Hub>,
    /// The webhook subscriptions of `events/subscribe`.
    pub webhooks: Arc<Webhooks>,
    /// Ends the open streams.
    pub stop: CancellationToken,
}

/// Marks a stream that watches the client's session itself.
#[derive(Clone)]
struct EndsItself;

/// An answer given before a method is run.
struct Refused(Box<Response>);

impl From<Response> for Refused {
    fn from(response: Response) -> Self {
        Self(Box::new(response))
    }
}

fn refuse(status: StatusCode, id: &Value, error: &RpcFailure) -> Refused {
    rpc::json(status, rpc::failure(id, error)).into()
}

fn bad_request(id: &Value, error: &RpcFailure) -> Refused {
    refuse(StatusCode::BAD_REQUEST, id, error)
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn session_header(headers: &HeaderMap) -> Option<&str> {
    text(headers, SESSION_HEADER).filter(|id| !id.is_empty())
}

fn version_header(headers: &HeaderMap) -> Option<&str> {
    text(headers, VERSION_HEADER).filter(|version| !version.is_empty())
}

fn is_supported(version: &str) -> bool {
    VERSIONS.contains(&version)
}

fn unsupported_version(version: &str) -> RpcFailure {
    let message = format!(
        "Unsupported protocol version '{version}'; supported versions: {}",
        VERSIONS.join(", ")
    );
    RpcFailure::new(rpc::UNSUPPORTED_PROTOCOL_VERSION, message)
        .with_data(json!({ "supported": VERSIONS, "requested": version }))
}

/// The token of an `Authorization: Bearer` header; empty without one.
fn bearer(headers: &HeaderMap) -> &str {
    let value = text(headers, "authorization").unwrap_or_default();
    match value.split_at_checked(7) {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer ") => token.trim(),
        _ => "",
    }
}

/// The origin the client reached the server at.
pub(crate) fn origin(headers: &HeaderMap) -> Option<String> {
    let host = text(headers, "host").filter(|host| !host.is_empty())?;
    let https = text(headers, "x-forwarded-proto").is_some_and(|proto| {
        let first = proto.split(',').next().unwrap_or_default();
        first.trim().eq_ignore_ascii_case("https")
    });
    let scheme = if https { "https" } else { "http" };
    Some(format!("{scheme}://{host}"))
}

/// Where a client learns to sign in is only told to one that has no token, or
/// one of the kind signed-in clients have.
fn unauthorized(headers: &HeaderMap, token: &str) -> Response {
    let mut challenge = Vec::new();
    if (token.is_empty() || token.contains('.'))
        && let Some(origin) = origin(headers)
    {
        challenge.push(format!(
            r#"resource_metadata="{origin}/.well-known/oauth-protected-resource/mcp""#
        ));
    }
    if !token.is_empty() {
        challenge.push(r#"error="invalid_token""#.to_owned());
    }
    let challenge = format!("Bearer {}", challenge.join(", "));
    let body = json!({
        "error": "invalid_mcp_credential",
        "message": "A valid talia MCP credential is required.",
    });
    let mut response = rpc::json(StatusCode::UNAUTHORIZED, talia_json::stringify(&body));
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(challenge) = HeaderValue::from_str(challenge.trim_end()) {
        headers.insert(header::WWW_AUTHENTICATE, challenge);
    }
    response
}

fn invalid_mode_limit() -> Response {
    let body = json!({
        "error": "invalid_mode_limit",
        "message": "T3-Mode-Limit must be <runtimeMode>/<interactionMode>, e.g. auto/default.",
    });
    let response = rpc::json(StatusCode::BAD_REQUEST, talia_json::stringify(&body));
    with_header(response, "cache-control", "no-store")
}

fn is_json(headers: &HeaderMap) -> bool {
    let value = text(headers, "content-type").unwrap_or_default();
    let media_type = value.split(';').next().unwrap_or_default();
    media_type.trim().eq_ignore_ascii_case("application/json")
}

/// Both types have to be named; a wildcard does not do.
fn accepts_both(headers: &HeaderMap) -> bool {
    let accept = text(headers, "accept").unwrap_or_default();
    let accepts = |wanted: &str| {
        accept.split(',').any(|entry| {
            let mut parts = entry.split(';').map(str::trim);
            parts
                .next()
                .is_some_and(|it| it.eq_ignore_ascii_case(wanted))
                && parts.all(|parameter| match parameter.split_once('=') {
                    Some((name, weight)) if name.trim().eq_ignore_ascii_case("q") => weight
                        .trim()
                        .parse::<f64>()
                        .is_ok_and(|weight| weight > 0.0 && weight <= 1.0),
                    _ => true,
                })
        })
    };
    accepts("application/json") && accepts("text/event-stream")
}

/// A header the client may have written as `=?base64?…?=`.
fn decoded(value: &str) -> Option<String> {
    let encoded = value
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="));
    match encoded {
        None => Some(value.to_owned()),
        Some(encoded) => String::from_utf8(STANDARD.decode(encoded).ok()?).ok(),
    }
}

/// One JSON-RPC message of a client.
struct Message {
    /// `None` for a notification.
    id: Option<Value>,
    /// `None` for a response to a request of the server.
    method: Option<String>,
    params: Value,
    /// The whole message, when it is a response.
    response: Value,
}

impl Message {
    fn read(body: &Value) -> Option<Self> {
        let body = body.as_object()?;
        if body.get("jsonrpc") != Some(&json!("2.0")) {
            return None;
        }
        let id = body.get("id").cloned();
        if id
            .as_ref()
            .is_some_and(|id| !id.is_string() && !id.is_number())
        {
            return None;
        }
        let method = match body.get("method") {
            Some(Value::String(method)) => Some(method.clone()),
            Some(_) => return None,
            None => {
                let answers = body.contains_key("result") != body.contains_key("error");
                if id.is_none() || !answers {
                    return None;
                }
                None
            }
        };
        let response = match method {
            None => Value::Object(body.clone()),
            Some(_) => Value::Null,
        };
        Some(Self {
            id,
            method,
            params: body.get("params").cloned().unwrap_or_default(),
            response,
        })
    }
}

/// Whether a client with these capabilities takes a form to put to a person: one
/// that names no mode does, one that names only URLs does not.
fn asks_people(capabilities: &Value) -> bool {
    let elicitation = &capabilities["elicitation"];
    elicitation.is_object()
        && (elicitation.get("form").is_some() || elicitation.get("url").is_none())
}

/// The checks of a stateless request's envelope.
fn check_stateless(headers: &HeaderMap, body: &Value, id: &Value) -> Result<(), Refused> {
    let mismatch = |message: &str| bad_request(id, &RpcFailure::new(HEADER_MISMATCH, message));
    let missing = |message: &str| bad_request(id, &RpcFailure::new(INVALID_PARAMS, message));
    let method = body["method"].as_str().unwrap_or_default();
    let Some(version) = version_header(headers) else {
        return Err(mismatch("MCP-Protocol-Version header is required"));
    };
    if method != CANCELLED || body.get("id").is_some() {
        let meta = &body["params"]["_meta"];
        let Some(named) = meta[VERSION_META].as_str() else {
            return Err(missing("Required request metadata is missing"));
        };
        if named != version {
            return Err(mismatch(
                "MCP-Protocol-Version header does not match request metadata",
            ));
        }
        if !meta[CAPABILITIES_META].is_object() {
            return Err(missing(
                "io.modelcontextprotocol/clientCapabilities request metadata is required",
            ));
        }
    }
    if version != Protocol::Stateless.version() {
        return Err(bad_request(id, &unsupported_version(version)));
    }
    if text(headers, "mcp-method") != Some(method) {
        return Err(mismatch("Mcp-Method header does not match request method"));
    }
    let params = &body["params"];
    let target = match method {
        "tools/call" | "prompts/get" => Some(&params["name"]),
        _ if method.starts_with("events/") && method != "events/list" => Some(&params["name"]),
        "resources/read" => Some(&params["uri"]),
        _ => None,
    };
    if let Some(target) = target {
        let named = text(headers, "mcp-name");
        let optional = matches!(method, "events/subscribe" | "events/unsubscribe");
        let matches = match named {
            None => optional,
            Some(named) => decoded(named).as_deref() == target.as_str(),
        };
        if !matches {
            return Err(mismatch(
                "Mcp-Name header does not match request parameters",
            ));
        }
    }
    Ok(())
}

fn with_header(mut response: Response, name: &'static str, value: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(value) {
        response.headers_mut().insert(name, value);
    }
    response
}

fn in_session(response: Response) -> Response {
    with_header(response, VERSION_HEADER, Protocol::Sessions.version())
}

/// A call of a session that is being answered.
type Run = Pin<Box<dyn Future<Output = (Result<String, RpcFailure>, bool)> + Send>>;

/// A call whose tool has asked its client for input. Dropping it, as when the
/// client goes, ends the call: a question nobody answers approves nothing.
struct Asking {
    run: Run,
    asks: mpsc::UnboundedReceiver<Ask>,
    post: Post,
    id: Value,
    /// A question still to be sent.
    next: Option<Ask>,
    /// The request that waits for the client's response.
    waits: Option<u64>,
}

impl Asking {
    fn stream(self) -> Response {
        let events = stream::unfold(Some(self), |call| async move {
            let mut call = call?;
            loop {
                if let Some(ask) = call.next.take() {
                    // A session that has just ended has nobody to ask.
                    let Some(id) = call.post.ask(ask.reply) else {
                        continue;
                    };
                    call.waits = Some(id);
                    let event = rpc::event(&client_input::request(id, &ask.params));
                    return Some((event, Some(call)));
                }
                tokio::select! {
                    biased;
                    () = call.post.cancelled.cancelled() => {
                        let id = call.waits?;
                        return Some((rpc::event(&client_input::withdrawn(id)), None));
                    }
                    (answer, changed) = &mut call.run => {
                        let mut events = String::new();
                        if changed {
                            events.push_str(&rpc::event(LIST_CHANGED));
                        }
                        let message = match answer {
                            Ok(result) => rpc::success(&call.id, &result),
                            Err(error) => rpc::failure(&call.id, &error),
                        };
                        events.push_str(&rpc::event(&message));
                        return Some((events, None));
                    }
                    Some(ask) = call.asks.recv() => call.next = Some(ask),
                }
            }
        });
        let body = Body::from_stream(events.map(Ok::<_, std::convert::Infallible>));
        rpc::with_type(StatusCode::OK, rpc::EVENT_STREAM, body)
    }
}

impl Endpoint {
    pub async fn handle(self: &Arc<Self>, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        let (caller, expires_at) = match self.caller(&parts).await {
            Err(Refused(response)) => return *response,
            Ok(caller) => caller,
        };
        let answer = self.transport(&parts, body, &caller).await;
        let answer = answer.unwrap_or_else(|Refused(response)| *response);
        let answer = match expires_at {
            // Using a link keeps it for longer, and the other side is told.
            Some(at) => with_header(answer, linked::EXPIRES_AT, &at),
            None => answer,
        };
        self.while_signed_in(answer, &caller)
    }

    /// Ends a stream when the session of the client it goes to is revoked or
    /// expires: who may read it was only checked once (`endWithSession`).
    fn while_signed_in(&self, response: Response, caller: &Caller) -> Response {
        let streams = text(response.headers(), "content-type") == Some(rpc::EVENT_STREAM)
            && response.extensions().get::<EndsItself>().is_none();
        let (true, Some(client), Some(links)) = (streams, caller.outside(), self.links.get())
        else {
            return response;
        };
        let (links, session) = (Arc::clone(links), client.session_id.clone());
        let ended = Box::pin(async move { links.ended(&session).await });
        response.map(|body| Body::from_stream(body.into_data_stream().take_until(ended)))
    }

    /// Who sends a request, and for a link when its session now ends.
    async fn caller(
        &self,
        parts: &request::Parts,
    ) -> Result<(Arc<Caller>, Option<String>), Refused> {
        let headers = &parts.headers;
        // A browser page is never a client; this ends DNS rebinding.
        if headers.contains_key(header::ORIGIN) {
            return Err(rpc::empty(StatusCode::FORBIDDEN).into());
        }
        let token = bearer(headers);
        let mut expires_at = None;
        let who = match self.credentials.registry().resolve(token) {
            Some(grant) => Who::Agent(grant),
            None => {
                let session = match self.links.get() {
                    Some(links) if !token.is_empty() => links.authenticate_mcp(parts).await.ok(),
                    _ => None,
                };
                let session = session.ok_or_else(|| unauthorized(headers, token))?;
                expires_at = session
                    .linked
                    .then(|| session.caller.expires_at.to_string());
                let client = linked::client(headers, session);
                Who::Outside(Arc::new(client.ok_or_else(invalid_mode_limit)?))
            }
        };
        let settings = self.settings.get().map(|reader| reader.current());
        let offered = self.feedback.get().is_some_and(|reports| reports.offered());
        // The command saves a person's report whatever agents are offered.
        let command = matches!(&who, Who::Outside(client) if client.label == FEEDBACK_COMMAND);
        let allowed = settings
            .as_ref()
            .is_some_and(|settings| settings.agent_feedback.mode.as_str() != "off");
        let caller = Arc::new(Caller {
            who,
            feedback_offered: offered,
            thread_groups: settings
                .as_ref()
                .is_some_and(|settings| settings.thread_groups_enabled),
            workflows: settings
                .as_ref()
                .is_some_and(|settings| settings.workflows_enabled),
            agent_feedback: match offered {
                true => allowed,
                false => command,
            },
            origin: origin(headers),
            exposure: Exposure::read(headers),
            // Told by the session or the request, which are read later.
            input: None,
        });
        BodyDeadline::vouch_for(&parts.extensions);
        Ok((caller, expires_at))
    }

    /// The session a request names, if it is one it may use.
    fn session<'a>(
        &self,
        headers: &'a HeaderMap,
        id: &Value,
        initializes: bool,
    ) -> Result<Option<&'a str>, Refused> {
        let session = session_header(headers);
        if session.is_some_and(|session| !self.sessions.exists(session)) {
            let error = RpcFailure::new(
                rpc::INVALID_REQUEST,
                "Unknown or expired MCP-Session-Id; send initialize without an MCP-Session-Id \
                 header to start a new session",
            );
            return Err(refuse(StatusCode::NOT_FOUND, id, &error));
        }
        if !initializes && let Some(version) = version_header(headers) {
            if !is_supported(version) {
                return Err(bad_request(id, &unsupported_version(version)));
            }
            let negotiated = Protocol::Sessions.version();
            if session.is_some() && version != negotiated {
                let message = format!(
                    "MCP-Protocol-Version header '{version}' does not match negotiated protocol \
                     version '{negotiated}'"
                );
                let error = RpcFailure::new(HEADER_MISMATCH, message);
                return Err(bad_request(id, &error));
            }
        }
        Ok(session)
    }

    async fn transport(
        self: &Arc<Self>,
        parts: &request::Parts,
        body: Body,
        caller: &Arc<Caller>,
    ) -> Result<Response, Refused> {
        let headers = &parts.headers;
        if parts.method == Method::DELETE {
            let Some(session) = self.session(headers, &Value::Null, false)? else {
                return Ok(rpc::empty(StatusCode::BAD_REQUEST));
            };
            // Whoever knows the id may end it, as upstream: it does not keep whose
            // session it is, and the id is random and only told to who began it.
            self.sessions.end(session);
            return Ok(rpc::empty(StatusCode::NO_CONTENT));
        }
        if parts.method != Method::POST {
            let response = rpc::empty(StatusCode::METHOD_NOT_ALLOWED);
            return Ok(with_header(response, "allow", "POST, DELETE"));
        }
        let body = axum::body::to_bytes(body, MAX_BODY).await;
        let body = body.map_err(|error| {
            rpc::empty(if error.into_inner().is::<LengthLimitError>() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            })
        })?;
        let body = talia_json::parse(&String::from_utf8_lossy(&body)).ok();
        let stateless_header = version_header(headers) == Some(Protocol::Stateless.version());

        // Upstream answers these before the transport, which would refuse them.
        let named = text(headers, "mcp-method").unwrap_or_default();
        if stateless_header
            && named.starts_with("notifications/")
            && named != CANCELLED
            && body.as_ref().is_some_and(|body| {
                body["jsonrpc"] == "2.0" && body["method"] == named && body.get("id").is_none()
            })
        {
            return Ok(rpc::empty(StatusCode::ACCEPTED));
        }

        let unnamed = &Value::Null;
        if !is_json(headers) {
            let message = "Content-Type must be application/json";
            let error = RpcFailure::new(rpc::INVALID_REQUEST, message);
            let status = StatusCode::UNSUPPORTED_MEDIA_TYPE;
            return Err(refuse(status, unnamed, &error));
        }
        if !accepts_both(headers) {
            let message = "Accept header must include both application/json and text/event-stream";
            let error = RpcFailure::new(rpc::INVALID_REQUEST, message);
            return Err(refuse(StatusCode::NOT_ACCEPTABLE, unnamed, &error));
        }
        let Some(body) = body else {
            if !stateless_header {
                if let Some(version) = version_header(headers).filter(|it| !is_supported(it)) {
                    return Err(bad_request(unnamed, &unsupported_version(version)));
                }
                self.session(headers, unnamed, false)?;
            }
            let error = RpcFailure::new(rpc::PARSE_ERROR, "Parse error").tagged("ParseError");
            return Err(refuse(StatusCode::OK, unnamed, &error));
        };
        if let Some(batch) = body.as_array() {
            if batch.is_empty() {
                let error = RpcFailure::invalid_request("Invalid Request");
                return Err(bad_request(unnamed, &error));
            }
            if !stateless_header {
                self.session(headers, unnamed, false)?;
            }
            let error = RpcFailure::invalid_request(
                "JSON-RPC batches are not supported; send each message in its own POST request",
            );
            return Err(bad_request(unnamed, &error));
        }

        let id = body.get("id").filter(|id| id.is_string() || id.is_number());
        let id = id.unwrap_or(unnamed);
        let initializes = body["method"] == "initialize";
        let stateless = body["params"]["_meta"].get(VERSION_META).is_some()
            || (!initializes && stateless_header);
        let session = if stateless {
            check_stateless(headers, &body, id)?;
            None
        } else {
            self.session(headers, id, initializes)?
        };
        let Some(message) = Message::read(&body) else {
            let error = RpcFailure::invalid_request("Invalid Request");
            return Err(refuse(StatusCode::OK, id, &error));
        };
        let requests = match &caller.who {
            Who::Agent(grant) => Some(Requests {
                credentials: Arc::clone(&self.credentials),
                thread: grant.thread_id.clone(),
                instance: grant.instance_id.clone(),
                ids: Arc::clone(&self.env.get().uuids),
            }),
            Who::Outside(_) => None,
        };
        let mut asks = None;
        let input = match session {
            Some(session) if self.sessions.asks_people(session) => {
                let (ask, asked) = mpsc::unbounded_channel();
                asks = Some(asked);
                Some(ClientInput::session(ask, requests))
            }
            Some(_) => None,
            None if stateless => {
                let takes_forms = asks_people(&body["params"]["_meta"][CAPABILITIES_META]);
                Some(ClientInput::sessionless(
                    takes_forms,
                    &message.params,
                    requests,
                ))
            }
            None => None,
        };
        let caller = &match input {
            Some(input) => Arc::new(Caller {
                input: Some(Arc::new(input)),
                ..Caller::clone(caller)
            }),
            None => Arc::clone(caller),
        };
        if stateless {
            return self.stateless(message, caller).await;
        }
        match session {
            Some(_) if initializes => Err(bad_request(
                id,
                &RpcFailure::invalid_request(
                    "initialize must not include an MCP-Session-Id header",
                ),
            )),
            None if initializes => Ok(self.initialize(&message, &caller)),
            None => Err(bad_request(
                id,
                &RpcFailure::invalid_request(
                    "MCP-Session-Id header is required; send initialize to start a session",
                ),
            )),
            Some(session) => Ok(self.in_session(session, message, caller, asks).await),
        }
    }

    fn initialize(&self, message: &Message, caller: &Caller) -> Response {
        let result = methods::initialize(&message.params, self.server_version, caller);
        let response = match (&message.id, &result) {
            (None, _) => rpc::json(StatusCode::ACCEPTED, String::new()),
            (Some(id), Ok(result)) => rpc::json(StatusCode::OK, rpc::success(id, result)),
            (Some(id), Err(error)) => rpc::json(StatusCode::OK, rpc::failure(id, error)),
        };
        if result.is_err() {
            return response;
        }
        let session = self.env.get().uuids.v4();
        self.sessions.add(
            session.clone(),
            asks_people(&message.params["capabilities"]),
        );
        in_session(with_header(response, SESSION_HEADER, &session))
    }

    fn methods<'a>(&'a self, protocol: Protocol, caller: &'a Arc<Caller>) -> Methods<'a> {
        Methods {
            protocol,
            tools: self.tools.get(),
            caller,
            loaded: &self.loaded,
            sessions: self.credentials.sessions(),
            list_changed: AtomicBool::new(false),
            server_version: self.server_version,
            hub: self.hub.get(),
        }
    }

    /// `true` when the answer has to say first that the caller's tools changed.
    fn announce(&self, methods: &Methods<'_>) -> bool {
        let changed = methods.list_changed.load(Ordering::Relaxed);
        if changed {
            // An error means that nobody listens.
            let _listening = self.list_changed.send(());
        }
        changed
    }

    async fn in_session(
        self: &Arc<Self>,
        session: &str,
        message: Message,
        caller: &Arc<Caller>,
        mut asks: Option<mpsc::UnboundedReceiver<Ask>>,
    ) -> Response {
        let Message {
            id,
            method,
            params,
            response,
        } = message;
        let Some(method) = method else {
            if let Some(id) = &id {
                self.sessions.replied(session, id, response);
            }
            return rpc::json(StatusCode::ACCEPTED, String::new());
        };
        let Some(post) = self.sessions.post(session, id.as_ref()) else {
            return rpc::empty(StatusCode::NOT_FOUND);
        };
        if id.is_none() && method == CANCELLED {
            self.sessions.cancel(session, &params["requestId"]);
        }
        let (endpoint, caller) = (Arc::clone(self), Arc::clone(caller));
        // The answer, and whether to say first that the caller's tools changed.
        let mut run: Run = Box::pin(async move {
            let methods = endpoint.methods(Protocol::Sessions, &caller);
            let answer = methods.answer(&method, &params).await;
            let changed = answer.is_ok() && endpoint.announce(&methods);
            (answer, changed)
        });
        let asked = async {
            match &mut asks {
                Some(asks) => asks.recv().await,
                None => std::future::pending().await,
            }
        };
        let answer = tokio::select! {
            biased;
            () = post.cancelled.cancelled() => None,
            answer = &mut run => Some(answer),
            // The tool asks its client: the response becomes a stream that
            // carries the question, then the result.
            Some(ask) = asked => match (&id, asks) {
                (Some(id), Some(asks)) => {
                    let id = id.clone();
                    let call = Asking { run, asks, post, id, next: Some(ask), waits: None };
                    return in_session(call.stream());
                }
                // A notification has nothing to answer.
                _ => None,
            },
        };
        let response = match (id, answer) {
            (None, _) => rpc::json(StatusCode::ACCEPTED, String::new()),
            (Some(_), None) => rpc::events(&[]),
            (Some(id), Some((Ok(result), true))) => {
                rpc::events(&[LIST_CHANGED.to_owned(), rpc::success(&id, &result)])
            }
            (Some(id), Some((Ok(result), false))) => {
                rpc::json(StatusCode::OK, rpc::success(&id, &result))
            }
            (Some(id), Some((Err(error), _))) => {
                rpc::json(StatusCode::OK, rpc::failure(&id, &error))
            }
        };
        if !self.sessions.exists(session) {
            return rpc::empty(StatusCode::NOT_FOUND);
        }
        in_session(response)
    }

    async fn stateless(&self, message: Message, caller: &Arc<Caller>) -> Result<Response, Refused> {
        let method = message.method.as_deref().unwrap_or_default();
        let Some(id) = message.id.clone() else {
            // A cancellation ends the connection it is about, so one that comes
            // on its own is about nothing.
            return Ok(rpc::empty(if method == CANCELLED {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::ACCEPTED
            }));
        };
        if !methods::is_stateless_method(method) {
            let error = RpcFailure::method_not_found(method).tagged("MethodNotFound");
            return Err(refuse(StatusCode::NOT_FOUND, &id, &error));
        }
        if method == "subscriptions/listen" {
            return Ok(self.listen(&id, &message.params));
        }
        if method == "events/stream" {
            return Ok(self.events_stream(caller, &id, &message.params));
        }
        let methods = self.methods(Protocol::Stateless, caller);
        let answer = match method {
            "events/subscribe" => {
                let subscribed = events::subscribe(
                    self.hub.get(),
                    &self.webhooks,
                    caller,
                    &message.params,
                    &self.env.get().clock,
                    self.ended(caller),
                );
                let subscribed = subscribed.await;
                subscribed.map(|result| format!("{{{},{result}}}", methods.complete()))
            }
            "events/unsubscribe" => {
                let hub = self.hub.get();
                events::unsubscribe(hub, &self.webhooks, caller, &message.params)
                    .map(|()| format!("{{{}}}", methods.complete()))
            }
            _ => methods.answer(method, &message.params).await,
        };
        self.announce(&methods);
        Ok(match answer {
            Ok(result) => rpc::json(StatusCode::OK, rpc::success(&id, &result)),
            Err(error) => {
                let status = match error.code {
                    rpc::METHOD_NOT_FOUND => StatusCode::NOT_FOUND,
                    _ => StatusCode::OK,
                };
                rpc::json(status, rpc::failure(&id, &error))
            }
        })
    }

    /// Ends when the session of a signed-in client does.
    fn ended(&self, caller: &Caller) -> BoxFuture<'static, ()> {
        match (caller.outside(), self.links.get()) {
            (Some(client), Some(links)) => {
                let (links, session) = (Arc::clone(links), client.session_id.clone());
                async move { links.ended(&session).await }.boxed()
            }
            _ => std::future::pending().boxed(),
        }
    }

    /// `events/stream` ends itself when the client's session does, so that it
    /// can say so first.
    fn events_stream(&self, caller: &Caller, id: &Value, params: &Value) -> Response {
        let revoked = self.ended(caller);
        let around = events::Surroundings {
            clock: Arc::clone(&self.env.get().clock),
            stop: self.stop.clone(),
            revoked,
            server_info: methods::server_info(self.server_version, caller),
            keepalive: KEEPALIVE,
        };
        let mut response = events::stream(self.hub.get(), caller, id, params, around);
        response.extensions_mut().insert(EndsItself);
        response
    }

    /// `subscriptions/listen`: a stream that stays open and says when somebody's
    /// list of tools changed.
    fn listen(&self, id: &Value, params: &Value) -> Response {
        let wanted = &params["notifications"];
        let flag = |name: &str| match wanted.get(name) {
            None => Some(false),
            Some(value) => value.as_bool(),
        };
        let tools = flag("toolsListChanged");
        let uris = match wanted.get("resourceSubscriptions") {
            None => true,
            Some(Value::Array(uris)) => uris.iter().all(Value::is_string),
            Some(_) => false,
        };
        let well_formed = wanted.is_object()
            && uris
            && flag("promptsListChanged").is_some()
            && flag("resourcesListChanged").is_some();
        let Some(tools) = tools.filter(|_| well_formed) else {
            return rpc::events(&[rpc::failure(id, &RpcFailure::invalid_params())]);
        };
        let mut honored = Map::new();
        if tools {
            honored.insert("toolsListChanged".to_owned(), Value::Bool(true));
        }
        let acknowledged = json!({
            "jsonrpc": "2.0",
            "method": "notifications/subscriptions/acknowledged",
            "params": {
                "_meta": { "io.modelcontextprotocol/subscriptionId": id },
                "notifications": honored,
            },
        });
        let first = rpc::event(&talia_json::stringify(&acknowledged));
        let clock = Arc::clone(&self.env.get().clock);
        let silence = stream::unfold(clock, |clock| async move {
            clock.sleep(KEEPALIVE).await;
            Some((": keepalive\n\n".to_owned(), clock))
        });
        let changed = json!({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed",
            "params": { "_meta": { "io.modelcontextprotocol/subscriptionId": id } },
        });
        let changed = rpc::event(&talia_json::stringify(&changed));
        let listening = tools.then(|| self.list_changed.subscribe());
        let changes = stream::unfold(listening, move |listening| {
            let changed = changed.clone();
            async move {
                let mut listening = listening?;
                match listening.recv().await {
                    Err(RecvError::Closed) => None,
                    Ok(()) | Err(RecvError::Lagged(_)) => Some((changed, Some(listening))),
                }
            }
        });
        let events = stream::once(async { first }).chain(stream::select(silence, changes));
        let events = events.take_until(self.stop.clone().cancelled_owned());
        let body = Body::from_stream(events.map(Ok::<_, std::convert::Infallible>));
        rpc::with_type(StatusCode::OK, rpc::EVENT_STREAM, body)
    }
}
