//! A session with one machine that the account opens. [`crate::keys`] sends with it as it does with
//! the token of a paired server; nobody else is given it. Upstream:
//! `client-runtime/src/authorization/service.ts`.
//!
//! The session is bound to this device's key, lasts an hour, is only in memory, and is had anew
//! ahead of its end: an open socket goes on with the next session of the same key.
//!
//! While the account service is out, the machine goes on letting this device in for a while, at the
//! addresses that it told itself and through its tunnel ([`super::outage`]).
//!
//! At an address that this device was paired with directly the machine itself gives the next session
//! for the last one, so the account service is not needed there ([`Direct`]). That one is kept.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use tokio::sync::watch;

use super::World;
use super::account::{Account, SignIn, account_read, lock};
use super::device::DeviceKey;
use super::outage::{DAY, Without};
use super::proof::{BadKey, Key, device_code};
use super::reads::Entry;
use super::refusal::{Heard, Kind, Refusal};
use super::web::{By, NoAnswer, Sent, ask};
use crate::failure::{Cause, Hop, Stop};
use crate::http;
use crate::keys::{Keys, OTHER_SERVER};
use crate::routes::Found;
use crate::store::connect::Lasting;
use crate::store::{Direct, Token};
use crate::time::Millis;
use crate::transport::{Over, Trust};
use crate::wire::Environment;

/// A session this close to its end is had anew first (`DPOP_ACCESS_TOKEN_REFRESH_SKEW_MS`).
const EARLY: Millis = 60 * 1000;
/// How long all of it may take, as upstream (`authorization/service.ts`).
pub(super) const PATIENCE: Duration = Duration::from_secs(30);
/// How long of that is for the account service, where the machine can go on without it.
const SERVICE_PATIENCE: Duration = Duration::from_secs(15);
/// Between two tries to renew, at least.
pub(super) const PAUSE: Duration = Duration::from_secs(5);
/// A computer that slept notices a session's end this much later at most: a pause does not count
/// the time asleep.
pub(super) const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// One that is turned down this soon after it was given is not asked for again.
const YOUNG: Millis = 10 * 1000;
/// How long a session is good that is bound to a key (`RENEWABLE_ACCESS_TOKEN_TTL`).
const HOUR: Millis = 60 * 60 * 1000;

/// A machine of the account, as somebody who is signed in uses it. Every clone is the same one.
#[derive(Clone)]
pub struct Machine(Arc<Of>);

struct Of {
    account: Account,
    /// The sign-in it is used under. Once that is over, so is this.
    turn: u64,
    environment_id: String,
    /// The one address it is asked at, which it told itself. None: where the account says that it is.
    at: Option<Found>,
    /// What pairing with this address gave. None: the account opens it.
    direct: Option<Mutex<Direct>>,
    /// The yes that this address needs. None: it needs none.
    yes: Option<Yes>,
    /// Where it was last. Empty before that is known.
    origin: Mutex<String>,
    pass: Mutex<Option<Pass>>,
    /// Held while a session is asked for: once at a time.
    asking: tokio::sync::Mutex<()>,
}

/// What the person says to a machine's addresses at home that nothing encrypts. Every clone is the
/// same one. A yes that was taken back stays so: the next is another one.
#[derive(Clone)]
pub(crate) struct Yes(Arc<Answer>);

struct Answer {
    given: bool,
    taken_back: watch::Sender<bool>,
}

impl Yes {
    pub(crate) fn new(given: bool) -> Self {
        Self(Arc::new(Answer {
            given,
            taken_back: watch::Sender::new(false),
        }))
    }

    /// Everything that goes by it ends, and nothing more is sent.
    pub(crate) fn take_back(&self) {
        self.0.taken_back.send_replace(true);
    }

    pub(super) fn holds(&self) -> bool {
        self.0.given && !*self.0.taken_back.borrow()
    }

    pub(super) async fn taken_back(&self) {
        let mut taken_back = self.0.taken_back.subscribe();
        // The sender is held here.
        let _ = taken_back.wait_for(|is| *is).await;
    }
}

/// Whether it is the same yes.
impl PartialEq for Yes {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Nobody has said yes so far.
impl Default for Yes {
    fn default() -> Self {
        Self::new(false)
    }
}

/// What opens the machine now: an address, and what is good there and nowhere else.
#[derive(Clone)]
pub(crate) struct Pass {
    pub(crate) origin: String,
    pub(crate) token: Token,
    key: Arc<Key>,
    world: World,
    given_at: Millis,
    expires_at: Millis,
    /// Set where the machine gave it while the account service was out.
    without: Option<Without>,
}

impl Pass {
    /// For one request, with `token` for the session or a ticket.
    pub(crate) fn prove(&self, method: &str, path: &str, token: &str) -> Result<String, BadKey> {
        let address = format!("{}{path}", self.origin);
        self.key
            .prove(method, &address, Some(token), &self.world.once())
    }

    /// One that `device` got by itself, with its `key`.
    pub(super) fn new(origin: &str, token: Token, device: &DeviceKey, key: Arc<Key>) -> Self {
        let given_at = device.world().now();
        Self {
            origin: origin.to_owned(),
            token,
            key,
            world: device.world().clone(),
            given_at,
            expires_at: given_at.saturating_add(HOUR),
            without: None,
        }
    }

    /// For as long as the machine said.
    pub(super) fn lasting(mut self, seconds: i64) -> Self {
        let lasts = seconds.saturating_mul(1000);
        self.expires_at = self.given_at.saturating_add(lasts);
        self
    }

    /// Whether it is good for a while at `now`.
    pub(super) fn is_good(&self, now: Millis) -> bool {
        self.left(now) > 0
    }

    /// How long until it is had anew.
    pub(super) fn left(&self, now: Millis) -> Millis {
        self.expires_at - EARLY - now
    }

    /// Whether asking again would give the same.
    pub(super) fn is_new(&self, now: Millis) -> bool {
        // Not of one from the future: the clock was set back since.
        (0..YOUNG).contains(&(now - self.given_at))
    }
}

/// Said to a pairing that is under way: the person took the address away, or the way over the account
/// is gone.
#[derive(Clone, Default)]
pub(crate) struct Unwanted(Arc<AtomicBool>);

impl Unwanted {
    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Seen by nobody: whoever took it away waits for nothing.
const TAKEN_AWAY: &str = "The route was removed while pairing.";

/// What the machine lets a device in with once. It names itself nowhere.
#[derive(Deserialize)]
pub(super) struct Code {
    pub(super) id: String,
    pub(super) credential: String,
    /// The session with which ends what comes of it. Only one that was made over SSH says it.
    #[serde(default, rename = "endsWith")]
    pub(super) ends_with: Option<String>,
}

/// What both servers give, for one that does not say it.
fn an_hour() -> i64 {
    60 * 60
}

/// A session as a machine gives it.
#[derive(Deserialize)]
pub(super) struct Given {
    pub(super) access_token: String,
    /// Where it is not said, the token is a plain one.
    #[serde(default)]
    pub(super) token_type: String,
    #[serde(default = "an_hour")]
    pub(super) expires_in: i64,
    /// What it may do, with a space between.
    #[serde(default)]
    pub(super) scope: String,
    /// In seconds, where it was given without the account service: when that is over.
    #[serde(default)]
    pub(super) connect_outage_ends_in: Option<i64>,
    /// What the server calls it, where it ends with another one.
    #[serde(default)]
    pub(super) session_id: Option<String>,
}

impl Given {
    /// One that is not bound to the key would open the machine for whoever has it.
    pub(super) fn is_bound(&self) -> bool {
        self.token_type == "DPoP"
    }
}

/// Names the machine and not what opens it.
impl std::fmt::Debug for Machine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Machine")
            .field("environment_id", &self.0.environment_id)
            .finish_non_exhaustive()
    }
}

pub(super) fn not_let() -> Refusal {
    let words = "This address is not encrypted, and you have not said that it may be used.";
    Refusal::new(Kind::Blocked, words)
}

impl Account {
    /// A machine of the account, to connect to with [`crate::Client::start_over`]. None when
    /// nobody is signed in. While the files are read at the start there is one, which waits for that,
    /// and when they could not be read there is one that says so and looks again.
    #[must_use]
    pub fn machine(&self, environment_id: &str) -> Option<Machine> {
        let turn = self.inner().turn();
        let state = self.sign_in_state();
        let roster = self.roster();
        let mut listed = roster.machines.iter().map(|one| &one.linked);
        let listed = listed.find(|one| one.environment_id == environment_id);
        let used = matches!(state, SignIn::In { .. } | SignIn::Loading);
        (used || self.inner().is_unread()).then(|| {
            Machine(Arc::new(Of {
                account: self.clone(),
                turn,
                environment_id: environment_id.to_owned(),
                at: None,
                direct: None,
                yes: None,
                origin: Mutex::new(listed.map_or_else(String::new, |one| one.origin.clone())),
                pass: Mutex::default(),
                asking: tokio::sync::Mutex::default(),
            }))
        })
    }
}

impl Machine {
    #[must_use]
    pub fn environment_id(&self) -> &str {
        &self.0.environment_id
    }

    /// The same machine at an address that it told itself. The account opens it there with a session
    /// of its own: what is good at one address is sent to no other. `yes` counts where the person is
    /// asked about the address.
    pub(crate) fn at(&self, found: &Found, yes: &Yes) -> Self {
        self.found(found, yes, None)
    }

    /// The same machine at an address that this device was paired with directly, over this account.
    pub(crate) fn direct(&self, way: &Direct, yes: &Yes) -> Self {
        self.found(&way.found, yes, Some(way.clone()))
    }

    fn found(&self, found: &Found, yes: &Yes, direct: Option<Direct>) -> Self {
        Self(Arc::new(Of {
            account: self.0.account.clone(),
            turn: self.0.turn,
            environment_id: self.0.environment_id.clone(),
            at: Some(found.clone()),
            direct: direct.map(Mutex::new),
            yes: found.asks().then(|| yes.clone()),
            origin: Mutex::new(found.origin.clone()),
            pass: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
        }))
    }

    /// Whether it is asked at an address that it told itself.
    pub(crate) fn is_found(&self) -> bool {
        self.0.at.is_some()
    }

    /// Which pairing with its address it goes by. None: the account opens it.
    fn link(&self) -> Option<String> {
        let direct = self.0.direct.as_ref()?;
        Some(lock(direct).link.clone())
    }

    /// Whether the Keychain would be asked for something that it did not give when it was last asked.
    /// It may ask the person each time, so nothing that runs by itself goes there until they press
    /// something ([`Machine::hears_press`]).
    pub(crate) fn waits_for_a_press(&self) -> bool {
        let reads = self.0.account.inner().device.reads();
        let is_refused = match &self.0.direct {
            // That one needs the key alone.
            Some(_) => reads.is_refused(Entry::Key),
            None => reads.is_any_refused(),
        };
        // With a session nothing is read.
        is_refused && !matches!(self.held(), Ok(Some(_)))
    }

    /// Whether the Keychain is being asked for something, which can wait for the person. Another try
    /// would only wait behind that.
    pub(crate) fn is_keychain_asked(&self) -> bool {
        self.0.account.inner().device.reads().is_open()
    }

    /// The Keychain may be asked once more.
    pub(crate) fn hears_press(&self) {
        self.0.account.inner().device.reads().forget();
    }

    pub(crate) fn is_direct(&self) -> bool {
        self.0.direct.is_some()
    }

    /// Whether it goes by a pairing with its address that `before` does not.
    pub(crate) fn is_paired_since(&self, before: &Self) -> bool {
        self.is_direct() && self.ends_with(before) && self.link() != before.link()
    }

    /// Over what alone it is asked at an address that it told itself ([`Found::over`]).
    fn over_what(&self) -> Option<Over> {
        self.0.at.as_ref().and_then(Found::over)
    }

    /// See [`crate::keys::Route::is_sure`]. The account's own address is always encrypted.
    pub(crate) fn is_sure(&self) -> bool {
        self.over_what() != Some(Over::Home)
    }

    /// What is believed of a connection to it.
    pub(crate) fn trust(&self, trust: &Trust) -> Trust {
        match self.over_what() {
            Some(over) => trust.over(over),
            None => trust.clone(),
        }
    }

    /// Whether it is used under the same sign-in: both end with that.
    pub(crate) fn ends_with(&self, other: &Self) -> bool {
        self.0.turn == other.0.turn
    }

    /// Whether it is used under the same sign-in, at the same address.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let at = |one: &Self| one.0.at.as_ref().map(|at| at.origin.clone());
        self.ends_with(other)
            && self.0.environment_id == other.0.environment_id
            && at(self) == at(other)
            && self.link() == other.link()
            && self.over_what() == other.over_what()
            && self.0.yes == other.0.yes
    }

    /// Its address, which is no secret.
    #[must_use]
    pub fn origin(&self) -> String {
        lock(&self.0.origin).clone()
    }

    fn now(&self) -> Millis {
        self.0.account.inner().asker.world.now()
    }

    fn signed_in(&self) -> Result<(), Refusal> {
        self.0.account.inner().same(self.0.turn)
    }

    /// Whether what opens the machine may be sent to it: the person is signed in, and has said yes to
    /// an address that needs it.
    pub(crate) fn may_be_sent(&self) -> Result<(), Refusal> {
        self.signed_in()?;
        match &self.0.yes {
            Some(yes) if !yes.holds() => Err(not_let()),
            _ => Ok(()),
        }
    }

    /// Waits until the person takes the yes back that this address needs.
    pub(crate) async fn taken_back(&self) {
        match &self.0.yes {
            Some(yes) => yes.taken_back().await,
            None => std::future::pending().await,
        }
    }

    /// Whether nobody has said no since the machine gave `pass` without the account service.
    fn holds(&self, pass: &Pass) -> bool {
        let outage = &self.0.account.inner().outage;
        { pass.without }.is_none_or(|without| outage.holds(&self.0.environment_id, without))
    }

    /// Waits until there is a no to the session, where that was given without the service.
    async fn refused(&self) {
        let mut noes = self.0.account.inner().outage.noes();
        loop {
            noes.borrow_and_update();
            let pass = lock(&self.0.pass).clone();
            let is_over = pass.is_some_and(|pass| !self.holds(&pass));
            if is_over {
                return;
            }
            // The account is held here: its sender does not go.
            let _ = noes.changed().await;
        }
    }

    /// The session, if there is one that is good for a while. None is given once the person has
    /// signed out.
    fn held(&self) -> Result<Option<Pass>, Refusal> {
        let mut pass = lock(&self.0.pass);
        self.may_be_sent().inspect_err(|_| *pass = None)?;
        let now = self.now();
        // One that was refused stays until there is another: whoever is connected with it looks.
        Ok({ pass.clone() }.filter(|pass| pass.is_good(now) && self.holds(pass)))
    }

    /// What opens the machine: the session there is, or a new one.
    pub(crate) async fn pass(&self) -> Result<Pass, Refusal> {
        if let Some(pass) = self.held()? {
            return Ok(pass);
        }
        let _one = self.0.asking.lock().await;
        // Whoever was first got one for all.
        if let Some(pass) = self.held()? {
            return Ok(pass);
        }
        let given = self.in_time(self.ask()).await;
        let mut pass = lock(&self.0.pass);
        self.may_be_sent().inspect_err(|_| *pass = None)?;
        let given = given?;
        if !self.holds(&given) {
            let words = "Talia Connect does not let this device in to this machine any more.";
            return Err(Refusal::new(Kind::Later, words));
        }
        lock(&self.0.origin).clone_from(&given.origin);
        *pass = Some(given.clone());
        Ok(given)
    }

    /// What is asked of the machine ends after a while, and when this address must not be used.
    async fn in_time<T>(
        &self,
        asked: impl Future<Output = Result<T, Refusal>>,
    ) -> Result<T, Refusal> {
        let asked = tokio::select! {
            biased;
            () = self.taken_back() => return Err(not_let()),
            asked = tokio::time::timeout(PATIENCE, asked) => asked,
        };
        let silent = || match self.is_found() {
            true => NoAnswer::Silent.of_machine(true),
            // The service or the machine: the time was for both.
            false => Refusal::machine_away("Timed out renewing the environment credential.")
                .at(Stop::UNREACHABLE),
        };
        asked.unwrap_or_else(|_| Err(silent()))
    }

    /// Lets go of a session that did not work, unless there is another one by now.
    pub(crate) fn drop_pass(&self, bad: &Pass) {
        let mut pass = lock(&self.0.pass);
        if pass.as_ref().is_some_and(|pass| pass.token == bad.token) {
            *pass = None;
        }
    }

    /// Whether asking again would give the same.
    pub(crate) fn is_new(&self, pass: &Pass) -> bool {
        pass.is_new(self.now())
    }

    /// Another session after the machine turned `refused` down. None when that one was new: then
    /// the next would be turned down as well.
    pub(crate) async fn another(&self, refused: &Pass) -> Option<Result<Pass, Refusal>> {
        if self.is_new(refused) {
            return None;
        }
        if let Some(direct) = &self.0.direct {
            let mut way = lock(direct);
            if way.token == refused.token {
                way.expires_at = 0;
            }
        }
        self.drop_pass(refused);
        Some(self.pass().await)
    }

    /// Asks the service for a way to the machine, and the machine for a session.
    async fn ask(&self) -> Result<Pass, Refusal> {
        let (inner, id) = (self.0.account.inner(), &self.0.environment_id);
        // Before this device's key, which an app from before may have left in the account's file.
        account_read(inner).await;
        if inner.is_unread() {
            inner.look(self.0.turn).await?;
        }
        if let Some(direct) = &self.0.direct {
            return self.renewed(direct).await;
        }
        let at = match &self.0.at {
            // The account is asked for nothing before it is known that the machine is there.
            Some(found) => Some((
                found.origin.clone(),
                self.who_is_there(&found.origin).await?,
            )),
            None => None,
        };
        let mut way = std::pin::pin!(inner.way(self.0.turn, id));
        // Many requests can wait here that nobody answers. A machine that can go on without the
        // service is asked after a while, and on a slow line the service has the rest of the time.
        // Whether the one behind the tunnel can is only known where a session of it is kept.
        let way = if at.as_ref().is_none_or(|(_, there)| self.can_go_on(there)) {
            match tokio::time::timeout(SERVICE_PATIENCE, &mut way).await {
                Ok(way) => way,
                Err(_) => match self.goes_on(at.as_ref(), Refusal::silent()).await {
                    Ok(given) => return Ok(given),
                    Err(_) => way.await,
                },
            }
        } else {
            way.await
        };
        let way = match way {
            Ok(way) => way,
            Err(refusal) => return self.goes_on(at.as_ref(), refusal).await,
        };
        let (origin, there) = match at {
            Some(at) => at,
            None => {
                let there = self.who_is_there(&way.origin).await?;
                (way.origin, there)
            }
        };
        self.vouched(origin, &there, &way.credential).await
    }

    /// Whether the machine can let this device in here while the account service is out.
    fn can_go_on(&self, there: &Environment) -> bool {
        let can = &there.capabilities;
        can.connect_outage_renewal == Some(true)
            && (self.is_found() || can.connect_outage_tunnel == Some(true))
    }

    /// A session for a yes of the account service. It is kept for when the service is out, with the
    /// address that gave it.
    async fn vouched(
        &self,
        origin: String,
        there: &Environment,
        credential: &str,
    ) -> Result<Pass, Refusal> {
        let (inner, id) = (self.0.account.inner(), &self.0.environment_id);
        let there_at = origin.clone();
        let given = self.redeem(origin, there, credential).await;
        match &given {
            Ok(given) if self.can_go_on(there) => {
                let session = Lasting {
                    environment_id: id.clone(),
                    origin: given.origin.clone(),
                    of_account: !self.is_found(),
                    key: given.key.thumbprint().to_owned(),
                    token: given.token.clone(),
                    until: given.given_at.saturating_add(DAY),
                };
                inner.vouched(self.0.turn, session);
            }
            Err(no) if no.kind() == Kind::Unapproved => {
                inner.turned_down(self.0.turn, id, &there_at);
            }
            _ => {}
        }
        given
    }

    /// The next session while the account service is out, for the last one that it vouched for. The
    /// machine finds out itself whether it is out. In every other case `refusal` stands. `at` is where
    /// it is and what it says of itself; without it, it is asked where its tunnel was last.
    async fn goes_on(
        &self,
        at: Option<&(String, Environment)>,
        refusal: Refusal,
    ) -> Result<Pass, Refusal> {
        let (inner, id, turn) = (self.0.account.inner(), &self.0.environment_id, self.0.turn);
        let is_older = at.is_some_and(|(_, there)| !self.can_go_on(there));
        if refusal.heard != Some(Heard::Out) || is_older {
            return Err(refusal);
        }
        let Ok(key) = inner.key().await else {
            return Err(refusal);
        };
        let origin = at.map(|(origin, _)| origin.as_str());
        let of = (origin, key.thumbprint());
        let Some((session, since)) = inner.lasting(turn, id, of).await else {
            return Err(refusal);
        };
        let there_at = session.origin.clone();
        let behind_tunnel;
        let there = match at {
            Some((_, there)) => there,
            None => match self.who_is_there(&there_at).await {
                Ok(there) if self.can_go_on(&there) => {
                    behind_tunnel = there;
                    &behind_tunnel
                }
                _ => return Err(refusal),
            },
        };
        let mut fields = session.token.renewal().to_vec();
        fields.push(("connect_outage", "1"));
        match self.exchange(there_at.clone(), there, &fields).await {
            Ok((mut given, ends_in)) => {
                let left = ends_in.map(|seconds| seconds.saturating_mul(1000));
                let until = left.map_or(session.until, |left| given.given_at.saturating_add(left));
                let without = Without { since };
                given.without = Some(without);
                inner.goes_on(turn, (id, &there_at), (until, given.expires_at), without);
                Ok(given)
            }
            Err(no) if no.bad_token || no.kind() == Kind::Unapproved => {
                inner.turned_down(turn, id, &there_at);
                Err(refusal)
            }
            // It cannot be reached now, or finds the service where this device does not.
            Err(_) => {
                inner.ends_at(turn, id, &there_at);
                Err(refusal)
            }
        }
    }

    /// Asks the machine at this address who it is. Nothing else is sent before that is known.
    async fn who_is_there(&self, origin: &str) -> Result<Environment, Refusal> {
        let trust = &self.trust(&self.0.account.inner().asker.trust);
        let address = format!("{origin}/.well-known/t3/environment");
        let answer = ask(trust, Method::GET, &address, By::Nobody, Sent::Nothing);
        let answer = answer.await;
        let answer = answer.map_err(|none| none.of_machine(self.is_found()))?;
        if !answer.is_yes() {
            return Err(Refusal::of_machine(answer.status, &answer.body));
        }
        let there: Environment = answer.json().ok_or_else(|| {
            Refusal::new(
                Kind::Later,
                "The machine gave an answer that cannot be read.",
            )
            .at(Stop::default())
        })?;
        if there.environment_id != self.0.environment_id {
            return Err(Refusal::new(Kind::Blocked, OTHER_SERVER).at(Stop::default()));
        }
        Ok(there)
    }

    /// A session for what lets this device in once.
    async fn redeem(
        &self,
        origin: String,
        there: &Environment,
        credential: &str,
    ) -> Result<Pass, Refusal> {
        let fields = http::redeeming(credential);
        Ok(self.exchange(origin, there, &fields).await?.0)
    }

    /// The session that pairing with this address gave, or the next one, which the machine gives for
    /// it and the proof of the key (`directDpopToken` in upstream's `authorization/service.ts`).
    async fn renewed(&self, direct: &Mutex<Direct>) -> Result<Pass, Refusal> {
        let inner = self.0.account.inner();
        let way = lock(direct).clone();
        let origin = way.found.origin.clone();
        if way.expires_at - EARLY > self.now() {
            return Ok(Pass {
                origin,
                token: way.token,
                key: inner.key().await?,
                world: inner.asker.world.clone(),
                // It is not known here: one that is refused is renewed.
                given_at: 0,
                expires_at: way.expires_at,
                without: None,
            });
        }
        let there = self.who_is_there(&origin).await?;
        let given = self.exchange(origin, &there, &way.token.renewal()).await;
        let (given, _) = given.map_err(|mut refusal| {
            if refusal.bad_token {
                refusal.kind = Kind::NotTaken;
            }
            refusal
        })?;
        let next = Direct {
            token: given.token.clone(),
            expires_at: given.expires_at,
            ..way
        };
        *lock(direct) = next.clone();
        let (store, id) = (inner.store.clone(), self.0.environment_id.clone());
        let kept = tokio::task::spawn_blocking(move || store.renew_direct(&id, &next));
        // Where it is not kept, the one before is renewed at the next start.
        let _ = kept.await;
        Ok(given)
    }

    /// Pairs this device with `found`, an address that this machine of the `account` told
    /// (`pairDirectlyConnection` in upstream's `connection/onboarding.ts`). The code comes over
    /// `keys`, a connection to the machine that is up, and is good for this device's key alone. It
    /// is asked for once the machine is there at the address, and sent nowhere else. Once it is
    /// `unwanted` nothing of it stays here, and a code that was not used goes back.
    pub(crate) async fn pairs(
        &self,
        keys: &Keys,
        (found, sure): (&Found, bool),
        yes: &Yes,
        account: &str,
        unwanted: &Unwanted,
    ) -> Result<Direct, Refusal> {
        let at = self.at(found, yes);
        let goes_on = || match unwanted.is_set() {
            true => Err(Refusal::new(Kind::Blocked, TAKEN_AWAY)),
            false => at.may_be_sent(),
        };
        goes_on()?;
        let there = at.in_time(at.who_is_there(&found.origin)).await?;
        if !there.capabilities.pairs_directly() {
            let words = "Update talia on this machine to pair directly.";
            return Err(Refusal::new(Kind::Blocked, words));
        }
        goes_on()?;
        let bound = serde_json::json!({"bindToSessionKey": true});
        let code = http::own_json(keys, "/api/auth/pairing-token", Some(bound)).await;
        let no_code = |why: &dyn std::fmt::Display| {
            let words = format!("The machine could not issue a pairing code: {why}");
            Refusal::new(Kind::Later, words)
        };
        let code = code.map_err(|error| match error {
            http::HttpError::WithoutConnect => Refusal::new(Kind::Later, error.to_string()),
            error => no_code(&error),
        })?;
        let code: Code =
            serde_json::from_slice(&code).map_err(|_| no_code(&"its answer cannot be read."))?;
        let given = match goes_on() {
            Ok(()) => {
                let redeeming = at.redeem(found.origin.clone(), &there, &code.credential);
                at.in_time(redeeming).await
            }
            Err(refusal) => Err(refusal),
        };
        let given = match given {
            Ok(given) => given,
            Err(refusal) => {
                // It may be unused. It is over in a few minutes if this does not get there.
                let unused = serde_json::json!({"id": code.id});
                let _ = http::own_json(keys, "/api/auth/pairing-links/revoke", Some(unused)).await;
                return Err(refusal);
            }
        };
        let direct = Direct {
            found: found.clone(),
            link: code.id,
            token: given.token,
            expires_at: given.expires_at,
            sure,
        };
        // Where it is not kept, the session stays in the machine's list of clients until its owner ends
        // it there, or thirty days have passed: only the address itself could say which one it is.
        self.keeps(&direct, account, unwanted).await?;
        Ok(direct)
    }

    /// Writes down what pairing with an address gave.
    async fn keeps(
        &self,
        direct: &Direct,
        account: &str,
        unwanted: &Unwanted,
    ) -> Result<(), Refusal> {
        let store = self.0.account.inner().store.clone();
        let (id, account) = (self.0.environment_id.clone(), account.to_owned());
        let (way, over, machine) = (direct.clone(), unwanted.clone(), self.clone());
        let kept = tokio::task::spawn_blocking(move || -> std::io::Result<bool> {
            let is_over = || over.is_set() || machine.signed_in().is_err();
            if is_over() || !store.keep_direct(&id, &account, &way)? {
                return Ok(false);
            }
            // Whoever takes it away from here on finds it on the disk.
            if is_over() {
                store.forget_direct(&id, &way.found.origin, Some(&way.link))?;
            }
            Ok(true)
        });
        let kept = kept.await.map_err(std::io::Error::other).flatten();
        let kept = kept.map_err(|error| {
            Refusal::new(Kind::Later, format!("It could not be saved: {error}"))
        })?;
        if unwanted.is_set() {
            return Err(Refusal::new(Kind::Blocked, TAKEN_AWAY));
        }
        if !kept || self.signed_in().is_err() {
            let words = "You signed out of Talia Connect while pairing.";
            return Err(Refusal::new(Kind::Blocked, words));
        }
        Ok(())
    }

    /// Asks the machine at `origin`, which said that it is this one, for a session with `fields`. The
    /// second is what it says of when it lets this device in no longer without the account service.
    async fn exchange(
        &self,
        origin: String,
        there: &Environment,
        fields: &[(&str, &str)],
    ) -> Result<(Pass, Option<i64>), Refusal> {
        let inner = self.0.account.inner();
        let world = &inner.asker.world;
        let trust = &self.trust(&inner.asker.trust);
        let key = inner.key().await?;
        let address = format!("{origin}/oauth/token");
        let proof = key.prove("POST", &address, None, &world.once());
        let proof = proof.map_err(|bad| Refusal::new(Kind::Blocked, bad.to_string()))?;
        self.may_be_sent()?;
        let by = By::Key {
            proof: &proof,
            token: None,
        };
        let answer = ask(trust, Method::POST, &address, by, Sent::Form(fields)).await;
        let answer = answer.map_err(|none| none.of_machine(self.is_found()))?;
        if !answer.is_yes() {
            let refusal = Refusal::of_machine(answer.status, &answer.body);
            return Err(if refusal.kind() == Kind::Unapproved {
                let host = crate::one_line(&there.label);
                Refusal::unapproved(&host, &device_code(key.thumbprint()))
            } else {
                refusal
            });
        }
        let given: Given = answer.json().filter(Given::is_bound).ok_or_else(|| {
            Refusal::new(
                Kind::Blocked,
                "The machine gave no session for this device's key.",
            )
            .at(Stop::at(Hop::Machine).cause(Cause::InvalidResponse))
        })?;
        let pass = Pass::new(&origin, given.access_token.into(), &inner.device, key);
        Ok((pass.lasting(given.expires_in), given.connect_outage_ends_in))
    }

    /// Waits until this address of the machine is not to be used any more: [`Machine::signed_out`],
    /// or the yes to it is taken back, or it was only let in without the account service and there
    /// was a no.
    pub(crate) async fn over(&self) {
        tokio::select! {
            () = self.refused() => {}
            () = self.signed_out() => {}
            () = self.taken_back() => {}
        }
    }

    /// Waits until the person has signed out, or somebody else has signed in.
    pub(crate) async fn signed_out(&self) {
        let mut turns = self.0.account.inner().turns();
        // The account is held here: its sender does not go.
        let _ = turns.wait_for(|turn| *turn != self.0.turn).await;
    }

    /// Has a new session ahead of the end of each, while a socket is open
    /// (`renewDpopBeforeExpiry`), and looks whether another running app has signed out. After a
    /// refusal that somebody has to do something about it only looks. Ends with the sign-in.
    pub(crate) async fn keep_fresh(&self) {
        let mut asks = true;
        while self.may_be_sent().is_ok() {
            let now = self.now();
            let left = lock(&self.0.pass).as_ref().map_or(0, |pass| pass.left(now));
            let left = Duration::from_millis(u64::try_from(left).unwrap_or(0));
            let left = if asks { left } else { LONGEST_PAUSE };
            tokio::time::sleep(left.clamp(PAUSE, LONGEST_PAUSE)).await;
            // Where the sign-in is over the loop ends.
            let _ = self.0.account.inner().look(self.0.turn).await;
            if asks && let Err(refusal) = self.pass().await {
                asks = refusal.kind() == Kind::Later;
            }
        }
    }
}
