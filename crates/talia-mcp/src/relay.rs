//! `/mcp/up/<name>` (`McpGatewayHttp.ts`): an agent's requests to a server it
//! is signed in to, sent on with the token added here and checked against the
//! settings as they are now. Nothing of a request or an answer is logged.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::response::Response;
use futures_util::{StreamExt as _, stream};
use http_body_util::{BodyDataStream, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    ACCEPT, ALLOW, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap,
    HeaderName, HeaderValue, ORIGIN, WWW_AUTHENTICATE,
};
use hyper::{Method, StatusCode};
use serde_json::{Value, json};
use talia_app::{BodyDeadline, Need, Refusals, Sender, Want};
use talia_contracts::McpServerTransport;
use talia_kernel::{Env, Reads, SettingsReader};
use talia_prims::{Clock, timeout};
use talia_provider::Secret;

use crate::credentials::Credentials;
use crate::gateway::{self, Gateway, Route};
use crate::outbound::{BODY_WAIT, Outbound};
use crate::registry::Grant;
use crate::sign_ins::McpSignIns;

const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const SESSION: &str = "mcp-session-id";

pub(crate) struct Relay {
    pub(crate) env: Need<Env>,
    pub(crate) gateway: Arc<Gateway>,
    pub(crate) credentials: Arc<Credentials>,
    pub(crate) reads: Need<dyn Reads>,
    pub(crate) settings: Want<dyn SettingsReader>,
    pub(crate) sign_ins: Want<dyn McpSignIns>,
    pub(crate) outbound: Outbound,
    /// Requests without a good credential, for the log.
    pub(crate) refusals: Refusals,
}

/// What an agent sent, as far as it goes on.
struct Sent {
    method: Method,
    headers: HeaderMap,
    body: Option<Bytes>,
    bearer: String,
}

fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

/// A refusal in JSON, never kept by anybody.
fn refuse(status: StatusCode, error: &str, message: &str) -> Response {
    let body: Value = json!({ "error": error, "message": message });
    let mut response = Response::new(Body::from(talia_json::stringify(&body)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn unreachable_server() -> Response {
    refuse(
        StatusCode::BAD_GATEWAY,
        "mcp_upstream_unreachable",
        "The MCP server couldn't be reached.",
    )
}

/// Runs `work` unless the route ends first; `None` when it did.
async fn while_routed<T>(route: &Route, work: impl Future<Output = T>) -> Option<T> {
    if !route.is_active() {
        return None;
    }
    tokio::select! {
        () = route.ended() => None,
        value = work => Some(value),
    }
}

/// Whether a request only says hello.
fn is_handshake(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body).is_ok_and(|message| {
        let method = message["method"].as_str();
        matches!(method, Some("initialize" | "server/discover"))
    })
}

fn forwarded(name: &HeaderName) -> bool {
    let name = name.as_str();
    matches!(name, "accept" | "content-type" | "last-event-id")
        || (name.starts_with("mcp-") && name != SESSION)
}

impl Relay {
    pub(crate) async fn handle(&self, request: Request) -> Response {
        if request.headers().contains_key(ORIGIN) {
            return empty(StatusCode::FORBIDDEN);
        }
        let path = request.uri().path();
        let name = path.strip_prefix(gateway::PATH_PREFIX).unwrap_or_default();
        if name.is_empty() || name.contains('/') {
            return empty(StatusCode::NOT_FOUND);
        }
        let name = name.to_owned();
        let method = request.method().clone();
        if ![Method::POST, Method::GET, Method::DELETE].contains(&method) {
            let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
            let allow = HeaderValue::from_static("GET, POST, DELETE");
            response.headers_mut().insert(ALLOW, allow);
            return response;
        }
        let header = request.headers().get(AUTHORIZATION);
        let bearer = (header.and_then(|header| header.to_str().ok()))
            .and_then(|header| header.strip_prefix("Bearer "))
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let Some(grant) = self.credentials.registry().resolve(&bearer) else {
            let from = Sender::of(request.headers(), request.extensions());
            let clock = &self.env.get().clock;
            self.refusals.note(clock, "no good credential", from);
            let mut response = refuse(
                StatusCode::UNAUTHORIZED,
                "invalid_mcp_credential",
                "A valid T3 Code MCP credential is required.",
            );
            let challenge = HeaderValue::from_static(r#"Bearer error="invalid_token""#);
            response.headers_mut().insert(WWW_AUTHENTICATE, challenge);
            return response;
        };
        BodyDeadline::vouch_for(request.extensions());
        let route = (self.gateway).upstream(&grant.thread_id, &grant.credential_id, &name);
        let route = match route {
            Some(route) if self.still_allowed(&grant, &route).await => route,
            _ => {
                tracing::warn!(thread_id = %grant.thread_id, server = %name, "the gateway has no route for a request");
                return empty(StatusCode::NOT_FOUND);
            }
        };
        let session = request.headers().get(SESSION).cloned();
        if let Some(session) = &session
            && !session.to_str().is_ok_and(|session| route.owns(session))
        {
            return empty(StatusCode::NOT_FOUND);
        }
        let headers = request.headers().clone();
        let mut body = None;
        if method == Method::POST {
            let declared = (headers.get(CONTENT_LENGTH))
                .and_then(|length| length.to_str().ok()?.parse::<usize>().ok());
            if declared.is_some_and(|length| length > MAX_REQUEST_BYTES) {
                return empty(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let Ok(read) = to_bytes(request.into_body(), MAX_REQUEST_BYTES).await else {
                return empty(StatusCode::PAYLOAD_TOO_LARGE);
            };
            body = Some(read);
        }
        let sent = Sent {
            method,
            headers,
            body,
            bearer,
        };
        let response = self.relay(&grant, &route, &name, &sent).await;
        response.unwrap_or_else(|| empty(StatusCode::NOT_FOUND))
    }

    /// Whether settings still give the thread this server.
    async fn still_allowed(&self, grant: &Grant, route: &Route) -> bool {
        let Some(reader) = self.settings.get() else {
            return false;
        };
        let thread = self.reads.get().find_thread(&grant.thread_id).await;
        let Ok(Some(thread)) = thread else {
            return false;
        };
        if thread.deleted_at.is_some() {
            return false;
        }
        let switches = thread.tool_overrides.as_ref().and_then(Option::as_ref);
        let project = thread.project_id.as_str();
        gateway::still_allows(&reader.current(), project, switches, &route.server)
    }

    /// Checked right before anything goes to the server: the credential still
    /// opens this session, the route still stands and settings still allow it.
    async fn authorized(&self, grant: &Grant, route: &Route, sent: &Sent) -> bool {
        let current = self.credentials.registry().resolve(&sent.bearer);
        current.is_some_and(|current| {
            current.credential_id == grant.credential_id && current.thread_id == grant.thread_id
        }) && route.is_active()
            && self.still_allowed(grant, route).await
    }

    /// `None` when the route ended on the way.
    async fn relay(
        &self,
        grant: &Grant,
        route: &Route,
        name: &str,
        sent: &Sent,
    ) -> Option<Response> {
        let sign_ins = self.sign_ins.get();
        let token = match sign_ins {
            Some(sign_ins) => {
                while_routed(route, sign_ins.access_token(&route.server, None)).await?
            }
            None => None,
        };
        let Some(mut token) = token else {
            return self.sign_in_required(grant, route, name, sent).await;
        };
        if !self.authorized(grant, route, sent).await {
            return None;
        }
        let Some(mut answer) = while_routed(route, self.send(route, sent, &token)).await? else {
            return Some(unreachable_server());
        };
        if answer.status() == StatusCode::UNAUTHORIZED
            && let Some(sign_ins) = sign_ins
        {
            let renewed = sign_ins.access_token(&route.server, Some(&token));
            let renewed = while_routed(route, renewed).await?;
            let Some(renewed) = renewed.filter(|it| it.reveal() != token.reveal()) else {
                return self.sign_in_required(grant, route, name, sent).await;
            };
            token = renewed;
            if !self.authorized(grant, route, sent).await {
                return None;
            }
            let Some(again) = while_routed(route, self.send(route, sent, &token)).await? else {
                return Some(unreachable_server());
            };
            answer = again;
            if answer.status() == StatusCode::UNAUTHORIZED {
                return self.sign_in_required(grant, route, name, sent).await;
            }
        }
        let status = answer.status();
        if status.is_redirection() {
            tracing::warn!(thread_id = %grant.thread_id, server = %name, "a routed server answered with a redirect");
            let message = format!("{name} answered with a redirect.");
            let refused = refuse(StatusCode::BAD_GATEWAY, "mcp_upstream_redirect", &message);
            return Some(refused);
        }
        if !route.is_active() {
            return None;
        }
        if status.is_success() {
            if let Some(issued) = answer
                .headers()
                .get(SESSION)
                .and_then(|it| it.to_str().ok())
            {
                route.claim(issued);
            }
            if let Some(sign_ins) = sign_ins {
                sign_ins.signed_in(&grant.thread_id, name).await;
            }
            let session = sent.headers.get(SESSION).and_then(|it| it.to_str().ok());
            if sent.method == Method::DELETE
                && let Some(session) = session
            {
                route.drop_session(session);
            }
        }
        Some(passed_on(route, &self.env.get().clock, answer))
    }

    /// The request as it goes to the server: the configured headers without
    /// their `Authorization`, the agent's protocol headers, and the token.
    async fn send(
        &self,
        route: &Route,
        sent: &Sent,
        token: &Secret,
    ) -> Option<hyper::Response<Incoming>> {
        let McpServerTransport::McpHttpTransport(http) = &route.server.transport else {
            return None;
        };
        let body = Full::new(sent.body.clone().unwrap_or_default());
        let mut request = hyper::Request::builder()
            .method(sent.method.clone())
            .uri(url::Url::parse(&http.url).ok()?.as_str())
            .body(body)
            .ok()?;
        let headers = request.headers_mut();
        for variable in &http.headers {
            let redacted = variable.value_redacted == Some(true) && variable.value.is_empty();
            let name = HeaderName::from_bytes(variable.name.as_bytes()).ok()?;
            if redacted || name == AUTHORIZATION {
                continue;
            }
            headers.insert(name, HeaderValue::from_str(&variable.value).ok()?);
        }
        for name in sent.headers.keys().filter(|name| forwarded(name)) {
            headers.remove(name);
            for value in sent.headers.get_all(name) {
                headers.append(name.clone(), value.clone());
            }
        }
        if let Some(session) = sent.headers.get(SESSION) {
            headers.insert(HeaderName::from_static(SESSION), session.clone());
        }
        let mut authorization =
            HeaderValue::from_str(&format!("Bearer {}", token.reveal())).ok()?;
        authorization.set_sensitive(true);
        headers.insert(AUTHORIZATION, authorization);
        if sent.body.is_some() && !headers.contains_key(CONTENT_TYPE) {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        if !headers.contains_key(ACCEPT) {
            headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        }
        self.outbound.send(request, &self.env.get().clock).await
    }

    async fn sign_in_required(
        &self,
        grant: &Grant,
        route: &Route,
        name: &str,
        sent: &Sent,
    ) -> Option<Response> {
        if let Some(sign_ins) = self.sign_ins.get() {
            let handshake = sent.body.as_deref().is_none_or(is_handshake);
            let noted = sign_ins.sign_in_required(&grant.thread_id, name, handshake);
            while_routed(route, noted).await?;
        }
        let message = format!("Sign in to {name} in T3 Code, then try again.");
        let refused = refuse(StatusCode::UNAUTHORIZED, "mcp_sign_in_required", &message);
        route.is_active().then_some(refused)
    }
}

/// The body as it comes, broken off when nothing comes for [`BODY_WAIT`].
fn unstalled(
    body: Incoming,
    clock: Arc<dyn Clock>,
) -> impl futures_util::Stream<Item = Result<Bytes, axum::BoxError>> + Send {
    stream::unfold(Some(BodyDataStream::new(body)), move |body| {
        let clock = Arc::clone(&clock);
        async move {
            let mut body = body?;
            match timeout(&*clock, BODY_WAIT, body.next()).await {
                Some(next) => Some((next?.map_err(Into::into), Some(body))),
                None => Some((Err("the server went quiet".into()), None)),
            }
        }
    })
}

/// The server's answer for the agent, cut off when the route ends.
fn passed_on(route: &Route, clock: &Arc<dyn Clock>, answer: hyper::Response<Incoming>) -> Response {
    let (parts, body) = answer.into_parts();
    let body = unstalled(body, Arc::clone(clock)).take_until(route.ended());
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = parts.status;
    let headers = response.headers_mut();
    let kept = HeaderValue::from_static("no-store, no-transform");
    headers.insert(CACHE_CONTROL, kept);
    for name in parts.headers.keys() {
        if name == CONTENT_TYPE || name.as_str().starts_with("mcp-") {
            for value in parts.headers.get_all(name) {
                headers.append(name.clone(), value.clone());
            }
        }
    }
    response
}
