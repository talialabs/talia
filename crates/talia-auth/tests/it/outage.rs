//! Devices of Talia Connect while its account service is out: what holds for a day, what ends it,
//! and what is as before.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, RpcRequest, ViaHome, ViaTunnel};
use talia_auth::{ConnectDevice, ConnectOutage};
use talia_prims::DateTimeUtc;
use tokio::sync::mpsc::unbounded_channel;

use crate::devices::{changed, ends, gets_in_with, minutes, revoke, runs_out, watched};
use crate::proofs::{Phone, renewing};
use crate::replay::{Chan, next_events};
use crate::support::{Answer, START, Server, SignedIn, get_with, post};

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
    /// What happens while the service is asked.
    meanwhile: Mutex<Option<Meanwhile>>,
    /// How often the link can be asked for before there is none.
    looks: Mutex<Option<usize>>,
    /// How often it was.
    looked: AtomicUsize,
}

type Meanwhile = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

#[async_trait]
impl ConnectOutage for Outage {
    async fn link(&self) -> Option<String> {
        self.looked.fetch_add(1, Ordering::SeqCst);
        let mut looks = self.looks.lock().unwrap();
        match looks.as_mut() {
            Some(0) => return None,
            Some(looks) => *looks -= 1,
            None => {}
        }
        self.link.lock().unwrap().clone()
    }
    async fn is_out(&self) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(then) = self.then.lock().unwrap().take() {
            *self.link.lock().unwrap() = then;
        }
        let meanwhile = self.meanwhile.lock().unwrap().take();
        if let Some(meanwhile) = meanwhile {
            meanwhile.await;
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
    /// What the phone asks for comes through the public tunnel.
    via_tunnel: bool,
}

impl Stage {
    /// The service is out.
    async fn new() -> Self {
        Self::by(false).await
    }

    async fn by(via_tunnel: bool) -> Self {
        let service = Arc::new(Outage {
            link: Mutex::new(Some(LINK.to_owned())),
            is_out: AtomicBool::new(true),
            asked: AtomicUsize::new(0),
            then: Mutex::default(),
            meanwhile: Mutex::default(),
            looks: Mutex::default(),
            looked: AtomicUsize::new(0),
        });
        Self {
            server: Server::start_with(None, &Connect(service.clone())).await,
            service,
            phone: Phone::new(),
            count: AtomicUsize::new(0),
            via_tunnel,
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
        self.sends(asks(token, &proof, true)).await
    }

    async fn sends(&self, request: Request<Body>) -> Answer {
        self.sends_by(request, self.via_tunnel).await
    }

    async fn sends_by(&self, mut request: Request<Body>, via_tunnel: bool) -> Answer {
        if via_tunnel {
            request.extensions_mut().insert(ViaTunnel);
        }
        self.server.send(request).await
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

    /// What shows that the phone has `token`, for one request.
    fn shows(&self, line: (&str, &str), token: &str) -> [(&'static str, String); 2] {
        let proof = self
            .phone
            .proof(&self.server, &self.id(), line, Some(token));
        [("authorization", format!("DPoP {token}")), ("dpop", proof)]
    }

    async fn is_in(&self, token: &str) -> bool {
        self.is_in_by(token, self.via_tunnel).await
    }

    async fn is_in_by(&self, token: &str, via_tunnel: bool) -> bool {
        let shown = self.shows(("GET", "/api/auth/session"), token);
        let request = get_with("/api/auth/session", &headers(&shown));
        let answer = self.sends_by(request, via_tunnel).await;
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        answer["authenticated"] == true
    }

    /// The phone asks for something with `token`.
    async fn posts(&self, path: &str, body: &Value, token: &str) -> Answer {
        let shown = self.shows(("POST", path), token);
        self.sends(post(path, body, &headers(&shown))).await
    }

    /// The status of an upgrade with a ticket for `token`.
    async fn upgrades(&self, token: &str, via_tunnel: bool) -> u16 {
        let answer = self
            .posts("/api/auth/websocket-ticket", &json!({}), token)
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        let ticket = answer["ticket"].as_str().unwrap();
        let shown = self.shows(("GET", "/probe/rpc"), ticket);
        let path = format!("/probe/rpc?wsTicket={ticket}");
        let request = get_with(&path, &headers(&shown[1..]));
        self.sends_by(request, via_tunnel).await.status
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

fn headers<'a>(shown: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    { shown.iter() }
        .map(|(name, value)| (*name, value.as_str()))
        .collect()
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

pub fn asks(token: &str, proof: &str, is_outage: bool) -> Request<Body> {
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

/// The port for the devices of the account, when the tunnel's name cannot be asked for a new session.
#[tokio::test]
async fn it_goes_on_at_home_too_while_the_service_is_out() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    let ask = || {
        let mut request = asks(&token, &stage.proof(&stage.phone), true);
        request.extensions_mut().insert(ViaHome);
        stage.server.send(request)
    };
    let answer = ask().await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer["token_type"], "DPoP");
    stage.is_out(false);
    assert_ne!(ask().await.status, 200);
}

#[tokio::test]
async fn a_device_stays_in_while_the_service_is_out_and_goes_back_to_it() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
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
}

#[tokio::test]
async fn it_ends_with_the_24th_hour_however_often_it_is_used() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (session, mut token) = stage.gets_in().await;
        let parts = Server::session(&session);
        let socket = stage.server.sessions.connected(&parts);
        let socket = socket.await;
        let mut passed = 0;
        while passed + 9 < DAY {
            // Not while the socket's task reads: nine minutes do not pass in that.
            watched(&stage.server).await;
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
        // It looked again in between.
        watched(&stage.server).await;
        stage.minutes(1).await;
        assert!(!stage.is_in(&token).await);
        runs_out(&stage.server, &socket).await;
        let asked = stage.asked();
        stage.is_turned_away(&token, "a day").await;
        assert_eq!(stage.asked(), asked, "nobody is asked for nothing");
    }
}

/// A machine that slept is past the end while its sockets still wait. Here the end comes nearer.
#[tokio::test]
async fn a_socket_looks_at_the_time_every_half_minute() {
    for goes_on in [false, true] {
        let stage = Stage::new().await;
        let (session, token) = stage.gets_in().await;
        if goes_on {
            stage.minutes(55).await;
            stage.went_on(&token).await;
        }
        let parts = Server::session(&session);
        let socket = stage.server.sessions.connected(&parts).await;
        watched(&stage.server).await;
        let over = "expires_at = '2000-01-01T00:00:00.000Z'";
        changed(&stage.server, &session, over).await;
        stage.server.settled().await;
        assert!(!socket.ended.is_cancelled(), "nobody told it");
        stage.server.clock.advance(Duration::from_secs(30)).await;
        ends(&socket).await;
    }
}

#[tokio::test]
async fn only_a_new_yes_of_the_service_moves_the_end() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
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
}

#[tokio::test]
async fn a_restart_moves_nothing() {
    for via_tunnel in [false, true] {
        let mut stage = Stage::by(via_tunnel).await;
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
}

#[tokio::test]
async fn a_clock_that_is_set_back_ends_it() {
    for via_tunnel in [false, true] {
        for restarts in [false, true] {
            let mut stage = Stage::by(via_tunnel).await;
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
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (_, token) = stage.gets_in().await;
        stage.minutes(30).await;
        let other = Phone::called("another phone");
        let proof = stage.proof(&other);
        let answer = stage.sends(asks(&token, &proof, true)).await;
        assert_eq!(answer.status, 401, "{}", answer.body);

        // One that was paired here directly goes on as it always did, and not by this.
        let paired = renewing(&stage.server, &other).await;
        let proof = stage.proof(&other);
        let answer = stage.sends(asks(&paired, &proof, true)).await;
        assert_eq!(answer.status, 401, "{}", answer.body);
        let proof = stage.proof(&other);
        let answer = stage.sends(asks(&paired, &proof, false)).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        assert!(!answer.body.contains("connect_outage"), "{}", answer.body);
        assert_eq!(stage.asked(), 0, "a stranger has nobody asked");
    }
}

#[tokio::test]
async fn a_proof_is_good_for_one_question() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (_, token) = stage.gets_in().await;
        let proof = stage.proof(&stage.phone);
        stage.is_out(false);
        let answer = stage.sends(asks(&token, &proof, true)).await;
        assert_eq!(answer.status, 409, "{}", answer.body);
        stage.is_out(true);
        let answer = stage.sends(asks(&token, &proof, true)).await;
        assert_eq!(answer.status, 401, "{}", answer.body);
        assert_eq!(stage.asked(), 1);
    }
}

#[tokio::test]
async fn whoever_is_revoked_here_is_out_at_once_also_during_an_outage() {
    for via_tunnel in [false, true] {
        for by_device in [false, true] {
            let stage = Stage::by(via_tunnel).await;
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
}

/// The owner presses "Revoke others", or somebody does with a computer that they should not have. It is
/// over for all others at once, and a device that should be in comes back with the service.
#[tokio::test]
async fn whoever_revokes_the_others_ends_what_goes_on_for_them_and_not_their_own() {
    let path = "/api/auth/clients/revoke-others";
    for via_tunnel in [false, true] {
        for by_owner in [true, false] {
            let stage = Stage::by(via_tunnel).await;
            let owner = stage.server.sign_in().await;
            let (session, token) = stage.gets_in().await;
            let lost = Phone::called("a lost computer");
            let (_, of_lost) = gets_in_with(&stage.server, &lost, &stage.id()).await;
            let parts = Server::session(&session);
            let socket = stage.server.sessions.connected(&parts).await;
            stage.minutes(55).await;
            let (token, ..) = stage.went_on(&token).await;
            let asks_as_lost = async |token: &str| {
                let proof = stage.proof(&lost);
                stage.sends(asks(token, &proof, true)).await
            };
            let answer = asks_as_lost(&of_lost).await;
            assert_eq!(answer.status, 200, "{}", answer.body);
            let answer: Value = serde_json::from_str(&answer.body).unwrap();
            let of_lost = answer["access_token"].as_str().unwrap();

            let answer = if by_owner {
                let request = post(path, &json!({}), &[("cookie", &owner.cookie)]);
                stage.server.send(request).await
            } else {
                let id = stage.id();
                let proof = lost.proof(&stage.server, &id, ("POST", path), Some(of_lost));
                let shown = format!("DPoP {of_lost}");
                let shown = [("authorization", shown.as_str()), ("dpop", &proof)];
                stage.sends(post(path, &json!({}), &shown)).await
            };
            assert_eq!(answer.status, 200, "{}", answer.body);
            ends(&socket).await;
            assert!(!stage.is_in(&token).await);
            let asked = stage.asked();
            stage.is_turned_away(&token, "revoked").await;
            assert_eq!(stage.asked(), asked);
            let of_lost = asks_as_lost(of_lost).await.status;
            assert_eq!(of_lost, if by_owner { 401 } else { 200 });

            // The service vouches for it again, and then it goes on again as well.
            let (_, token) = stage.gets_in().await;
            let (token, ..) = stage.went_on(&token).await;
            assert!(stage.is_in(&token).await);
        }
    }
}

/// The service said that this machine is no longer in the account, or it is in another.
#[tokio::test]
async fn a_clear_no_that_this_machine_hears_ends_it_at_once() {
    for via_tunnel in [false, true] {
        for now in [None, Some("another link")] {
            let stage = Stage::by(via_tunnel).await;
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
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (_, token) = stage.gets_in().await;
        stage.minutes(55).await;
        *stage.service.then.lock().unwrap() = Some(None);
        stage.is_turned_away(&token, "no longer linked").await;
        assert_eq!(stage.asked(), 1);
        stage.minutes(5).await;
        assert!(!stage.is_in(&token).await);
    }
}

/// Whoever has the session has it by either way, and with neither more than with the other.
#[tokio::test]
async fn what_goes_on_is_the_same_by_the_tunnel_and_directly() {
    for (asked_by_tunnel, other) in [(false, true), (true, false)] {
        let stage = Stage::by(asked_by_tunnel).await;
        let owner = stage.server.sign_in().await;
        let (session, token) = stage.gets_in().await;
        let parts = Server::session(&session);
        let socket = stage.server.sessions.connected(&parts).await;
        watched(&stage.server).await;

        stage.minutes(55).await;
        let (token, _, most) = stage.went_on(&token).await;
        assert_eq!(most, DAY - 55);
        for way in [asked_by_tunnel, other] {
            assert!(stage.is_in_by(&token, way).await);
            assert_eq!(stage.upgrades(&token, way).await, 200);
            let path = "/api/auth/pairing-token";
            let shown = stage.shows(("POST", path), &token);
            let request = post(path, &json!({}), &headers(&shown));
            assert_eq!(stage.sends_by(request, way).await.status, 403);
        }
        assert_eq!(stage.shown(&owner, &session).await, Some(time(DAY)));

        // The other way goes on with the same session, to the same end.
        stage.minutes(9).await;
        let proof = stage.proof(&stage.phone);
        let answer = stage.sends_by(asks(&token, &proof, true), other).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(answer["connect_outage_ends_in"], (DAY - 64) * 60);
        assert_eq!(stage.shown(&owner, &session).await, Some(time(DAY)));
        assert!(!socket.ended.is_cancelled(), "past the hour");

        // Nobody asks any more, and it is over by both.
        let token = answer["access_token"].as_str().unwrap();
        stage.minutes(11).await;
        assert!(!stage.is_in_by(token, false).await && !stage.is_in_by(token, true).await);
        runs_out(&stage.server, &socket).await;
    }
}

/// A socket goes on with the newest session of its key, as ever. That can be one from another
/// address, which goes on without the service.
#[tokio::test]
async fn a_socket_moves_on_to_what_goes_on_and_ends_with_it() {
    let stage = Stage::by(true).await;
    let owner = stage.server.sign_in().await;
    let (first, _) = stage.gets_in().await;
    stage.minutes(5).await;
    let (other, second) = stage.gets_in().await;
    let parts = Server::session(&first);
    let socket = stage.server.sessions.connected(&parts).await;
    watched(&stage.server).await;
    stage.minutes(54).await;
    stage.went_on(&second).await;
    for _ in 0..3 {
        stage.minutes(1).await;
        watched(&stage.server).await;
    }
    assert!(!socket.ended.is_cancelled());
    // It has no more than that session: it gives nobody access either.
    let mut parts = parts;
    parts.scopes = ["access:write".to_owned()].into();
    let may = |method| {
        let sessions = &stage.server.sessions;
        sessions.authorize(&parts, method, &json!({})).is_ok()
    };
    assert!(!may("peerLinks.pairClient"));
    revoke(&stage.server, &owner, &other).await;
    ends(&socket).await;
}

/// What anybody on the internet can send. None of it has this machine ask the service, or even look at
/// its own data, and none of it stands in the way of the device that it is about.
#[tokio::test]
async fn false_requests_ask_nobody_and_lock_nobody_out() {
    let stage = Stage::by(true).await;
    let (session, token) = stage.gets_in().await;
    stage.minutes(55).await;
    let stranger = Phone::called("a stranger");
    let (head, tail) = token.split_at(token.len() / 2);
    let looked = stage.service.looked.load(Ordering::SeqCst);
    for _ in 0..20 {
        for (token, by) in [
            // Seen somewhere, with a key of their own.
            (token.clone(), &stranger),
            // Made up, and changed.
            ("made-up".to_owned(), &stranger),
            (format!("{head}A{tail}"), &stranger),
            (format!("{head}A{tail}"), &stage.phone),
        ] {
            let proof = stage.proof(by);
            let answer = stage.sends(asks(&token, &proof, true)).await;
            assert_eq!(answer.status, 401, "{}", answer.body);
        }
    }
    assert_eq!(stage.asked(), 0);
    assert_eq!(stage.service.looked.load(Ordering::SeqCst), looked);

    // The device's own request, which somebody has copied, is good once.
    let proof = stage.proof(&stage.phone);
    let answer = stage.sends(asks(&token, &proof, true)).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    for _ in 0..20 {
        let answer = stage.sends(asks(&token, &proof, true)).await;
        assert_eq!(answer.status, 401, "{}", answer.body);
    }
    assert_eq!(stage.asked(), 1);
    let (token, ..) = stage.went_on(&token).await;
    assert!(stage.is_in(&token).await);
    let owner = stage.server.sign_in().await;
    assert_eq!(stage.shown(&owner, &session).await, Some(time(DAY)));
}

/// Calls that can give somebody access, or leave a webhook behind.
pub fn that_let_in() -> Vec<(&'static str, Value)> {
    vec![
        ("guestShare.create", json!({})),
        ("peerLinks.pairClient", json!({})),
        ("peerLinks.pairLink", json!({ "access": "read-only" })),
        ("peerLinks.link", json!({})),
        ("peerLinks.answerRequest", json!({})),
        (
            "server.updateSettings",
            json!({ "patch": { "requireConnectDeviceApproval": false } }),
        ),
        (
            "scheduledTasks.upsert",
            json!({ "id": "one", "schedule": { "type": "webhook" } }),
        ),
        ("scheduledTasks.rotateWebhookToken", json!({ "id": "one" })),
        // It can be a webhook's.
        (
            "scheduledTasks.setEnabled",
            json!({ "id": "one", "enabled": true }),
        ),
    ]
}

/// Some that are much like them and do not.
pub fn that_do_not() -> Vec<(&'static str, Value)> {
    vec![
        ("server.updateSettings", json!({ "patch": {} })),
        ("peerLinks.unlink", json!({})),
        ("peerLinks.list", json!({})),
        (
            "scheduledTasks.upsert",
            json!({ "schedule": { "type": "interval", "everyMs": 3_600_000 } }),
        ),
        (
            "scheduledTasks.upsert",
            json!({ "schedule": { "type": "fixed_time", "timeOfDay": "02:30" } }),
        ),
        (
            "scheduledTasks.upsert",
            json!({ "schedule": { "type": "once", "runAt": "2027-01-01T09:00:00.000Z" } }),
        ),
        (
            "scheduledTasks.setEnabled",
            json!({ "id": "one", "enabled": false }),
        ),
        ("scheduledTasks.runNow", json!({ "id": "one" })),
        ("scheduledTasks.delete", json!({ "id": "one" })),
    ]
}

/// Whatever would let somebody in for longer than the day.
#[tokio::test]
async fn it_gives_nobody_access_and_can_take_it_away() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let owner = stage.server.sign_in().await;
        let (session, token) = stage.gets_in().await;
        // A socket that was opened before the service was out goes by the first session's name.
        let mut socket = Server::session(&session);
        let scopes =
            "access:read access:write orchestration:read orchestration:operate settings:write";
        socket.scopes = scopes.split(' ').map(str::to_owned).collect();
        let access = json!({ "access": "read-only" });
        let calls = that_let_in();
        let may = |method: &str, payload: &Value| {
            let may = stage.server.sessions.authorize(&socket, method, payload);
            may.map_err(|error| format!("{error:?}"))
        };
        for (method, payload) in &calls {
            assert_eq!(may(method, payload), Ok(()), "{method}");
        }
        let path = "/api/auth/pairing-token";
        let answer = stage.posts(path, &json!({}), &token).await;
        assert_eq!(answer.status, 200, "{}", answer.body);

        stage.minutes(55).await;
        let (token, ..) = stage.went_on(&token).await;
        let link = json!({ "access": "read-only", "purpose": "peer-link" });
        for (path, body) in [
            (path, json!({ "bindToSessionKey": true })),
            (path, json!({})),
            (path, access),
            (path, link),
            (
                "/api/auth/connect-devices/approve",
                json!({ "pairingLinkId": "one" }),
            ),
            ("/api/talia/connect-right", json!({})),
        ] {
            let answer = stage.posts(path, &body, &token).await;
            assert_eq!(answer.status, 403, "{path} {body}: {}", answer.body);
            let answer: Value = serde_json::from_str(&answer.body).unwrap();
            assert_eq!(answer["_tag"], "TaliaConnectOutageError", "{path} {body}");
        }
        for (method, payload) in &calls {
            let refused = may(method, payload).unwrap_err();
            assert!(
                refused.contains("Talia Connect cannot be reached"),
                "{refused}"
            );
        }
        for (method, payload) in &that_do_not() {
            assert_eq!(may(method, payload), Ok(()), "{method}");
        }
        let body = json!({ "sessionId": owner.id });
        let answer = stage.posts("/api/auth/clients/revoke", &body, &token);
        assert_eq!(answer.await.body, "{\"revoked\":true}");

        // The service vouches for it again.
        let (_, token) = stage.gets_in().await;
        let answer = stage
            .posts(path, &json!({ "bindToSessionKey": true }), &token)
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        for (method, payload) in &calls {
            assert_eq!(may(method, payload), Ok(()), "{method}");
        }
    }
}

/// An agent that is let in stays for thirty days, and with `relay:configure` the machine can be put
/// into another account.
#[tokio::test]
async fn it_approves_no_agent_and_moves_the_machine_nowhere() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (session, token) = stage.gets_in().await;
        let rights = "scopes = json_array('access:write', 'orchestration:read', 'relay:configure')";
        changed(&stage.server, &session, rights).await;
        let asks = |token: &str| {
            let path = "/api/auth/session";
            let shown = stage.shows(("GET", path), token);
            let mut shown = headers(&shown);
            shown.push(("host", "127.0.0.1:3773"));
            get_with(path, &shown).into_parts().0
        };
        let approver = stage.server.links.approver(&asks(&token)).await;
        assert_eq!(approver.expect("it may").session_id, session);
        let me = stage.server.sessions.authenticate(&asks(&token)).await;
        assert!(me.expect("it is in").has_scope("relay:configure"));

        stage.minutes(55).await;
        let (token, ..) = stage.went_on(&token).await;
        assert!(stage.server.links.approver(&asks(&token)).await.is_none());
        let me = stage.server.sessions.authenticate(&asks(&token)).await;
        let me = me.expect("it is in");
        assert!(me.has_scope("access:write") && !me.has_scope("relay:configure"));
    }
}

/// What this server knows of the sessions that go on is gone then, and read again.
#[tokio::test]
async fn it_gives_nobody_access_after_a_restart_either() {
    let stage = Stage::new().await;
    let (session, token) = stage.gets_in().await;
    stage.minutes(55).await;
    let (token, ..) = stage.went_on(&token).await;
    let stage = stage.restarted().await;
    assert_eq!(stage.upgrades(&token, false).await, 200);
    let mut socket = Server::session(&session);
    socket.scopes = ["access:write", "orchestration:read"]
        .map(str::to_owned)
        .into();
    let call = |method: &str| stage.server.sessions.authorize(&socket, method, &json!({}));
    let refused = format!("{:?}", call("guestShare.create").unwrap_err());
    assert!(
        refused.contains("Talia Connect cannot be reached"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_revocation_while_the_service_is_asked_wins() {
    for via_tunnel in [false, true] {
        for by_device in [false, true] {
            let stage = Stage::by(via_tunnel).await;
            let owner = stage.server.sign_in().await;
            let (session, token) = stage.gets_in().await;
            stage.minutes(55).await;
            let (path, body) = match by_device {
                true => (
                    "/api/auth/connect-devices/revoke",
                    json!({ "proofKeyThumbprint": stage.phone.thumbprint() }),
                ),
                false => ("/api/auth/clients/revoke", json!({ "sessionId": session })),
            };
            let revoked = post(path, &body, &[("cookie", &owner.cookie)]);
            let revoked = stage.server.sending(revoked);
            *stage.service.meanwhile.lock().unwrap() = Some(Box::pin(async move {
                assert_eq!(revoked.await.body, "{\"revoked\":true}");
            }));
            stage.is_turned_away(&token, "revoked").await;
            assert_eq!(stage.asked(), 1);
            assert!(!stage.is_in(&token).await);
        }
    }
}

/// The link ends after the last look before the session is written.
#[tokio::test]
async fn a_no_that_comes_while_it_is_written_ends_it_again() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    stage.minutes(55).await;
    *stage.service.looks.lock().unwrap() = Some(2);
    stage.is_turned_away(&token, "no longer linked").await;
    assert_eq!(stage.asked(), 1);
    assert!(!stage.is_in(&token).await);
}

#[tokio::test]
async fn it_goes_on_with_the_rights_it_had() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (session, token) = stage.gets_in().await;
        changed(
            &stage.server,
            &session,
            "scopes = '[\"orchestration:read\"]'",
        )
        .await;
        stage.minutes(55).await;
        let answer = stage.goes_on(&token).await;
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(answer["scope"], "orchestration:read");
    }
}

/// The service vouches for a device by a code. Until the device uses it, nothing is new.
#[tokio::test]
async fn a_code_that_is_not_used_moves_nothing() {
    let stage = Stage::new().await;
    let (_, token) = stage.gets_in().await;
    stage.minutes(10 * 60).await;
    let key = stage.phone.thumbprint();
    let device = ConnectDevice {
        key: &key,
        label: "Talia Connect",
        ask: false,
        link: LINK,
    };
    stage.server.connect.connect_code(device).await.unwrap();
    assert_eq!(stage.went_on(&token).await.2, 14 * 60);
}

/// The device is no longer trusted, and its session was not ended with that.
#[tokio::test]
async fn a_device_that_is_not_trusted_does_not_go_on() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (_, token) = stage.gets_in().await;
        stage.minutes(55).await;
        let forgotten = stage
            .server
            .store
            .write(|tx| -> Result<_, talia_store::Error> {
                Ok(tx.execute("DELETE FROM auth_connect_devices", [])?)
            });
        assert_eq!(forgotten.await.unwrap(), 1);
        assert!(stage.is_in(&token).await);
        stage.is_turned_away(&token, "not trusted").await;
        assert_eq!(stage.asked(), 0);
    }
}

#[tokio::test]
async fn a_proof_for_something_else_is_no_proof() {
    for via_tunnel in [false, true] {
        let stage = Stage::by(via_tunnel).await;
        let (_, token) = stage.gets_in().await;
        for line in [("GET", "/oauth/token"), ("POST", "/api/auth/session")] {
            let proof = stage.phone.proof(&stage.server, &stage.id(), line, None);
            let answer = stage.sends(asks(&token, &proof, true)).await;
            assert_eq!(answer.status, 401, "{line:?}: {}", answer.body);
        }
        assert_eq!(stage.asked(), 0);
    }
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
