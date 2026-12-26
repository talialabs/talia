//! For tests alone: the sign-in service, the account service and a machine, on ports of this
//! computer. It takes only what the real ones take: each proof is verified and good once, each
//! renewing token and each way to the machine is good once. The account service exchanges the token
//! of a sign-in of the app alone, not of one of the command `talia connect`, whose token opens the
//! list of the machines and no machine.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, UPGRADE};
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use url::form_urlencoded;

pub const MACHINE: &str = "environment-1";
/// Opens the machine for an app that was paired with it.
pub const PAIRED: &str = "made-up-paired";
const HOUR: i64 = 60 * 60;
/// What the app and the command are called at the sign-in service.
const APP: &str = "client-app";
pub const COMMAND: &str = "client-command";

/// What a test changes, and what it looks at.
#[derive(Default)]
pub struct StandIn {
    /// The account service with the sign-in behind it, and the machine.
    pub service: String,
    pub machine: String,
    /// Milliseconds: the time of the app and of all of these.
    pub now: AtomicI64,
    /// Requests by what they were, in turn.
    pub heard: Mutex<Vec<String>>,
    /// Every secret that was given out.
    pub given: Mutex<Vec<String>>,
    /// The user that signs in.
    pub user: Mutex<String>,
    /// What the browser was sent with.
    pub challenge: Mutex<String>,
    /// The app says that it is the command, as one that was set up wrongly would.
    pub is_command: AtomicBool,
    /// The sign-in service does not answer when it is told that a token is over.
    pub deaf: AtomicBool,
    /// What the sign-in service says to a renewal instead of granting it.
    pub renewal: Mutex<Option<(u16, Value)>>,
    /// The machine is not in the account, or was taken out of it.
    pub unlinked: AtomicBool,
    /// The machine asks its owner first.
    pub unapproved: AtomicBool,
    /// What the machine says that it is, when not [`MACHINE`].
    pub claims: Mutex<Option<String>>,
    /// What the machine calls the kind of its token, when not `DPoP`.
    pub kind: Mutex<Option<String>>,
    /// Answers of the account service instead of its own, by path.
    pub instead: Mutex<BTreeMap<String, (u16, Value)>>,
    /// Requests, by what they are called in `heard`, whose sender finds the line dead afterwards:
    /// they are done all the same.
    pub cut: Mutex<HashSet<String>>,
    /// Requests that wait until a test lets them go on.
    pub held: Mutex<BTreeMap<String, Arc<Semaphore>>>,
    /// The machine's own word on its link.
    pub link: Mutex<Value>,
    /// Bodies of the requests about a link, in turn.
    pub said: Mutex<Vec<(String, Value)>>,
    /// The machines that ask to join the account, as the account service has them.
    pub waiting: Mutex<Vec<Value>>,
    /// A real server instead of the machine here, and the code that opens it.
    pub real: Mutex<Option<Real>>,
    /// The token of a device that was paired with the machine. It is good at any address but the
    /// one the account gives.
    pub paired: Mutex<Option<String>>,
    /// The machine's own sign-ins, as talia's server has them.
    pub own: Mutex<Own>,
    /// What the machine was sent to be let in with, and at which address (`host`).
    pub signed: Mutex<Vec<(String, String)>>,
    /// What is good now.
    good: Mutex<Good>,
}

/// The sign-ins at the machine, beside the one of [`PAIRED`], which is the session "session-old".
/// Those that a code gave are bound to a key and called "session-1" and on.
#[derive(Default)]
pub struct Own {
    /// Codes that nobody has used.
    pub codes: HashSet<String>,
    /// The session of each token, with its key.
    pub sessions: BTreeMap<String, (String, String)>,
    /// The sessions that were given the right to link the machine.
    pub rightful: HashSet<String>,
    pub ended: Vec<String>,
    /// What a session of a code may not do.
    pub lacks: Option<&'static str>,
    /// What only such a session may do.
    pub more: Option<&'static str>,
    /// Nobody is told which session one of a code is.
    pub is_silent: bool,
}

/// A server that is not a stand-in.
#[derive(Clone)]
pub struct Real {
    pub environment_id: String,
    pub origin: String,
    pub code: String,
}

#[derive(Default)]
struct Good {
    number: usize,
    /// With whose sign-in each is.
    access: BTreeMap<String, String>,
    refresh: HashSet<String>,
    /// With the key each is bound to.
    bound: BTreeMap<String, String>,
    ways: BTreeMap<String, String>,
    sessions: BTreeMap<String, String>,
    tickets: BTreeMap<String, String>,
    proofs: HashSet<String>,
}

struct Asked {
    method: Method,
    path: String,
    query: BTreeMap<String, String>,
    headers: HeaderMap,
    body: Bytes,
}

impl Asked {
    fn form(&self) -> BTreeMap<String, String> {
        form_urlencoded::parse(&self.body).into_owned().collect()
    }

    fn header(&self, name: &str) -> &str {
        let value = self.headers.get(name);
        value.and_then(|value| value.to_str().ok()).unwrap_or("")
    }

    fn token(&self, scheme: &str) -> &str {
        let value = self.header("authorization").strip_prefix(scheme);
        value.map_or("", str::trim)
    }
}

type Said = (u16, Value);

fn hashed(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text))
}

/// The time at which `now` begins.
pub const START: i64 = 1_798_027_200_000;

impl StandIn {
    pub async fn start() -> Arc<Self> {
        let (mut listeners, mut origins) = (Vec::new(), Vec::new());
        for _ in 0..2 {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
            let port = listener.local_addr().expect("an address").port();
            origins.push(format!("http://127.0.0.1:{port}"));
            listeners.push(listener);
        }
        let this = Arc::new(Self {
            service: origins[0].clone(),
            machine: origins[1].clone(),
            now: AtomicI64::new(START),
            user: Mutex::new("user_1".to_owned()),
            link: Mutex::new(unlinked()),
            ..Self::default()
        });
        for (listener, origin) in listeners.into_iter().zip(origins) {
            let this = Arc::clone(&this);
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let (this, origin) = (Arc::clone(&this), origin.clone());
                    let service = service_fn(move |request| {
                        let (this, origin) = (Arc::clone(&this), origin.clone());
                        async move { this.answer(&origin, request).await }
                    });
                    let serving = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades();
                    tokio::spawn(serving);
                }
            });
        }
        this
    }

    /// The four variables that name it.
    pub fn variable(&self, name: &str) -> Option<String> {
        let host = self.service.strip_prefix("http://").expect("plain");
        let key = base64::engine::general_purpose::STANDARD.encode(format!("{host}$"));
        match name {
            "TALIA_CONNECT_URL" | "TALIA_CONNECT_PAGE_URL" => Some(self.service.clone()),
            "TALIA_CONNECT_CLERK_KEY" => Some(format!("pk_test_{key}")),
            "TALIA_CONNECT_CLI_CLIENT_ID" => Some(COMMAND.to_owned()),
            "TALIA_CONNECT_APP_CLIENT_ID" => Some(self.client().to_owned()),
            _ => None,
        }
    }

    fn client(&self) -> &'static str {
        let is_command = self.is_command.load(Ordering::SeqCst);
        if is_command { COMMAND } else { APP }
    }

    /// The clock moves, back when `seconds` is negative.
    pub fn later(&self, seconds: i64) {
        self.now.fetch_add(seconds * 1000, Ordering::SeqCst);
    }

    /// How often this was asked.
    pub fn count(&self, what: &str) -> usize {
        let heard = self.heard.lock().expect("heard");
        heard.iter().filter(|one| *one == what).count()
    }

    /// Takes every session of the machine back.
    pub fn end_sessions(&self) {
        self.good.lock().expect("good").sessions.clear();
    }

    /// Takes every token of the account back, and not what renews them.
    pub fn end_access(&self) {
        self.good.lock().expect("good").access.clear();
    }

    /// How many renewing tokens are good.
    pub fn renewable(&self) -> usize {
        self.good.lock().expect("good").refresh.len()
    }

    /// Takes every token for a device's key back.
    pub fn end_bound(&self) {
        self.good.lock().expect("good").bound.clear();
    }

    /// The browser of a person who says yes: it goes to the way back that `address` names.
    pub fn came_back(&self, address: &str) -> String {
        let (page, asked) = address
            .split_once('#')
            .expect("nothing is sent to the page");
        assert_eq!(page, format!("{}/connect", self.service));
        let asked: BTreeMap<String, String> = form_urlencoded::parse(asked.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(asked["client"], "app");
        self.challenge
            .lock()
            .expect("the challenge")
            .clone_from(&asked["challenge"]);
        format!(
            "http://127.0.0.1:{}/callback?code=code-1&state={}",
            asked["port"], asked["state"]
        )
    }

    fn make(&self, kind: &str) -> String {
        let mut good = self.good.lock().expect("good");
        good.number += 1;
        let made = format!("made-up-{kind}-{}", good.number);
        self.given.lock().expect("given").push(made.clone());
        made
    }

    fn granted(&self) -> Said {
        let (access, refresh) = (self.make("access"), self.make("refresh"));
        let mut good = self.good.lock().expect("good");
        good.access.insert(access.clone(), self.client().to_owned());
        good.refresh.insert(refresh.clone());
        let user = self.user.lock().expect("the user").clone();
        let claims = json!({"sub": user, "email": format!("{user}@example.org")});
        let claims = URL_SAFE_NO_PAD.encode(talia_json::stringify(&claims));
        let answer = json!({
            "access_token": access, "refresh_token": refresh, "id_token": format!("x.{claims}.x"),
            "token_type": "Bearer", "expires_in": HOUR,
        });
        (200, answer)
    }

    /// The key that proves this request, and with `token` that one.
    fn proven(&self, origin: &str, asked: &Asked, token: Option<&str>) -> Result<String, String> {
        let proof = asked.header("dpop");
        let mut parts = proof.split('.');
        let mut part = || URL_SAFE_NO_PAD.decode(parts.next().unwrap_or_default());
        let (header, says, signature) = (part(), part(), part());
        let read = |part: Result<Vec<u8>, _>| -> Result<Value, String> {
            let part = part.map_err(|_| "no base64url")?;
            serde_json::from_slice(&part).map_err(|_| "no JSON".to_owned())
        };
        let (header, says) = (read(header)?, read(says)?);
        let jwk = &header["jwk"];
        let number = |name: &str| {
            let number = jwk[name].as_str().unwrap_or_default();
            URL_SAFE_NO_PAD.decode(number).unwrap_or_default()
        };
        let point = [vec![4], number("x"), number("y")].concat();
        let signed = proof.rsplit_once('.').ok_or("no signature")?.0;
        let public = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point);
        public
            .verify(signed.as_bytes(), &signature.map_err(|_| "no base64url")?)
            .map_err(|_| "a wrong signature")?;
        let now = self.now.load(Ordering::SeqCst) / 1000;
        let looks = [
            header["typ"] == "dpop+jwt" && header["alg"] == "ES256" && jwk["d"].is_null(),
            says["htm"] == asked.method.as_str(),
            says["htu"] == format!("{origin}{}", asked.path),
            // A server that is none of these looks at the real time.
            says["iat"]
                .as_i64()
                .is_some_and(|made| (made - now).abs() < 30),
            says["ath"].as_str().map(str::to_owned) == token.map(hashed),
        ];
        if looks.contains(&false) {
            return Err(format!("{looks:?}: {says}"));
        }
        let once = says["jti"].as_str().unwrap_or_default().to_owned();
        let mut good = self.good.lock().expect("good");
        if once.len() != 36 || !good.proofs.insert(once) {
            return Err("a proof of before".to_owned());
        }
        let named = json!({"crv": jwk["crv"], "kty": jwk["kty"], "x": jwk["x"], "y": jwk["y"]});
        Ok(hashed(&talia_json::stringify(&named)))
    }

    /// No answer cuts the line.
    async fn answer(
        &self,
        origin: &str,
        request: Request<Incoming>,
    ) -> Result<Response<Full<Bytes>>, std::io::Error> {
        let (parts, body) = request.into_parts();
        let body = body.collect().await.map(|body| body.to_bytes());
        let query = parts.uri.query().unwrap_or_default().as_bytes();
        let asked = Asked {
            method: parts.method.clone(),
            path: parts.uri.path().to_owned(),
            query: form_urlencoded::parse(query).into_owned().collect(),
            headers: parts.headers.clone(),
            body: body.unwrap_or_default(),
        };
        let what = if origin == self.service {
            asked.path.clone()
        } else {
            format!("machine{}", asked.path)
        };
        let instead = { self.instead.lock().expect("instead") }
            .get(&what)
            .cloned();
        let (cut, held) = (
            self.cut.lock().expect("the cuts").contains(&what),
            { self.held.lock().expect("what waits") }
                .get(&what)
                .cloned(),
        );
        let what = match asked.form().get("grant_type") {
            Some(grant) if origin == self.service && asked.path == "/oauth/token" => {
                format!("{what} {grant}")
            }
            _ => what,
        };
        self.heard.lock().expect("heard").push(what);
        if let Some(held) = held {
            held.acquire().await.expect("it is not closed").forget();
        }
        if asked.path == "/oauth/token/revoke" && self.deaf.load(Ordering::SeqCst) {
            return std::future::pending().await;
        }
        let is_socket = asked.path.starts_with("/ws") || asked.path == "/api/preview/tunnel";
        if origin == self.machine && is_socket {
            return Ok(match self.socket(origin, &asked) {
                Ok(()) => {
                    let upgrading =
                        hyper::upgrade::on(Request::from_parts(parts, Full::<Bytes>::default()));
                    // Open until the app lets go.
                    let is_main = asked.path == "/ws";
                    tokio::spawn(async move {
                        let Ok(open) = upgrading.await else {
                            return;
                        };
                        let mut open = TokioIo::new(open);
                        if is_main {
                            stays_up(open).await;
                        } else {
                            let _ = tokio::io::copy(&mut open, &mut tokio::io::sink()).await;
                        }
                    });
                    let key = asked.headers.get(SEC_WEBSOCKET_KEY).expect("a key");
                    Response::builder()
                        .status(StatusCode::SWITCHING_PROTOCOLS)
                        .header(CONNECTION, "Upgrade")
                        .header(UPGRADE, "websocket")
                        .header(SEC_WEBSOCKET_ACCEPT, derive_accept_key(key.as_bytes()))
                        .body(Full::default())
                        .expect("an answer")
                }
                Err(why) => reply(refused(&why)),
            });
        }
        let said = instead.unwrap_or_else(|| {
            if origin == self.service {
                self.service(origin, &asked)
            } else {
                self.machine(origin, &asked)
            }
        });
        if cut {
            return Err(std::io::Error::other("the line is cut"));
        }
        Ok(reply(said))
    }

    fn note(&self, asked: &Asked) -> Value {
        let body = serde_json::from_slice(&asked.body).unwrap_or(Value::Null);
        let mut said = self.said.lock().expect("what was said");
        said.push((asked.path.clone(), Value::clone(&body)));
        body
    }

    /// A machine called `name` asks to join.
    pub fn asks(&self, name: &str) -> Value {
        let der = Sha256::digest(name);
        let at = "2026-12-26T09:00:00.000Z";
        let request = json!({
            "requestId": format!("hr_{name}_1234567890abcdef"), "status": "pending",
            "environmentId": format!("environment-{name}"),
            "environmentPublicKey": base64::engine::general_purpose::STANDARD.encode(der),
            "hostKeyThumbprint": URL_SAFE_NO_PAD.encode(Sha256::digest(der)),
            "managedTunnelsEnabled": true, "observed": null, "decidedAt": null,
            "reported": {"hostName": name, "platform": "linux", "arch": "x64", "version": "1.2.3"},
            "createdAt": at, "lastSeenAt": at, "expiresAt": "2099-01-01T00:00:00.000Z",
        });
        let mut waiting = self.waiting.lock().expect("who waits");
        waiting.push(request.clone());
        request
    }

    /// `POST /v1/client/host-requests/:requestId/approve` and `/reject`: for the key alone that the
    /// request came with, and once.
    fn decide(&self, asked: &Asked) -> Said {
        let body = self.note(asked);
        let mut parts = asked.path.rsplit('/');
        let (verb, id) = (parts.next(), parts.next().unwrap_or_default());
        let no = |status: u16, tag: &str, reason: Value| {
            (
                status,
                json!({"_tag": tag, "reason": reason, "traceId": "t"}),
            )
        };
        let mut waiting = self.waiting.lock().expect("who waits");
        let at = waiting.iter().position(|one| one["requestId"] == id);
        let Some(at) = at else {
            return no(404, "RelayHostRequestNotFoundError", Value::Null);
        };
        if verb == Some("reject") {
            let mut one = waiting.remove(at);
            one["status"] = json!("rejected");
            return (200, one);
        }
        let one = &mut waiting[at];
        if one["hostKeyThumbprint"] != body["hostKeyThumbprint"] {
            return no(400, "RelayHostRequestInvalidError", json!("key_mismatch"));
        }
        if one["status"] != "pending" {
            return no(409, "RelayHostRequestConflictError", Value::Null);
        }
        one["status"] = json!("approved");
        (200, one.clone())
    }

    /// `POST /v1/client/environment-links` and what comes before it.
    fn links(&self, asked: &Asked) -> Said {
        let body = self.note(asked);
        if asked.path.ends_with("-challenges") {
            let challenge = self.make("challenge");
            let at = "2026-12-26T10:05:00.000Z";
            return (200, json!({"challenge": challenge, "expiresAt": at}));
        }
        let proof = body["proof"].as_str().unwrap_or_default();
        let is_real = self.real.lock().expect("a server").is_some();
        let fresh = if is_real {
            self.is_of_real(proof)
        } else {
            let mut good = self.good.lock().expect("good");
            good.proofs.remove(&format!("link {proof}"))
        };
        if !fresh {
            let tag = "RelayEnvironmentLinkProofInvalidError";
            let reason = "challenge_invalid";
            return (400, json!({"_tag": tag, "reason": reason, "traceId": "t"}));
        }
        self.unlinked.store(false, Ordering::SeqCst);
        let (credential, connector) = (self.make("credential"), self.make("connector"));
        let kind = "cloudflare_tunnel";
        let at = "https://machine.example.org/";
        let link = json!({
            "ok": true, "cloudUserId": *self.user.lock().expect("the user"),
            "environmentId": self.id(),
            "endpoint": {"httpBaseUrl": at, "wsBaseUrl": at, "providerKind": kind},
            "endpointRuntime": {"providerKind": kind, "connectorToken": connector, "tunnelId": "1"},
            "relayIssuer": self.service, "environmentCredential": credential,
            "cloudMintPublicKey": "a key",
        });
        (200, link)
    }

    /// Whether a real server says in it that it is itself, for a challenge that was given.
    fn is_of_real(&self, proof: &str) -> bool {
        let says = proof.split('.').nth(1).unwrap_or_default();
        let says = URL_SAFE_NO_PAD.decode(says).unwrap_or_default();
        let says: Value = serde_json::from_slice(&says).unwrap_or_default();
        let given = self.given.lock().expect("given").clone();
        says["environmentId"] == self.id()
            && says["aud"] == self.service
            && says["endpoint"]["providerKind"] == "cloudflare_tunnel"
            && given.iter().any(|one| says["challenge"] == one.as_str())
    }

    /// Which of its own sign-ins asks.
    fn own_session(&self, origin: &str, asked: &Asked) -> Option<String> {
        let own = self.own.lock().expect("the sign-ins");
        let session = if asked.token("Bearer ") == PAIRED {
            "session-old".to_owned()
        } else {
            let token = asked.token("DPoP ");
            let (session, key) = own.sessions.get(token)?.clone();
            (self.proven(origin, asked, Some(token)) == Ok(key)).then_some(session)?
        };
        (!own.ended.contains(&session)).then_some(session)
    }

    /// A code or a token of a sign-in of the machine's own, traded for a token.
    fn trade_own(&self, origin: &str, asked: &Asked) -> Option<Said> {
        let form = asked.form();
        let sent = form.get("subject_token")?;
        let mut own = self.own.lock().expect("the sign-ins");
        let session = if own.codes.remove(sent) {
            assert_eq!(form["client_label"], "talia desktop");
            assert_eq!(form["client_device_type"], "desktop");
            assert!(!form["client_os"].is_empty());
            let number = own.sessions.len() + 1;
            (format!("session-{number}"), None)
        } else {
            let (session, key) = own.sessions.get(sent)?.clone();
            (session, Some(key))
        };
        let (session, key) = session;
        let proven = self.proven(origin, asked, None);
        let known = key.is_none_or(|key| proven.as_ref() == Ok(&key));
        let Some(key) = proven
            .ok()
            .filter(|_| known && !own.ended.contains(&session))
        else {
            return Some(refused("no sign-in"));
        };
        let token = self.make("own");
        own.sessions.insert(token.clone(), (session, key));
        let body = json!({"access_token": token, "token_type": "DPoP", "expires_in": HOUR});
        Some((200, body))
    }

    /// What the machine says of its own sign-ins, and does with them.
    fn sign_ins(&self, session: &str, asked: &Asked) -> Said {
        let is_new = session != "session-old";
        let mut own = self.own.lock().expect("the sign-ins");
        match asked.path.as_str() {
            "/api/auth/session" if is_new && own.is_silent => (500, json!({})),
            "/api/auth/session" => {
                let mut scopes = vec!["terminal:operate", "access:write", "relay:write"];
                scopes.retain(|scope| !is_new || own.lacks != Some(*scope));
                scopes.extend(own.more.filter(|_| is_new));
                let body = json!({"authenticated": true, "sessionId": session, "permissions": scopes,
                    "scopes": scopes});
                (200, body)
            }
            "/api/auth/pairing-token" => {
                // Nothing said is the standard scopes.
                assert_eq!(asked.body.as_ref(), b"{}");
                let code = self.make("code");
                own.codes.insert(code.clone());
                (
                    200,
                    json!({"id": "1", "credential": code, "expiresAt": "2099-01-01T00:00:00.000Z"}),
                )
            }
            "/api/auth/clients/revoke" => {
                let body: Value = serde_json::from_slice(&asked.body).expect("JSON");
                own.ended
                    .push(body["sessionId"].as_str().expect("an id").to_owned());
                (200, json!({"revoked": true}))
            }
            _ => {
                own.rightful.insert(session.to_owned());
                (200, json!({"connectRight": "has"}))
            }
        }
    }

    /// The machine's routes under `/api/connect/`, for a session that was paired. One that a code
    /// gave links only with the right to it.
    fn own_link(&self, session: &str, asked: &Asked) -> Said {
        let body = self.note(asked);
        let mut link = self.link.lock().expect("the link");
        let given = { self.own.lock().expect("the sign-ins") }
            .rightful
            .contains(session);
        let lacks = !given && link["linkableHere"] == json!(false);
        match (asked.method.as_str(), asked.path.as_str()) {
            ("GET", "/api/connect/link-state") => {
                let mut link = link.clone();
                if given {
                    link["linkableHere"] = json!(true);
                    link["connectRight"] = json!("has");
                } else if session != "session-old" {
                    link["connectRight"] = json!("press");
                }
                (200, link)
            }
            ("POST", "/api/connect/link-proof" | "/api/connect/relay-config") if lacks => {
                let tag = "EnvironmentScopeRequiredError";
                (
                    403,
                    json!({"_tag": tag, "requiredPermission": "relay:configure"}),
                )
            }
            ("POST", "/api/connect/link-proof") => {
                assert_eq!(body["relayIssuer"], self.service);
                let proof = signed_for(MACHINE, &self.make("proof"));
                let mut good = self.good.lock().expect("good");
                good.proofs.insert(format!("link {proof}"));
                (200, json!(proof))
            }
            ("POST", "/api/connect/relay-config") => {
                link["linked"] = json!(true);
                link["managedTunnelActive"] = json!(true);
                link["linkRevoked"] = json!(false);
                link["cloudUserId"] = body["cloudUserId"].clone();
                link["relayUrl"] = body["relayUrl"].clone();
                (200, json!({"ok": true}))
            }
            ("POST", "/api/connect/preferences") => {
                for name in ["publishAgentActivity", "holdWebhooksWhileOffline"] {
                    link[name] = body[name].clone();
                }
                (200, link.clone())
            }
            ("POST", "/api/connect/unlink") => {
                *link = unlinked();
                (200, json!({"ok": true}))
            }
            _ => (404, json!({})),
        }
    }

    fn service(&self, origin: &str, asked: &Asked) -> Said {
        let (form, id) = (asked.form(), self.id());
        let field = |name: &str| form.get(name).map_or("", String::as_str);
        let no = |error: &str| (400, json!({ "error": error }));
        let auth = |reason: &str| {
            let tag = "RelayAuthInvalidError";
            let body =
                json!({"_tag": tag, "code": "auth_invalid", "reason": reason, "traceId": "t"});
            (401, body)
        };
        let account = || {
            let good = self.good.lock().expect("good");
            good.access.contains_key(asked.token("Bearer "))
        };
        match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/oauth/token") => match field("grant_type") {
                "authorization_code" => {
                    let challenge = self.challenge.lock().expect("the challenge").clone();
                    let right = field("code") == "code-1"
                        && hashed(field("code_verifier")) == challenge
                        && field("client_id") == self.client()
                        && field("redirect_uri").starts_with("http://127.0.0.1:");
                    if right {
                        self.granted()
                    } else {
                        no("invalid_grant")
                    }
                }
                "refresh_token" => {
                    if let Some(said) = self.renewal.lock().expect("the renewal").clone() {
                        return said;
                    }
                    let spent = {
                        let mut good = self.good.lock().expect("good");
                        !good.refresh.remove(field("refresh_token"))
                    };
                    if spent {
                        no("invalid_grant")
                    } else {
                        self.granted()
                    }
                }
                _ => no("unsupported_grant_type"),
            },
            // RFC 7009: it says yes to whatever it is given.
            ("POST", "/oauth/token/revoke") => {
                assert_eq!(field("token_type_hint"), "refresh_token");
                assert_eq!(field("client_id"), self.client());
                let mut good = self.good.lock().expect("good");
                good.refresh.remove(field("token"));
                (200, json!({}))
            }
            ("POST", "/v1/client/dpop-token") => {
                let key = match self.proven(origin, asked, None) {
                    Ok(key) => key,
                    Err(_) => return auth("invalid_dpop"),
                };
                // `verifyClerkBearerToken`, and what our service takes besides: the app's.
                let known = { self.good.lock().expect("good") }
                    .access
                    .get(field("subject_token"))
                    .is_some_and(|client| client == APP);
                let token_type = "urn:ietf:params:oauth:token-type:access_token";
                let right = field("grant_type")
                    == "urn:ietf:params:oauth:grant-type:token-exchange"
                    && field("subject_token_type") == "urn:ietf:params:oauth:token-type:jwt"
                    && field("requested_token_type") == token_type
                    && field("resource") == origin
                    && field("client_id") == "t3-web";
                if !known || !right {
                    return auth("invalid_bearer");
                }
                let token = self.make("bound");
                let mut good = self.good.lock().expect("good");
                good.bound.insert(token.clone(), key);
                let body = json!({
                    "access_token": token, "issued_token_type": token_type, "token_type": "DPoP",
                    "expires_in": HOUR, "scope": field("scope"),
                });
                (200, body)
            }
            ("GET", "/v1/environments") if account() => {
                let record = |id: &str, at: &str| {
                    json!({
                        "environmentId": id, "label": "A machine", "linkedAt": "2026-12-26T10:00:00.000Z",
                        "endpoint": {"httpBaseUrl": at, "wsBaseUrl": at, "providerKind": "cloudflare_tunnel"},
                    })
                };
                let machine = record(&id, &format!("{}/", self.at()));
                let odd = record("environment-2", "http://machine.example.org/");
                let mut all = vec![machine, odd];
                if self.unlinked.load(Ordering::SeqCst) {
                    all.remove(0);
                }
                (200, json!({ "environments": all }))
            }
            ("GET", "/v1/client/host-requests") if account() => {
                let waiting = self.waiting.lock().expect("who waits").clone();
                (200, json!({ "requests": waiting }))
            }
            ("POST", path) if path.starts_with("/v1/client/host-requests/") => {
                if account() {
                    self.decide(asked)
                } else {
                    auth("invalid_bearer")
                }
            }
            ("DELETE", path) if account() && path.ends_with(&id) => {
                self.unlinked.store(true, Ordering::SeqCst);
                (200, json!({"ok": true}))
            }
            ("POST", path) if path.starts_with("/v1/client/environment-link") => {
                if account() {
                    self.links(asked)
                } else {
                    auth("invalid_bearer")
                }
            }
            ("DELETE", _) if account() => (404, json!({})),
            ("GET" | "DELETE", _) => auth("invalid_bearer"),
            ("POST", path) => {
                let token = asked.token("DPoP ").to_owned();
                let key = { self.good.lock().expect("good") }
                    .bound
                    .get(&token)
                    .cloned();
                let Some(key) = key else {
                    return auth("invalid_bearer");
                };
                if self.proven(origin, asked, Some(&token)) != Ok(key.clone()) {
                    return auth("invalid_dpop");
                }
                let endpoint =
                    json!({"httpBaseUrl": self.at(), "wsBaseUrl": self.at(), "providerKind": "x"});
                if path == format!("/v1/environments/{id}/status") {
                    let descriptor = json!({"environmentId": id, "label": "Renamed", "orchestrationProtocolVersion": 2});
                    let body = json!({
                        "environmentId": id, "endpoint": endpoint, "status": "online",
                        "checkedAt": "2026-12-26T10:00:00.000Z", "descriptor": descriptor,
                    });
                    return (200, body);
                }
                assert_eq!(path, format!("/v1/environments/{id}/connect"));
                let body: Value = serde_json::from_slice(&asked.body).expect("JSON");
                assert_eq!(body["clientKeyThumbprint"], key);
                let real = self.real.lock().expect("a server").clone();
                let way = real.map_or_else(|| self.make("way"), |real| real.code);
                self.good
                    .lock()
                    .expect("good")
                    .ways
                    .insert(way.clone(), key);
                let body = json!({
                    "environmentId": id, "endpoint": endpoint, "credential": way,
                    "expiresAt": "2026-12-26T10:05:00.000Z",
                });
                (200, body)
            }
            _ => (404, json!({})),
        }
    }

    fn at(&self) -> String {
        let real = self.real.lock().expect("a server").clone();
        real.map_or_else(|| self.machine.clone(), |real| real.origin)
    }

    fn id(&self) -> String {
        let real = self.real.lock().expect("a server").clone();
        real.map_or_else(|| MACHINE.to_owned(), |real| real.environment_id)
    }

    /// Whether the session is good, and the proof of the key it is bound to.
    fn session(&self, origin: &str, asked: &Asked) -> Result<String, String> {
        let host = asked.header("host").to_owned();
        let own = format!("http://{host}") != self.machine;
        let sent = asked.header("authorization").to_owned();
        self.signed.lock().expect("signed").push((host, sent));
        if own {
            let paired = self.paired.lock().expect("the token").clone();
            let is_paired = paired.as_deref() == Some(asked.token("Bearer "));
            return is_paired.then(String::new).ok_or("not paired".to_owned());
        }
        let token = asked.token("DPoP ").to_owned();
        let key = { self.good.lock().expect("good") }
            .sessions
            .get(&token)
            .cloned();
        let key = key.ok_or("no session")?;
        let proven = self.proven(origin, asked, Some(&token))?;
        if proven == key {
            Ok(key)
        } else {
            Err("another key".to_owned())
        }
    }

    fn socket(&self, origin: &str, asked: &Asked) -> Result<(), String> {
        let Some(ticket) = asked.query.get("wsTicket") else {
            return self.session(origin, asked).map(drop);
        };
        let key = { self.good.lock().expect("good") }.tickets.remove(ticket);
        let proven = self.proven(origin, asked, Some(ticket))?;
        if Some(proven) == key {
            Ok(())
        } else {
            Err("another key".to_owned())
        }
    }

    fn machine(&self, origin: &str, asked: &Asked) -> Said {
        if asked.path == "/.well-known/t3/environment" {
            assert!(asked.headers.get(AUTHORIZATION).is_none());
            let id = self.claims.lock().expect("the claim").clone();
            let id = id.unwrap_or_else(|| MACHINE.to_owned());
            let body = json!({"environmentId": id, "label": "A  machine", "orchestrationProtocolVersion": 2});
            return (200, body);
        }
        if asked.path == "/oauth/token"
            && let Some(said) = self.trade_own(origin, asked)
        {
            return said;
        }
        if asked.path == "/oauth/token" {
            let form = asked.form();
            let way = { self.good.lock().expect("good") }
                .ways
                .remove(form.get("subject_token").map_or("", String::as_str));
            let proven = self.proven(origin, asked, None);
            if way.is_none() || proven.as_ref().ok() != way.as_ref() {
                return refused("another key");
            }
            if self.unapproved.load(Ordering::SeqCst) {
                let tag = "EnvironmentConnectApprovalPendingError";
                return (
                    403,
                    json!({"_tag": tag, "code": "connect_approval_pending", "traceId": "t"}),
                );
            }
            let token = self.make("session");
            let key = proven.expect("a key");
            { self.good.lock().expect("good") }
                .sessions
                .insert(token.clone(), key);
            let kind = self.kind.lock().expect("the kind").clone();
            let body = json!({
                "access_token": token, "token_type": kind.unwrap_or_else(|| "DPoP".to_owned()),
                "expires_in": HOUR, "scope": "x",
            });
            return (200, body);
        }
        let of_link = asked.path.starts_with("/api/connect/");
        let of_sign_ins = [
            "/api/auth/session",
            "/api/auth/pairing-token",
            "/api/auth/clients/revoke",
            "/api/talia/connect-right",
        ];
        if of_link || of_sign_ins.contains(&asked.path.as_str()) {
            return match self.own_session(origin, asked) {
                None => refused("no session"),
                Some(session) if of_link => self.own_link(&session, asked),
                Some(session) => self.sign_ins(&session, asked),
            };
        }
        // An address that says itself who may have it.
        if asked.path == "/open" {
            return (
                200,
                json!({"signed": asked.headers.contains_key(AUTHORIZATION)}),
            );
        }
        match self.session(origin, asked) {
            Err(why) => refused(&why),
            Ok(key) if asked.path == "/api/auth/websocket-ticket/media" => {
                let ticket = self.make("ticket");
                { self.good.lock().expect("good") }
                    .tickets
                    .insert(ticket.clone(), key);
                (200, json!({ "ticket": ticket }))
            }
            Ok(_) => (200, json!({"body": String::from_utf8_lossy(&asked.body)})),
        }
    }
}

/// A proof as a machine writes one, which says that it is `environment_id`.
pub fn signed_for(environment_id: &str, signature: &str) -> String {
    let says = talia_json::stringify(&json!({ "environmentId": environment_id }));
    format!("made-up.{}.{signature}", URL_SAFE_NO_PAD.encode(says))
}

/// A machine that is in nobody's account.
pub fn unlinked() -> Value {
    json!({
        "linked": false, "cloudUserId": null, "relayUrl": null, "relayIssuer": null,
        "managedTunnelActive": false, "publishAgentActivity": false, "linkRevoked": false,
        "linkableHere": true, "holdWebhooksWhileOffline": false,
    })
}

fn refused(why: &str) -> Said {
    let body = json!({
        "_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid", "reason": "invalid_credential",
        "traceId": "t", "why": why,
    });
    (401, body)
}

fn reply((status, body): Said) -> Response<Full<Bytes>> {
    let mut answer = Response::new(Full::from(talia_json::stringify(&body)));
    *answer.status_mut() = StatusCode::from_u16(status).expect("a status");
    answer
}

/// The socket of a client: it answers what keeps a connection up and what every window says of
/// itself, and leaves everything else open.
async fn stays_up(open: TokioIo<hyper::upgrade::Upgraded>) {
    let mut socket = WebSocketStream::from_raw_socket(open, Role::Server, None).await;
    while let Some(Ok(frame)) = socket.next().await {
        let Frame::Text(text) = frame else {
            continue;
        };
        let asked: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let answer = if asked["_tag"] == "Ping" {
            json!({"_tag": "Pong"})
        } else if asked["tag"] == "server.reportClientActivity" {
            json!({"_tag": "Exit", "requestId": asked["id"], "exit": {"_tag": "Success"}})
        } else {
            continue;
        };
        if socket.send(Frame::text(answer.to_string())).await.is_err() {
            return;
        }
    }
}
