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
use tokio::sync::{Semaphore, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use url::form_urlencoded;

pub const MACHINE: &str = "environment-1";
/// Opens the machine for an app that was paired with it.
pub const PAIRED: &str = "made-up-paired";
/// What the machine calls that session.
pub const FIRST: &str = "the-first-session";
const HOUR: i64 = 60 * 60;
/// What a session may do that pairing by the address gave.
pub const SCOPE: &str = "orchestration:read access:write relay:configure";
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
    /// The version that the machine says it speaks at these addresses (`host`), when not its own.
    pub versions: Mutex<BTreeMap<String, i64>>,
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
    /// At which address (`host`) each request about a link came, and its path.
    pub linked_at: Mutex<Vec<(String, String)>>,
    /// Bodies of the requests about a link, in turn.
    pub said: Mutex<Vec<(String, Value)>>,
    /// The machines that ask to join the account, as the account service has them.
    pub waiting: Mutex<Vec<Value>>,
    /// A real server instead of the machine here, and the code that opens it.
    pub real: Mutex<Option<Real>>,
    /// What the machine tells of its addresses in its configuration, while it tells any.
    pub endpoints: Arc<Mutex<Option<Value>>>,
    /// The commands that came over any socket, by their ids and in turn.
    pub commands: Arc<Mutex<Vec<String>>>,
    /// The machine says that it did them. Until then none has an answer.
    pub confirms: watch::Sender<bool>,
    /// How often the sockets of all clients were ended.
    pub ended: watch::Sender<u64>,
    /// The token of a device that was paired with the machine. It is good at any address but the
    /// one the account gives, where a session of the account is good as well.
    pub paired: Mutex<Option<String>>,
    /// What the machine was sent to be let in with, and at which address (`host`).
    pub signed: Mutex<Vec<(String, String)>>,
    /// What it was sent for a session, and at which address.
    pub redeemed: Mutex<Vec<(String, String)>>,
    /// Codes to pair with the machine by its address, and whether it renews a session of each that
    /// is bound to a key. A code that a starting server prints is one that it does not renew.
    pub printed: Mutex<BTreeMap<String, bool>>,
    /// The codes that came without a proof of a key.
    pub bare: Mutex<Vec<String>>,
    /// What was asked for with each code that is good for whoever has it.
    pub wanted: Mutex<Vec<Value>>,
    /// The same with each that is good for this device's key alone.
    pub wanted_bound: Mutex<Vec<Value>>,
    /// At these hosts a proof is for an encrypted address. What comes there is not encrypted all the
    /// same.
    pub encrypted: Mutex<HashSet<String>>,
    /// What a session may do that the machine renewed, when not [`SCOPE`].
    pub scope: Mutex<Option<&'static str>>,
    /// The machine gives nothing for a code that comes without a proof.
    pub gives_nothing_plain: AtomicBool,
    /// With what the machine answers instead of giving a code to pair with.
    pub gives_no_codes: Mutex<Option<u16>>,
    /// What the machine says to a renewal instead of granting it.
    pub on_renewal: Mutex<Option<(u16, Value)>>,
    /// What the machine says of a session that it does not take: "session_expired", say.
    pub over: Mutex<Option<&'static str>>,
    /// The machine can go on letting a device in while the account service is out.
    pub outlasts: AtomicBool,
    /// Through its tunnel as well, which is the address that the account gives.
    pub outlasts_by_tunnel: AtomicBool,
    /// It finds that service out itself. Otherwise it says that it is there.
    pub finds_out: AtomicBool,
    /// What it says to a device that asks for that instead of granting or refusing it by itself.
    pub on_outage: Mutex<Option<(u16, Value)>>,
    /// The sessions it was sent for that, each with the address (`host`).
    pub outlasting: Mutex<Vec<(String, String)>>,
    /// The machine knows nothing of pairing an address directly.
    pub is_older: AtomicBool,
    /// It gives a session for the key of a device that has a plain one, which ends with that.
    pub gives_over_ssh: AtomicBool,
    /// What was asked for with each code for that.
    pub wanted_own: Mutex<Vec<Value>>,
    /// The sessions that were ended by their names, in turn. That of the plain one is [`FIRST`].
    pub ended_ones: Mutex<Vec<String>>,
    /// The account service can sign an app out, and the page has it confirm the app's key.
    pub knows_apps: AtomicBool,
    /// The keys of the apps that are signed in, or were.
    pub apps: Mutex<BTreeMap<String, App>>,
    /// The key that the page has asked a code for, and the code.
    app_code: Mutex<Option<(String, String)>>,
    /// What is good now.
    good: Mutex<Good>,
}

/// An app as the account's list has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub confirmed: bool,
    pub ended: bool,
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
    /// When the account service said yes to each, and at which address.
    vouched: BTreeMap<String, (i64, String)>,
    tickets: BTreeMap<String, String>,
    /// Pairing codes by their id, each with the key that it is bound to.
    codes: BTreeMap<String, (String, String)>,
    /// Every token of a device that such a code let in, with its key: it is good for the next one.
    direct: BTreeMap<String, String>,
    /// The codes that a plain session had made for the key of its own device, by their id.
    own_codes: HashSet<String>,
    /// Every token that came of those, with what the machine calls its session.
    own: BTreeMap<String, String>,
    proofs: HashSet<String>,
}

impl Good {
    fn end_own(&mut self, session: Option<&str>) -> bool {
        let its = { self.own.iter() }.filter(|(_, of)| session.is_none_or(|one| *of == one));
        let its: Vec<String> = its.map(|(token, _)| token.clone()).collect();
        for token in &its {
            self.own.remove(token);
            self.sessions.remove(token);
            self.direct.remove(token);
        }
        !its.is_empty()
    }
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

    /// Its owner takes the devices away that were paired directly.
    pub fn end_direct(&self) {
        let mut good = self.good.lock().expect("good");
        for token in std::mem::take(&mut good.direct).into_keys() {
            good.sessions.remove(&token);
        }
    }

    /// Takes back what it gave over SSH, and not what gave that.
    pub fn end_given(&self) {
        self.good.lock().expect("good").end_own(None);
    }

    /// Takes nothing any more that it gave over SSH, though none of it was ended.
    pub fn refuses_given(&self) {
        let mut good = self.good.lock().expect("good");
        let its: Vec<String> = good.own.keys().cloned().collect();
        for token in its {
            good.sessions.remove(&token);
            good.direct.remove(&token);
        }
    }

    /// Takes back what it gave at this address (`host`), and nothing else.
    pub fn end_direct_at(&self, host: &str) {
        let signed = self.signed.lock().expect("signed").clone();
        let mut good = self.good.lock().expect("good");
        for (_, sent) in signed.iter().filter(|(at, _)| at == host) {
            let token = sent.strip_prefix("DPoP ").expect("a bound one");
            good.direct.remove(token);
            good.sessions.remove(token);
        }
    }

    /// Takes this one back.
    pub fn end_token(&self, token: &str) {
        let mut good = self.good.lock().expect("good");
        good.direct.remove(token);
        good.sessions.remove(token);
    }

    /// How many tokens of devices are good that were paired directly.
    pub fn direct_devices(&self) -> usize {
        self.good.lock().expect("good").direct.len()
    }

    /// Requests that are called so in `heard` wait until [`StandIn::lets_go`].
    pub fn holds(&self, what: &str) {
        let mut held = self.held.lock().expect("what waits");
        held.insert(what.to_owned(), Arc::new(Semaphore::new(0)));
    }

    pub fn lets_go(&self, what: &str) {
        let held = self.held.lock().expect("what waits").remove(what);
        held.expect("it is held").add_permits(1000);
    }

    /// How many pairing codes are good.
    pub fn codes(&self) -> usize {
        self.good.lock().expect("good").codes.len()
    }

    /// Takes every token of the account back, and not what renews them.
    pub fn end_access(&self) {
        self.good.lock().expect("good").access.clear();
    }

    /// Every client loses its connection.
    pub fn ends_sockets(&self) {
        self.ended.send_modify(|count| *count += 1);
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
        let mut state = asked["state"].clone();
        if self.knows_apps.load(Ordering::SeqCst)
            && let Some(key) = asked.get("key").filter(|key| !self.is_ended(key))
        {
            let code = self.make("app-code");
            state = format!("{state}.{code}");
            *self.app_code.lock().expect("the code") = Some((key.clone(), code));
        }
        format!(
            "http://127.0.0.1:{}/callback?code=code-1&state={state}",
            asked["port"]
        )
    }

    fn is_ended(&self, key: &str) -> bool {
        let apps = self.apps.lock().expect("the apps");
        apps.get(key).is_some_and(|app| app.ended)
    }

    /// Somebody signs an app of the account out, on the page.
    pub fn signs_out(&self, key: &str) {
        let mut apps = self.apps.lock().expect("the apps");
        apps.entry(key.to_owned()).or_default().ended = true;
    }

    /// Why the service lets an app with this key in no more, if so. None: it has shown no key.
    fn shut(&self, key: Option<&str>) -> Option<Said> {
        let apps = self.apps.lock().expect("the apps");
        let app = key.and_then(|key| apps.get(key));
        let why = if app.is_some_and(|app| app.ended) {
            "ended"
        } else if apps.values().any(|app| app.ended) && !app.is_some_and(|app| app.confirmed) {
            "unconfirmed"
        } else {
            return None;
        };
        let body = json!({"_tag": "RelayAuthInvalidError", "code": "auth_invalid",
            "reason": "invalid_bearer", "appSignIn": why, "traceId": "t"});
        Some((401, body))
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
            says["iat"].is_i64(),
            says["ath"].as_str().map(str::to_owned) == token.map(hashed),
        ];
        if looks.contains(&false) {
            return Err(format!("{looks:?}: {says}"));
        }
        // A server that is none of these looks at the real time.
        let made = says["iat"].as_i64().unwrap_or_default();
        if (made - now).abs() >= 30 {
            return Err(OUT_OF_TIME.to_owned());
        }
        let once = says["jti"].as_str().unwrap_or_default().to_owned();
        let mut good = self.good.lock().expect("good");
        if once.len() != 36 || !good.proofs.insert(once) {
            return Err("a proof of before".to_owned());
        }
        let named = json!({"crv": jwk["crv"], "kty": jwk["kty"], "x": jwk["x"], "y": jwk["y"]});
        Ok(hashed(&talia_json::stringify(&named)))
    }

    /// What this request waits for: by its name, or by that and the host it was sent to.
    fn holds_up(&self, what: &str, host: &str) -> Option<Arc<Semaphore>> {
        let held = self.held.lock().expect("what waits");
        let host = host.split(':').next().unwrap_or_default();
        let one = held
            .get(what)
            .or_else(|| held.get(&format!("{what} at {host}")));
        one.cloned()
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
            self.holds_up(&what, asked.header("host")),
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
        // A machine is at every address at which it was asked, and believes no proof for another.
        let host = asked.header("host");
        let is_encrypted = self.encrypted.lock().expect("encrypted").contains(host);
        let here = format!("http{}://{host}", if is_encrypted { "s" } else { "" });
        let origin = if origin == self.machine {
            &*here
        } else {
            origin
        };
        let is_socket = asked.path.starts_with("/ws") || asked.path == "/api/preview/tunnel";
        if origin != self.service && is_socket {
            return Ok(match self.socket(origin, &asked) {
                Ok(()) => {
                    let upgrading =
                        hyper::upgrade::on(Request::from_parts(parts, Full::<Bytes>::default()));
                    // Open until the app lets go.
                    let is_main = asked.path == "/ws";
                    let endpoints = Arc::clone(&self.endpoints);
                    let mut ended = self.ended.subscribe();
                    let commands = Arc::clone(&self.commands);
                    let confirms = self.confirms.subscribe();
                    tokio::spawn(async move {
                        let Ok(open) = upgrading.await else {
                            return;
                        };
                        let mut open = TokioIo::new(open);
                        if is_main {
                            tokio::select! {
                                () = stays_up(open, &endpoints, &commands, confirms) => {}
                                _ = ended.changed() => {}
                            }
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
                Err(why) => reply(self.turns_down(&why)),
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

    /// The machine's routes under `/api/connect/`, for a session that was paired.
    fn own_link(&self, asked: &Asked) -> Said {
        if asked.token("Bearer ") != PAIRED {
            return refused("no session");
        }
        let at = (asked.header("host").to_owned(), asked.path.clone());
        self.linked_at.lock().expect("where").push(at);
        let body = self.note(asked);
        let mut link = self.link.lock().expect("the link");
        match (asked.method.as_str(), asked.path.as_str()) {
            ("GET", "/api/connect/link-state") => (200, link.clone()),
            ("POST", "/api/talia/connect-right") => {
                link["linkableHere"] = json!(true);
                (200, json!({"connectRight": "has"}))
            }
            ("POST", "/api/connect/link-proof") if link["linkableHere"] == json!(false) => {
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
                // Talia's own can be asked for alone.
                if body.get("publishAgentActivity").is_some() {
                    for name in ["publishAgentActivity", "holdWebhooksWhileOffline"] {
                        link[name] = body[name].clone();
                    }
                }
                // Talia's own stays as it is when it is not said.
                if let Some(on) = body.get("accountDevicesAtHome") {
                    link["accountDevicesAtHome"] = on.clone();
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
        if account() {
            let token = Some(asked.token("Bearer "));
            // Beside the token, and for that one.
            let shown = self.proven(origin, asked, token).ok();
            if let Some(no) = self.shut(shown.as_deref()) {
                return no;
            }
        }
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
                if self.knows_apps.load(Ordering::SeqCst) {
                    let named = (key.clone(), field("app_code").to_owned());
                    let mut waits = self.app_code.lock().expect("the code");
                    let confirmed = waits.as_ref() == Some(&named);
                    if confirmed {
                        *waits = None;
                    }
                    let mut apps = self.apps.lock().expect("the apps");
                    let app = apps.entry(key.clone()).or_default();
                    app.confirmed |= confirmed && !app.ended;
                    field("app_name").clone_into(&mut app.name);
                }
                if let Some(no) = self.shut(Some(&key)) {
                    return no;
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
            ("GET", "/v1/client/t3chat-link") if account() => {
                let limit = json!({"available": false, "link": null, "maxTunnelsOverride": 5});
                (200, limit)
            }
            ("GET", "/v1/client/app-sign-ins") if account() => {
                if !self.knows_apps.load(Ordering::SeqCst) {
                    return (404, Value::Null);
                }
                let apps = self.apps.lock().expect("the apps");
                let at = "2026-12-26T10:00:00.000Z";
                let apps: Vec<_> = { apps.iter() }
                    .map(|(key, app)| {
                        json!({
                            "key": key, "name": app.name, "system": "Linux", "firstUsedAt": at,
                            "lastUsedAt": at, "confirmed": app.confirmed,
                            "endedAt": app.ended.then_some(at),
                        })
                    })
                    .collect();
                (200, json!({ "apps": apps }))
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
                // As the service does: the key that the token is bound to, before the proof.
                if let Some(no) = self.shut(Some(&key)) {
                    return no;
                }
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

    fn turns_down(&self, why: &str) -> Said {
        // As a machine says it (`talia-auth`, `dpop.rs`): that is about the proof, and what it was sent
        // with may be good.
        if why == OUT_OF_TIME {
            return unproven();
        }
        let (status, mut body) = refused(why);
        if let Some(over) = *self.over.lock().expect("why") {
            body["credentialFailureReason"] = over.into();
        }
        (status, body)
    }

    /// Whether the session is good, and the proof of the key it is bound to.
    fn session(&self, origin: &str, asked: &Asked) -> Result<String, String> {
        let host = asked.header("host").to_owned();
        let own = format!("http://{host}") != self.machine;
        let sent = asked.header("authorization").to_owned();
        self.signed.lock().expect("signed").push((host, sent));
        if own && !asked.header("authorization").starts_with("DPoP ") {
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

    /// A session of a device that is paired directly: for a code, or for its last one. None when it
    /// is neither.
    fn direct(&self, origin: &str, asked: &Asked, subject: &str, kind: &str) -> Option<Said> {
        let renews = kind == "urn:ietf:params:oauth:token-type:access_token";
        let (code, key) = {
            let good = self.good.lock().expect("good");
            let code = { good.codes.iter() }.find(|(_, (code, _))| code == subject);
            match code {
                Some((id, (_, key))) => (Some(id.clone()), Some(key.clone())),
                None if renews => (None, good.direct.get(subject).cloned()),
                None => return None,
            }
        };
        let proven = match self.proven(origin, asked, None) {
            Err(why) if key.is_some() => return Some(self.turns_down(&why)),
            proven => proven.ok(),
        };
        let Some(key) = key.filter(|key| proven.as_ref() == Some(key)) else {
            return Some(self.turns_down("another key, or it was taken away"));
        };
        if code.is_some() && self.unapproved.load(Ordering::SeqCst) {
            return Some((500, json!({})));
        }
        let token = self.make("direct");
        let mut good = self.good.lock().expect("good");
        let mut own = good.own.get(subject).cloned();
        if let Some(id) = code {
            good.codes.remove(&id);
            own = good.own_codes.remove(&id).then(|| hashed(&token));
        }
        good.sessions.insert(token.clone(), key.clone());
        good.direct.insert(token.clone(), key);
        let mut body = json!({
            "access_token": token, "token_type": "DPoP", "expires_in": HOUR,
            "scope": self.scope.lock().expect("the scope").unwrap_or(SCOPE),
        });
        if let Some(session) = own {
            if !renews {
                body["session_id"] = session.as_str().into();
            }
            good.own.insert(token, session);
        }
        Some((200, body))
    }

    /// A session for a code that was printed, or for one that is bound to nothing. None when it is
    /// neither.
    fn by_address(&self, origin: &str, asked: &Asked, subject: &str) -> Option<Said> {
        let made = {
            let good = self.good.lock().expect("good");
            let mut codes = good.codes.iter();
            let its = codes.find(|(_, (code, key))| code == subject && key.is_empty());
            its.map(|(id, _)| id.clone())
        };
        let printed = { self.printed.lock().expect("the codes") }
            .get(subject)
            .copied();
        let renews = printed.or_else(|| made.is_some().then_some(true))?;
        let is_bare = asked.header("dpop").is_empty();
        if is_bare {
            { self.bare.lock().expect("bare") }.push(subject.to_owned());
            if self.gives_nothing_plain.load(Ordering::SeqCst) {
                return Some((500, json!({})));
            }
        }
        let key = match is_bare {
            true => None,
            false => match self.proven(origin, asked, None) {
                Ok(key) => Some(key),
                Err(_) => return Some(unproven()),
            },
        };
        { self.printed.lock().expect("the codes") }.remove(subject);
        let token = self.make(if key.is_some() { "direct" } else { "plain" });
        let mut good = self.good.lock().expect("good");
        if let Some(id) = made {
            good.codes.remove(&id);
        }
        let kind = match key {
            Some(key) => {
                good.sessions.insert(token.clone(), key.clone());
                if renews {
                    good.direct.insert(token.clone(), key);
                }
                "DPoP"
            }
            None => {
                *self.paired.lock().expect("the token") = Some(token.clone());
                "Bearer"
            }
        };
        let body = json!({
            "access_token": token, "token_type": kind, "expires_in": HOUR, "scope": SCOPE,
        });
        Some((200, body))
    }

    /// The next session without the account service, for ten minutes and for a day at most after that
    /// said yes.
    fn outlasts(&self, origin: &str, asked: &Asked, subject: &str) -> Said {
        let host = asked.header("host").to_owned();
        { self.outlasting.lock().expect("what was asked") }
            .push((host.clone(), subject.to_owned()));
        let proven = self.proven(origin, asked, None);
        if let Some(said) = self.on_outage.lock().expect("the answer").clone() {
            return said;
        }
        if !self.outlasts.load(Ordering::SeqCst) {
            return refused("it knows no such thing");
        }
        if !self.finds_out.load(Ordering::SeqCst) {
            let body = json!({"_tag": "TaliaConnectIsThereError", "code": "connect_is_there",
                "traceId": "t"});
            return (409, body);
        }
        let (key, vouched) = {
            let good = self.good.lock().expect("good");
            let key = good.sessions.get(subject).cloned();
            (key, good.vouched.get(subject).cloned())
        };
        let left = vouched.filter(|(_, at)| *at == host).map(|(at, _)| {
            let passed = (self.now.load(Ordering::SeqCst) - at) / 1000;
            24 * HOUR - passed
        });
        let Some(left) = left.filter(|left| *left > 0 && key.is_some() && proven.ok() == key)
        else {
            return self.turns_down("another key, or it is over");
        };
        let token = self.make("without");
        let mut good = self.good.lock().expect("good");
        good.sessions.insert(token.clone(), key.expect("a key"));
        let body = json!({
            "access_token": token, "token_type": "DPoP", "expires_in": left.min(10 * 60),
            "scope": "x", "connect_outage_ends_in": left,
        });
        (200, body)
    }

    fn machine(&self, origin: &str, asked: &Asked) -> Said {
        if asked.path == "/.well-known/t3/environment" {
            assert!(asked.headers.get(AUTHORIZATION).is_none());
            let id = self.claims.lock().expect("the claim").clone();
            let id = id.unwrap_or_else(|| MACHINE.to_owned());
            let versions = self.versions.lock().expect("the versions");
            let version = versions.get(asked.header("host")).copied().unwrap_or(2);
            let pairs = !self.is_older.load(Ordering::SeqCst);
            let body = json!({
                "environmentId": id, "label": "A  machine", "orchestrationProtocolVersion": version,
                "capabilities": {"accessTokenRenewal": pairs, "sessionKeyPairing": pairs,
                    "ownKeyPairing": self.gives_over_ssh.load(Ordering::SeqCst),
                    "connectOutageRenewal": self.outlasts.load(Ordering::SeqCst),
                    "connectOutageTunnel": self.outlasts_by_tunnel.load(Ordering::SeqCst)},
            });
            return (200, body);
        }
        if asked.path == "/oauth/token" {
            let form = asked.form();
            let subject = form.get("subject_token").map_or("", String::as_str);
            if form.get("connect_outage").is_some_and(|asks| asks == "1") {
                return self.outlasts(origin, asked, subject);
            }
            { self.redeemed.lock().expect("redeemed") }
                .push((asked.header("host").to_owned(), subject.to_owned()));
            let kind = form.get("subject_token_type").map_or("", String::as_str);
            if let Some(said) = self.by_address(origin, asked, subject) {
                return said;
            }
            let renews = kind == "urn:ietf:params:oauth:token-type:access_token";
            let on_renewal = self.on_renewal.lock().expect("the answer").clone();
            if let Some(said) = on_renewal.filter(|_| renews) {
                return said;
            }
            if let Some(said) = self.direct(origin, asked, subject, kind) {
                return said;
            }
            let way = { self.good.lock().expect("good") }.ways.remove(subject);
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
            let now = self.now.load(Ordering::SeqCst);
            {
                let mut good = self.good.lock().expect("good");
                good.sessions.insert(token.clone(), key);
                let at = (now, asked.header("host").to_owned());
                good.vouched.insert(token.clone(), at);
            }
            let kind = self.kind.lock().expect("the kind").clone();
            let body = json!({
                "access_token": token, "token_type": kind.unwrap_or_else(|| "DPoP".to_owned()),
                "expires_in": HOUR, "scope": "x",
            });
            return (200, body);
        }
        if asked.path.starts_with("/api/connect/") || asked.path == "/api/talia/connect-right" {
            return self.own_link(asked);
        }
        // An address that says itself who may have it.
        if asked.path == "/open" {
            return (
                200,
                json!({"signed": asked.headers.contains_key(AUTHORIZATION)}),
            );
        }
        match self.session(origin, asked) {
            Err(why) => self.turns_down(&why),
            Ok(key) if asked.path == "/api/auth/websocket-ticket/media" => {
                let ticket = self.make("ticket");
                { self.good.lock().expect("good") }
                    .tickets
                    .insert(ticket.clone(), key);
                (200, json!({ "ticket": ticket }))
            }
            Ok(key) if asked.path == "/api/auth/pairing-token" => {
                if let Some(status) = *self.gives_no_codes.lock().expect("the answer") {
                    return (status, json!({"error": "It gives none."}));
                }
                let body: Value = serde_json::from_slice(&asked.body).expect("a body");
                let is_bound = body["bindToSessionKey"] == true;
                let own = body["ownKeyThumbprint"].as_str().map(str::to_owned);
                let is_own = own.is_some();
                let key = own.unwrap_or(if is_bound { key } else { String::new() });
                let wanted = match (is_own, is_bound) {
                    (true, _) => &self.wanted_own,
                    (_, true) => &self.wanted_bound,
                    _ => &self.wanted,
                };
                wanted.lock().expect("wanted").push(body);
                let (id, code) = (self.make("link"), self.make("code"));
                let mut good = self.good.lock().expect("good");
                good.codes.insert(id.clone(), (code.clone(), key));
                let expires = "2030-01-01T00:00:00.000Z";
                let mut body = json!({"id": id, "credential": code, "expiresAt": expires});
                if is_own {
                    body["endsWith"] = FIRST.into();
                    good.own_codes.insert(id);
                }
                (200, body)
            }
            Ok(_) if asked.path == "/api/auth/pairing-links/revoke" => {
                let body: Value = serde_json::from_slice(&asked.body).expect("a body");
                let id = body["id"].as_str().expect("an id");
                let gone = { self.good.lock().expect("good") }.codes.remove(id);
                (200, json!({"revoked": gone.is_some()}))
            }
            Ok(_)
                if asked.path == "/api/auth/session"
                    && asked.token("DPoP ").contains("-direct-") =>
            {
                let id = hashed(asked.token("DPoP "));
                (200, json!({"sessionId": id, "scopes": []}))
            }
            Ok(_) if asked.path == "/api/auth/clients/revoke" => {
                let body: Value = serde_json::from_slice(&asked.body).expect("a body");
                assert_ne!(body["sessionId"], hashed(asked.token("DPoP ")), "itself");
                let named = body["sessionId"].as_str().expect("a name").to_owned();
                self.ended_ones
                    .lock()
                    .expect("the ended ones")
                    .push(named.clone());
                let mut good = self.good.lock().expect("good");
                if named == FIRST {
                    assert_eq!(asked.token("Bearer "), "", "itself");
                    good.end_own(None);
                    *self.paired.lock().expect("the token") = None;
                    return (200, json!({"revoked": true}));
                }
                if good.end_own(Some(&named)) {
                    return (200, json!({"revoked": true}));
                }
                let its = { good.sessions.keys() }.find(|token| body["sessionId"] == hashed(token));
                let its = its.cloned();
                if let Some(token) = &its {
                    good.sessions.remove(token);
                    good.direct.remove(token);
                }
                (200, json!({"revoked": its.is_some()}))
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

/// Why a proof is not taken that was made too long ago, or is of a time to come.
const OUT_OF_TIME: &str = "a proof of another time";

/// The proof is not taken, whatever it was sent with.
pub fn unproven() -> Said {
    let (status, mut body) = refused("no proof");
    body["dpopFailureReason"] = "time_window".into();
    (status, body)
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
async fn stays_up(
    open: TokioIo<hyper::upgrade::Upgraded>,
    endpoints: &Mutex<Option<Value>>,
    commands: &Mutex<Vec<String>>,
    mut confirms: watch::Receiver<bool>,
) {
    let mut socket = WebSocketStream::from_raw_socket(open, Role::Server, None).await;
    // The commands that have no answer yet.
    let mut waiting: Vec<Value> = Vec::new();
    loop {
        let answered = match *confirms.borrow_and_update() {
            true => std::mem::take(&mut waiting),
            false => Vec::new(),
        };
        for id in answered {
            let done = json!({"_tag": "Success", "value": {"sequence": 1}});
            let answer = json!({"_tag": "Exit", "requestId": id, "exit": done});
            if socket.send(Frame::text(answer.to_string())).await.is_err() {
                return;
            }
        }
        let frame = tokio::select! {
            frame = socket.next() => frame,
            Ok(()) = confirms.changed() => continue,
        };
        let Some(Ok(frame)) = frame else {
            return;
        };
        let Frame::Text(text) = frame else {
            continue;
        };
        let asked: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if asked["tag"] == "orchestration.dispatchCommand" {
            let id = asked["payload"]["commandId"].as_str().unwrap_or_default();
            commands.lock().expect("the commands").push(id.to_owned());
            waiting.push(asked["id"].clone());
            continue;
        }
        let answer = if asked["_tag"] == "Ping" {
            json!({"_tag": "Pong"})
        } else if asked["tag"] == "server.reportClientActivity" {
            json!({"_tag": "Exit", "requestId": asked["id"], "exit": {"_tag": "Success"}})
        } else if asked["tag"] == "peerLinks.pairClient" {
            let offer = json!({"type": "credential", "environmentId": "elsewhere", "label": "Tide",
                "urls": ["https://tide.example.org"], "credential": "ABCDEFGH2345",
                "expiresAt": "2026-12-21T12:00:00.000Z"});
            json!({"_tag": "Exit", "requestId": asked["id"],
                "exit": {"_tag": "Success", "value": offer}})
        } else if asked["tag"] == "subscribeServerConfig" {
            let Some(told) = endpoints.lock().expect("the addresses").clone() else {
                continue;
            };
            let config = json!({"type": "snapshot", "config": {"directEndpoints": told}});
            json!({"_tag": "Chunk", "requestId": asked["id"], "values": [config]})
        } else {
            continue;
        };
        if socket.send(Frame::text(answer.to_string())).await.is_err() {
            return;
        }
    }
}
