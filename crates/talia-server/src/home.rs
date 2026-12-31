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
//! It is plain HTTP, as upstream's. The key of a session never travels, and a proof counts once, so
//! what is read along the way lets nobody in; what is said there can be read, and changed, by
//! whoever controls that network. So the machine is not linked over it ([`LINKS`]), and the app asks
//! its person before it goes there.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Router};
use serde_json::Value;
use talia_app::{ACCOUNT_ONLY, HomeDoor, ViaHome};
use talia_auth::{SessionCheck, TicketUse};
use talia_config::discovery::HomeNetwork;
use talia_prims::Clock;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::serving::{self, Capacity};

/// How soon it is seen that this machine is in another network.
const LOOK: Duration = Duration::from_secs(5);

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

/// Opens and shuts it.
pub(crate) struct Keeper {
    pub home: Arc<Home>,
    pub network: HomeNetwork,
    pub port: u16,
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
        loop {
            let is_wanted = *wanted.borrow_and_update();
            if !is_wanted {
                if !doors.is_empty() {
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
        let told = self.network.endpoints(&*self.clock, self.port).await;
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
fn is_open(method: &Method, path: &str) -> bool {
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
