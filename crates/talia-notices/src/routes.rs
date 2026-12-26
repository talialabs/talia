//! The routes with which a page turns notices on for the device it runs on
//! (`docs/design/as-built/talia-connect.md`, "Notices on the phone").
//!
//! SECURITY: a device sees and changes what is its own and nothing else, and no
//! answer holds an address.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::routing::{MethodRouter, get, post};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use talia_app::{Need, Registry};
use talia_auth::{NoOwners, Owner, SessionCheck, SessionOwners};
use talia_connect::NoPushSignature;
use talia_contracts::AuthEnvironmentScope as Scope;

use crate::desk::{Desk, Not, Subscription};
use crate::feature::Shared;

const PATH: &str = "/api/connect/notices";
const JSON: &str = "application/json";
/// Four times what the longest address and its keys need.
const MOST: usize = 8 * 1024;

#[derive(Serialize)]
struct Refusal {
    reason: &'static str,
    message: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct State {
    public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    on: bool,
    only_when_needed: bool,
}

#[derive(Serialize)]
struct Done {
    ok: bool,
}

/// No `Debug`: it is all that is needed to call the phone.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Brought {
    public_key: String,
    address: String,
    keys: Keys,
    only_when_needed: bool,
}

#[derive(Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Looking {
    /// It has to be said, if only that nothing is open.
    #[serde(deserialize_with = "Option::deserialize")]
    thread_id: Option<String>,
}

/// A body that says nothing. Only a page of this server, or one that it allows,
/// can send JSON.
#[derive(Deserialize)]
struct Nothing {}

fn answer(status: StatusCode, body: &impl Serialize) -> Response {
    let body = talia_json::to_vec(body).unwrap_or_default();
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn refuse(status: StatusCode, reason: &'static str, message: &'static str) -> Response {
    answer(status, &Refusal { reason, message })
}

/// The `reason` a page goes by, and a sentence for the person.
fn said(not: Not) -> (StatusCode, &'static str, &'static str) {
    const AWAY: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
    const CONFLICT: StatusCode = StatusCode::CONFLICT;
    match not {
        Not::Service(NoPushSignature::NotLinked) => (
            CONFLICT,
            "notLinked",
            "This machine is in no account of Talia Connect.",
        ),
        Not::Service(NoPushSignature::NoKey) => (
            AWAY,
            "noKey",
            "Notices are not set up at Talia Connect yet.",
        ),
        Not::Service(NoPushSignature::Closed) => (AWAY, "closed", "Talia Connect is closed."),
        Not::Service(NoPushSignature::Away { .. }) => (
            AWAY,
            "serviceAway",
            "Talia Connect does not answer. Try again in a moment.",
        ),
        Not::OtherKey => (
            CONFLICT,
            "otherKey",
            "Talia Connect has another key by now. Turn notices on again.",
        ),
        Not::AddressRefused => (
            StatusCode::BAD_REQUEST,
            "addressRefused",
            "This is not the address of a browser's push service.",
        ),
        Not::TooMany => (
            CONFLICT,
            "tooMany",
            "This machine calls 20 devices already. Turn notices off on one of them.",
        ),
        Not::Off => (CONFLICT, "off", "Notices are off on this device."),
        Not::TooSoon => (
            StatusCode::TOO_MANY_REQUESTS,
            "tooSoon",
            "A test was sent a moment ago.",
        ),
        Not::Gone => (
            CONFLICT,
            "gone",
            "This device ended its notices. Turn them on again.",
        ),
        Not::PushServiceRefused => (
            AWAY,
            "pushServiceRefused",
            "The browser's push service did not take the notice.",
        ),
        Not::PushServiceAway => (
            AWAY,
            "pushServiceAway",
            "The browser's push service could not be reached.",
        ),
        Not::Unkept => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "unkept",
            "This machine could not write it down.",
        ),
    }
}

fn no(not: Not) -> Response {
    let (status, reason, message) = said(not);
    refuse(status, reason, message)
}

fn done(result: Result<(), Not>) -> Response {
    match result {
        Ok(()) => answer(StatusCode::OK, &Done { ok: true }),
        Err(not) => no(not),
    }
}

fn malformed() -> Response {
    let status = StatusCode::BAD_REQUEST;
    refuse(status, "malformed", "The request is not one of this route.")
}

/// What was sent, if it is JSON of this kind. The error of a wrong one is not
/// told: it can quote what was sent.
async fn read<T: DeserializeOwned>(request: Request) -> Result<T, Response> {
    let (parts, body) = request.into_parts();
    let kind = parts.headers.get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if !kind.eq_ignore_ascii_case(JSON) {
        let status = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        return Err(refuse(status, "malformed", "This route takes JSON."));
    }
    let body = axum::body::to_bytes(body, MOST).await;
    let body = body.map_err(|_| malformed())?;
    // An object first: serde takes a list for a struct too.
    let object: Map<String, Value> = serde_json::from_slice(&body).map_err(|_| malformed())?;
    serde_json::from_value(Value::Object(object)).map_err(|_| malformed())
}

/// Who may ask.
#[derive(Clone)]
pub(crate) struct Door {
    pub auth: Need<dyn SessionCheck>,
    pub owners: Need<dyn SessionOwners>,
    pub shared: Shared,
}

impl Door {
    /// The device that asks, if it may read threads. An agent or a linked server
    /// has no person who looks at it.
    async fn opens(&self, request: Request) -> Result<(Arc<Desk>, Owner, Request), Response> {
        let (parts, body) = request.into_parts();
        let auth = self.auth.get();
        let session = auth
            .authenticate_for(&parts, Scope::OrchestrationRead)
            .await?;
        let owner = self.owners.get().owner(&session.session_id).await;
        let owner = owner.map_err(|NoOwners| {
            let status = StatusCode::INTERNAL_SERVER_ERROR;
            refuse(
                status,
                "unread",
                "This machine could not look up the session.",
            )
        })?;
        let owner = owner.ok_or_else(|| {
            let message = "Only a device that a person uses can have notices.";
            refuse(StatusCode::FORBIDDEN, "notAllowed", message)
        })?;
        let desk = self.shared.get().ok_or_else(|| {
            let not = Not::Service(NoPushSignature::Away { after: None });
            no(not)
        })?;
        desk.seen(&owner).await;
        Ok((desk, owner, Request::from_parts(parts, body)))
    }
}

async fn state(desk: Arc<Desk>, owner: Owner, _: Request) -> Response {
    // First: when the machine has left the account, this ends them.
    let key = desk.key().await;
    let wish = desk.wish(&owner);
    let state = State {
        reason: key.as_ref().err().map(|not| said(*not).1),
        public_key: key.ok(),
        on: wish.is_some(),
        only_when_needed: wish.unwrap_or_default(),
    };
    answer(StatusCode::OK, &state)
}

async fn turn_on(desk: Arc<Desk>, owner: Owner, request: Request) -> Response {
    let brought: Brought = match read(request).await {
        Ok(brought) => brought,
        Err(refused) => return refused,
    };
    let subscription = Subscription {
        public_key: brought.public_key,
        address: brought.address,
        p256dh: brought.keys.p256dh,
        auth: brought.keys.auth,
        only_when_needed: brought.only_when_needed,
    };
    done(desk.turn_on(owner, subscription).await)
}

async fn turn_off(desk: Arc<Desk>, owner: Owner, request: Request) -> Response {
    match read(request).await {
        Ok(Nothing {}) => done(desk.turn_off(&owner).await),
        Err(refused) => refused,
    }
}

async fn test(desk: Arc<Desk>, owner: Owner, request: Request) -> Response {
    match read(request).await {
        Ok(Nothing {}) => done(desk.test(&owner).await),
        Err(refused) => refused,
    }
}

async fn looking(desk: Arc<Desk>, owner: Owner, request: Request) -> Response {
    match read(request).await {
        Ok(Looking { .. }) if desk.wish(&owner).is_none() => no(Not::Off),
        Ok(Looking { thread_id }) => {
            desk.looks_at(owner, thread_id);
            done(Ok(()))
        }
        Err(refused) => refused,
    }
}

/// Opens the door and lets `then` answer.
fn behind<F, Fut>(door: &Door, method: fn(HandlerOf) -> MethodRouter, then: F) -> MethodRouter
where
    F: Fn(Arc<Desk>, Owner, Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Response> + Send + 'static,
{
    let door = door.clone();
    method(Arc::new(move |request| {
        let (door, then) = (door.clone(), then.clone());
        Box::pin(async move {
            match door.opens(request).await {
                Ok((desk, owner, request)) => then(desk, owner, request).await,
                Err(refused) => refused,
            }
        })
    }))
}

type Answering = std::pin::Pin<Box<dyn Future<Output = Response> + Send>>;
type HandlerOf = Arc<dyn Fn(Request) -> Answering + Send + Sync>;

fn by_get(handler: HandlerOf) -> MethodRouter {
    get(move |request: Request| handler(request))
}

fn by_post(handler: HandlerOf) -> MethodRouter {
    post(move |request: Request| handler(request))
}

pub(crate) fn register(app: &mut Registry, door: &Door) {
    app.http(Method::GET, PATH, behind(door, by_get, state));
    app.http(Method::POST, PATH, behind(door, by_post, turn_on));
    let at = |name: &str| format!("{PATH}/{name}");
    app.http(Method::POST, &at("off"), behind(door, by_post, turn_off));
    app.http(Method::POST, &at("test"), behind(door, by_post, test));
    app.http(Method::POST, &at("looking"), behind(door, by_post, looking));
}
