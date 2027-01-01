//! The HTTP routes. Upstream: `auth/http.ts` 293-635; the bodies are in
//! `packages/contracts/src/auth.ts`.
//!
//! The order of the checks shows in the answers: first who asks, then the body,
//! then the scope.

use std::sync::Arc;

use axum::body::{Bytes, to_bytes};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use axum::routing::{MethodRouter, get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use talia_app::{BodyDeadline, Registry};
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts::{
    AuthEnvironmentScope as Scope, AuthMcpClientAccess, ServerAuthSessionMethod as Method,
};
use talia_prims::DateTimeUtc;

use crate::answer;
use crate::check::TicketUse;
use crate::connect_right::ConnectRight;
use crate::core::{Descriptor, Issued, Verified};
use crate::desktop;
use crate::dpop;
use crate::error::{AuthError, Ended};
use crate::links;
use crate::request::{self, Source};
use crate::rows::DeviceType;
use crate::scopes::{self, Granted};
use crate::service::{Auth, Service};

const MAX_BODY: usize = 1024 * 1024;
/// Of a request whose sender is not known yet, where upstream takes as much as
/// of any other. The app sends a few hundred bytes there.
const MAX_STRANGERS_BODY: usize = 16 * 1024;
const JSON: &str = "application/json";
const FORM: &str = "application/x-www-form-urlencoded";

const TOKEN_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const ACCESS_TOKEN: &str = "urn:ietf:params:oauth:token-type:access_token";
const PAIRING_CODE: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";

type Answer = Result<Response, Response>;

/// A route's handler, given the request's head and its unread body.
fn route<F, Fut>(
    service: &Arc<Service>,
    handler: F,
) -> impl Fn(Request) -> BoxedAnswer + Clone + use<F, Fut>
where
    F: Fn(Arc<Service>, Parts, axum::body::Body) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Answer> + Send + 'static,
{
    let service = Arc::clone(service);
    move |request| {
        let (parts, body) = request.into_parts();
        let answer = handler(Arc::clone(&service), parts, body);
        Box::pin(async move { answer.await.unwrap_or_else(|refusal| refusal) })
    }
}

type BoxedAnswer = std::pin::Pin<Box<dyn Future<Output = Response> + Send>>;

pub(crate) fn register(app: &mut Registry, service: &Arc<Service>) {
    let mut add = |path: &str, handler: MethodRouter, method| app.http(method, path, handler);
    use axum::http::Method as Verb;
    add("/api/auth/session", get(route(service, session)), Verb::GET);
    add(
        "/.well-known/t3/desktop-readiness",
        get(route(service, readiness)),
        Verb::GET,
    );
    let mut posts = |path: &str, handler: MethodRouter| add(path, handler, Verb::POST);
    posts(
        "/api/auth/browser-session",
        post(route(service, browser_session)),
    );
    posts("/oauth/token", post(route(service, token)));
    posts(
        "/api/auth/websocket-ticket",
        post(route(service, |service, parts, _| {
            ticket(service, parts, None)
        })),
    );
    for (path, usage) in [
        ("/api/auth/websocket-ticket/rpc", TicketUse::Rpc),
        ("/api/auth/websocket-ticket/media", TicketUse::Media),
    ] {
        let handler = route(service, move |service, parts, _| {
            ticket(service, parts, Some(usage))
        });
        posts(path, post(handler));
    }
    posts(
        "/api/auth/websocket-ticket/{use}",
        post(route(service, |service, parts, _| async move {
            service.check(&parts).await?;
            Err(answer::malformed())
        })),
    );
    posts(
        "/api/auth/pairing-token",
        post(route(service, pairing_code)),
    );
    posts(
        "/api/auth/pairing-links/revoke",
        post(route(service, revoke_pairing_code)),
    );
    posts(
        "/api/auth/clients/revoke",
        post(route(service, revoke_client)),
    );
    posts(
        "/api/auth/clients/revoke-others",
        post(route(service, revoke_others)),
    );
    posts(
        "/api/auth/connect-devices/approve",
        post(route(service, approve_device)),
    );
    posts(
        "/api/auth/connect-devices/revoke",
        post(route(service, revoke_device)),
    );
    // Not upstream's.
    posts(
        "/api/talia/connect-right",
        post(route(service, connect_right)),
    );
}

impl Service {
    fn refuse(&self, error: &AuthError, internal: &str) -> Response {
        answer::refusal(self.random.as_ref(), error, internal)
    }

    fn opened(&self, internal: &str) -> Result<&Auth, Response> {
        self.auth().map_err(|error| self.refuse(&error, internal))
    }

    /// The key a new code is bound to if the request asks for that: the
    /// caller's own, which it then must have.
    fn binding(
        &self,
        session: &Verified,
        asked: Option<&Value>,
    ) -> Result<Option<String>, Response> {
        if asked.is_none() {
            return Ok(None);
        }
        let key = session.proof_key.clone();
        key.map(Some)
            .ok_or_else(|| answer::invalid_request(self.random.as_ref(), "session_key_required"))
    }

    fn require(&self, session: &Verified, scope: Scope) -> Result<(), Response> {
        self.unless_lacking(session.scopes.contains(&scope), scope)
    }

    /// `require` for a scope that another client is to get.
    fn require_to_give(&self, session: &Verified, scope: Scope) -> Result<(), Response> {
        self.unless_lacking(session.may_give(scope), scope)
    }

    fn unless_lacking(&self, may: bool, scope: Scope) -> Result<(), Response> {
        may.then_some(())
            .ok_or_else(|| answer::scope_required(self.random.as_ref(), scope))
    }
}

async fn read_body(
    parts: &Parts,
    body: axum::body::Body,
    wanted: &str,
    most: usize,
) -> Result<Bytes, Response> {
    let content_type = request::header(parts, "content-type");
    let content_type = content_type.as_deref().map_or_else(
        || JSON.to_owned(),
        |value| {
            let essence = value.split(';').next().unwrap_or_default();
            talia_prims::js::trim(essence).to_ascii_lowercase()
        },
    );
    if content_type != wanted {
        return Err(answer::unsupported_type(&content_type));
    }
    let length = request::header(parts, "content-length").and_then(|length| length.parse().ok());
    if length.is_some_and(|length: usize| length > most) {
        return Err(answer::too_large());
    }
    to_bytes(body, most).await.map_err(|_| answer::too_large())
}

async fn read_json<T: for<'de> Deserialize<'de>>(
    parts: &Parts,
    body: axum::body::Body,
    most: usize,
) -> Result<T, Response> {
    let bytes = read_body(parts, body, JSON, most).await?;
    // Into an object first: serde would take an array for a struct too.
    let object: Map<String, Value> =
        talia_json::from_str(&String::from_utf8_lossy(&bytes)).map_err(|_| answer::malformed())?;
    T::deserialize(Value::Object(object)).map_err(|_| answer::malformed())
}

/// A key that may be left out, but not be `null`.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionState<'a> {
    authenticated: bool,
    auth: &'a Descriptor,
    #[serde(flatten)]
    session: Option<SessionDetails>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionDetails {
    #[serde(flatten)]
    granted: Granted,
    session_method: Method,
    session_id: String,
    expires_at: DateTimeUtc,
}

/// Proves to a desktop app that this is the server it started. Only one that
/// was handed a secret for it answers.
async fn readiness(service: Arc<Service>, parts: Parts, _: axum::body::Body) -> Answer {
    let auth = service.opened("internal_error")?;
    let challenge = url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "challenge");
    let proof = auth.core.setup.desktop.as_deref().zip(challenge);
    let proof = proof.and_then(|(app, (_, challenge))| desktop::readiness_proof(app, &challenge));
    Ok(match proof {
        Some(proof) => proof.into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

/// Who am I? A credential that is not good is no error here.
async fn session(service: Arc<Service>, parts: Parts, _: axum::body::Body) -> Answer {
    const FAILED: &str = "internal_error";
    let auth = service.opened(FAILED)?;
    let found = match auth.check(&parts).await {
        Ok(session) => Some(session),
        Err(error) if error.is_credential() => None,
        Err(error) => return Err(service.refuse(&error, FAILED)),
    };
    let moved = found
        .as_ref()
        .filter(|session| session.method == Method::BrowserSessionCookie)
        .and_then(|session| {
            // A cookie under the old name is given the new one.
            request::credential(&parts, &auth.core.cookies)
                .filter(|credential| credential.source == Source::LegacyCookie)
                .map(|credential| (credential.token, session.expires_at))
        });
    let response = answer::ok(&SessionState {
        authenticated: found.is_some(),
        auth: &auth.core.descriptor,
        session: found.map(|session| SessionDetails {
            granted: session.scopes.as_slice().into(),
            session_method: session.method,
            session_id: session.id,
            expires_at: session.expires_at,
        }),
    });
    Ok(match moved {
        Some((token, expires_at)) => cookie(auth, &parts, response, &token, expires_at),
        None => response,
    })
}

fn cookie(
    auth: &Auth,
    parts: &Parts,
    response: Response,
    token: &str,
    expires_at: DateTimeUtc,
) -> Response {
    answer::not_stored(answer::with_session_cookie(
        response,
        &auth.core.cookies.name,
        token,
        expires_at,
        request::is_secure(parts),
    ))
}

#[derive(Deserialize)]
struct BrowserSessionRequest {
    credential: TrimmedNonEmptyString,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserSession {
    authenticated: bool,
    #[serde(flatten)]
    granted: Granted,
    session_method: Method,
    expires_at: DateTimeUtc,
}

/// Exchanges a pairing code for a cookie.
async fn browser_session(service: Arc<Service>, parts: Parts, body: axum::body::Body) -> Answer {
    const FAILED: &str = "browser_session_issuance_failed";
    let request: BrowserSessionRequest = read_json(&parts, body, MAX_STRANGERS_BODY).await?;
    let auth = service.opened(FAILED)?;
    let previous = request::credential(&parts, &auth.core.cookies)
        .filter(|credential| credential.source.is_cookie())
        .map(|credential| credential.token);
    let client = request::client(&parts);
    let issued = auth
        .write(move |core, tx| {
            core.pair_browser(tx, request.credential.as_str(), client, previous.as_deref())
        })
        .await
        .map_err(|error| {
            auth.unpaired(&parts, &error);
            service.refuse(&error, FAILED)
        })?;
    // The code is spent: its answer has to arrive also in a crowd of strangers.
    BodyDeadline::vouch_for(&parts.extensions);
    let response = answer::ok(&BrowserSession {
        authenticated: true,
        granted: issued.scopes.as_slice().into(),
        session_method: issued.method,
        expires_at: issued.expires_at,
    });
    Ok(cookie(
        auth,
        &parts,
        response,
        &issued.token,
        issued.expires_at,
    ))
}

/// The form of a token request. A key given twice is an error.
#[derive(Deserialize)]
struct TokenRequest {
    grant_type: String,
    subject_token: TrimmedNonEmptyString,
    subject_token_type: String,
    requested_token_type: String,
    scope: Option<TrimmedNonEmptyString>,
    client_label: Option<TrimmedNonEmptyString>,
    client_device_type: Option<DeviceType>,
    client_os: Option<TrimmedNonEmptyString>,
    /// `1`: talia's own app asks for the session to go on because it cannot reach the account
    /// service (`outage.rs`).
    connect_outage: Option<String>,
}

fn token_request(form: &[u8]) -> Option<TokenRequest> {
    let mut fields = Map::new();
    for (name, value) in url::form_urlencoded::parse(form) {
        let value = Value::String(value.into_owned());
        // `null` stands for a list, which no field takes.
        fields
            .entry(name)
            .and_modify(|value| *value = Value::Array(Vec::new()))
            .or_insert(value);
    }
    let request: TokenRequest = serde_json::from_value(Value::Object(fields)).ok()?;
    let known = request.grant_type == TOKEN_EXCHANGE
        && request.requested_token_type == ACCESS_TOKEN
        && [PAIRING_CODE, ACCESS_TOKEN].contains(&request.subject_token_type.as_str());
    known.then_some(request)
}

/// `None` when the text is not a list of scopes or names none that exist.
fn requested_scopes(text: &str) -> Option<Vec<Scope>> {
    let mut scopes = Vec::new();
    for word in text.split(' ') {
        let is_token = !word.is_empty()
            && word
                .bytes()
                .all(|byte| matches!(byte, 0x21 | 0x23..=0x5b | 0x5d..=0x7e));
        if !is_token {
            return None;
        }
        if let Ok(scope) = serde_json::from_value::<Scope>(word.into())
            && scopes::can_be_granted(scope)
            && !scopes.contains(&scope)
        {
            scopes.push(scope);
        }
    }
    (!scopes.is_empty()).then_some(scopes)
}

#[derive(Serialize)]
struct AccessToken {
    access_token: String,
    issued_token_type: &'static str,
    token_type: &'static str,
    expires_in: i64,
    scope: String,
    /// In seconds, when the session goes on without the account service: when that ends for good.
    #[serde(skip_serializing_if = "Option::is_none")]
    connect_outage_ends_in: Option<i64>,
    /// Not upstream's: the name of a session that ends with another one, by which its device ends it.
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

/// Exchanges a pairing code for a token, or a token that renews for its next
/// one (RFC 8693). With a `DPoP` header the token is bound to the key that
/// signed it (RFC 9449).
async fn token(service: Arc<Service>, parts: Parts, body: axum::body::Body) -> Answer {
    const FAILED: &str = "access_token_issuance_failed";
    let random = service.random.as_ref();
    let bytes = read_body(&parts, body, FORM, MAX_STRANGERS_BODY).await?;
    let request = token_request(&bytes).ok_or_else(answer::malformed)?;
    let requested = match request.scope.as_ref() {
        None => None,
        Some(text) => Some(
            requested_scopes(text.as_str())
                .ok_or_else(|| answer::invalid_request(random, "invalid_scope"))?,
        ),
    };
    let proof = if parts.headers.contains_key("dpop") {
        let core = &service.opened(FAILED)?.core;
        let sent = request::header(&parts, "dpop");
        let proof = core.proof(&parts, sent.as_deref(), None, None);
        Some(proof.map_err(|error| {
            let refusal = service.refuse(&error, FAILED);
            answer::with_dpop_challenge(refusal, error.is_credential())
        })?)
    } else {
        None
    };
    let proven = proof.is_some();
    let at_home = request::via_home(&parts);
    let is_outage = request.connect_outage.as_deref() == Some("1");
    let answered = async {
        let auth = service.opened(FAILED)?;
        let (mut ends_in, mut session_id) = (None, None);
        let renewal = request.subject_token_type == ACCESS_TOKEN;
        let issued = if renewal {
            // Only a token bound to a key can be renewed.
            if requested.is_some() {
                return Err(answer::invalid_request(random, "invalid_scope"));
            }
            let Some(proof) = proof else {
                let error = AuthError::Invalid("a renewal without a proof");
                let refusal = service.refuse(&error, FAILED);
                return Err(answer::with_dpop_challenge(refusal, true));
            };
            let token = String::from(request.subject_token);
            if is_outage {
                let outlasted = outlasted(&service, auth, token, proof).await;
                outlasted.map(|(issued, left, now)| {
                    ends_in = Some(left / 1000);
                    (Ok(issued), now)
                })
            } else if at_home {
                // Only what pairing gave renews, never a session of the account.
                Err(AuthError::AccountOnly)
            } else {
                auth.write(move |core, tx| {
                    let issued = core.renew_token(tx, &token, &proof)?;
                    Ok((Ok(issued), core.now()))
                })
                .await
            }
        } else {
            let mut client = request::client(&parts);
            client.label = request.client_label.map(String::from);
            if let Some(device_type) = request.client_device_type {
                client.device_type = device_type;
            }
            if let Some(os) = request.client_os {
                client.os = Some(os.into());
            }
            let asking = client.clone();
            let issued = auth
                .write(move |core, tx| {
                    let code = request.subject_token.as_str();
                    let requested = requested.as_deref();
                    let issued =
                        core.pair_token(tx, code, client, requested, proof.as_ref(), at_home)?;
                    let token = issued.as_ref().ok().map(|issued| issued.token.as_str());
                    let id = token.map(|token| core.given_id(tx, token)).transpose()?;
                    Ok((issued, core.now(), id.flatten()))
                })
                .await
                .map(|(issued, now, id)| {
                    session_id = id;
                    (issued, now)
                });
            // Of its own: what was refused has written nothing.
            if let Err(AuthError::Waiting(link)) = &issued {
                let link = link.clone();
                auth.write(move |core, tx| core.device_waits(tx, &link, &asking))
                    .await
                    .map_err(|error| service.refuse(&error, FAILED))?;
            }
            issued
        };
        let refused = |error: AuthError| {
            if renewal {
                auth.refused(&parts, &error);
            } else {
                auth.unpaired(&parts, &error);
            }
            service.refuse(&error, FAILED)
        };
        let (issued, now): (Result<Issued, AuthError>, _) = issued.map_err(refused)?;
        // The write is kept, and with it the code spent; the answer is no.
        let issued = issued.map_err(refused)?;
        BodyDeadline::vouch_for(&parts.extensions);
        if proven {
            auth.core.prune_proofs();
        }
        let scope: Vec<&str> = issued.scopes.iter().map(|scope| scope.as_str()).collect();
        Ok(answer::ok(&AccessToken {
            access_token: issued.token,
            issued_token_type: ACCESS_TOKEN,
            token_type: match issued.method {
                Method::DpopAccessToken => "DPoP",
                _ => "Bearer",
            },
            expires_in: (issued.expires_at.millis() - now.millis()).max(0) / 1000,
            scope: scope.join(" "),
            connect_outage_ends_in: ends_in,
            session_id,
        }))
    };
    match answered.await {
        Ok(response) => Ok(answer::not_stored(response)),
        Err(response) => Err(answer::not_stored(response)),
    }
}

/// The session of `token` goes on because the account service is out: with how long it can at
/// most, in millis, and the time.
async fn outlasted(
    service: &Service,
    auth: &Auth,
    token: String,
    proof: dpop::Proof,
) -> Result<(Issued, i64, DateTimeUtc), AuthError> {
    // Before anything is read or written: the tunnel brings requests of strangers.
    auth.core.of_device(&token, &proof)?;
    let not_linked = || AuthError::Invalid("not linked with Talia Connect");
    let outage = service.outage.get().ok_or_else(not_linked)?;
    let link = outage.link().await.ok_or_else(not_linked)?;
    let asked = (token.clone(), proof.clone(), link.clone());
    let may = auth.write(move |core, tx| {
        let (token, proof, link) = asked;
        core.asks_to_outlast(tx, &token, &proof, &link)
    });
    if !may.await? {
        return Err(AuthError::Ended(Ended::Expired));
    }
    // Only now, so that no stranger has this server ask, nor a proof that was seen before.
    let is_out = outage.is_out().await;
    if outage.link().await.as_ref() != Some(&link) {
        return Err(not_linked());
    }
    if !is_out {
        return Err(AuthError::ServiceIsThere);
    }
    let by = link.clone();
    let issued = auth.write(move |core, tx| {
        let (issued, left) = core.outlast(tx, &token, &proof, &by)?;
        Ok((issued, left, core.now()))
    });
    let issued = issued.await?;
    // The link may have ended while that was written, and whoever ends what went by it been faster.
    let now = outage.link().await;
    if now.as_ref() != Some(&link) {
        auth.write(move |core, tx| core.end_outlasting(tx, now.as_deref()))
            .await?;
        return Err(not_linked());
    }
    Ok(issued)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Ticket {
    ticket: String,
    expires_at: DateTimeUtc,
}

/// A ticket for a socket, or for what a page loads without headers.
async fn ticket(service: Arc<Service>, parts: Parts, usage: Option<TicketUse>) -> Answer {
    const FAILED: &str = "websocket_ticket_issuance_failed";
    let session = service.check(&parts).await?;
    let (ticket, expires_at) = service
        .opened(FAILED)?
        .core
        .ticket(
            &session.id,
            usage,
            session.proof_key.as_deref(),
            request::via_home(&parts),
        )
        .map_err(|error| answer::not_stored(service.refuse(&error, FAILED)))?;
    Ok(answer::not_stored(answer::ok(&Ticket {
        ticket,
        expires_at,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingCodeRequest {
    #[serde(default, deserialize_with = "present")]
    label: Option<TrimmedNonEmptyString>,
    #[serde(default, deserialize_with = "present")]
    scopes: Option<Vec<Scope>>,
    #[serde(default, deserialize_with = "present")]
    access: Option<AuthMcpClientAccess>,
    #[serde(default, deserialize_with = "present")]
    purpose: Option<String>,
    /// Only `true` has a meaning, and only without a purpose.
    #[serde(default, deserialize_with = "present")]
    bind_to_session_key: Option<Value>,
    /// Not upstream's: the key of the caller's own device, whose session is not bound to it. What
    /// comes of the code ends with that session (`given.rs`).
    #[serde(default, deserialize_with = "present")]
    own_key_thumbprint: Option<String>,
}

impl PairingCodeRequest {
    fn is_valid(&self) -> bool {
        let scopes = self.scopes.iter().flatten().copied();
        let known = scopes.into_iter().all(scopes::can_be_granted);
        let own = self.own_key_thumbprint.as_ref().is_none_or(|key| {
            let alone = self.access.is_none()
                && self.purpose.is_none()
                && self.bind_to_session_key.is_none();
            alone && is_thumbprint(key)
        });
        known
            && own
            && match self.purpose.as_deref() {
                None => self
                    .bind_to_session_key
                    .as_ref()
                    .is_none_or(|value| *value == Value::Bool(true)),
                Some("peer-link") => self.access.is_some(),
                Some(_) => false,
            }
    }
}

/// Of a key (RFC 7638): SHA-256 in base64url.
fn is_thumbprint(text: &str) -> bool {
    text.len() == 43 && { text.bytes() }.all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairingCode {
    id: String,
    credential: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    expires_at: DateTimeUtc,
    /// The session with which ends what comes of it, where that was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    ends_with: Option<String>,
}

/// Makes a code for another device, with no more scopes than the caller has. At the port for the
/// devices of the account at home only one for the caller's own key: any other would let in whoever
/// reads it on that network first.
async fn pairing_code(service: Arc<Service>, parts: Parts, body: axum::body::Body) -> Answer {
    const FAILED: &str = "pairing_credential_issuance_failed";
    let session = service.check(&parts).await?;
    let request: PairingCodeRequest = read_json(&parts, body, MAX_BODY).await?;
    if !request.is_valid() {
        return Err(answer::malformed());
    }
    service.require(&session, Scope::AccessWrite)?;
    let is_for_a_key = request.purpose.is_none() && request.bind_to_session_key.is_some();
    if request::via_home(&parts) && !is_for_a_key {
        return Err(service.refuse(&AuthError::CodeForAnybody, FAILED));
    }
    if let Some(access) = request.access {
        for scope in links::scopes_of(access) {
            service.require_to_give(&session, scope)?;
        }
        // Without a purpose it approves one agent's sign-in.
        let purpose = request.purpose.is_some().then_some("peer-link");
        let key = match purpose {
            Some(_) => None,
            None => service.binding(&session, request.bind_to_session_key.as_ref())?,
        };
        let label = request.label.map(String::from);
        let code = service
            .opened(FAILED)?
            .write(move |core, tx| match purpose {
                Some(_) => core.create_link_code(tx, &session.id, access, label),
                None => core.create_approval_code(tx, &session.id, access, label, key),
            })
            .await
            .map_err(|error| service.refuse(&error, FAILED))?;
        return Ok(links::code_answer(code, access, purpose));
    }
    let own_key = request.own_key_thumbprint;
    let scopes = request.scopes.unwrap_or_else(|| match own_key {
        None => scopes::standard(),
        // All that the caller may, but for the right to link this server, which is for one session.
        Some(_) => { session.scopes.iter().copied() }
            .filter(|scope| scopes::can_be_granted(*scope) && *scope != Scope::RelayConfigure)
            .collect(),
    });
    let repeated = (1..scopes.len()).any(|index| scopes[..index].contains(&scopes[index]));
    let links = own_key.is_some() && scopes.contains(&Scope::RelayConfigure);
    if scopes.is_empty() || repeated || links {
        let random = service.random.as_ref();
        return Err(answer::invalid_request(random, "invalid_scope"));
    }
    for scope in &scopes {
        service.require_to_give(&session, *scope)?;
    }
    let key = service.binding(&session, request.bind_to_session_key.as_ref())?;
    let label = request.label.map(String::from);
    let ends_with = own_key.is_some().then(|| session.id.clone());
    let code = service
        .opened(FAILED)?
        .write(move |core, tx| match own_key {
            Some(own) => core.create_own_code(tx, &session.id, scopes, label, own),
            None => core.create_pairing_code(tx, &session.id, scopes, label, key),
        })
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    Ok(answer::ok(&PairingCode {
        id: code.link.id,
        credential: code.credential,
        label: code.link.label,
        expires_at: code.link.expires_at,
        ends_with,
    }))
}

#[derive(Serialize)]
struct Revoked {
    revoked: bool,
}

#[derive(Deserialize)]
struct RevokeCodeRequest {
    id: TrimmedNonEmptyString,
}

async fn revoke_pairing_code(
    service: Arc<Service>,
    parts: Parts,
    body: axum::body::Body,
) -> Answer {
    const FAILED: &str = "pairing_link_revoke_failed";
    let session = service.check(&parts).await?;
    let request: RevokeCodeRequest = read_json(&parts, body, MAX_BODY).await?;
    service.require(&session, Scope::AccessWrite)?;
    let revoked = service
        .opened(FAILED)?
        .write(move |core, tx| core.revoke_code(tx, request.id.as_str()))
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    Ok(answer::ok(&Revoked { revoked }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeClientRequest {
    session_id: TrimmedNonEmptyString,
}

async fn revoke_client(service: Arc<Service>, parts: Parts, body: axum::body::Body) -> Answer {
    const FAILED: &str = "client_session_revoke_failed";
    let session = service.check(&parts).await?;
    let request: RevokeClientRequest = read_json(&parts, body, MAX_BODY).await?;
    service.require(&session, Scope::AccessWrite)?;
    let revoked = service
        .opened(FAILED)?
        .write(move |core, tx| core.revoke_client(tx, &session.id, request.session_id.as_str()))
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    Ok(answer::ok(&Revoked { revoked }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevokedCount {
    revoked_count: usize,
}

async fn revoke_others(service: Arc<Service>, parts: Parts, _: axum::body::Body) -> Answer {
    const FAILED: &str = "client_session_revoke_failed";
    let session = service.check(&parts).await?;
    service.require(&session, Scope::AccessWrite)?;
    let revoked_count = service
        .opened(FAILED)?
        .write(move |core, tx| core.revoke_others(tx, &session.id))
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    Ok(answer::ok(&RevokedCount { revoked_count }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApproveDeviceRequest {
    pairing_link_id: TrimmedNonEmptyString,
}

#[derive(Serialize)]
struct Approved {
    approved: bool,
}

/// Lets in a device that waits with its key.
async fn approve_device(service: Arc<Service>, parts: Parts, body: axum::body::Body) -> Answer {
    const FAILED: &str = "connect_device_approve_failed";
    let session = service.check(&parts).await?;
    let request: ApproveDeviceRequest = read_json(&parts, body, MAX_BODY).await?;
    service.require(&session, Scope::AccessWrite)?;
    let approved = service
        .opened(FAILED)?
        .write(move |core, tx| {
            core.approve_device(tx, &session.id, request.pairing_link_id.as_str())
        })
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    Ok(answer::ok(&Approved { approved }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeDeviceRequest {
    proof_key_thumbprint: TrimmedNonEmptyString,
}

async fn revoke_device(service: Arc<Service>, parts: Parts, body: axum::body::Body) -> Answer {
    const FAILED: &str = "connect_device_revoke_failed";
    let session = service.check(&parts).await?;
    let request: RevokeDeviceRequest = read_json(&parts, body, MAX_BODY).await?;
    service.require(&session, Scope::AccessWrite)?;
    let revoked = service
        .opened(FAILED)?
        .write(move |core, tx| core.revoke_device(tx, request.proof_key_thumbprint.as_str()))
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    Ok(answer::ok(&Revoked { revoked }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Right {
    connect_right: ConnectRight,
}

/// Gives the session that asks what it needs to switch Talia Connect on, or says why not.
async fn connect_right(service: Arc<Service>, parts: Parts, _: axum::body::Body) -> Answer {
    const FAILED: &str = "connect_right_failed";
    let session = service.check(&parts).await?;
    let caller = session.id.clone();
    let connect_right = service
        .opened(FAILED)?
        .write(move |core, tx| core.give_connect_right(tx, &caller))
        .await
        .map_err(|error| service.refuse(&error, FAILED))?;
    if connect_right == ConnectRight::Has {
        return Ok(answer::ok(&Right { connect_right }));
    }
    let standard = scopes::standard();
    let lacks = { standard.iter() }.find(|scope| !session.scopes.contains(scope));
    let lacks = lacks.copied().unwrap_or(Scope::RelayConfigure);
    Err(answer::scope_required(service.random.as_ref(), lacks))
}
