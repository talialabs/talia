//! Devices of Talia Connect while its account service is out: what holds for a day, what ends it,
//! and what is as before.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, RpcRequest, ViaTunnel};
use talia_auth::ConnectOutage;
use talia_prims::DateTimeUtc;
use tokio::sync::mpsc::unbounded_channel;

use crate::devices::{ends, gets_in_with, minutes, revoke, watched};
use crate::proofs::{Phone, renewing};
use crate::replay::{Chan, next_events};
use crate::support::{Answer, START, Server, SignedIn, post};

/// The link that the codes of these tests are made for (`devices.rs`).
const LINK: &str = "a link";
const DAY: i64 = 24 * 60;

/// What this server finds of the account service.
struct Outage {
    link: Mutex<Option<String>>,
    is_out: AtomicBool,
    asked: AtomicUsize,
    /// The link that is there once the service was asked.
    then: Mutex<Option<Option<String>>>,
}

#[async_trait]
impl ConnectOutage for Outage {
    async fn link(&self) -> Option<String> {
        self.link.lock().unwrap().clone()
    }
    async fn is_out(&self) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(then) = self.then.lock().unwrap().take() {
            *self.link.lock().unwrap() = then;
        }
        self.is_out.load(Ordering::SeqCst)
    }
}

struct Connect(Arc<Outage>);

impl Feature for Connect {
    fn name(&self) -> &'static str {
        "connect"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ConnectOutage>(self.0.clone());
    }
}

struct Stage {
    server: Server,
    service: Arc<Outage>,
    phone: Phone,
    count: AtomicUsize,
}

impl Stage {
    /// The service is out.
    async fn new() -> Self {
        let service = Arc::new(Outage {
            link: Mutex::new(Some(LINK.to_owned())),
            is_out: AtomicBool::new(true),
            asked: AtomicUsize::new(0),
            then: Mutex::default(),
        });
        Self {
            server: Server::start_with(None, &Connect(service.clone())).await,
            service,
            phone: Phone::new(),
            count: AtomicUsize::new(0),
        }
    }

    async fn restarted(self) -> Self {
        let others = Connect(self.service.clone());
        Self {
            server: self.server.restart_with(Some(&others)).await,
            ..self
        }
    }

    fn id(&self) -> String {
        format!("proof-{}", self.count.fetch_add(1, Ordering::SeqCst))
    }

    fn is_out(&self, is_out: bool) {
        self.service.is_out.store(is_out, Ordering::SeqCst);
    }

    fn asked(&self) -> usize {
        self.service.asked.load(Ordering::SeqCst)
    }

    /// The service vouches for the phone: its session, and the token of that.
    async fn gets_in(&self) -> (String, String) {
        gets_in_with(&self.server, &self.phone, &self.id()).await
    }

    fn proof(&self, phone: &Phone) -> String {
        phone.proof(&self.server, &self.id(), ("POST", "/oauth/token"), None)
    }

    async fn goes_on(&self, token: &str) -> Answer {
        let proof = self.proof(&self.phone);
        self.server.send(asks(token, &proof, true)).await
    }

    /// It goes on, and this is its token, how long it lasts and how long it can at most, in minutes.
    async fn went_on(&self, token: &str) -> (String, i64, i64) {
        let answer = self.goes_on(token).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(answer["token_type"], "DPoP");
        let minutes = |name: &str| {
            let seconds = answer[name].as_i64().unwrap();
            assert_eq!(seconds % 60, 0, "{name}");
            seconds / 60
        };
        (
            answer["access_token"].as_str().unwrap().to_owned(),
            minutes("expires_in"),
            minutes("connect_outage_ends_in"),
        )
    }

    async fn is_turned_away(&self, token: &str, why: &str) {
        let answer = self.goes_on(token).await;
        assert_eq!(answer.status, 401, "{why}: {}", answer.body);
    }

    async fn is_in(&self, token: &str) -> bool {
        let line = ("GET", "/api/auth/session");
        let proof = self
            .phone
            .proof(&self.server, &self.id(), line, Some(token));
        let authorization = format!("DPoP {token}");
        let shown = [("authorization", authorization.as_str()), ("dpop", &proof)];
        self.server.who_is(&shown).await["authenticated"] == true
    }

    async fn minutes(&self, count: i64) {
        minutes(&self.server, count.try_into().unwrap()).await;
    }

    /// Somebody sets the clock back.
    async fn back(&self, minutes: i64) {
        let now = DateTimeUtc::now(&self.server.clock).millis();
        self.server.clock.set_millis(now - minutes * 60_000).await;
    }

    /// Until when the owner sees that the phone is let in without the service.
    async fn shown(&self, owner: &SignedIn, session: &str) -> Option<String> {
        let list = clients(&self.server, owner).await;
        let mut list = list.as_array().unwrap().iter();
        let one = list.find(|one| one["sessionId"] == session)?;
        let until = one.get("connectOutageUntil")?;
        Some(until.as_str().unwrap().to_owned())
    }
}

/// The devices, as the owner's app is told of them.
async fn clients(server: &Server, owner: &SignedIn) -> Value {
    let (sender, mut events) = unbounded_channel();
    let mut request = RpcRequest::local("subscribeAuthAccess", json!({}));
    request.session = Arc::new(Server::session(&owner.id));
    let rpc = server.app.rpc.clone();
    let stream = tokio::spawn(async move { rpc.stream(request, &mut Chan(sender)).await });
    let first = next_events(&mut events, 1).await.remove(0);
    stream.abort();
    assert_eq!(first["type"], "snapshot", "{first}");
    first["payload"]["clientSessions"].clone()
}

fn asks(token: &str, proof: &str, is_outage: bool) -> Request<Body> {
    let mut form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={token}\
         &subject_token_type=urn:ietf:params:oauth:token-type:access_token\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
    );
    if is_outage {
        form += "&connect_outage=1";
    }
    Request::post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("dpop", proof)
        .body(Body::from(form))
        .unwrap()
}

fn time(minutes: i64) -> String {
    let time = DateTimeUtc::from_millis(START + minutes * 60_000);
    time.unwrap().format_iso()
}

#[tokio::test]
async fn a_device_stays_in_while_the_service_is_out_and_goes_back_to_it() {
    let stage = Stage::new().await;
    let owner = stage.server.sign_in().await;
    let (session, token) = stage.gets_in().await;
    let parts = Server::session(&session);
    let socket = stage.server.sessions.connected(&parts);
    let socket = socket.await;
    watched(&stage.server).await;
    assert_eq!(stage.shown(&owner, &session).await, None);

    stage.minutes(55).await;
    let (token, lasts, most) = stage.went_on(&token).await;
    assert_eq!((lasts, most), (10, DAY - 55));
    assert_eq!(stage.shown(&owner, &session).await, Some(time(DAY)));
    stage.minutes(9).await;
    let (token, lasts, most) = stage.went_on(&token).await;
    assert_eq!((lasts, most), (10, DAY - 64));
    stage.minutes(9).await;
    assert!(stage.is_in(&token).await);
    assert!(!socket.ended.is_cancelled(), "past the hour");

    // It is there again: this machine lengthens nothing, whatever the device says.
    stage.is_out(false);
    let answer = stage.goes_on(&token).await;
    assert_eq!(answer.status, 409, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer["_tag"], "TaliaConnectIsThereError");
    let (next, _) = stage.gets_in().await;
    assert_ne!(next, session);
    for id in [&session, &next] {
        assert_eq!(stage.shown(&owner, id).await, None);
    }
    stage.minutes(2).await;
    assert!(!stage.is_in(&token).await);
    watched(&stage.server).await;
    assert!(!socket.ended.is_cancelled(), "it has the next session");
}

#[tokio::test]
async fn it_ends_with_the_24th_hour_however_often_it_is_used() {
    let stage = Stage::new().await;
    let (session, mut token) = stage.gets_in().await;
    let parts = Server::session(&session);
    let socket = stage.server.sessions.connected(&parts);
    let socket = socket.await;
    let mut passed = 0;
    while passed + 9 < DAY {
        stage.minutes(9).await;
        passed += 9;
        let (next, lasts, most) = stage.went_on(&token).await;
        assert_eq!(most, DAY - passed);
        assert_eq!(lasts, most.min(10), "{passed}");
        token = next;
    }
    // This machine looked for the service itself each time.
    assert_eq!(i64::try_from(stage.asked()).unwrap(), passed / 9);
    assert!(!socket.ended.is_cancelled());
    // The time was moved on above while the socket's task was still reading, so it may look late. One
    // that begins now has looked before the time moves.
    drop(socket);
    while stage.server.clock.sleepers() > 0 {
        stage.server.settled().await;
    }
    let socket = stage.server.sessions.connected(&parts).await;
    watched(&stage.server).await;
    stage.minutes(DAY - passed - 1).await;
    assert!(stage.is_in(&token).await);
    assert!(!socket.ended.is_cancelled());
    stage.minutes(1).await;
    assert!(!stage.is_in(&token).await);
    ends(&socket).await;
    let asked = stage.asked();
    stage.is_turned_away(&token, "a day").await;
    assert_eq!(stage.asked(), asked, "nobody is asked for nothing");
}

#[tokio::test]
async fn only_a_new_yes_of_the_service_moves_the_end() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    // It is there for a moment and vouches for nobody.
    stage.minutes(20 * 60).await;
    stage.is_out(false);
    assert_eq!(stage.goes_on(&token).await.status, 409);
    stage.is_out(true);
    stage.minutes(5).await;
    let (first, _, most) = stage.went_on(&token).await;
    assert_eq!(most, 4 * 60 - 5);

    stage.minutes(55).await;
    let (_, second) = stage.gets_in().await;
    stage.minutes(3 * 60).await;
    stage
        .is_turned_away(&first, "a day after its own yes")
        .await;
    stage.minutes(16 * 60).await;
    let (_, _, most) = stage.went_on(&second).await;
    assert_eq!(most, 5 * 60);
}

#[tokio::test]
async fn a_restart_moves_nothing() {
    let mut stage = Stage::new().await;
    let (_, mut token) = stage.gets_in().await;
    for hours in 1..24 {
        stage.minutes(60).await;
        stage = stage.restarted().await;
        let (next, _, most) = stage.went_on(&token).await;
        assert_eq!(most, DAY - 60 * hours);
        assert!(stage.is_in(&next).await);
        token = next;
    }
    stage.minutes(60).await;
    stage = stage.restarted().await;
    assert!(!stage.is_in(&token).await);
    stage.is_turned_away(&token, "a day").await;
}

#[tokio::test]
async fn a_clock_that_is_set_back_ends_it() {
    for restarts in [false, true] {
        let mut stage = Stage::new().await;
        let (_, token) = stage.gets_in().await;
        stage.minutes(60).await;
        let (token, ..) = stage.went_on(&token).await;
        stage.back(30).await;
        if restarts {
            stage = stage.restarted().await;
        }
        assert!(!stage.is_in(&token).await, "{restarts}");
        stage.is_turned_away(&token, "set back").await;
        // Not either once it is right again.
        stage.minutes(31).await;
        stage.is_turned_away(&token, "right again").await;

        // The service has the last word, by whatever clock.
        let (_, token) = stage.gets_in().await;
        stage.minutes(60).await;
        assert_eq!(stage.went_on(&token).await.2, DAY - 60);
    }
}

/// Nobody asked for anything since the last time was written down.
#[tokio::test]
async fn a_clock_that_is_set_back_while_the_server_is_off_ends_it() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    stage.minutes(40).await;
    for (_, hook) in &stage.server.app.stop {
        hook().await.unwrap();
    }
    stage.back(10).await;
    let stage = stage.restarted().await;
    stage.is_turned_away(&token, "set back").await;
}

/// As a clock is that runs too fast and is put right, or one that somebody sets back often.
#[tokio::test]
async fn small_steps_back_are_counted() {
    let mut stage = Stage::new().await;
    let (_, mut token) = stage.gets_in().await;
    for step in 1..144 {
        stage.minutes(10).await;
        stage.back(1).await;
        if step % 50 == 0 {
            stage = stage.restarted().await;
        }
        let (next, _, most) = stage.went_on(&token).await;
        // A restart can cost what the clock went back by since the last look.
        assert!(most <= DAY - 10 * step + 2, "{step}: {most}");
        token = next;
    }
    stage.minutes(12).await;
    assert!(!stage.is_in(&token).await);
    stage.is_turned_away(&token, "a day has passed").await;
}

#[tokio::test]
async fn another_key_or_another_device_gets_nothing() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    stage.minutes(30).await;
    let other = Phone::called("another phone");
    let proof = stage.proof(&other);
    let answer = stage.server.send(asks(&token, &proof, true)).await;
    assert_eq!(answer.status, 401, "{}", answer.body);

    // One that was paired here directly goes on as it always did, and not by this.
    let paired = renewing(&stage.server, &other).await;
    let proof = stage.proof(&other);
    let answer = stage.server.send(asks(&paired, &proof, true)).await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    let proof = stage.proof(&other);
    let answer = stage.server.send(asks(&paired, &proof, false)).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert!(!answer.body.contains("connect_outage"), "{}", answer.body);
    assert_eq!(stage.asked(), 0, "a stranger has nobody asked");
}

#[tokio::test]
async fn a_proof_is_good_for_one_question() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    let proof = stage.proof(&stage.phone);
    stage.is_out(false);
    let answer = stage.server.send(asks(&token, &proof, true)).await;
    assert_eq!(answer.status, 409, "{}", answer.body);
    stage.is_out(true);
    let answer = stage.server.send(asks(&token, &proof, true)).await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert_eq!(stage.asked(), 1);
}

#[tokio::test]
async fn whoever_is_revoked_here_is_out_at_once_also_during_an_outage() {
    for by_device in [false, true] {
        let stage = Stage::new().await;
        let owner = stage.server.sign_in().await;
        let (session, token) = stage.gets_in().await;
        let parts = Server::session(&session);
        let socket = stage.server.sessions.connected(&parts);
        let socket = socket.await;
        stage.minutes(55).await;
        let (token, ..) = stage.went_on(&token).await;
        if by_device {
            let body = json!({ "proofKeyThumbprint": stage.phone.thumbprint() });
            let path = "/api/auth/connect-devices/revoke";
            let answer = post(path, &body, &[("cookie", &owner.cookie)]);
            let answer = stage.server.send(answer).await;
            assert_eq!(answer.body, "{\"revoked\":true}");
        } else {
            revoke(&stage.server, &owner, &session).await;
        }
        ends(&socket).await;
        assert!(!stage.is_in(&token).await);
        let asked = stage.asked();
        stage.is_turned_away(&token, "revoked").await;
        assert_eq!(stage.asked(), asked);
    }
}

/// The service said that this machine is no longer in the account, or it is in another.
#[tokio::test]
async fn a_clear_no_that_this_machine_hears_ends_it_at_once() {
    for now in [None, Some("another link")] {
        let stage = Stage::new().await;
        let (session, token) = stage.gets_in().await;
        let parts = Server::session(&session);
        let socket = stage.server.sessions.connected(&parts);
        let socket = socket.await;
        stage.minutes(55).await;
        let (token, ..) = stage.went_on(&token).await;
        stage.server.connect.linked_by(Some(LINK)).await;
        assert!(stage.is_in(&token).await, "nothing is new");

        *stage.service.link.lock().unwrap() = now.map(str::to_owned);
        stage.is_turned_away(&token, "another link").await;
        stage.server.connect.linked_by(now).await;
        assert!(!stage.is_in(&token).await);
        ends(&socket).await;
        // It is back in the account, which vouched for nobody since.
        *stage.service.link.lock().unwrap() = Some(LINK.to_owned());
        stage.is_turned_away(&token, "it was over").await;
    }
}

/// What the service itself vouched for lasts its hour, as before this, and does not go on.
#[tokio::test]
async fn a_clear_no_leaves_the_hour_of_the_service() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    stage.server.connect.linked_by(None).await;
    stage.minutes(59).await;
    assert!(stage.is_in(&token).await);
    stage.is_turned_away(&token, "there was a no").await;
    stage.minutes(1).await;
    assert!(!stage.is_in(&token).await);
}

#[tokio::test]
async fn a_no_that_comes_while_the_service_is_asked_counts() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    stage.minutes(55).await;
    *stage.service.then.lock().unwrap() = Some(None);
    stage.is_turned_away(&token, "no longer linked").await;
    assert_eq!(stage.asked(), 1);
    stage.minutes(5).await;
    assert!(!stage.is_in(&token).await);
}

#[tokio::test]
async fn nothing_goes_on_over_the_tunnel() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    let proof = stage.proof(&stage.phone);
    let mut request = asks(&token, &proof, true);
    request.extensions_mut().insert(ViaTunnel);
    let answer = stage.server.send(request).await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert_eq!(stage.asked(), 0);
}

/// An app that does not know of this, and a server that has no Talia Connect.
#[tokio::test]
async fn who_does_not_ask_for_it_gets_what_was_always_there() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    let proof = stage.proof(&stage.phone);
    let answer = stage.server.send(asks(&token, &proof, false)).await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert_eq!(stage.asked(), 0);

    let server = Server::unscripted().await;
    let phone = Phone::new();
    let (_, token) = gets_in_with(&server, &phone, "alone").await;
    let proof = phone.proof(&server, "goes on", ("POST", "/oauth/token"), None);
    let answer = server.send(asks(&token, &proof, true)).await;
    assert_eq!(answer.status, 401, "{}", answer.body);
    server.clock.advance(Duration::from_mins(61)).await;
    let owner = server.sign_in().await;
    let list = clients(&server, &owner).await.to_string();
    assert!(!list.contains("connectOutage"), "{list}");
}
