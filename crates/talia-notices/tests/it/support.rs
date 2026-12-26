//! A server with this crate and stand-ins for all that it asks, and a push
//! service on 127.0.0.1 with a phone behind it that reads what comes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::handler::Handler;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum::routing::any_service;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::elliptic_curve::point::AffineCoordinates as _;
use p256::{PublicKey, SecretKey};
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hmac::{HMAC_SHA256, Key, sign};
use serde_json::{Value, json};
use talia_app::{App, ClientSession, Feature, Registry, RpcError, ServerOptions, Want, assemble};
use talia_auth::{Connection, NoOwners, Owner, SessionCheck, SessionOwners, TicketUse};
use talia_connect::{Account, NoPushSignature, PushSignature, PushSignatures, PushToken};
use talia_contracts::AuthEnvironmentScope;
use talia_kernel::{Cause, Env, ReactorList, ThreadShells};
use talia_model::{EventBody, EventDraft, EventId, StoredEvent, ThreadId, ThreadShell, Timestamp};
use talia_notices::{NoticesFeature, PushServices};
use talia_prims::{Clock, DateTimeUtc, ManualClock, SeededRandom, Uuids};
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// `NOW` of `tests/upstream/record.mjs`.
pub const START: i64 = 1_788_523_200_000;
pub const ENVIRONMENT: &str = "7a11a000-0000-4000-8000-000000000001";
pub const NOTICES: &str = "/api/connect/notices";
const PATIENCE: Duration = Duration::from_secs(20);
/// How long a push service has.
pub const ANSWERS: Duration = Duration::from_secs(20);

// The phone of RFC 8291.
pub const P256DH: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
pub const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
const SECRET: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
/// Two keys of an account service: points of the RFC's examples.
pub const KEY: &str =
    "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
pub const OTHER_KEY: &str = P256DH;

fn decoded(text: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(text).unwrap()
}

/// As a browser reads a notice (RFC 8291).
fn opened(body: &[u8]) -> Value {
    let hash = |key: &[u8], data: &[&[u8]]| {
        let tag = sign(&Key::new(HMAC_SHA256, key), &data.concat());
        tag.as_ref().to_vec()
    };
    let secret = SecretKey::from_slice(&decoded(SECRET)).unwrap();
    let (salt, rest) = body.split_at(16);
    assert_eq!(rest[..5], [0, 0, 16, 0, 65]);
    let (point, record) = rest[5..].split_at(65);
    let sender = PublicKey::from_sec1_bytes(point).unwrap();
    let shared = (sender.to_projective() * *secret.to_nonzero_scalar()).to_affine();
    let shared = hash(&decoded(AUTH), &[shared.x().as_ref()]);
    let phone = decoded(P256DH);
    let secret = hash(&shared, &[b"WebPush: info\0", &phone, point, &[1]]);
    let root = hash(salt, &[&secret]);
    let key = hash(&root, &[b"Content-Encoding: aes128gcm\0", &[1]]);
    let nonce = hash(&root, &[b"Content-Encoding: nonce\0", &[1]]);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key[..16]).unwrap());
    let nonce = Nonce::try_assume_unique_for_key(&nonce[..12]).unwrap();
    let mut record = record.to_vec();
    let text = key.open_in_place(nonce, Aad::empty(), &mut record).unwrap();
    let (last, text) = text.split_last().unwrap();
    assert_eq!(*last, 2);
    serde_json::from_slice(text).unwrap()
}

#[derive(Clone, Debug)]
pub struct Pushed {
    /// Without the slash: the name of the phone.
    pub phone: String,
    pub headers: HeaderMap,
    pub message: Value,
}

impl Pushed {
    pub fn kind(&self) -> &str {
        self.message["kind"].as_str().unwrap()
    }
    pub fn header(&self, name: &str) -> &str {
        self.headers[name].to_str().unwrap()
    }
}

/// A status, and a header with it.
type NextAnswer = (u16, Option<(&'static str, String)>);

#[derive(Default)]
struct Heard {
    /// It takes each notice and never answers.
    is_silent: AtomicBool,
    /// It refuses the signature of whatever goes to this phone.
    refused: Mutex<Option<&'static str>>,
    got: Mutex<Vec<Pushed>>,
    /// Without one, 201.
    answers: Mutex<VecDeque<NextAnswer>>,
}

pub struct PushService {
    pub origin: String,
    heard: Arc<Heard>,
    /// Of the machine that it is the push service of.
    rest: Rest,
}

/// When nothing goes on: each task of the crate sleeps until the test moves its
/// clock, or waits where the test holds it.
#[derive(Clone)]
struct Rest {
    clock: ManualClock,
    held: Arc<AtomicUsize>,
    tasks: TaskTracker,
}

impl Rest {
    async fn comes(&self) {
        // What was woken a moment ago is still counted as asleep.
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        let rests = || self.clock.sleepers() + self.held.load(Ordering::SeqCst) == self.tasks.len();
        soon("nothing goes on", rests).await;
    }
}

async fn takes(State(heard): State<Arc<Heard>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, 4096).await.unwrap();
    assert_eq!(parts.method, "POST");
    let phone = parts.uri.path()[1..].to_owned();
    heard.got.lock().unwrap().push(Pushed {
        phone: phone.clone(),
        headers: parts.headers,
        message: opened(&body),
    });
    if heard.is_silent.load(Ordering::SeqCst) {
        std::future::pending::<()>().await;
    }
    if *heard.refused.lock().unwrap() == Some(&*phone) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let answer = heard.answers.lock().unwrap().pop_front();
    let (status, header) = answer.unwrap_or((201, None));
    let mut response = StatusCode::from_u16(status).unwrap().into_response();
    if let Some((name, value)) = header {
        response.headers_mut().insert(name, value.parse().unwrap());
    }
    response
}

impl PushService {
    async fn open(rest: Rest) -> Self {
        let heard = Arc::new(Heard::default());
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0));
        let listener = listener.await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().fallback(takes).with_state(heard.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            origin,
            heard,
            rest,
        }
    }

    pub fn never_takes(&self, phone: &'static str) {
        *self.heard.refused.lock().unwrap() = Some(phone);
    }

    pub fn is_silent(&self, silent: bool) {
        self.heard.is_silent.store(silent, Ordering::SeqCst);
    }

    pub fn answers(&self, statuses: impl IntoIterator<Item = u16>) {
        let answers = statuses.into_iter().map(|status| (status, None));
        self.heard.answers.lock().unwrap().extend(answers);
    }

    pub fn answers_with(&self, status: u16, name: &'static str, value: &str) {
        let answer = (status, Some((name, value.to_owned())));
        self.heard.answers.lock().unwrap().push_back(answer);
    }

    pub fn got(&self) -> Vec<Pushed> {
        self.heard.got.lock().unwrap().clone()
    }

    /// Waits for so many, in all.
    pub async fn hears(&self, count: usize, what: &str) -> Vec<Pushed> {
        soon(what, || self.heard.got.lock().unwrap().len() >= count).await;
        self.got()
    }

    /// That there are so many, and that no other one comes.
    pub async fn hears_only(&self, count: usize, what: &str) -> Vec<Pushed> {
        self.rest.comes().await;
        let got = self.got();
        assert_eq!(got.len(), count, "{what}: {got:?}");
        got
    }
}

/// Waits for what goes on outside the test's own time, on the disk and the wire.
pub async fn soon(what: &str, holds: impl Fn() -> bool) {
    let waiting = async {
        while !holds() {
            tokio::task::yield_now().await;
        }
    };
    let waited = tokio::time::timeout(PATIENCE, waiting).await;
    assert!(waited.is_ok(), "{what}");
}

/// The time of the test, but for requests, which are always waited for:
/// otherwise a busy machine would look like a service that does not answer. Not
/// so where a test has one that does not.
struct Patient(Arc<World>);

impl Clock for Patient {
    fn now_millis(&self) -> i64 {
        self.0.clock.now_millis()
    }
    fn monotonic(&self) -> Duration {
        self.0.clock.monotonic()
    }
    fn sleep(&self, duration: Duration) -> talia_prims::clock::Sleep {
        if duration == ANSWERS && !self.0.gives_up.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        self.0.clock.sleep(duration)
    }
}

pub fn account(name: &str) -> Account {
    serde_json::from_value(json!(name)).unwrap()
}

/// What the rest of the server says, and what it was asked.
pub struct World {
    pub clock: ManualClock,
    /// By the id of the session.
    pub owners: Mutex<HashMap<String, Owner>>,
    pub gone: Mutex<HashSet<Owner>>,
    pub are_owners_read: Mutex<bool>,
    pub account: Mutex<Result<Option<Account>, NoPushSignature>>,
    /// The key of the account service.
    pub key: Mutex<Result<&'static str, NoPushSignature>>,
    /// What it was asked: the key alone, or a signature for whom.
    pub asked: Mutex<Vec<Option<String>>>,
    /// A thread without the usual.
    pub threads: Mutex<BTreeMap<String, Value>>,
    pub are_threads_read: Mutex<bool>,
    /// Whether a push service that does not answer is given up.
    pub gives_up: AtomicBool,
    /// Held by a test, no signature comes.
    pub signs: tokio::sync::Mutex<()>,
    /// How many wait for one.
    held: Arc<AtomicUsize>,
}

/// What each thread has that a test does not say.
pub fn base() -> Value {
    let recorded = include_str!("../upstream/expected/courses.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    recorded["base"].clone()
}

fn whole(id: &str, said: &Value) -> Value {
    let mut thread = base();
    let all = thread.as_object_mut().unwrap();
    all.insert("id".to_owned(), id.into());
    all.extend(said.as_object().unwrap().clone());
    thread
}

#[async_trait]
impl SessionCheck for World {
    async fn authenticate(&self, _: &Parts) -> Result<ClientSession, Response> {
        unreachable!("each route needs a scope")
    }
    /// `x-session` names the session. `narrow` may not read threads.
    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        assert_eq!(scope, AuthEnvironmentScope::OrchestrationRead);
        let id = parts.headers.get("x-session");
        let id = id.ok_or_else(|| StatusCode::UNAUTHORIZED.into_response())?;
        if id == "narrow" {
            return Err(StatusCode::FORBIDDEN.into_response());
        }
        Ok(ClientSession {
            session_id: id.to_str().unwrap().to_owned(),
            ..ClientSession::default()
        })
    }
    async fn authenticate_upgrade(
        &self,
        _: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        unreachable!("talia-notices has no socket")
    }
    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        unreachable!("talia-notices has no methods")
    }
    async fn connected(&self, _: &ClientSession) -> Connection {
        unreachable!("talia-notices has no socket")
    }
}

#[async_trait]
impl SessionOwners for World {
    async fn owner(&self, id: &str) -> Result<Option<Owner>, NoOwners> {
        Ok(self.owners.lock().unwrap().get(id).cloned())
    }
    async fn gone(&self, owners: Vec<Owner>) -> Result<Vec<Owner>, NoOwners> {
        if !*self.are_owners_read.lock().unwrap() {
            return Err(NoOwners);
        }
        let gone = self.gone.lock().unwrap();
        Ok(owners.into_iter().filter(|it| gone.contains(it)).collect())
    }
}

#[async_trait]
impl PushSignatures for World {
    async fn account(&self) -> Result<Option<Account>, NoPushSignature> {
        self.account.lock().unwrap().clone()
    }
    async fn sign(&self, audience: Option<&str>) -> Result<PushSignature, NoPushSignature> {
        let account = self.account.lock().unwrap().clone()?;
        let account = account.ok_or(NoPushSignature::NotLinked)?;
        if audience.is_some() {
            self.held.fetch_add(1, Ordering::SeqCst);
            drop(self.signs.lock().await);
            self.held.fetch_sub(1, Ordering::SeqCst);
        }
        let count = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(audience.map(str::to_owned));
            asked.len()
        };
        let public_key = (*self.key.lock().unwrap())?.to_owned();
        let until = self.clock.now_millis() + 12 * 3600 * 1000;
        let token = audience.map(|_| PushToken {
            token: format!("signature-{count}"),
            until: DateTimeUtc::from_millis(until).unwrap(),
        });
        Ok(PushSignature {
            public_key,
            token,
            account,
        })
    }
    fn environment_id(&self) -> Option<String> {
        Some(ENVIRONMENT.to_owned())
    }
}

#[async_trait]
impl ThreadShells for World {
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        if !*self.are_threads_read.lock().unwrap() {
            return Err(talia_kernel::cause("not now"));
        }
        let threads = self.threads.lock().unwrap();
        let found = ids.iter().filter_map(|id| threads.get(id.as_str()));
        Ok(found
            .map(|thread| serde_json::from_value(thread.clone()).unwrap())
            .collect())
    }
}

struct Surroundings {
    world: Arc<World>,
    store: Store,
    options: ServerOptions,
    reactors: Mutex<Option<Want<ReactorList>>>,
}

impl Feature for Surroundings {
    fn name(&self) -> &'static str {
        "surroundings"
    }
    fn register(&self, app: &mut Registry) {
        let clock: Arc<dyn Clock> = Arc::new(Patient(self.world.clone()));
        let random = Arc::new(SeededRandom::from_number(7));
        app.provides(Arc::new(self.options.clone()));
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(Env {
            clock: Arc::clone(&clock),
            uuids: Arc::new(Uuids::new(random, clock)),
        }));
        app.provides::<dyn SessionCheck>(self.world.clone());
        app.provides::<dyn SessionOwners>(self.world.clone());
        app.provides::<dyn PushSignatures>(self.world.clone());
        app.provides::<dyn ThreadShells>(self.world.clone());
        *self.reactors.lock().unwrap() = Some(app.wants());
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub text: String,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap()
    }
    pub fn reason(&self) -> String {
        let body = self.json();
        assert!(body["message"].as_str().unwrap().ends_with('.'), "{body}");
        body["reason"].as_str().unwrap().to_owned()
    }
}

pub struct Machine {
    pub world: Arc<World>,
    pub push: PushService,
    pub store: Store,
    reactors: Arc<ReactorList>,
    app: App,
    dir: TempDir,
}

impl Machine {
    /// Of `sessions` "phone" and "tablet" have a key; "browser" has none.
    pub async fn new() -> Self {
        let owners = [
            ("phone", Owner::Key("phone-key".to_owned())),
            ("phone-again", Owner::Key("phone-key".to_owned())),
            ("tablet", Owner::Key("tablet-key".to_owned())),
            ("browser", Owner::Session("browser".to_owned())),
        ];
        let owners = owners.map(|(id, owner)| (id.to_owned(), owner));
        let world = Arc::new(World {
            clock: ManualClock::at(START),
            owners: Mutex::new(HashMap::from(owners)),
            gone: Mutex::default(),
            are_owners_read: Mutex::new(true),
            account: Mutex::new(Ok(Some(account("the-account")))),
            key: Mutex::new(Ok(KEY)),
            asked: Mutex::default(),
            threads: Mutex::default(),
            are_threads_read: Mutex::new(true),
            gives_up: AtomicBool::default(),
            signs: tokio::sync::Mutex::default(),
            held: Arc::default(),
        });
        let dir = TempDir::new().unwrap();
        let store = Store::open(Options::new(StateDir::new(dir.path())));
        let store = store.await.unwrap();
        let project = "INSERT INTO projection_projects
            (project_id, title, workspace_root, scripts_json, created_at, updated_at)
            VALUES ('the-project', 'A project', '/workspace', '[]', ?1, ?1)";
        let written = store.write(move |tx| {
            tx.execute(project, ["2026-01-01T00:00:00.000Z"])?;
            Ok::<_, talia_store::Error>(())
        });
        written.await.unwrap();
        let push = PushService::open(Rest {
            clock: world.clock.clone(),
            held: world.held.clone(),
            tasks: TaskTracker::new(),
        });
        let push = push.await;
        Self::in_dir(world, push, store, dir).await
    }

    async fn in_dir(world: Arc<World>, mut push: PushService, store: Store, dir: TempDir) -> Self {
        let options = ServerOptions {
            host: None,
            port: 3773,
            base_dir: dir.path().to_owned(),
            state_dir: dir.path().to_owned(),
            cwd: dir.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        let surroundings = Surroundings {
            world: world.clone(),
            store: store.clone(),
            options,
            reactors: Mutex::default(),
        };
        let random = Arc::new(SeededRandom::from_number(1));
        let list = PushServices::on_this_machine(&push.origin);
        let notices = NoticesFeature::new(random, list);
        push.rest.tasks = notices.tasks();
        let app = assemble(&[&surroundings, &notices]).unwrap();
        for (_, _, hook) in &app.start {
            hook(CancellationToken::new()).await.unwrap();
        }
        let reactors = surroundings.reactors.into_inner().unwrap().unwrap();
        let machine = Self {
            reactors: Arc::clone(reactors.get().unwrap()),
            world,
            push,
            store,
            app,
            dir,
        };
        machine.rests().await;
        machine
    }

    pub async fn stop(&self) {
        for (_, hook) in &self.app.stop {
            hook().await.unwrap();
        }
    }

    /// Another server on the same files, `off` later.
    pub async fn restarts(self, off: Duration, meanwhile: impl FnOnce(&World)) -> Self {
        self.stop().await;
        self.world.clock.advance(off).await;
        meanwhile(&self.world);
        Self::in_dir(self.world, self.push, self.store, self.dir).await
    }

    pub fn file(&self) -> PathBuf {
        self.dir.path().join("secrets/phone-notices.bin")
    }

    /// Until nothing goes on any more: all was looked at, and each notice was
    /// taken, was given up or waits for its next try.
    pub async fn rests(&self) {
        self.push.rest.comes().await;
    }

    pub async fn passes(&self, seconds: u64) {
        for _ in 0..seconds {
            self.world.clock.advance(Duration::from_secs(1)).await;
            self.rests().await;
        }
    }

    /// `said` of the thread is new; null deletes it. The event follows.
    pub async fn thread(&self, id: &str, said: &Value) {
        let nothing = json!({});
        let thread = whole(id, if said.is_null() { &nothing } else { said });
        if said.is_null() {
            self.world.threads.lock().unwrap().remove(id);
        } else {
            let mut threads = self.world.threads.lock().unwrap();
            threads.insert(id.to_owned(), thread.clone());
        }
        self.happens(id, "thread.metadata-updated", thread).await;
    }

    pub async fn happens(&self, id: &str, kind: &str, payload: Value) {
        let body = EventBody::from_json(kind, payload).unwrap().unwrap();
        let at = Timestamp::from_epoch_millis(self.world.clock.now_millis()).unwrap();
        let draft = EventDraft::new(ThreadId::new(id).unwrap(), at, body);
        let event = StoredEvent {
            sequence: 1,
            command_id: None,
            event: draft.with_id(EventId::new("event").unwrap()),
        };
        for reactor in &self.reactors.0 {
            if reactor.filter().includes(&event.event.body) && reactor.wants(&event) {
                reactor.handle(&event).await.unwrap();
            }
        }
        self.rests().await;
    }

    pub async fn send(&self, request: Request) -> Answer {
        let router = self.app.http.iter().fold(Router::new(), |router, route| {
            router.route(&route.path, route.handler.clone())
        });
        let handler = any_service(router);
        let response = Handler::<(), ()>::call(handler, request, ()).await;
        let (parts, body) = response.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        Answer {
            status: parts.status.as_u16(),
            headers: parts.headers,
            text: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    pub async fn state(&self, session: &str) -> Value {
        let request = Request::builder().uri(NOTICES).header("x-session", session);
        let answer = self.send(request.body(Body::empty()).unwrap()).await;
        assert_eq!(answer.status, 200, "{answer:?}");
        answer.json()
    }

    /// `name`: of the route below `N`, or empty.
    pub async fn post(&self, session: &str, name: &str, body: &Value) -> Answer {
        let path = match name {
            "" => NOTICES.to_owned(),
            name => format!("{NOTICES}/{name}"),
        };
        let request = Request::post(path)
            .header("x-session", session)
            .header("content-type", "application/json");
        let request = request.body(Body::from(body.to_string())).unwrap();
        self.send(request).await
    }

    /// What a page sends for the phone `name`.
    pub fn subscription(&self, name: &str) -> Value {
        json!({
            "publicKey": KEY,
            "address": format!("{}/{name}", self.push.origin),
            "keys": { "p256dh": P256DH, "auth": AUTH },
            "onlyWhenNeeded": false,
        })
    }

    /// The device of `session` turns notices on, as the phone of the same name.
    pub async fn on(&self, session: &str) {
        let subscription = self.subscription(session);
        let answer = self.post(session, "", &subscription).await;
        assert_eq!(
            (answer.status, answer.text.as_str()),
            (200, "{\"ok\":true}")
        );
        self.rests().await;
        // The first look, half a second later at most.
        self.passes(1).await;
    }
}

/// `seconds` after the start, as text.
pub fn at(seconds: i64) -> String {
    DateTimeUtc::from_millis(START + seconds * 1000)
        .unwrap()
        .format_iso()
}

pub fn runs(seconds: i64) -> Value {
    json!({
        "status": "running", "activityRunStatus": "running", "latestRunId": "a-run",
        "updatedAt": at(seconds),
    })
}

pub fn asks(seconds: i64, id: &str) -> Value {
    let mut thread = runs(seconds);
    let request = json!({ "id": id, "kind": "command", "createdAt": at(seconds) });
    thread["pendingRuntimeRequest"] = request;
    thread
}

pub fn ends(seconds: i64, run: &str, status: &str) -> Value {
    json!({
        "status": status, "latestRunId": run, "latestRunCompletedAt": at(seconds),
        "updatedAt": at(seconds),
    })
}
