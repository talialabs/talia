//! Who is given the session.
//!
//! The token may only go to the server it came from. An address alone does not say that: a laptop
//! on another network can find something else at the same address. So this file opens every
//! connection that carries the token, or something of the person's, or a ticket: it asks on that
//! connection which server it is, and sends on the same one. A connection that closes in between
//! is opened and asked again. One that has answered waits a while for what is got next ([`Idle`]), as
//! long as the client's own connection is the same one. Beside that, [`Keys`] sends only while that
//! ([`Gate::connect`]) is up. Nobody else is given the token.
//!
//! What this does not stop: the server's id is public, so a server that copies it still gets the
//! token, and over plain `http` anybody on the way can read and change what is sent. `https` is
//! the answer to both. An address that a machine tells itself is used over plain `http` only once
//! the person has said yes ([`Found::asks`]), or where Tailscale encrypts it. Pairing sends the code
//! of the link, never a token.
//!
//! A machine of a Talia Connect account ([`Machine`]) is one more kind of session ([`Way`]): its
//! token is had from the account when it is needed and is bound to this device's key, so each
//! request also carries a proof made for it alone. Who asks for something is not concerned: files,
//! uploads, pictures and streams go over either kind. Where this device was paired with an address of
//! such a machine directly, its token is the machine's own and is bound to the key as well.
//!
//! So is that of a server that was paired by its address, where the server can renew such a session
//! ([`ByKey`]). Over it the server gives a session of its own for each address that it tells itself.
//! One that was paired before, over SSH or as this computer's own has a plain token. Over SSH it gives
//! those sessions too, each bound to the key ([`OverSsh`]): the plain token stays inside of SSH.
//!
//! A server can be reached in several ways ([`Route`]). Each is opened with what it was given and
//! nothing else: one request or socket takes its address, its token and what is had after a refusal
//! from the same way, also when the client goes over to another one meanwhile.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::http::request::Builder;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use url::Url;
use url::form_urlencoded::Serializer;

use crate::client::NOT_CONNECTED;
use crate::connect::{ByKey, DeviceKey, Giver, Kind, Machine, OverSsh, Pass, Refusal, Yes};
use crate::connection::WayOut;
use crate::failure::{self, Cause, Failure, Hop, Stop, Via};
use crate::http::{ACCOUNT_ONLY, HttpError, PROTOCOL};
use crate::packed::{self, Unpacked};
use crate::routes::{self, CHECK, Check, Class, Dial, Found, Plan, Tried};
use crate::rpc::socket_url;
use crate::store::idle::{Checked, Idle};
use crate::store::{Direct, Session};
use crate::transport::{self, Cut, Over, Trust};
use crate::wire::{Capabilities, Environment};

/// Said when something else answers at the saved address.
pub(crate) const OTHER_SERVER: &str = "Another server answers at this address now.";

/// Said when a machine does not take the session the account gave.
const NOT_TAKEN: &str = "The machine does not accept this device's Talia Connect session.";

/// One way to a server: the address it is saved under, and what opens it.
#[derive(Clone)]
pub struct Route {
    saved: String,
    way: Way,
    kind: routes::Kind,
    /// What the server gives this device sessions for its other addresses with, over SSH. It is there
    /// also while SSH is not: those sessions go on without that.
    over_ssh: Option<OverSsh>,
}

impl Route {
    /// By a session that pairing gave. Its address is where the server answers now, which is not
    /// the saved one of a machine over SSH.
    #[must_use]
    pub fn paired(saved: &str, session: Session) -> Self {
        Self::paired_with(saved, session, None)
    }

    /// [`Route::paired`] where the session may be bound to the key of this `device`.
    #[must_use]
    pub fn paired_with(saved: &str, session: Session, device: Option<&DeviceKey>) -> Self {
        let by_key = device.and_then(|device| ByKey::of(&session, device));
        let over_ssh = OverSsh::of(saved, &session, device);
        let way = match by_key {
            Some(by_key) => Way::ByKey(by_key),
            None if session.token.as_bound().is_none() => Way::Paired(Arc::new(session)),
            None => {
                let words = "This talia has no key to open this server with. Pair it again.";
                let why = Shut::Blocked(words.to_owned(), WayOut::Pair);
                Way::Shut(session.environment_id.into(), why)
            }
        };
        Self {
            saved: saved.to_owned(),
            way,
            kind: routes::Kind::of(saved),
            over_ssh,
        }
    }

    /// Over the person's account.
    #[must_use]
    pub fn over_connect(saved: &str, machine: Machine) -> Self {
        Self {
            saved: saved.to_owned(),
            way: Way::Connect(machine),
            kind: routes::Kind::of(saved),
            over_ssh: None,
        }
    }

    /// At an address that the machine told itself, opened by the account as [`Route::over_connect`].
    pub(crate) fn found(found: &Found, machine: &Machine, yes: &Yes) -> Self {
        Self {
            saved: found.origin.clone(),
            way: Way::Connect(machine.at(found, yes)),
            kind: found.kind(),
            over_ssh: None,
        }
    }

    /// [`Route::found`] at an address that the person lets be used. For tests with a real server, which
    /// tells none on a computer's own network.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn told(origin: &str, machine: &Machine) -> Self {
        let found = Found {
            origin: origin.to_owned(),
            tailscale: false,
            held: false,
            sure: false,
            account_only: false,
        };
        Self::found(&found, machine, &Yes::new(true))
    }

    /// At an address that this device was paired with directly over the account.
    pub(crate) fn direct(direct: &Direct, machine: &Machine, yes: &Yes) -> Self {
        Self {
            saved: direct.found.origin.clone(),
            way: Way::Connect(machine.direct(direct, yes)),
            kind: direct.found.kind(),
            over_ssh: None,
        }
    }

    /// At an address that a server told itself which was paired by its address or is reached over SSH.
    /// `session` is of that address alone.
    pub(crate) fn learned(found: &Found, session: ByKey) -> Self {
        Self {
            saved: found.origin.clone(),
            way: Way::ByKey(session),
            kind: found.kind(),
            over_ssh: None,
        }
    }

    /// What the server gives this device sessions for the addresses with that it tells itself.
    pub(crate) fn giver(&self) -> Option<Giver> {
        let over_ssh = self.over_ssh.clone().map(Giver::OverSsh);
        over_ssh.or_else(|| self.own_by_key().cloned().map(Giver::ByKey))
    }

    /// The session that is bound to this device's key, of an address that the person gave.
    pub(crate) fn own_by_key(&self) -> Option<&ByKey> {
        self.by_key().filter(|by_key| !by_key.is_learned())
    }

    pub(crate) fn by_key(&self) -> Option<&ByKey> {
        match &self.way {
            Way::ByKey(by_key) => Some(by_key),
            _ => None,
        }
    }

    pub(crate) fn is_learned(&self) -> bool {
        self.by_key().is_some_and(ByKey::is_learned)
    }

    /// The machine, for a way over the account itself.
    pub(crate) fn account(&self) -> Option<&Machine> {
        match &self.way {
            Way::Connect(machine) if !machine.is_found() => Some(machine),
            _ => None,
        }
    }

    /// The same, also at an address that the machine told itself.
    pub(crate) fn over_account(&self) -> Option<&Machine> {
        match &self.way {
            Way::Connect(machine) => Some(machine),
            _ => None,
        }
    }

    pub(crate) fn via(&self) -> Via {
        self.account().map_or(Via::Direct, |_| Via::Connect)
    }

    /// Whether it leads to this computer or stays in this network: a live server answers at once.
    pub(crate) fn is_near(&self) -> bool {
        matches!(self.kind, routes::Kind::Loopback | routes::Kind::Lan)
    }

    /// Whether it leads to a number in the network that this computer is in. Away from there nobody
    /// answers, however long that is.
    pub(crate) fn is_at_home(&self) -> bool {
        self.kind == routes::Kind::Lan
    }

    pub(crate) fn is_found(&self) -> bool {
        self.is_learned() || matches!(&self.way, Way::Connect(machine) if machine.is_found())
    }

    pub(crate) fn is_direct(&self) -> bool {
        matches!(&self.way, Way::Connect(machine) if machine.is_direct())
    }

    /// Whether what comes over it is the machine's own word: nobody in between can change it, as it is
    /// encrypted or goes over Tailscale's own interface alone.
    pub(crate) fn is_sure(&self) -> bool {
        match &self.way {
            Way::Connect(machine) => machine.is_sure(),
            // One that was itself told where somebody could change it may be of another machine.
            Way::ByKey(by_key) if by_key.is_doubted() => false,
            _ => { self.session() }.is_some_and(|session| session.origin.starts_with("https:")),
        }
    }

    /// See [`Keys::is_plain`].
    pub(crate) fn is_plain(&self) -> bool {
        self.way.is_plain()
    }

    /// Whether the account opens it, with a session that can bring this device in elsewhere
    /// (`signsInThroughConnect`).
    pub(crate) fn is_opened_by_account(&self) -> bool {
        matches!(&self.way, Way::Connect(machine) if !machine.is_direct())
    }

    /// Whether it cannot be begun on this computer now ([`Route::shut`]).
    pub(crate) fn is_shut(&self) -> bool {
        matches!(self.way, Way::Shut(..))
    }

    /// The server's own way, where it cannot be begun on this computer now. It has its place among
    /// the others and says why; nothing is sent over it.
    #[must_use]
    pub fn shut(saved: &str, environment_id: &str, why: Shut) -> Self {
        Self {
            saved: saved.to_owned(),
            way: Way::Shut(environment_id.into(), why),
            kind: routes::Kind::of(saved),
            over_ssh: None,
        }
    }

    /// The same of the way over SSH. The sessions that the server gave with this one for its other
    /// addresses are used all the same.
    #[must_use]
    pub fn shut_over_ssh(
        saved: &str,
        session: &Session,
        device: Option<&DeviceKey>,
        why: Shut,
    ) -> Self {
        Self {
            over_ssh: OverSsh::of(saved, session, device),
            ..Self::shut(saved, &session.environment_id, why)
        }
    }

    #[must_use]
    pub fn saved(&self) -> &str {
        &self.saved
    }

    /// The session that pairing gave, as it is saved.
    fn session(&self) -> Option<&Session> {
        match &self.way {
            Way::Paired(session) => Some(session),
            Way::ByKey(by_key) => Some(by_key.session()),
            Way::Connect(_) | Way::Shut(..) => None,
        }
    }

    fn environment_id(&self) -> &str {
        match &self.way {
            Way::Paired(session) => &session.environment_id,
            Way::ByKey(by_key) => &by_key.session().environment_id,
            Way::Connect(machine) => machine.environment_id(),
            Way::Shut(environment_id, _) => environment_id,
        }
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.saved == other.saved
            && match (&self.way, &other.way) {
                (Way::Paired(one), Way::Paired(other)) => one == other,
                (Way::ByKey(one), Way::ByKey(other)) => one.is_same(other),
                (Way::Connect(one), Way::Connect(other)) => one.is_same(other),
                (Way::Shut(_, one), Way::Shut(_, other)) => one == other,
                _ => false,
            }
    }

    /// The sessions of the way before and now, where this is the same way with the token of another
    /// pairing.
    pub(crate) fn paired_anew<'a>(
        &'a self,
        before: &'a Self,
    ) -> Option<(&'a Session, &'a Session)> {
        if self.is_learned() || before.is_learned() {
            return None;
        }
        let (old, new) = (before.session()?, self.session()?);
        (self.saved == before.saved && new.token != old.token).then_some((old, new))
    }

    /// Whether this is the same way as `before`, with what another pairing gave.
    fn takes_over(&self, before: &Self) -> bool {
        self.paired_anew(before).is_some()
            || match (&before.way, &self.way) {
                (Way::Connect(old), Way::Connect(new)) => {
                    self.saved == before.saved && new.is_paired_since(old)
                }
                // Learned once more, or the person paired it themselves.
                (Way::ByKey(old), Way::ByKey(new)) => {
                    self.saved == before.saved && old.is_learned() && !new.is_same(old)
                }
                _ => false,
            }
    }
}

/// Names the way and not what opens it.
impl std::fmt::Debug for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Route").field(&self.saved).finish()
    }
}

/// Why a server's own way cannot be begun on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shut {
    /// It may be possible in a while.
    Later(String),
    /// Trying again alone does not help, and what does (`credentialMissingError` in upstream's
    /// `connection/errors.ts`).
    Blocked(String, WayOut),
}

impl Shut {
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::Later(reason) | Self::Blocked(reason, _) => reason,
        }
    }

    fn unopened(self) -> Unopened {
        match self {
            Self::Later(reason) => Unopened::Failed(Failure::new(reason, Stop::UNREACHABLE)),
            Self::Blocked(reason, way_out) => {
                Unopened::Blocked(Failure::new(reason, Stop::at(Hop::Device)), way_out)
            }
        }
    }
}

/// The way the client is connected over, or was last.
struct Active {
    route: Route,
    /// No other one is left once the sign-in is over that this one came from.
    only: bool,
    /// The other ways, in the order they are tried.
    others: Vec<Way>,
    /// Of this connection of the client.
    idle: Idle,
}

/// What an attempt over all ways came to.
pub(crate) struct Landed {
    pub(crate) route: Route,
    pub(crate) socket: Socket,
    pub(crate) capabilities: Capabilities,
    /// Which release of the server it is ([`Environment::release`]).
    pub(crate) release: Option<String>,
    pub(crate) cut: Cut,
}

/// The client's side: it holds the ways to the server and says when the connection is up.
pub(crate) struct Gate {
    /// In the order they are tried. There is always one.
    routes: Vec<Route>,
    active: watch::Sender<Active>,
    trust: Trust,
    /// The number of the connection, zero while there is none.
    up: watch::Sender<u64>,
    /// How many there were.
    count: u64,
}

impl Gate {
    #[cfg(test)]
    pub(crate) fn new(session: Session, trust: Trust) -> Self {
        let saved = session.origin.clone();
        Self::by(Route::paired(&saved, session), Vec::new(), trust)
    }

    /// `others` that are of another server are left out.
    pub(crate) fn by(first: Route, others: Vec<Route>, trust: Trust) -> Self {
        let mut gate = Self {
            active: watch::Sender::new(Active {
                route: first.clone(),
                only: true,
                others: Vec::new(),
                idle: Idle::default(),
            }),
            routes: Vec::new(),
            trust,
            up: watch::Sender::new(0),
            count: 0,
        };
        gate.change([first].into_iter().chain(others).collect());
        gate
    }

    pub(crate) fn routes(&self) -> &[Route] {
        &self.routes
    }

    /// The place of the way in use, or that was in use last. None when it was taken away.
    pub(crate) fn at(&self) -> Option<usize> {
        let active = self.active.borrow();
        self.place_of(&active.route)
    }

    /// The way in use, or that was in use last, also when it was taken away.
    pub(crate) fn active(&self) -> Route {
        self.active.borrow().route.clone()
    }

    pub(crate) fn has(&self, route: &Route) -> bool {
        self.place_of(route).is_some()
    }

    fn place_of(&self, route: &Route) -> Option<usize> {
        self.routes.iter().position(|one| one.is_same(route))
    }

    /// Whether every way ends with the sign-in that this one came from.
    fn ends_with(&self, route: &Route) -> bool {
        let Way::Connect(machine) = &route.way else {
            return false;
        };
        let theirs = |one: &Route| matches!(&one.way, Way::Connect(one) if one.ends_with(machine));
        self.routes.iter().all(theirs)
    }

    /// All ways but this one.
    fn beside(&self, route: &Route) -> Vec<Way> {
        let others = self.routes.iter().filter(|one| !one.is_same(route));
        others.map(|one| one.way.clone()).collect()
    }

    /// The ways are others now. False when nothing is. One in use that was paired anew stays behind
    /// itself with its token of before, until it is open with the new one.
    pub(crate) fn change(&mut self, mut routes: Vec<Route>) -> bool {
        let active = self.active.borrow().route.clone();
        routes.retain(|route| route.environment_id() == active.environment_id());
        if self.place_of(&active).is_some()
            && let Some(at) = { routes.iter() }.position(|route| route.takes_over(&active))
        {
            routes.insert(at + 1, active);
        }
        let same = routes.len() == self.routes.len() && { routes.iter().zip(&self.routes) }
            .all(|(new, old)| new.is_same(old) && new.kind == old.kind);
        if routes.is_empty() || same {
            return false;
        }
        for route in &mut routes {
            // That one has the session of the account in it, which is asked for again otherwise.
            if let Some(known) = self.routes.iter().find(|known| known.is_same(route)) {
                route.way.clone_from(&known.way);
            }
        }
        self.routes = routes;
        let active = self.active.borrow().route.clone();
        let (only, others) = (self.ends_with(&active), self.beside(&active));
        self.active.send_modify(|active| {
            active.only = only;
            active.others = others;
        });
        true
    }

    /// The connection to the checked server is open, over this way. True when the way is let go that
    /// it was with its token of before.
    pub(crate) fn open(&mut self, route: Route) -> bool {
        let before = self.routes.len();
        if let Some(at) = self.place_of(&route)
            && { self.routes.get(at + 1) }.is_some_and(|behind| route.takes_over(behind))
        {
            self.routes.remove(at + 1);
        }
        let paired_anew = self.routes.len() < before;
        let active = Active {
            only: self.ends_with(&route),
            others: self.beside(&route),
            idle: Idle::default(),
            route,
        };
        // First, so that nobody who waits for the connection takes the way before.
        self.active.send_replace(active).idle.end();
        self.count += 1;
        self.up.send_replace(self.count);
        paired_anew
    }

    /// There is no connection any more.
    pub(crate) fn close(&self) {
        self.up.send_replace(0);
        self.active.borrow().idle.end();
    }

    /// The machine slept, or the network is another one: what waited may be dead without knowing.
    pub(crate) fn clear_idle(&self) {
        self.active.borrow().idle.clear();
    }

    /// For what runs beside the client's connection.
    pub(crate) fn keys(&self) -> Keys {
        Keys {
            by: By::Now(self.active.subscribe()),
            idle: None,
            trust: self.trust.clone(),
            up: self.up.subscribe(),
            beside: false,
        }
    }

    fn dialing(&self) -> Dialing {
        let one = |route: &Route| (route.clone(), self.keys().fixed(route.way.clone()));
        Dialing(self.routes.iter().map(one).collect())
    }

    /// The worker's own connection, which is what says that the client is connected: over the ways
    /// in their order, until one opens. The future borrows nothing.
    pub(crate) fn connect(
        &self,
        plan: Plan,
    ) -> impl Future<Output = (Result<Landed, Unopened>, Tried)> + use<> {
        let mut dialing = self.dialing();
        for (_, keys) in &mut dialing.0 {
            keys.beside = plan.beside;
        }
        async move {
            let kinds: Vec<_> = { dialing.0.iter() }.map(|(route, _)| route.kind).collect();
            let (landed, tried) = routes::connect(&dialing, &kinds, &plan).await;
            let landed = landed.map(|(_, landed)| landed);
            let silent = || Unopened::Failed(silent());
            (landed.map_err(|why| why.unwrap_or_else(silent)), tried)
        }
    }

    /// Opens a connection over another way, beside the one that is up. None when nobody answers
    /// there. Where that cannot be known before, it is tried.
    pub(crate) fn preflight(
        &self,
        at: usize,
    ) -> impl Future<Output = Option<Result<Landed, Unopened>>> + Send + use<> {
        let dialing = self.dialing();
        async move {
            match dialing.check(at).await {
                Check::Answered | Check::Unchecked => {}
                Check::Silent => return None,
            }
            let (route, keys) = dialing.0.get(at)?;
            Some(keys.open(route.clone()).await)
        }
    }

    /// Whether the machine answers over a way that is not used. It is asked who it is, and nothing of
    /// the session or the person is sent.
    pub(crate) fn is_there(&self, route: &Route) -> impl Future<Output = bool> + Send + use<> {
        let keys = self.keys().fixed(route.way.clone());
        async move { keys.is_answered().await }
    }

    /// Has the session of a way that is not in use renewed, so that it does not end unused.
    pub(crate) fn renew(
        &self,
        route: &Route,
    ) -> impl Future<Output = Result<(), Unopened>> + Send + use<> {
        let keys = self.keys().fixed(route.way.clone());
        async move {
            match keys.way() {
                Way::ByKey(by_key) => by_key.pass(&keys).await.map(drop),
                _ => Ok(()),
            }
        }
    }

    /// Keeps the session good while the connection is up. Dropped, it stops.
    pub(crate) fn keep_fresh(&self) -> Fresh {
        let way = self.active.borrow().route.way.clone();
        let task = match way.clone() {
            Way::Connect(machine) => tokio::spawn(async move { machine.keep_fresh().await }),
            Way::ByKey(by_key) => {
                let keys = self.keys().fixed(way);
                tokio::spawn(async move { by_key.keep_fresh(&keys).await })
            }
            Way::Paired(_) | Way::Shut(..) => return Fresh(None),
        };
        Fresh(Some(task))
    }

    /// Waits until what the way in use came from is over.
    pub(crate) async fn over(&self) {
        let way = self.active.borrow().route.way.clone();
        way.over().await;
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.active.borrow().idle.end();
    }
}

/// The ways of one attempt.
struct Dialing(Vec<(Route, Keys)>);

impl Dial for Dialing {
    type Up = Landed;
    type Error = Unopened;

    /// Who answers there is public: nothing of the session or the person is sent.
    fn check(&self, at: usize) -> impl Future<Output = Check> + Send + 'static {
        let own = { self.0.get(at) }
            .filter(|(route, _)| route.session().is_some() || route.is_found())
            .map(|(_, keys)| keys.clone());
        async move {
            let Some(keys) = own else {
                return Check::Unchecked;
            };
            let origin = keys.origin();
            match tokio::time::timeout(CHECK, keys.checked(&origin)).await {
                Ok(Ok(_)) => Check::Answered,
                _ => Check::Silent,
            }
        }
    }

    async fn connect(&self, at: usize) -> Result<Landed, Unopened> {
        let (route, keys) = &self.0[at];
        keys.open(route.clone()).await
    }

    fn class(&self, at: usize, error: &Unopened) -> Class {
        let route = &self.0[at].0;
        let own = !matches!(route.way, Way::Connect(_));
        match error {
            Unopened::Failed(_)
            | Unopened::NothingThere
            | Unopened::OwnPort
            | Unopened::TunnelOff
            | Unopened::Unapproved(_) => Class::Later,
            // Whoever answers there may say anything: the other ways are tried all the same.
            Unopened::OtherVersion(_) if route.is_found() => Class::ByAccount,
            Unopened::OtherVersion(_) => Class::Unsupported,
            // It is had anew by itself.
            Unopened::SignIn(_) if route.is_learned() => Class::Ended,
            _ if route.is_learned() => Class::ByAccount,
            // The person can pair it once more.
            Unopened::SignIn(_) if route.is_direct() => Class::NotTaken,
            _ if !own => Class::ByAccount,
            Unopened::SignIn(_) => Class::NotTaken,
            Unopened::OtherServer | Unopened::Blocked(..) => Class::Refused,
        }
    }
}

/// See [`Gate::keep_fresh`].
pub(crate) struct Fresh(Option<tokio::task::JoinHandle<()>>);

impl Drop for Fresh {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

pub(crate) type Socket = WebSocketStream<Box<dyn transport::Stream>>;

/// Why there is no connection to send on.
pub(crate) enum Unopened {
    Failed(Failure),
    /// The server does not take what pairing gave.
    SignIn(Failure),
    OtherServer,
    OtherVersion(Failure),
    /// The server was reached and nothing listens on the port that the tunnel names.
    NothingThere,
    /// The port that the tunnel names is the server's own.
    OwnPort,
    /// The server's tunnel is switched off.
    TunnelOff,
    /// Trying again would fail again: why, and what helps.
    Blocked(Failure, WayOut),
    /// Its owner has to approve this device: what to do.
    Unapproved(Failure),
}

impl From<Refusal> for Unopened {
    fn from(refusal: Refusal) -> Self {
        match refusal.kind() {
            Kind::Later => Self::Failed(refusal.into()),
            Kind::Blocked => Self::Blocked(refusal.into(), WayOut::None),
            Kind::SignedOut => Self::Blocked(refusal.into(), WayOut::SignIn),
            Kind::Unlinked => Self::Blocked(refusal.into(), WayOut::Link),
            Kind::Unapproved => Self::Unapproved(refusal.into()),
            Kind::NotTaken => Self::SignIn(refusal.into_sign_in()),
        }
    }
}

/// It is not known who did not.
pub(crate) fn silent() -> Failure {
    Failure::new("The server did not answer.", Stop::UNREACHABLE)
}

/// `theirs`: the version that the server speaks, which one from before there were versions does not
/// say.
fn other_version(theirs: Option<i64>, ours: i64) -> Failure {
    let cause = Cause::between(theirs.unwrap_or(1), ours);
    let stop = Stop::at(Hop::Machine).cause(cause);
    Failure::new("This server speaks another version.", stop)
}

impl Unopened {
    /// The same of an attempt over this way.
    fn over(mut self, via: Via) -> Self {
        if let Self::Failed(why)
        | Self::Blocked(why, _)
        | Self::Unapproved(why)
        | Self::OtherVersion(why)
        | Self::SignIn(why) = &mut self
        {
            why.via = via;
        }
        self
    }

    pub(crate) fn words(self) -> String {
        match self {
            Self::Failed(why)
            | Self::Blocked(why, _)
            | Self::Unapproved(why)
            | Self::OtherVersion(why) => why.to_string(),
            Self::SignIn(_) => "The server does not accept this sign-in any more.".to_owned(),
            Self::OtherServer => OTHER_SERVER.to_owned(),
            Self::NothingThere => "Nothing listens on that port there.".to_owned(),
            Self::OwnPort => "That port is the server's own.".to_owned(),
            Self::TunnelOff => "The preview tunnel is switched off there.".to_owned(),
        }
    }
}

/// A request that has no answer.
#[derive(Debug)]
pub(crate) enum Unanswered {
    /// Nothing of it was sent: why, in words.
    NotSent(String),
    /// It may have arrived: what went wrong.
    Lost(String),
}

/// Set by the server's tunnel when it reached the port and nothing listens, and for its own port.
const PORT_REFUSED: &str = "x-t3-tunnel-port-refused";
const TUNNEL_DISABLED: &str = "x-t3-tunnel-disabled";
const SOCKET_OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// To open a connection and to be told on it which server it is.
const CHECK_PATIENCE: Duration = Duration::from_secs(15);
/// Before a socket is tried again over a connection that is not known to be lost.
const AGAIN: Duration = Duration::from_millis(500);
/// A connection that a server or a proxy closes right after the check is opened again this often.
const TRIES: u32 = 3;
/// One that waited may have died without a word. After this time without an answer a new one is opened
/// beside it, and whichever answers first is taken. The other one failing is no answer.
pub(crate) const QUIET: Duration = Duration::from_secs(2);
/// So many connections wait for the pictures of a thread that is opened. More take part of a slow line
/// from its text.
const AHEAD: usize = 2;
/// A server's description is small.
const LARGEST_DESCRIPTION: usize = 64 * 1024;
/// The largest answer read whole.
const LARGEST_ANSWER: usize = 64 * 1024 * 1024;

/// What [`Keys::on_checked`] got no answer for.
enum Unsent {
    Words(String),
    Unopened(Unopened),
    Lost(String),
}

/// The client is gone.
#[derive(Debug)]
pub(crate) struct Gone;

/// Which kind of session it is.
#[derive(Clone)]
enum Way {
    /// A token that pairing gave.
    Paired(Arc<Session>),
    /// One that pairing gave and that is bound to this device's key.
    ByKey(ByKey),
    /// Whatever the account gives for its machine now.
    Connect(Machine),
    /// It cannot be begun, to the server with this id.
    Shut(Arc<str>, Shut),
}

impl Way {
    /// Whether nothing encrypts what leaves this computer over it, as far as its address says. One of
    /// Tailscale's may be anybody's while Tailscale is off, so it counts too ([`Keys::protected`]).
    fn is_plain(&self) -> bool {
        match self {
            Self::Paired(session) => is_plain(&session.origin),
            // See [`Route::is_sure`]. That an address was told over SSH says who had it then. What is
            // said there without encryption may come from whoever has it since.
            Self::ByKey(by_key) => by_key.is_doubted() || is_plain(&by_key.session().origin),
            Self::Connect(machine) => !machine.is_sure(),
            Self::Shut(..) => false,
        }
    }

    /// What is believed of a connection over it.
    fn trust(&self, trust: &Trust) -> Trust {
        match self {
            Self::Connect(machine) => machine.trust(trust),
            Self::ByKey(by_key) => by_key.trust(trust),
            _ => trust.clone(),
        }
    }

    /// Waits until the person has signed out of the account, or takes back that this address is used.
    /// Never, at an address that the person paired themselves.
    async fn over(&self) {
        match self {
            Self::Paired(_) | Self::Shut(..) => std::future::pending().await,
            Self::ByKey(by_key) => by_key.taken_back().await,
            Self::Connect(machine) => machine.over().await,
        }
    }

    /// Waits for the first of the two alone, with which all ways over the account end.
    async fn signed_out(&self) {
        match self {
            Self::Paired(_) | Self::ByKey(_) | Self::Shut(..) => std::future::pending().await,
            Self::Connect(machine) => machine.signed_out().await,
        }
    }

    /// And for the second.
    async fn taken_back(&self) {
        match self {
            Self::Paired(_) | Self::Shut(..) => std::future::pending().await,
            Self::ByKey(by_key) => by_key.taken_back().await,
            Self::Connect(machine) => machine.taken_back().await,
        }
    }

    /// Whether what opens the server may be sent over it now.
    fn may_be_sent(&self) -> Result<(), String> {
        match self {
            Self::Paired(_) | Self::Shut(..) => Ok(()),
            Self::ByKey(by_key) => by_key.may_be_sent().map_err(|why| why.to_string()),
            Self::Connect(machine) => machine.may_be_sent().map_err(|why| why.to_string()),
        }
    }
}

/// Whether what goes to this address leaves the computer, and is not encrypted. One over SSH leads
/// to this computer.
fn is_plain(origin: &str) -> bool {
    !origin.starts_with("https:") && routes::Kind::of(origin) != routes::Kind::Loopback
}

/// A header that nothing logs.
fn secret(text: &str) -> Result<HeaderValue, String> {
    let value = HeaderValue::from_str(text);
    let mut value = value.map_err(|_| "The session cannot be sent.".to_owned())?;
    value.set_sensitive(true);
    Ok(value)
}

/// The opening of a socket to the server of `origin` where a file leads there. A session that is bound
/// to a key proves the address that it is for, so the server has to see that one: also that it is
/// `https`, which a proxy says on the usual way.
#[cfg(unix)]
fn asked_through_a_file(
    origin: &str,
    path: &str,
) -> Result<Request<()>, tokio_tungstenite::tungstenite::Error> {
    let (scheme, host) = origin.split_once("://").unwrap_or(("http", origin));
    let mut request = format!("ws://{host}{path}").into_client_request()?;
    if scheme == "https" {
        let https = HeaderValue::from_static("https");
        request.headers_mut().insert("x-forwarded-proto", https);
    }
    Ok(request)
}

/// The session as it is good for one request.
enum Opens {
    Paired(Arc<Session>),
    /// Bound to this device's key.
    ByKey(Pass),
}

impl Opens {
    fn origin(&self) -> &str {
        match self {
            Self::Paired(session) => &session.origin,
            Self::ByKey(pass) => &pass.origin,
        }
    }

    /// Signs a request to `path` of this session's address.
    fn sign(&self, headers: &mut HeaderMap, method: &Method, path: &str) -> Result<(), String> {
        let token = match self {
            Self::Paired(session) => format!("Bearer {}", session.token.0),
            Self::ByKey(pass) => {
                let token = &pass.token.0;
                let proof = pass.prove(method.as_str(), path, token);
                headers.insert("dpop", secret(&proof.map_err(|bad| bad.to_string())?)?);
                format!("DPoP {token}")
            }
        };
        headers.insert(header::AUTHORIZATION, secret(&token)?);
        Ok(())
    }

    /// Proves a ticket in `path`: one that a session bound to a key was given is bound as well.
    fn prove_ticket(&self, headers: &mut HeaderMap, path: &str) -> Result<(), String> {
        let Self::ByKey(pass) = self else {
            return Ok(());
        };
        let query = path.split_once('?').map_or("", |(_, query)| query);
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        if let Some((_, ticket)) = pairs.find(|(name, _)| name == "wsTicket") {
            let proof = pass.prove("GET", path, &ticket);
            headers.insert("dpop", secret(&proof.map_err(|bad| bad.to_string())?)?);
        }
        Ok(())
    }
}

/// What a task beside the client's connection has of the session.
#[derive(Clone)]
pub(crate) struct Keys {
    by: By,
    /// Those of the client's connection, for what is pinned to it.
    idle: Option<Idle>,
    trust: Trust,
    up: watch::Receiver<u64>,
    /// See [`Plan::beside`].
    beside: bool,
}

#[derive(Clone)]
enum By {
    /// Whichever way the client is connected over.
    Now(watch::Receiver<Active>),
    /// This one.
    Always(Way),
}

impl Keys {
    fn way(&self) -> Way {
        match &self.by {
            By::Now(active) => active.borrow().route.way.clone(),
            By::Always(way) => way.clone(),
        }
    }

    fn fixed(&self, way: Way) -> Self {
        Self {
            by: By::Always(way),
            idle: None,
            ..self.clone()
        }
    }

    /// The same for the way in use now, whatever is used later: for what belongs together, as a
    /// ticket and the socket it opens.
    pub(crate) fn pinned(&self) -> Self {
        let By::Now(active) = &self.by else {
            return self.clone();
        };
        // Both of the same connection.
        let active = active.borrow();
        Self {
            idle: Some(active.idle.clone()),
            ..self.fixed(active.route.way.clone())
        }
    }

    /// Whether the server in use runs on this computer. Not said of a way that is fixed.
    pub(crate) fn is_here(&self) -> bool {
        match &self.by {
            By::Now(active) => active.borrow().route.kind == routes::Kind::Loopback,
            By::Always(_) => false,
        }
    }

    /// Whether nothing encrypts what goes over the way in use ([`Way::is_plain`]). Then the app offers
    /// to nobody, in a link or to another machine, the addresses of itself that the machine tells over it.
    pub(crate) fn is_plain(&self) -> bool {
        self.way().is_plain()
    }

    /// The ways to the server that nobody in between can read, the one in use first, each as
    /// [`Keys::pinned`]. A plain address is among them for what goes over Tailscale's own interface
    /// alone: where that is not the way there, nothing is sent.
    pub(crate) fn protected(&self) -> Vec<Self> {
        let mut ways = vec![self.way()];
        if let By::Now(active) = &self.by {
            ways.extend(active.borrow().others.iter().cloned());
        }
        let held = |way: Way| {
            let is_plain = way.is_plain();
            let is_shut = match &way {
                Way::Shut(..) => true,
                Way::Paired(_) => false,
                // One that the machine told itself is held to the home network.
                Way::Connect(_) => is_plain,
                Way::ByKey(by_key) => by_key.is_at_home(),
            };
            if is_shut {
                return None;
            }
            let mut keys = self.fixed(way);
            if is_plain {
                keys.trust = self.trust.over(Over::Tailscale);
            }
            Some(keys)
        };
        ways.into_iter().filter_map(held).collect()
    }

    /// Whether the way leads to a number of Tailscale's, whoever has it now. Nothing is sent there.
    pub(crate) async fn is_at_tailscale(&self) -> bool {
        match Url::parse(&self.origin()) {
            Ok(url) => self.trust.leads_to_tailscale(&url).await,
            Err(_) => false,
        }
    }

    /// The same way, for as long as it leads to no such number: those are only good while the
    /// connection is held to Tailscale ([`Keys::protected`]).
    pub(crate) fn beside_tailscale(mut self) -> Self {
        // Those that wait were opened without this.
        self.idle = None;
        self.trust = self.trust.over(Over::Other);
        self
    }

    /// Whether the server answers there soon. It is asked who it is, and nothing of the session or the
    /// person is sent.
    pub(crate) async fn is_answered(&self) -> bool {
        let origin = self.origin();
        let checked = tokio::time::timeout(CHECK, self.checked(&origin)).await;
        matches!(checked, Ok(Ok(_)))
    }

    /// The worker's own connection over this way.
    async fn open(&self, route: Route) -> Result<Landed, Unopened> {
        let via = route.via();
        let opened = self.open_way(route).await;
        opened.map_err(|why| why.over(via))
    }

    async fn open_way(&self, route: Route) -> Result<Landed, Unopened> {
        // Before the time for the socket begins: it may take a word of the account service.
        let pass = self.pass().await?;
        let address = socket_url(pass.origin());
        let packed = route.kind != routes::Kind::Loopback;
        let opening = self.upgrade(&address, packed);
        let opened = tokio::time::timeout(SOCKET_OPEN_TIMEOUT, opening)
            .await
            .unwrap_or_else(|_| Err(Unopened::Failed(self.nobody_answered(pass.origin()))));
        if let (Way::ByKey(by_key), Opens::ByKey(pass), Err(Unopened::SignIn(_))) =
            (&route.way, &pass, &opened)
        {
            by_key.drop_pass(pass);
        }
        let (Way::Connect(machine), Opens::ByKey(pass)) = (&route.way, &pass) else {
            let (socket, environment, cut) = opened?;
            return Ok(Landed {
                cut,
                route,
                socket,
                release: environment.release(),
                capabilities: environment.capabilities,
            });
        };
        let opened = opened.map_err(|why| {
            // The machine may have another address by now, which the next try asks for. Beside a
            // connection that may only be slow that is no reason: what goes on there uses it too.
            let is_bad = matches!(why, Unopened::SignIn(_) | Unopened::OtherServer);
            if is_bad || !self.beside {
                machine.drop_pass(pass);
            }
            // Pairing it anew is not the way out.
            match why {
                Unopened::SignIn(_) if !machine.is_direct() => {
                    let stop = Stop::at(Hop::Machine).class(failure::Class::Authentication);
                    Unopened::Blocked(Failure::new(NOT_TAKEN, stop), WayOut::None)
                }
                Unopened::OtherServer if machine.is_new(pass) => {
                    Unopened::Blocked(OTHER_SERVER.into(), WayOut::None)
                }
                Unopened::OtherServer => Unopened::Failed(OTHER_SERVER.into()),
                why => why,
            }
        });
        let (socket, environment, cut) = opened?;
        Ok(Landed {
            cut,
            route,
            socket,
            release: environment.release(),
            capabilities: environment.capabilities,
        })
    }

    /// Which certificates are believed. It holds nothing secret.
    pub(crate) fn trust(&self) -> &Trust {
        &self.trust
    }

    /// The address, which is no secret.
    pub(crate) fn origin(&self) -> String {
        match self.way() {
            Way::Paired(session) => session.origin.clone(),
            Way::ByKey(by_key) => by_key.session().origin.clone(),
            Way::Connect(machine) => machine.origin(),
            Way::Shut(..) => String::new(),
        }
    }

    /// Which server it is, the same for every way. No secret either.
    pub(crate) fn environment_id(&self) -> String {
        match self.way() {
            Way::Paired(session) => session.environment_id.clone(),
            Way::ByKey(by_key) => by_key.session().environment_id.clone(),
            Way::Connect(machine) => machine.environment_id().to_owned(),
            Way::Shut(environment_id, _) => environment_id.to_string(),
        }
    }

    /// The session as it is good now.
    async fn pass(&self) -> Result<Opens, Unopened> {
        match self.way() {
            Way::Paired(session) => Ok(Opens::Paired(session)),
            Way::ByKey(by_key) => Ok(Opens::ByKey(by_key.pass(self).await?)),
            Way::Connect(machine) => Ok(Opens::ByKey(machine.pass().await?)),
            Way::Shut(_, why) => Err(why.unopened()),
        }
    }

    /// Another session after the server turned this one down. None where there is no other: then
    /// the refusal stands.
    async fn another(&self, refused: &Opens) -> Option<Result<Opens, Unopened>> {
        let Opens::ByKey(pass) = refused else {
            return None;
        };
        let another = match self.way() {
            Way::Connect(machine) => machine.another(pass).await?.map_err(Unopened::from),
            Way::ByKey(by_key) => by_key.another(pass, self).await?,
            Way::Paired(_) | Way::Shut(..) => return None,
        };
        Some(another.map(Opens::ByKey))
    }

    fn up(&self) -> Result<(), String> {
        match *self.up.borrow() {
            0 => Err(NOT_CONNECTED.to_owned()),
            _ => Ok(()),
        }
    }

    /// A new connection on which the server has just said that it is the one of this session.
    async fn checked(
        &self,
        origin: &str,
    ) -> Result<(SendRequest<Full<Bytes>>, Environment, Cut), Unopened> {
        let failed = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.to_owned(), error.to_string());
            Unopened::Failed(error.into())
        };
        let url = Url::parse(origin).map_err(|error| failed(&error))?;
        let trust = self.way().trust(&self.trust);
        let checking = async {
            let (socket, cut) = transport::open_to_cut(&url, &trust)
                .await
                .map_err(|error| Unopened::Failed(HttpError::unopened(origin, &error).into()))?;
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake(TokioIo::new(socket))
                    .await
                    .map_err(|error| failed(&error))?;
            // Ends when the sender and the last answer are dropped, and in the middle of one when the
            // person takes back that this address is used.
            let way = self.way();
            tokio::spawn(async move {
                tokio::select! {
                    _ = connection.with_upgrades() => {}
                    () = way.taken_back() => {}
                }
            });
            let request = Request::builder()
                .uri("/.well-known/t3/environment")
                .header(header::HOST, url.authority())
                .header(header::USER_AGENT, crate::rpc::AGENT)
                .header("x-t3-orchestration-protocol", PROTOCOL)
                .body(Full::default())
                .map_err(|error| failed(&error))?;
            let answer = sender
                .send_request(request)
                .await
                .map_err(|error| failed(&error))?;
            let status = answer.status();
            if !status.is_success() {
                return Err(Unopened::Failed(HttpError::Status(status).into()));
            }
            let body = Limited::new(answer.into_body(), LARGEST_DESCRIPTION)
                .collect()
                .await
                .map_err(|error| failed(&error))?
                .to_bytes();
            let environment: Environment = serde_json::from_slice(&body).map_err(|error| {
                Unopened::Failed(HttpError::Unreadable(error.to_string()).into())
            })?;
            if environment.environment_id != self.environment_id() {
                return Err(Unopened::OtherServer);
            }
            // Before a token goes there in clear, which would be turned down and is good elsewhere.
            if environment.account_only && !matches!(self.way(), Way::Connect(_)) {
                let stop = Stop::at(Hop::Machine);
                return Err(Unopened::Failed(Failure::new(ACCOUNT_ONLY, stop)));
            }
            Ok((sender, environment, cut))
        };
        tokio::time::timeout(CHECK_PATIENCE, checking)
            .await
            .unwrap_or_else(|_| Err(Unopened::Failed(HttpError::late(origin, &trust).into())))
    }

    /// Why it did not answer in the time there was: the server, or this computer's proxy. Asked at once.
    pub(crate) fn late(&self) -> HttpError {
        HttpError::late(&self.origin(), &self.way().trust(&self.trust))
    }

    /// The same of an address that the server was asked at.
    fn nobody_answered(&self, origin: &str) -> Failure {
        match HttpError::late(origin, &self.way().trust(&self.trust)) {
            HttpError::Silent => silent(),
            why => why.into(),
        }
    }

    /// Asks the server who it is, and nothing else. It is the one of this session.
    pub(crate) async fn who_is_there(&self) -> Result<Environment, Unopened> {
        let origin = self.origin();
        let checked = tokio::time::timeout(CHECK, self.checked(&origin)).await;
        let checked =
            checked.unwrap_or_else(|_| Err(Unopened::Failed(self.nobody_answered(&origin))));
        checked.map(|(_, environment, _)| environment)
    }

    /// Sends on the connection that was checked. `while_up` says whether the client's own connection
    /// must be up, which it cannot be for the one that opens it.
    async fn on_checked(
        &self,
        origin: &str,
        mut request: Request<Full<Bytes>>,
        version: Option<i64>,
        while_up: bool,
    ) -> Result<(Response<Incoming>, Environment, Checked, Cut), Unsent> {
        for _ in 0..TRIES {
            if while_up {
                self.up().map_err(Unsent::Words)?;
            }
            let checked = self.checked(origin).await;
            let (sender, environment, cut) = checked.map_err(Unsent::Unopened)?;
            let mut one = Checked::now(origin, sender);
            let theirs = environment.orchestration_protocol_version;
            if let Some(ours) = version
                && theirs != version
            {
                let why = other_version(theirs, ours);
                return Err(Unsent::Unopened(Unopened::OtherVersion(why)));
            }
            // It may have closed after its answer: then it is opened and asked again.
            if one.sender.ready().await.is_err() {
                continue;
            }
            // It may have been lost while the address was asked, or the way is not to be used now.
            if while_up {
                self.up().map_err(Unsent::Words)?;
            }
            self.way().may_be_sent().map_err(Unsent::Words)?;
            match one.sender.try_send_request(request).await {
                Ok(answer) => return Ok((answer, environment, one, cut)),
                Err(mut error) => match error.take_message() {
                    Some(unsent) => request = unsent,
                    None => return Err(Unsent::Lost(error.into_error().to_string())),
                },
            }
        }
        Err(Unsent::Words(
            "The server closed the connection before anything was sent.".to_owned(),
        ))
    }

    /// Asks the server at `origin` for the next session of one that is bound to a key, on the
    /// connection on which it has just said that it is the one of this session.
    pub(crate) async fn exchange(
        &self,
        origin: &str,
        proof: &str,
        fields: &[(&str, &str)],
    ) -> Result<(StatusCode, Bytes), Unopened> {
        let failed = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.to_owned(), error.to_string());
            Unopened::Failed(error.into())
        };
        let url = Url::parse(origin).map_err(|error| failed(&error))?;
        let proof = secret(proof)
            .map_err(|why| Unopened::Failed(Failure::new(why, Stop::at(Hop::Device))))?;
        let body = Serializer::new(String::new()).extend_pairs(fields).finish();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/oauth/token")
            .header(header::HOST, url.authority())
            .header(header::USER_AGENT, crate::rpc::AGENT)
            .header("x-t3-orchestration-protocol", PROTOCOL)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::CONTENT_LENGTH, body.len())
            .header("dpop", proof)
            .body(Full::new(Bytes::from(body)))
            .map_err(|error| failed(&error))?;
        let answered = self.on_checked(origin, request, None, false).await;
        let (answer, ..) = answered.map_err(|error| match error {
            Unsent::Words(why) => Unopened::Failed(why.into()),
            Unsent::Lost(why) => failed(&why),
            Unsent::Unopened(why) => why,
        })?;
        let status = answer.status();
        let body = Limited::new(answer.into_body(), LARGEST_DESCRIPTION)
            .collect()
            .await
            .map_err(|error| failed(&error))?;
        Ok((status, body.to_bytes()))
    }

    /// One request, with the token where `signed`. An address that carries what allows it (an
    /// upload, a file's) is not signed, and goes only to the checked server all the same.
    pub(crate) async fn request(
        &self,
        request: Builder,
        body: Bytes,
        signed: bool,
    ) -> Result<Response<Incoming>, Unanswered> {
        self.pinned().request_over(request, body, signed).await
    }

    async fn request_over(
        &self,
        request: Builder,
        body: Bytes,
        signed: bool,
    ) -> Result<Response<Incoming>, Unanswered> {
        // Before a session is asked for.
        self.up().map_err(Unanswered::NotSent)?;
        let mut request = request
            .body(Full::new(body))
            .map_err(|error| Unanswered::NotSent(error.to_string()))?;
        let mut pass = self.pass().await;
        let mut again = matches!(self.way(), Way::Connect(_) | Way::ByKey(_)) && signed;
        loop {
            let opens = pass.map_err(|why| Unanswered::NotSent(why.words()))?;
            self.address(&opens, &mut request, signed)?;
            // Kept only where there may be another session to send it with, once.
            let kept = std::mem::take(&mut again).then(|| request.clone());
            let answer = self.answer(&opens, request, signed).await?;
            let Some(same) = kept.filter(|_| answer.status() == StatusCode::UNAUTHORIZED) else {
                return Ok(answer);
            };
            // Turned down before anything was done.
            let Some(Ok(another)) = self.another(&opens).await else {
                return Ok(answer);
            };
            (pass, request) = (Ok(another), same);
        }
    }

    /// Opens connections for `GET`s that will come soon, so that they need not wait for that. On each the
    /// server says that it is the one of this session, as on every other, and it gets nothing of the
    /// session. Only to the server the client is connected to, and over the same way. Whoever asks for
    /// something hears what goes wrong there.
    pub(crate) fn connect_ahead(&self) {
        let up = *self.up.borrow();
        // On this computer it takes no time.
        if up == 0 || self.is_here() {
            return;
        }
        let keys = self.pinned();
        if keys.way().may_be_sent().is_err() {
            return;
        }
        for coming in { keys.idle.iter() }.flat_map(|idle| idle.expect(AHEAD)) {
            let keys = keys.clone();
            tokio::spawn(async move {
                let origin = keys.origin();
                let opened = tokio::select! {
                    opened = keys.checked(&origin) => opened,
                    () = keys.lost_after(up) => return,
                };
                if let Ok((sender, ..)) = opened {
                    coming.arrive(Checked::now(&origin, sender)).await;
                }
            });
        }
    }

    /// Sends it on a connection that waits, if there is one, and on a new one otherwise. What waited can
    /// have died: then it is asked once more. So that is for what changes nothing alone.
    async fn answer(
        &self,
        opens: &Opens,
        mut request: Request<Full<Bytes>>,
        signed: bool,
    ) -> Result<Response<Incoming>, Unanswered> {
        let origin = opens.origin();
        let gets = [Method::GET, Method::HEAD].contains(request.method());
        let Some(idle) = self.idle.as_ref().filter(|_| gets) else {
            return self.on_new(origin, request).await;
        };
        // One that is still coming began before a new one would, but may be stuck.
        let one = tokio::time::timeout(QUIET, idle.next(origin)).await;
        let Some(mut one) = one.ok().flatten() else {
            return self.on_new(origin, request).await;
        };
        // It may have been lost while the session was asked for, or the way is not to be used now.
        self.up().map_err(Unanswered::NotSent)?;
        self.way().may_be_sent().map_err(Unanswered::NotSent)?;
        let mut asked = std::pin::pin!(one.sender.try_send_request(request.clone()));
        let quiet = match tokio::time::timeout(QUIET, &mut asked).await {
            Ok(Ok(answer)) => {
                idle.give_back(one);
                return Ok(answer);
            }
            Ok(Err(_)) => false,
            Err(_) => true,
        };
        // The others waited as long.
        idle.clear();
        // A proof is good for one request.
        self.address(opens, &mut request, signed)?;
        let mut anew = std::pin::pin!(self.on_new(origin, request));
        if !quiet {
            return anew.await;
        }
        let answer = tokio::select! {
            old = &mut asked => match old {
                Ok(answer) => answer,
                Err(_) => return anew.await,
            },
            new = &mut anew => match new {
                Ok(answer) => return Ok(answer),
                // The old one may only be slow, as long as the server is there at all.
                Err(why) => tokio::select! {
                    old = asked => old.map_err(|_| why)?,
                    () = self.lost() => return Err(why),
                },
            },
        };
        idle.give_back(one);
        Ok(answer)
    }

    /// Sends it on a new connection, which waits for the next one afterwards.
    async fn on_new(
        &self,
        origin: &str,
        request: Request<Full<Bytes>>,
    ) -> Result<Response<Incoming>, Unanswered> {
        let sent = self.on_checked(origin, request, None, true).await;
        let (answer, _, one, _) = sent.map_err(|error| match error {
            Unsent::Words(why) => Unanswered::NotSent(why),
            Unsent::Unopened(why) => Unanswered::NotSent(why.words()),
            Unsent::Lost(why) => Unanswered::Lost(why),
        })?;
        if let Some(idle) = &self.idle {
            idle.give_back(one);
        }
        Ok(answer)
    }

    /// Writes on a request where it goes and who sends it.
    fn address(
        &self,
        opens: &Opens,
        request: &mut Request<Full<Bytes>>,
        signed: bool,
    ) -> Result<(), Unanswered> {
        let origin = opens.origin();
        let not_sent = |error: &dyn std::fmt::Display| {
            let error = HttpError::Unreachable(origin.to_owned(), error.to_string());
            Unanswered::NotSent(error.to_string())
        };
        let url = Url::parse(origin).map_err(|error| not_sent(&error))?;
        let host = url.authority().parse().map_err(|error| not_sent(&error))?;
        let (method, path) = (request.method().clone(), request.uri().to_string());
        let headers = request.headers_mut();
        headers.insert(header::HOST, host);
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(crate::rpc::AGENT),
        );
        headers.insert("x-t3-orchestration-protocol", HeaderValue::from(PROTOCOL));
        if signed {
            let signing = opens.sign(headers, &method, &path);
            signing.map_err(|error| not_sent(&error))?;
        }
        Ok(())
    }

    /// [`Keys::request`] with the whole answer, whatever its status. No redirect is followed.
    pub(crate) async fn transfer(
        &self,
        patience: Duration,
        request: Builder,
        body: Bytes,
        signed: bool,
    ) -> Result<(StatusCode, Bytes), HttpError> {
        let packed = signed && request.method_ref() == Some(&Method::GET) && !self.is_here();
        let request = if packed {
            request.header(header::ACCEPT_ENCODING, "gzip")
        } else {
            request
        };
        let exchange = async {
            let answer = self.request(request, body, signed).await;
            let answer = answer.map_err(|error| match error {
                Unanswered::NotSent(why) => HttpError::NotSent(why),
                Unanswered::Lost(why) => HttpError::Unreachable(self.origin(), why),
            })?;
            let status = answer.status();
            let encoding = answer.headers().get(header::CONTENT_ENCODING).cloned();
            let body = Limited::new(answer.into_body(), LARGEST_ANSWER)
                .collect()
                .await
                .map_err(|error| HttpError::Unreadable(error.to_string()))?
                .to_bytes();
            if packed {
                let body = packed::body(encoding.as_ref(), body, LARGEST_ANSWER).await;
                return match body {
                    Ok(body) => Ok((status, body)),
                    // What a refusal says is lost, but not that it is one.
                    Err(_) if !status.is_success() => Ok((status, Bytes::new())),
                    Err(error) => Err(HttpError::Unreadable(error.to_string())),
                };
            }
            Ok((status, body))
        };
        tokio::time::timeout(patience, exchange)
            .await
            .map_err(|_| self.late())?
    }

    /// A socket at a path of the server's, with the token where `signed` (a ticket in the path
    /// signs for itself).
    pub(crate) async fn socket(&self, path: &str, signed: bool) -> Result<Socket, Unopened> {
        self.up().map_err(|why| Unopened::Failed(why.into()))?;
        let keys = self.pinned();
        // `http` to `ws`, `https` to `wss`.
        let address = format!("{}{path}", keys.origin().replacen("http", "ws", 1));
        let (socket, ..) = { keys.upgrade_while(&address, signed, None, true, false) }.await?;
        Ok(socket)
    }

    /// [`Keys::socket`] once there is a connection, and what it goes over: it ends with that, whatever
    /// other way there is by then. When the connection is lost before the socket is open, or the way
    /// turns out to be dead without the app knowing yet, as after sleep or in another network, it
    /// begins again over the next one. Nobody's words have gone over it by then, so none go twice. A
    /// session that cannot be had is not asked for again over the same connection: over Talia Connect
    /// that would go to the account's service each time. It has no end of its own: the caller gives it
    /// one.
    pub(crate) async fn socket_when_connected(
        &self,
        path: &str,
        signed: bool,
    ) -> Result<(Socket, Self), Unopened> {
        let no_connection = || Unopened::Failed(NOT_CONNECTED.into());
        loop {
            let number = self.connected().await.map_err(|_| no_connection())?;
            let keys = self.pinned();
            // Without a client nothing comes after this one.
            let lost = async {
                self.lost_after(number).await;
                if self.client_is_gone() {
                    std::future::pending::<()>().await;
                }
            };
            let opening = async {
                // Once it is there it is kept, and the socket takes it.
                keys.pass().await.map_err(|why| (why, true))?;
                keys.socket(path, signed).await.map_err(|why| (why, false))
            };
            let opened = tokio::select! {
                opened = opening => opened,
                () = lost => continue,
                () = keys.over() => return Err(no_connection()),
            };
            let (why, is_without_session) = match opened {
                Ok(socket) => return Ok((socket, keys)),
                Err(why) => why,
            };
            let is_of_the_way = match &why {
                Unopened::Failed(failure) => {
                    *self.up.borrow() != number || failure.stop.is_of_the_way()
                }
                // The address is another machine's in this network.
                Unopened::OtherServer => true,
                _ => false,
            };
            if !is_of_the_way || self.client_is_gone() {
                return Err(why);
            }
            // The app notices soon. If it was only this one, it is tried again.
            let lost = tokio::time::timeout(AGAIN, self.lost_after(number)).await;
            if is_without_session && lost.is_err() {
                return Err(why);
            }
        }
    }

    /// A socket through a file of this computer, which the caller knows to be this server's. Only what
    /// it gave this app itself goes there, not what the account gives for it.
    #[cfg(unix)]
    pub(crate) async fn socket_in(
        &self,
        file: &std::path::Path,
        path: &str,
    ) -> Result<Socket, Unopened> {
        let failed = |error: &dyn std::fmt::Display| Unopened::Failed(error.to_string().into());
        self.up().map_err(|why| Unopened::Failed(why.into()))?;
        let keys = self.pinned();
        if matches!(keys.way(), Way::Connect(_)) {
            return Err(Unopened::SignIn(Failure::sign_in()));
        }
        let opens = keys.pass().await?;
        let opening = async {
            let stream = tokio::net::UnixStream::connect(file)
                .await
                .map_err(|error| failed(&error))?;
            let own = rustix::process::getuid().as_raw();
            if stream.peer_cred().map_err(|error| failed(&error))?.uid() != own {
                return Err(Unopened::OtherServer);
            }
            let mut request =
                asked_through_a_file(opens.origin(), path).map_err(|error| failed(&error))?;
            opens
                .sign(request.headers_mut(), &Method::GET, path)
                .map_err(|why| Unopened::Failed(why.into()))?;
            let stream: Box<dyn transport::Stream> = Box::new(stream);
            match tokio_tungstenite::client_async(request, stream).await {
                Ok((socket, _)) => Ok(socket),
                // The server's own words say more than the number.
                Err(tokio_tungstenite::tungstenite::Error::Http(refused)) => {
                    let words = refused.body().as_deref().map(String::from_utf8_lossy);
                    let words = words.unwrap_or_default();
                    // JSON is not for people, and has another number in it each time.
                    let words = if words.starts_with('{') { "" } else { &*words };
                    let words: String = words.chars().take(300).collect();
                    let why = format!("{} {words}", refused.status());
                    Err(Unopened::Failed(why.trim_end().into()))
                }
                Err(error) => Err(failed(&error)),
            }
        };
        tokio::time::timeout(SOCKET_OPEN_TIMEOUT, opening)
            .await
            .unwrap_or_else(|_| Err(Unopened::Failed(HttpError::Silent.into())))
    }

    async fn upgrade(
        &self,
        address: &str,
        packed: bool,
    ) -> Result<(Socket, Environment, Cut), Unopened> {
        let version = Some(PROTOCOL);
        { self.upgrade_while(address, true, version, false, packed) }.await
    }

    async fn upgrade_while(
        &self,
        address: &str,
        signed: bool,
        version: Option<i64>,
        while_up: bool,
        packed: bool,
    ) -> Result<(Socket, Environment, Cut), Unopened> {
        let failed = |error: &dyn std::fmt::Display| Unopened::Failed(error.to_string().into());
        let (mut parts, ()) = address
            .into_client_request()
            .map_err(|error| failed(&error))?
            .into_parts();
        // The connection is the server's already: the request names only the path.
        let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());
        parts.uri = path.parse().map_err(|error| failed(&error))?;
        if packed {
            let offer = HeaderValue::from_static(packed::OFFER);
            parts
                .headers
                .insert(header::SEC_WEBSOCKET_EXTENSIONS, offer);
        }
        let key = parts.headers.get(header::SEC_WEBSOCKET_KEY);
        let accept = derive_accept_key(key.map_or(&[][..], HeaderValue::as_bytes));
        let path = parts.uri.to_string();
        let request = Request::from_parts(parts, Full::<Bytes>::default());
        let mut opens = self.pass().await?;
        let mut again = signed;
        let (mut answer, environment, cut) = loop {
            let mut request = request.clone();
            let headers = request.headers_mut();
            // The session may have another address than when `address` was written.
            let host = Url::parse(opens.origin()).map_err(|error| failed(&error))?;
            let host = host.authority().parse().map_err(|error| failed(&error))?;
            headers.insert(header::HOST, host);
            let signing = if signed {
                opens.sign(headers, &Method::GET, &path)
            } else {
                opens.prove_ticket(headers, &path)
            };
            signing.map_err(|why| Unopened::Failed(Failure::new(why, Stop::at(Hop::Device))))?;
            let origin = opens.origin();
            let answered = self.on_checked(origin, request, version, while_up).await;
            let (answer, environment, _, cut) = answered.map_err(|error| match error {
                Unsent::Words(why) => Unopened::Failed(why.into()),
                Unsent::Lost(why) => Unopened::Failed(Failure::new(why, Stop::UNREACHABLE)),
                Unsent::Unopened(why) => why,
            })?;
            if answer.status() == StatusCode::UNAUTHORIZED
                && std::mem::take(&mut again)
                && let Some(another) = self.another(&opens).await
            {
                opens = another?;
                continue;
            }
            break (answer, environment, cut);
        };
        let says = |name| answer.headers().contains_key(name);
        match answer.status() {
            StatusCode::SWITCHING_PROTOCOLS => {}
            StatusCode::FORBIDDEN if says(TUNNEL_DISABLED) => return Err(Unopened::TunnelOff),
            StatusCode::FORBIDDEN if says(PORT_REFUSED) => return Err(Unopened::OwnPort),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(Unopened::SignIn(self.turned_down(answer).await));
            }
            _ if says(PORT_REFUSED) => return Err(Unopened::NothingThere),
            status => return Err(Unopened::Failed(HttpError::Status(status).into())),
        }
        let accepted = answer.headers().get(header::SEC_WEBSOCKET_ACCEPT);
        if accepted.map(HeaderValue::as_bytes) != Some(accept.as_bytes()) {
            return Err(Unopened::Failed("The server opened no socket.".into()));
        }
        let packed = packed && packed::is_agreed(answer.headers()).map_err(|why| failed(&why))?;
        let upgraded = hyper::upgrade::on(&mut answer)
            .await
            .map_err(|error| failed(&error))?;
        let stream = TokioIo::new(upgraded);
        let stream: Box<dyn transport::Stream> = if packed {
            Box::new(Unpacked::new(stream, Arc::clone(&cut.unpacked)))
        } else {
            Box::new(stream)
        };
        let socket = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
        Ok((socket, environment, cut))
    }

    /// Why the server did not take the session. One that is bound to this device's key ends without
    /// the app knowing when, so what the server says of it is read.
    async fn turned_down(&self, answer: Response<Incoming>) -> Failure {
        if !matches!(self.way(), Way::ByKey(_)) {
            return Failure::sign_in();
        }
        let status = answer.status().as_u16();
        let body = Limited::new(answer.into_body(), LARGEST_DESCRIPTION).collect();
        match tokio::time::timeout(CHECK, body).await {
            Ok(Ok(body)) => Refusal::of_address(status, &body.to_bytes()).into_sign_in(),
            _ => Failure::sign_in(),
        }
    }

    /// Whether the server can be had now, and is the one of this session. Sends nothing of it.
    pub(crate) async fn reachable(&self) -> bool {
        let keys = self.pinned();
        keys.up().is_ok() && keys.checked(&keys.origin()).await.is_ok()
    }

    /// For a question without a client. The client's own connection counts as up.
    pub(crate) fn of(session: Session) -> Self {
        let route = Route::paired(&session.origin.clone(), session);
        Self::alone(route, Trust::default())
    }

    /// As [`Keys::of`], over this way.
    pub(crate) fn alone(route: Route, trust: Trust) -> Self {
        let mut gate = Gate::by(route.clone(), Vec::new(), trust);
        gate.open(route);
        gate.keys()
    }

    /// How many connections wait.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> usize {
        self.pinned().idle.map_or(0, |idle| idle.count())
    }

    /// Waits for the connection, and gives its number.
    pub(crate) async fn connected(&self) -> Result<u64, Gone> {
        let mut up = self.up.clone();
        up.wait_for(|up| *up != 0)
            .await
            .map(|up| *up)
            .map_err(|_| Gone)
    }

    /// Whether there is no client any more. [`Keys::connected`] still gives its last connection then.
    pub(crate) fn client_is_gone(&self) -> bool {
        self.up.has_changed().is_err()
    }

    /// Waits until the connection there is now is not any more, or there is no client. That one
    /// over another way took its place at once counts too.
    pub(crate) async fn lost(&self) {
        let now = *self.up.borrow();
        self.lost_after(now).await;
    }

    /// The same for the connection with this number.
    pub(crate) async fn lost_after(&self, number: u64) {
        let mut up = self.up.clone();
        // An error says that the client is gone, which is lost too.
        let _ = up.wait_for(|up| *up == 0 || *up != number).await;
    }

    /// Waits until what the session came from is over, and there is no other way to the server: the
    /// person has signed out of the account. Never, for a server that was paired.
    pub(crate) async fn over(&self) {
        let mut active = match &self.by {
            By::Always(way) => return way.over().await,
            By::Now(active) => active.clone(),
        };
        loop {
            let (way, only) = {
                let now = active.borrow_and_update();
                (now.route.way.clone(), now.only)
            };
            tokio::select! {
                // The way over the account itself is left when only an address is not used any more.
                () = way.signed_out(), if only => return,
                changed = active.changed() => if changed.is_err() {
                    return way.over().await;
                },
            }
        }
    }

    /// Runs `work` while there is a connection, again after each new one, until the client is gone.
    pub(crate) async fn each_connection<W: Future<Output = ()>>(&self, work: impl Fn() -> W) {
        while let Ok(number) = self.connected().await {
            tokio::select! {
                () = work() => self.lost_after(number).await,
                () = self.lost_after(number) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Who opens a connection itself. Nothing of the session goes over one of these: what is sent
    /// with the token, or to the session's server, asks [`Keys`](super::Keys). The updater's goes to
    /// GitHub alone and says nothing of whoever asks. That of the community themes begins at
    /// open-vsx.org, follows it over `https`, and says no more than "talia" (tests of `web.rs`).
    const OPENS: [&str; 4] = [
        "http.rs",
        "store/keys.rs",
        "themes/open_vsx/web.rs",
        "updater/fetch.rs",
    ];

    /// As the server's proof of a key reads it (`url_of` in `talia-auth`).
    #[cfg(unix)]
    #[test]
    fn the_server_behind_a_file_sees_the_address_that_the_session_is_for() {
        for (origin, host, says) in [
            ("http://127.0.0.1:3773", "127.0.0.1:3773", None),
            ("http://[::1]:3773", "[::1]:3773", None),
            ("https://desk.example", "desk.example", Some("https")),
            (
                "https://desk.example:8443",
                "desk.example:8443",
                Some("https"),
            ),
        ] {
            let request = super::asked_through_a_file(origin, "/api/preview/app").unwrap();
            let sent = |name| { request.headers().get(name) }.map(|value| value.to_str().unwrap());
            assert_eq!(sent("host"), Some(host));
            assert_eq!(sent("x-forwarded-proto"), says);
            assert_eq!(request.uri().path(), "/api/preview/app");
        }
    }

    /// Who may name the header that opens something. `connect/web.rs` asks the account service with
    /// the account's own token, and opens no connection itself. The stand-in and the
    /// host's tests are servers, which read it.
    const NAMES_IT: [&str; 4] = [
        "browser/host/tests.rs",
        "connect/tests/stand_in.rs",
        "connect/web.rs",
        "store/keys.rs",
    ];

    #[test]
    fn who_opens_a_connection_is_known() {
        fn walk(folder: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).expect("the sources") {
                let path = entry.expect("a source").path();
                if path.is_dir() {
                    walk(&path, root, found);
                    continue;
                }
                let name = path
                    .strip_prefix(root)
                    .expect("below")
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let header = text.contains("AUTHORIZATION") || text.contains("\"authorization\"");
                assert!(
                    !header || NAMES_IT.contains(&name.as_str()),
                    "{name} writes the header itself"
                );
                if text.contains("transport::open") {
                    found.push(name);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&root, &root, &mut found);
        found.sort();
        assert_eq!(found, OPENS);
    }
}
