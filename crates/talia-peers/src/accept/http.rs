//! The routes an MCP client calls to sign in, and a link to ask for a pairing
//! code. Only a person's one-click approval takes a cookie.
//! Upstream: `auth/mcpOAuthHttp.ts`, `peer/http.ts`.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ORIGIN, PRAGMA};
use axum::http::request::Parts;
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use talia_app::{BodyDeadline, Registry};
use talia_auth::{LinkCode, LinkRefused, LinkedCaller};
use talia_contracts_rpc::{
    AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access, TrimmedNonEmptyString,
};
use talia_prims::DateTimeUtc;
use url::Url;

use super::{
    Accept, Approval, AuthorizationRequest, NotAuthorized, Refusal, TokenRequest, Urls, pages,
};
use crate::links::CLIENT_NAME_PREFIX;

/// Upstream takes 1 MiB. Nobody has shown a credential when a body is read
/// here, and what a linking environment sends is far below this.
const MAX_BODY: usize = 16 * 1024;
const MAX_CLIENT_LABEL: usize = 80;

pub(super) type Answer = Result<Response, Response>;

fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

pub(super) fn json_answer(status: StatusCode, body: &impl Serialize) -> Response {
    let Ok(body) = talia_json::to_string(body) else {
        return empty(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let kind = HeaderValue::from_static("application/json");
    response.headers_mut().insert(CONTENT_TYPE, kind);
    response
}

pub(super) fn not_stored(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

fn refused(refusal: &Refusal) -> Response {
    json_answer(StatusCode::BAD_REQUEST, refusal)
}

pub(super) fn not_approved(message: &str) -> Response {
    let body = json!({ "_tag": "AuthMcpApprovalError", "message": message });
    json_answer(StatusCode::BAD_REQUEST, &body)
}

fn header<'a>(parts: &'a Parts, name: &str) -> Option<&'a str> {
    parts
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
}

/// The origin a request names. Behind a proxy that speaks TLS it says so.
pub(super) fn urls(parts: &Parts) -> Urls {
    let https = header(parts, "x-forwarded-proto") == Some("https");
    let scheme = if https { "https" } else { "http" };
    let host = header(parts, "host").unwrap_or("localhost");
    let issuer = Url::parse(&format!("{scheme}://{host}/")).map_or_else(
        |_| "http://localhost".to_owned(),
        |url| url.origin().ascii_serialization(),
    );
    let resource = format!("{issuer}/mcp");
    Urls { issuer, resource }
}

async fn text(body: Body) -> Result<Vec<u8>, Response> {
    let bytes = to_bytes(body, MAX_BODY).await;
    bytes
        .map(Vec::from)
        .map_err(|_| empty(StatusCode::PAYLOAD_TOO_LARGE))
}

/// The body, if it says it is of this type. JSON needs no word about it.
async fn typed(parts: &Parts, body: Body, wanted: &str) -> Result<Vec<u8>, Response> {
    let given = header(parts, "content-type").unwrap_or("application/json");
    let given = given.split(';').next().unwrap_or_default().trim();
    if !given.eq_ignore_ascii_case(wanted) {
        let text = format!("Unsupported content-type: {}", given.to_ascii_lowercase());
        let mut response = Response::new(Body::from(text));
        *response.status_mut() = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        let kind = HeaderValue::from_static("text/plain");
        response.headers_mut().insert(CONTENT_TYPE, kind);
        return Err(response);
    }
    text(body).await
}

pub(super) async fn read_json<T: for<'de> Deserialize<'de>>(
    parts: &Parts,
    body: Body,
) -> Result<T, Response> {
    let bytes = typed(parts, body, "application/json").await?;
    let malformed = || empty(StatusCode::BAD_REQUEST);
    // Into an object first: serde would take an array for a struct too.
    let object: Map<String, Value> = talia_json::from_slice(&bytes).map_err(|_| malformed())?;
    T::deserialize(Value::Object(object)).map_err(|_| malformed())
}

async fn read_form<T: for<'de> Deserialize<'de>>(parts: &Parts, body: Body) -> Result<T, Response> {
    let bytes = typed(parts, body, "application/x-www-form-urlencoded").await?;
    let mut fields = Map::new();
    for (name, value) in url::form_urlencoded::parse(&bytes) {
        // A key given twice is a list, which no field takes.
        fields
            .entry(name)
            .and_modify(|value| *value = Value::Array(Vec::new()))
            .or_insert(Value::String(value.into_owned()));
    }
    T::deserialize(Value::Object(fields)).map_err(|_| empty(StatusCode::BAD_REQUEST))
}

#[derive(Deserialize)]
struct Registration {
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Option<Vec<String>>,
    #[serde(default)]
    software_id: Option<String>,
}

async fn register(accept: Arc<Accept>, _: Parts, body: Body) -> Answer {
    let bytes = text(body).await?;
    let invalid = |why: &str| {
        refused(&Refusal {
            error: "invalid_client_metadata",
            error_description: format!("Invalid client metadata{why}"),
        })
    };
    let given: Value =
        talia_json::from_slice(&bytes).map_err(|_| invalid(": Expected a valid JSON string"))?;
    if !given.is_object() {
        return Err(invalid(": Expected object"));
    }
    let registration = Registration::deserialize(given).map_err(|_| invalid("."))?;
    let client = accept
        .register(
            registration.client_name.as_deref(),
            registration.redirect_uris.unwrap_or_default(),
            registration.software_id.as_deref(),
        )
        .map_err(|refusal| refused(&refusal))?;
    Ok(not_stored(json_answer(
        StatusCode::CREATED,
        &json!({
            "client_id": client.client_id,
            "client_name": client.name,
            "redirect_uris": client.redirect_uris,
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }),
    )))
}

#[derive(Deserialize)]
struct DecisionRequest {
    authorization: AuthorizationRequest,
    decision: Decision,
}

/// No `Debug`: it holds the code.
#[derive(Deserialize)]
#[serde(tag = "_tag")]
enum Decision {
    #[serde(rename = "deny")]
    Deny,
    #[serde(rename = "pairing-code")]
    PairingCode {
        access: Access,
        code: TrimmedNonEmptyString,
    },
    /// With one click in a browser that is signed in here.
    #[serde(rename = "browser-session")]
    BrowserSession {
        access: Access,
        #[serde(rename = "csrfToken")]
        csrf_token: String,
    },
}

async fn decision(accept: Arc<Accept>, parts: Parts, body: Body) -> Answer {
    // Vouches for a person who is signed in, before their body is waited for.
    // Whether they may approve is looked at with what they decided.
    let _ = accept.sessions.get().approver(&parts).await;
    let request: DecisionRequest = read_json(&parts, body).await?;
    let to = |url: String| json_answer(StatusCode::OK, &json!({ "redirectTo": url }));
    let authorization = match accept.asked(&parts, urls(&parts), request.authorization) {
        Ok(authorization) => authorization,
        Err(NotAuthorized::Page(message)) => return Err(not_approved(&message)),
        Err(NotAuthorized::Redirect(url)) => return Ok(to(url)),
    };
    let approved = match request.decision {
        Decision::Deny => Ok(accept.deny(&authorization)),
        Decision::PairingCode { access, code } => {
            let approval = Approval::Code {
                access,
                code: code.as_str(),
            };
            let approved = accept.approve(&parts, authorization, approval).await;
            if approved.is_err() {
                accept.refused_code(&parts);
            } else {
                // The code is spent: the answer has to arrive.
                BodyDeadline::vouch_for(&parts.extensions);
            }
            approved
        }
        Decision::BrowserSession { access, csrf_token } => {
            let approval = Approval::Session {
                access,
                csrf: &csrf_token,
            };
            accept.approve(&parts, authorization, approval).await
        }
    };
    Ok(not_stored(match approved {
        Ok(url) => to(url),
        Err(message) => not_approved(&message),
    }))
}

async fn token(accept: Arc<Accept>, parts: Parts, body: Body) -> Answer {
    let request: TokenRequest = read_form(&parts, body).await?;
    let answer = accept.exchange(&parts, &urls(&parts), request).await;
    Ok(not_stored(match answer {
        Ok(token) => {
            BodyDeadline::vouch_for(&parts.extensions);
            json_answer(StatusCode::OK, &token)
        }
        Err(refusal) => refused(&refusal),
    }))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RevokeRequest {
    token: Option<String>,
}

/// The holder of a token ends its session. A token that is none is no error.
async fn revoke(accept: Arc<Accept>, parts: Parts, body: Body) -> Answer {
    let request: RevokeRequest = read_form(&parts, body).await?;
    if let Some(token) = request.token {
        let revoked = accept.sessions.get().revoke(&token).await;
        if revoked == Err(LinkRefused::Internal) {
            return Err(empty(StatusCode::INTERNAL_SERVER_ERROR));
        }
    }
    Ok(not_stored(empty(StatusCode::OK)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingRequest {
    scopes: Vec<Scope>,
    client_label: TrimmedNonEmptyString,
    #[serde(default)]
    link: Option<LinkRequest>,
}

#[derive(Deserialize)]
struct LinkRequest {
    access: Access,
}

/// No `Debug`: it holds the code.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Minted {
    credential: String,
    expires_at: DateTimeUtc,
}

fn problem(status: StatusCode, tag: &str, message: &str) -> Response {
    json_answer(status, &json!({ "_tag": tag, "message": message }))
}

fn forbidden(message: &str) -> Response {
    let tag = "EnvironmentHttpForbiddenError";
    problem(StatusCode::FORBIDDEN, tag, message)
}

fn internal(message: &str) -> Response {
    let tag = "EnvironmentHttpInternalServerError";
    problem(StatusCode::INTERNAL_SERVER_ERROR, tag, message)
}

/// Makes a code for a client of the environment that links here, or for a link
/// of a third one. Only a full-access link may ask: its agents already run as
/// the user of this machine and could make one themselves.
async fn client_pairing(accept: Arc<Accept>, parts: Parts, body: Body) -> Answer {
    // A body that cannot be read is answered first, as upstream does; the
    // link's body is waited for longer than a stranger's.
    let client = linked(&accept, &parts).await;
    let request: PairingRequest = read_json(&parts, body).await?;
    let minted = match client {
        Ok(client) => mint(&accept, client, request).await,
        Err(refusal) => Err(refusal),
    };
    Ok(not_stored(match minted {
        Ok(code) => json_answer(
            StatusCode::OK,
            &Minted {
                credential: code.credential,
                expires_at: code.expires_at,
            },
        ),
        Err(refusal) => refusal,
    }))
}

fn unauthorized() -> Response {
    problem(
        StatusCode::UNAUTHORIZED,
        "EnvironmentHttpUnauthorizedError",
        "Only a linked environment's session is accepted here.",
    )
}

/// The full-access link that asks.
async fn linked(accept: &Accept, parts: &Parts) -> Result<LinkedCaller, Response> {
    // No page of a browser holds a link's token.
    if parts.headers.contains_key(ORIGIN) {
        return Err(forbidden("This route does not accept browser requests."));
    }
    let sessions = accept.sessions.get();
    let client = sessions
        .authenticate_mcp(parts)
        .await
        .map_err(|refused| match refused {
            LinkRefused::Credential => unauthorized(),
            LinkRefused::Internal => internal("The session could not be checked."),
        })?;
    // An agent's token gets the same answer as a link that may do less.
    let caller = client.caller;
    if !client.linked || caller.access != Access::FullAccess {
        return Err(forbidden("Only a full-access link may pair a client here."));
    }
    Ok(caller)
}

async fn mint(
    accept: &Accept,
    caller: LinkedCaller,
    request: PairingRequest,
) -> Result<LinkCode, Response> {
    let sessions = accept.sessions.get();
    let via = caller
        .label
        .strip_prefix(CLIENT_NAME_PREFIX)
        .unwrap_or(&caller.label);
    let minted = match request.link {
        Some(link) => {
            let label = format!("Link · via {via}");
            sessions
                .link_code(&caller, link.access, &label)
                .await
                .map(Some)
        }
        None => {
            let client = request.client_label.as_str();
            let client: String = client.chars().take(MAX_CLIENT_LABEL).collect();
            let label = format!("{client} · via {via}");
            sessions.client_code(&caller, &request.scopes, &label).await
        }
    };
    match minted {
        Ok(Some(code)) => Ok(code),
        Ok(None) => Err(forbidden(
            "The client holds no access a pairing could carry.",
        )),
        Err(LinkRefused::Credential) => Err(unauthorized()),
        Err(LinkRefused::Internal) => Err(internal("The pairing could not be created.")),
    }
}

pub(crate) fn add_routes(app: &mut Registry, accept: &Arc<Accept>) {
    fn add<F, Fut>(app: &mut Registry, accept: &Arc<Accept>, method: Method, path: &str, handler: F)
    where
        F: Fn(Arc<Accept>, Parts, Body) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Answer> + Send + 'static,
    {
        let accept = Arc::clone(accept);
        let handler = move |request: Request| {
            let (parts, body) = request.into_parts();
            let answer = handler(Arc::clone(&accept), parts, body);
            async move { answer.await.unwrap_or_else(|refusal| refusal) }
        };
        let router = match method {
            Method::GET => get(handler),
            _ => post(handler),
        };
        app.http(method, path, router);
    }
    let (get, post) = (Method::GET, Method::POST);
    let resource = "/.well-known/oauth-protected-resource";
    add(
        app,
        accept,
        get.clone(),
        resource,
        pages::protected_resource,
    );
    add(
        app,
        accept,
        get.clone(),
        &format!("{resource}/mcp"),
        pages::protected_resource,
    );
    add(
        app,
        accept,
        get.clone(),
        "/.well-known/oauth-authorization-server",
        pages::authorization_server,
    );
    add(app, accept, get, "/oauth/mcp/authorize", pages::authorize);
    add(
        app,
        accept,
        post.clone(),
        "/oauth/mcp/approval",
        pages::approval,
    );
    add(app, accept, post.clone(), "/oauth/mcp/register", register);
    add(app, accept, post.clone(), "/oauth/mcp/decision", decision);
    add(app, accept, post.clone(), "/oauth/mcp/token", token);
    add(app, accept, post.clone(), "/oauth/mcp/revoke", revoke);
    add(
        app,
        accept,
        post,
        "/api/peer-link/client-pairing",
        client_pairing,
    );
}
