//! The port that is open on the local network for the devices of the Talia Connect account alone
//! (`loopbackByDefault` and `PrivateNetworkListener` in upstream's `server.ts`, newer than the pin).
//!
//! A server listens on this machine alone unless it is told otherwise, and a device of the account
//! that lies on the same desk goes over the tunnel and back. With the switch on, which is off at
//! first ([`talia_app::HomeWish`]), the server listens at its port on this machine's addresses in the
//! home network and the tailnet too, for as long as it has them.
//!
//! Upstream opens this with every link, for everybody who is paired. Here a person turns it on, and
//! only the devices that the account service vouched for get in. By which listener a connection came
//! is what tells it apart ([`ViaHome`]), and that is held to in two places:
//!
//! - `talia-auth` takes no other session there, no cookie, and no code but the account service's;
//! - [`guarded`] lets nothing through without such a session, unless it is in [`is_open`]. A route
//!   that is added later is closed.
//!
//! It is plain HTTP, as upstream's: what is said there can be read, and changed, by whoever controls
//! that network. What is read along the way must let nobody in, so `talia-auth` holds to this there:
//!
//! - the key of a session never travels, and a proof counts once;
//! - every ticket for a socket is bound to the key of whoever asks, and one that is not does not count;
//! - a code is made only for that key: any other would be good for the first one that reads it;
//! - no call over the socket gives access, makes a link or changes a webhook, and the list of the
//!   tasks comes without the addresses of their webhooks (`talia-schedules`).
//!
//! What is left are the addresses of files and uploads that this server signed: whoever reads one
//! there can load that file, or fill that upload, until it is over. Nor is the machine linked over
//! this port ([`LINKS`]), and the app asks its person before it goes there.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Router};
use serde_json::Value;
use talia_app::{ACCOUNT_ONLY, HomeDoor, ViaHome};
use talia_auth::{SessionCheck, TicketUse};
use talia_config::discovery::{HomeNetwork, machine::ThisMachine};
use talia_prims::Clock;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::serving::{self, Capacity};

/// How soon it is seen that this machine is in another network.
const LOOK: Duration = Duration::from_secs(5);

/// The switch may have been pressed on a device that came over this port: it still gets its answer.
const LAST_WORD: Duration = Duration::from_millis(500);

/// A handful of devices: strangers get few places at each address.
const DESCRIPTORS: u64 = 192;

/// What links this machine with an account. That needs a way that nobody can change.
const LINKS: [&str; 2] = ["/api/connect/link-proof", "/api/connect/relay-config"];

/// What the features see of it.
pub(crate) struct Home {
    /// Nobody said where the server listens.
    possible: bool,
    open: watch::Sender<Vec<Value>>,
}

impl HomeDoor for Home {
    fn possible(&self) -> bool {
        self.possible
    }

    fn endpoints(&self) -> watch::Receiver<Vec<Value>> {
        self.open.subscribe()
    }
}

impl Home {
    pub(crate) fn new(possible: bool) -> Self {
        Self {
            possible,
            open: watch::Sender::new(Vec::new()),
        }
    }

    fn say(&self, open: Vec<Value>) {
        self.open.send_if_modified(|now| {
            let is_new = *now != open;
            *now = open;
            is_new
        });
    }
}

/// Where this machine is at home now, as `directEndpoints` of the config has addresses.
#[async_trait]
pub(crate) trait Addresses: Send + Sync {
    /// None: it cannot be said now.
    async fn now(&self) -> Option<Vec<Value>>;
}

/// Those of this machine, at the server's port.
pub(crate) struct OfThisMachine {
    network: HomeNetwork,
    port: u16,
    clock: Arc<dyn Clock>,
}

impl OfThisMachine {
    pub(crate) fn new(port: u16, clock: Arc<dyn Clock>) -> Self {
        Self {
            network: HomeNetwork::new(Arc::new(ThisMachine::default())),
            port,
            clock,
        }
    }
}

#[async_trait]
impl Addresses for OfThisMachine {
    async fn now(&self) -> Option<Vec<Value>> {
        self.network.endpoints(&*self.clock, self.port).await
    }
}

/// Opens and shuts it.
pub(crate) struct Keeper {
    pub home: Arc<Home>,
    pub addresses: Arc<dyn Addresses>,
    /// What the server's own listener serves.
    pub app: Router,
    pub clock: Arc<dyn Clock>,
}

/// Shuts the port at one address when it is dropped.
struct Open {
    _shut: DropGuard,
}

impl Keeper {
    /// Until `stop`: open while it is `wanted`, at the addresses that this machine has then.
    pub(crate) async fn keep(self, mut wanted: watch::Receiver<bool>, stop: CancellationToken) {
        let mut doors: HashMap<SocketAddr, Open> = HashMap::new();
        // Said once in the log.
        let mut refused: HashSet<SocketAddr> = HashSet::new();
        let mut was_wanted = false;
        loop {
            let is_wanted = *wanted.borrow_and_update();
            if is_wanted != was_wanted {
                was_wanted = is_wanted;
                let now = if is_wanted { "on" } else { "off" };
                tracing::info!("the port for the account's devices at home is turned {now}");
            }
            if !is_wanted {
                if !doors.is_empty() {
                    tokio::select! {
                        () = stop.cancelled() => break,
                        () = self.clock.sleep(LAST_WORD) => {}
                    }
                    if *wanted.borrow() {
                        continue;
                    }
                    tracing::info!("the port for the account's devices at home is shut");
                }
                doors.clear();
                self.home.say(Vec::new());
            }
            let look = async {
                if is_wanted {
                    self.follow(&mut doors, &mut refused).await;
                    self.clock.sleep(LOOK).await;
                } else {
                    std::future::pending().await
                }
            };
            tokio::select! {
                () = stop.cancelled() => break,
                changed = wanted.changed() => if changed.is_err() { break },
                () = look => {}
            }
        }
        drop(doors);
        self.home.say(Vec::new());
    }

    async fn follow(
        &self,
        doors: &mut HashMap<SocketAddr, Open>,
        refused: &mut HashSet<SocketAddr>,
    ) {
        // A machine that does not answer in time is still where it was: nobody there is cut off.
        let Some(told) = self.addresses.now().await else {
            return;
        };
        let told: Vec<(SocketAddr, Value)> = { told.into_iter() }
            .filter_map(|one| Some((address_of(&one)?, one)))
            .collect();
        doors.retain(|at, _| told.iter().any(|(told, _)| told == at));
        for (at, _) in &told {
            if doors.contains_key(at) {
                continue;
            }
            match TcpListener::bind(at).await {
                Ok(socket) => {
                    doors.insert(*at, self.open(socket));
                    refused.remove(at);
                    tracing::info!("the account's devices at home get in at {at}");
                }
                // Another program has the port there, or the address went again.
                Err(error) => {
                    if refused.insert(*at) {
                        tracing::warn!(%error, "could not listen for the account's devices at {at}");
                    }
                }
            }
        }
        let open = told.into_iter().filter(|(at, _)| doors.contains_key(at));
        let open = open.map(|(_, mut one)| {
            one[ACCOUNT_ONLY] = Value::Bool(true);
            one
        });
        self.home.say(open.collect());
    }

    fn open(&self, socket: TcpListener) -> Open {
        let shut = CancellationToken::new();
        serving::start_until(
            shut.clone(),
            socket,
            marked(self.app.clone()),
            Capacity::of(Some(DESCRIPTORS)),
            Arc::clone(&self.clock),
        );
        Open {
            _shut: shut.drop_guard(),
        }
    }
}

/// `app` as it is served at the port for the account's devices.
fn marked(app: Router) -> Router {
    app.layer(Extension(ViaHome))
}

fn address_of(endpoint: &Value) -> Option<SocketAddr> {
    let url = endpoint["httpBaseUrl"].as_str()?;
    let address = url.strip_prefix("http://")?.trim_end_matches('/');
    address.parse().ok()
}

/// What is answered there without a session of a device of the account, and why.
pub(crate) fn is_open(method: &Method, path: &str) -> bool {
    let reads = matches!(*method, Method::GET | Method::HEAD);
    match path {
        // Whose server it is. Asked before anything is sent to it, and the tunnel says it too.
        "/.well-known/t3/environment" => reads,
        // Where the account service's code gives the session. `talia-auth` takes no other there.
        "/oauth/token" => *method == Method::POST,
        // It takes a session, or a ticket that only it knows, and `talia-auth` looks at whose.
        "/ws" => reads,
        // Addresses that this server signed for a session, for some minutes: what loads them, a
        // picture or an audio element, can send nothing else.
        "/api/voice/synthesis/audio" => reads,
        _ if path.starts_with("/api/assets/") => reads,
        _ if path.starts_with("/api/attachments/upload/") => *method == Method::POST,
        _ => false,
    }
}

/// `app`, of which a request that came to that port sees only what a device of the account may.
pub(crate) fn guarded(app: Router, sessions: &Arc<dyn SessionCheck>) -> Router {
    app.layer(from_fn_with_state(Arc::clone(sessions), admit))
}

async fn admit(
    State(sessions): State<Arc<dyn SessionCheck>>,
    request: Request,
    next: Next,
) -> Response {
    if request.extensions().get::<ViaHome>().is_none() {
        return next.run(request).await;
    }
    let (method, path) = (request.method(), request.uri().path());
    // A page asks so before it asks for something. It is told what it may send, and nothing else.
    let is_preflight = *method == Method::OPTIONS
        && (request.headers()).contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    if is_preflight || is_open(method, path) {
        return next.run(request).await;
    }
    if LINKS.contains(&path) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (mut parts, body) = request.into_parts();
    // The route asks again, and a bound token's proof counts once.
    talia_auth::checked_twice(&mut parts.extensions);
    // A ticket in the address where there is one, else what the headers say.
    let checked = sessions.authenticate_upgrade(&parts, TicketUse::Media);
    if let Err(refusal) = checked.await {
        return refusal;
    }
    next.run(Request::from_parts(parts, body)).await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::extract::WebSocketUpgrade;
    use axum::routing::get;
    use serde_json::json;
    use talia_prims::ManualClock;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

    use super::*;

    /// A machine that is in these networks. None: it does not say.
    struct Made(Mutex<Option<Vec<Value>>>);

    #[async_trait]
    impl Addresses for Made {
        async fn now(&self) -> Option<Vec<Value>> {
            self.0.lock().unwrap().clone()
        }
    }

    struct Stage {
        home: Arc<Home>,
        made: Arc<Made>,
        clock: ManualClock,
        wanted: watch::Sender<bool>,
        stop: CancellationToken,
        at: SocketAddr,
        keeps: tokio::task::JoinHandle<()>,
    }

    impl Stage {
        async fn new() -> Self {
            // A port that is free.
            let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = free.local_addr().unwrap();
            drop(free);
            let who = |home: Option<Extension<ViaHome>>| async move {
                let word = if home.is_some() {
                    "at home"
                } else {
                    "elsewhere"
                };
                word.to_owned()
            };
            let socket = |upgrade: WebSocketUpgrade| async move {
                upgrade
                    .on_upgrade(|mut socket| async move { while socket.recv().await.is_some() {} })
            };
            let app = Router::new()
                .route("/", get(who))
                .route("/socket", get(socket));
            let home = Arc::new(Home::new(true));
            let made = Arc::new(Made(Mutex::default()));
            let clock = ManualClock::at(0);
            let wanted = watch::Sender::new(false);
            let stop = CancellationToken::new();
            let keeper = Keeper {
                home: home.clone(),
                addresses: made.clone(),
                app,
                clock: Arc::new(clock.clone()),
            };
            let keeps = tokio::spawn(keeper.keep(wanted.subscribe(), stop.clone()));
            let stage = Self {
                home,
                made,
                clock,
                wanted,
                stop,
                at,
                keeps,
            };
            stage.is_in(true);
            stage
        }

        fn is_in(&self, network: bool) {
            let one = json!({ "kind": "lan", "httpBaseUrl": format!("http://{}/", self.at) });
            *self.made.0.lock().unwrap() = Some(network.then_some(one).into_iter().collect());
        }

        /// Until it is said to be open, or shut.
        async fn is_open(&self, is_open: bool) {
            let said = self.home.endpoints();
            let moves = async {
                while said.borrow().is_empty() == is_open {
                    self.clock.advance(LOOK).await;
                    tokio::task::yield_now().await;
                }
            };
            // Only a failing test waits this long.
            let moved = tokio::time::timeout(Duration::from_secs(10), moves).await;
            assert!(moved.is_ok(), "open: {is_open}");
        }

        /// A connection that has got its answer, and one that is a socket.
        async fn connected(&self) -> [TcpStream; 2] {
            let mut plain = TcpStream::connect(self.at).await.unwrap();
            let ask = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
            plain.write_all(ask).await.unwrap();
            assert!(heard(&mut plain, "at home").await.contains("200 OK"));
            let mut socket = TcpStream::connect(self.at).await.unwrap();
            let ask = b"GET /socket HTTP/1.1\r\nHost: x\r\nConnection: upgrade\r\n\
                Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
            socket.write_all(ask).await.unwrap();
            assert!(heard(&mut socket, "\r\n\r\n").await.contains("101"));
            [plain, socket]
        }
    }

    /// What is said until `ending`, or until it is closed.
    async fn heard(client: &mut TcpStream, ending: &str) -> String {
        let mut said = Vec::new();
        let mut byte = [0];
        while !String::from_utf8_lossy(&said).ends_with(ending) {
            if client.read(&mut byte).await.unwrap_or(0) == 0 {
                break;
            }
            said.push(byte[0]);
        }
        String::from_utf8(said).unwrap()
    }

    async fn all_end(clients: [TcpStream; 2]) {
        for mut client in clients {
            assert_eq!(heard(&mut client, "never").await, "");
        }
    }

    #[tokio::test]
    async fn it_is_shut_until_it_is_wanted_and_shutting_it_ends_what_came_to_it() {
        let stage = Stage::new().await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(stage.home.endpoints().borrow().is_empty());
        assert!(TcpStream::connect(stage.at).await.is_err());

        stage.wanted.send_replace(true);
        stage.is_open(true).await;
        let told = json!([{
            "kind": "lan",
            "httpBaseUrl": format!("http://{}/", stage.at),
            "accountOnly": true,
        }]);
        assert_eq!(json!(*stage.home.endpoints().borrow()), told);
        let mut clients = stage.connected().await;
        stage.wanted.send_replace(false);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        // Whoever shut it from there still hears so.
        let ask = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        clients[0].write_all(ask).await.unwrap();
        assert!(heard(&mut clients[0], "at home").await.contains("200 OK"));
        stage.is_open(false).await;
        all_end(clients).await;
        assert!(TcpStream::connect(stage.at).await.is_err());

        // It opens again, and ends with the server.
        stage.wanted.send_replace(true);
        stage.is_open(true).await;
        let clients = stage.connected().await;
        stage.stop.cancel();
        stage.is_open(false).await;
        all_end(clients).await;
        stage.keeps.await.unwrap();
        assert!(TcpStream::connect(stage.at).await.is_err());
    }

    #[tokio::test]
    async fn it_follows_this_machine_into_another_network() {
        let stage = Stage::new().await;
        stage.is_in(false);
        stage.wanted.send_replace(true);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(stage.home.endpoints().borrow().is_empty());
        stage.is_in(true);
        stage.is_open(true).await;
        let mut clients = stage.connected().await;
        // It does not say where it is for a while: whoever is there stays.
        *stage.made.0.lock().unwrap() = None;
        for _ in 0..20 {
            stage.clock.advance(LOOK).await;
            tokio::task::yield_now().await;
        }
        assert!(!stage.home.endpoints().borrow().is_empty());
        let ask = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        clients[0].write_all(ask).await.unwrap();
        assert!(heard(&mut clients[0], "at home").await.contains("200 OK"));
        stage.is_in(false);
        stage.is_open(false).await;
        all_end(clients).await;
        assert!(TcpStream::connect(stage.at).await.is_err());
    }

    #[test]
    fn only_what_is_listed_is_open_and_only_for_its_methods() {
        for (method, path) in [
            (Method::GET, "/.well-known/t3/environment"),
            (Method::POST, "/oauth/token"),
            (Method::GET, "/ws"),
            (Method::GET, "/api/assets/signed/picture.png"),
        ] {
            assert!(is_open(&method, path), "{path}");
        }
        for (method, path) in [
            (Method::GET, "/"),
            (Method::GET, "/oauth/token"),
            (Method::POST, "/ws"),
            (Method::POST, "/oauth/token/"),
            (Method::GET, "/api/assets"),
            (Method::GET, "/api/attachments/upload/signed"),
            (Method::POST, "/mcp"),
            (Method::POST, "/api/auth/browser-session"),
        ] {
            assert!(!is_open(&method, path), "{path}");
        }
    }
}
