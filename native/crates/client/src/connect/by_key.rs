//! A session that pairing by an address gave and that is bound to this device's key
//! (`authorizeDirectDpop` in upstream's `authorization/service.ts`). [`crate::keys`] sends with it as
//! it does with a plain one, to its own address alone.
//!
//! The server renews it for any token it had, ended or not. So the one that pairing gave is what is
//! saved, once, and what follows it is only in memory: no file and no Keychain is written each hour,
//! and two running apps do not take it from each other. Upstream saves each.
//!
//! Over a connection with such a session the server gives this device another one for each address
//! that it tells itself ([`Teaching::learns`]). The person's own never leaves the address that they
//! gave. Over SSH it does so for a plain one ([`super::over_ssh`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::account::lock;
use super::device::DeviceKey;
use super::machine::{Code, Given, LONGEST_PAUSE, PATIENCE, PAUSE, Pass, Yes, not_let};
use super::over_ssh::Giver;
use super::refusal::Refusal;
use crate::failure::{Cause, Failure, Hop, Stop};
use crate::http::{self, HttpError};
use crate::keys::{self, Keys, Route, Unopened};
use crate::routes::Found;
use crate::store::{Ends, Learned, Session, Token};
use crate::time::Millis;
use crate::transport::{Over, Trust};

/// The server lets a session live for thirty days without a renewal. One that is not in use is
/// renewed when this long has passed since the last time.
pub(super) const RENEWED_FOR: Millis = 24 * 60 * 60 * 1000;

/// It has ended a session that was not renewed for this long.
pub(crate) const LIVES_FOR: Millis = 30 * 24 * 60 * 60 * 1000;

/// Every clone is the same one.
#[derive(Clone)]
pub(crate) struct ByKey(Arc<Of>);

struct Of {
    session: Session,
    /// That of the session, as the server gave it.
    token: Token,
    ends: Ends,
    device: DeviceKey,
    /// None: the person gave its address.
    at: Option<At>,
    /// The server has said once whether it renews this one.
    is_answered: AtomicBool,
    /// When the server renewed it last in this run, and what it may do.
    renewed: Mutex<Option<(Millis, String)>>,
    pass: Mutex<Option<Pass>>,
    /// Held while the next one is asked for: once at a time.
    asking: tokio::sync::Mutex<()>,
}

/// An address that the server told itself.
struct At {
    found: Found,
    /// The yes that it needs. None: it needs none.
    yes: Option<Yes>,
}

/// The server is there at an address that it told itself, and may give a session for it.
pub(crate) struct Teaching {
    /// What the person has.
    pub(super) own: Giver,
    /// What the new one may do. Not said over SSH: the server gives what the first one may.
    pub(super) scopes: Vec<String>,
    pub(super) found: Found,
    pub(super) at: ByKey,
    pub(super) there: Keys,
}

/// Why there is no session for an address that the server told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unlearned {
    /// Nobody can be reached there.
    Away,
    /// It was reached, and something broke, or it cannot now. It may work later.
    Later,
    /// The same, and the server may have made a session that nobody has.
    Lost,
    /// The server itself, over the pairing, gives this device nothing for another address, whichever it
    /// is.
    NotLet,
}

impl Teaching {
    /// The second half. The code for the session comes over `keys`, a connection with the session of
    /// the pairing that is up. It is good for this device's key alone and goes nowhere else than to
    /// the address: on the connection on which the server has just said who it is.
    ///
    /// Which one the server made is not known here: only whoever is at the address says how it is
    /// called, and that may be the name of another device's. So it is never ended from here. Unused it
    /// ends by itself.
    pub(crate) async fn learns(self, keys: &Keys) -> Result<Learned, Unlearned> {
        self.at.may_be_sent().map_err(|_| Unlearned::Later)?;
        if let Giver::OverSsh(own) = &self.own {
            return own.learns(self.found, keys).await;
        }
        let wanted = json!({"bindToSessionKey": true, "scopes": self.scopes});
        let code = asks_for_code(keys, wanted).await?;
        let redeemed =
            tokio::time::timeout(PATIENCE, self.at.redeem(&self.there, &code.credential));
        let Ok(Some(pass)) = redeemed.await else {
            return Err(gives_back(keys, &code).await);
        };
        Ok(Learned {
            found: self.found,
            own: self.own.saved().to_owned(),
            pairing: self.own.pairing(),
            last: self.own.now(),
            token: pass.token,
            given: None,
        })
    }
}

/// The code for a session at another address.
pub(super) async fn asks_for_code(
    keys: &Keys,
    wanted: serde_json::Value,
) -> Result<Code, Unlearned> {
    let code = http::own_json(keys, "/api/auth/pairing-token", Some(wanted)).await;
    let code = code.map_err(|error| match error {
        HttpError::Forbidden | HttpError::SignInRefused => Unlearned::NotLet,
        _ => Unlearned::Later,
    })?;
    serde_json::from_slice(&code).map_err(|_| Unlearned::Later)
}

/// Nothing came of this code, which may be unused. It is over in a few minutes if this does not get
/// there.
pub(super) async fn gives_back(keys: &Keys, code: &Code) -> Unlearned {
    let unused = json!({"id": code.id});
    let back = http::own_json(keys, "/api/auth/pairing-links/revoke", Some(unused)).await;
    let back = back
        .ok()
        .and_then(|said| serde_json::from_slice(&said).ok());
    let is_back = back.is_some_and(|said: serde_json::Value| said["revoked"] == true);
    if is_back {
        Unlearned::Later
    } else {
        Unlearned::Lost
    }
}

/// Whoever is at an address that a server told itself says that it is this server, and that it gives
/// sessions which are renewed. `at` is for that address and opens nothing.
pub(super) async fn answers_there(
    at: &ByKey,
    trust: &Trust,
    found: &Found,
) -> Result<Keys, Unlearned> {
    at.may_be_sent().map_err(|_| Unlearned::Later)?;
    let there = Keys::alone(Route::learned(found, at.clone()), trust.clone());
    let who = there.who_is_there().await;
    let who = who.map_err(|error| match error {
        Unopened::Failed(why) if why.stop == Stop::UNREACHABLE => Unlearned::Away,
        _ => Unlearned::Later,
    })?;
    if !who.capabilities.pairs_directly() {
        // That is said of this address alone.
        return Err(Unlearned::Later);
    }
    Ok(there)
}

impl ByKey {
    /// None when the session is a plain one.
    pub(crate) fn of(session: &Session, device: &DeviceKey) -> Option<Self> {
        let (token, ends) = session.token.as_bound()?;
        Some(Self(Arc::new(Of {
            session: session.clone(),
            token,
            ends,
            device: device.clone(),
            at: None,
            is_answered: AtomicBool::new(false),
            renewed: Mutex::default(),
            pass: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
        })))
    }

    /// What this server gave for an address that it told itself. `yes` counts where the person is
    /// asked about the address.
    pub(crate) fn learned(&self, learned: &Learned, yes: &Yes) -> Self {
        self.at(&learned.found, yes, learned.token.clone())
    }

    /// The same server at an address for which there is no session: it can be asked who it is there,
    /// and nothing else.
    pub(crate) fn unopened(&self, found: &Found, yes: &Yes) -> Self {
        self.at(found, yes, Token::default())
    }

    fn at(&self, found: &Found, yes: &Yes, token: Token) -> Self {
        Self::beside(&self.0.session, &self.0.device, found, yes, token)
    }

    /// With the `token` that a server gave for an address that it told itself. `own` is a session at
    /// another one, of which nothing but the server's name is taken.
    pub(super) fn beside(
        own: &Session,
        device: &DeviceKey,
        found: &Found,
        yes: &Yes,
        token: Token,
    ) -> Self {
        Self(Arc::new(Of {
            session: Session {
                origin: found.origin.clone(),
                environment_id: own.environment_id.clone(),
                label: own.label.clone(),
                token: Token::bound(&token, Ends::Unused),
            },
            token,
            ends: Ends::Unused,
            device: device.clone(),
            at: Some(At {
                found: found.clone(),
                yes: found.asks().then(|| yes.clone()),
            }),
            // It is given only where the server renews.
            is_answered: AtomicBool::new(true),
            renewed: Mutex::default(),
            pass: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
        }))
    }

    pub(crate) fn device(&self) -> &DeviceKey {
        &self.0.device
    }

    pub(crate) fn is_learned(&self) -> bool {
        self.0.at.is_some()
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let at = |one: &Self| {
            one.0
                .at
                .as_ref()
                .map(|at| (at.found.clone(), at.yes.clone()))
        };
        self.session() == other.session() && at(self) == at(other)
    }

    /// The name of the pairing that gave it, which does not give it away.
    pub(crate) fn pairing(&self) -> String {
        self.0.session.token.digest()
    }

    /// What is believed of a connection to it.
    pub(crate) fn trust(&self, trust: &Trust) -> Trust {
        let over = self.found().and_then(Found::over);
        over.map_or_else(|| trust.clone(), |over| trust.over(over))
    }

    fn found(&self) -> Option<&Found> {
        self.0.at.as_ref().map(|at| &at.found)
    }

    /// Whether nothing encrypts its address, which the server told itself and which is at home.
    pub(crate) fn is_at_home(&self) -> bool {
        { self.found() }.is_some_and(|found| found.over() == Some(Over::Home))
    }

    /// See [`Found::is_doubted`].
    pub(crate) fn is_doubted(&self) -> bool {
        self.found().is_some_and(Found::is_doubted)
    }

    pub(crate) fn now(&self) -> Millis {
        self.0.device.world().now()
    }

    /// When the server renewed it last in this run.
    pub(crate) fn renewed(&self) -> Option<Millis> {
        lock(&self.0.renewed).as_ref().map(|(at, _)| *at)
    }

    fn yes(&self) -> Option<&Yes> {
        self.0.at.as_ref()?.yes.as_ref()
    }

    /// Whether what opens the server may be sent to it: the person has said yes to an address that
    /// needs it.
    pub(crate) fn may_be_sent(&self) -> Result<(), Refusal> {
        match self.yes() {
            Some(yes) if !yes.holds() => Err(not_let()),
            _ => Ok(()),
        }
    }

    /// Waits until the person takes the yes back that this address needs.
    pub(crate) async fn taken_back(&self) {
        match self.yes() {
            Some(yes) => yes.taken_back().await,
            None => std::future::pending().await,
        }
    }

    /// What a session for another address may do: what this one may, but for the right that a press
    /// gave to this one alone. None while the server has not renewed this one in this run, where it
    /// does not renew it at all, and where this one lets nobody else in.
    fn hands_on(&self) -> Option<Vec<String>> {
        let renewed = lock(&self.0.renewed);
        let (_, scope) = renewed.as_ref()?;
        let scopes = { scope.split_whitespace() }.filter(|one| *one != "relay:configure");
        let scopes: Vec<String> = scopes.map(str::to_owned).collect();
        let lets_in = scopes.iter().any(|one| one == "access:write");
        (self.0.ends == Ends::Unused && lets_in).then_some(scopes)
    }

    /// Whether [`ByKey::asks_there`] may lead to anything.
    pub(crate) fn teaches(&self) -> bool {
        !self.is_learned() && self.hands_on().is_some()
    }

    /// Whether that is so long ago that it is time to renew one again.
    pub(crate) fn is_day_since(&self, at: Millis) -> bool {
        !(0..RENEWED_FOR).contains(&(self.now() - at))
    }

    /// Whether the server renewed it so long ago that it is time again.
    pub(crate) fn is_due(&self) -> bool {
        self.0.ends == Ends::Unused && self.renewed().is_none_or(|at| self.is_day_since(at))
    }

    /// The first half of what gives this device a session for `found`, an address that the server told
    /// itself: whoever is there says that it is this server. An address that needs the person's yes is
    /// not called without one. `trust` is that of the connection with this session.
    pub(crate) async fn asks_there(
        &self,
        trust: &Trust,
        found: &Found,
        yes: &Yes,
    ) -> Result<Teaching, Unlearned> {
        let scopes = self.hands_on().ok_or(Unlearned::NotLet)?;
        let at = self.unopened(found, yes);
        let there = answers_there(&at, trust, found).await?;
        Ok(Teaching {
            own: Giver::ByKey(self.clone()),
            scopes,
            found: found.clone(),
            at,
            there,
        })
    }

    /// A session for a `code`. `keys` are for this way.
    async fn redeem(&self, keys: &Keys, code: &str) -> Option<Pass> {
        let Of {
            session, device, ..
        } = &*self.0;
        let key = device.known_key().await.ok()?;
        let address = format!("{}/oauth/token", session.origin);
        let proof = key.prove("POST", &address, None, &device.world().once());
        let fields = http::redeeming(code);
        let answer = keys.exchange(&session.origin, &proof.ok()?, &fields).await;
        let (status, body) = answer.ok()?;
        let given = serde_json::from_slice::<Given>(&body).ok();
        let given = given.filter(|given| status.is_success() && given.is_bound())?;
        let pass = Pass::new(&session.origin, given.access_token.into(), device, key);
        Some(pass.lasting(given.expires_in))
    }

    /// As it is saved.
    pub(crate) fn session(&self) -> &Session {
        &self.0.session
    }

    fn held(&self) -> Option<Pass> {
        let now = self.0.device.world().now();
        lock(&self.0.pass).clone().filter(|pass| pass.is_good(now))
    }

    /// See [`super::Machine::waits_for_a_press`].
    pub(crate) fn waits_for_a_press(&self) -> bool {
        // With a session nothing is read.
        self.0.device.waits_for_a_press() && self.held().is_none()
    }

    /// What opens the server now. `keys` are for this way: with them the server says who it is on
    /// the connection that the token is then sent on.
    pub(crate) async fn pass(&self, keys: &Keys) -> Result<Pass, Unopened> {
        if let Some(pass) = self.held() {
            return Ok(pass);
        }
        let _one = self.0.asking.lock().await;
        // Whoever was first got one for all.
        if let Some(pass) = self.held() {
            return Ok(pass);
        }
        let asked = tokio::time::timeout(PATIENCE, self.next(keys)).await;
        let silent = |_| Err(Unopened::Failed(keys::silent()));
        let given = asked.unwrap_or_else(silent)?;
        *lock(&self.0.pass) = Some(given.clone());
        Ok(given)
    }

    /// The one place where the end of such a session is moved: with each renewal the server lets it
    /// live for thirty days more.
    async fn next(&self, keys: &Keys) -> Result<Pass, Unopened> {
        let Of {
            session,
            token,
            ends,
            device,
            ..
        } = &*self.0;
        let key = device.known_key().await?;
        if *ends == Ends::InAnHour {
            return Ok(Pass::new(&session.origin, token.clone(), device, key));
        }
        let address = format!("{}/oauth/token", session.origin);
        let proof = key.prove("POST", &address, None, &device.world().once());
        let proof = proof.map_err(|bad| {
            Unopened::Failed(Failure::new(bad.to_string(), Stop::at(Hop::Device)))
        })?;
        let fields = token.renewal();
        let answer = keys.exchange(&session.origin, &proof, &fields).await;
        let (status, body) = answer?;
        if !status.is_success() {
            let refusal = Refusal::of_address(status.as_u16(), &body);
            if !refusal.bad_token {
                return Err(refusal.into());
            }
            // Pairing may have got no answer to whether this one is renewed. Then it is good for its
            // first hour all the same, unless the server says that the session is over.
            if !refusal.is_over() && !self.0.is_answered.swap(true, Ordering::SeqCst) {
                return Ok(Pass::new(&session.origin, token.clone(), device, key));
            }
            // The person can pair it once more.
            return Err(Unopened::SignIn(refusal.into_sign_in()));
        }
        self.0.is_answered.store(true, Ordering::SeqCst);
        let given = serde_json::from_slice::<Given>(&body).ok();
        let given = given.filter(Given::is_bound).ok_or_else(|| {
            let stop = Stop::at(Hop::Machine).cause(Cause::InvalidResponse);
            let words = "The server gave no session for this device's key.";
            Unopened::Failed(Failure::new(words, stop))
        })?;
        *lock(&self.0.renewed) = Some((device.world().now(), given.scope));
        let pass = Pass::new(&session.origin, given.access_token.into(), device, key);
        Ok(pass.lasting(given.expires_in))
    }

    /// Lets go of one that was turned down, unless there is another one by now.
    pub(crate) fn drop_pass(&self, bad: &Pass) {
        let mut pass = lock(&self.0.pass);
        if pass.as_ref().is_some_and(|pass| pass.token == bad.token) {
            *pass = None;
        }
    }

    /// Another one after the server turned `refused` down. None where it would be turned down too.
    pub(crate) async fn another(
        &self,
        refused: &Pass,
        keys: &Keys,
    ) -> Option<Result<Pass, Unopened>> {
        if self.0.ends == Ends::InAnHour || refused.is_new(self.0.device.world().now()) {
            return None;
        }
        self.drop_pass(refused);
        Some(self.pass(keys).await)
    }

    /// Has the next one ahead of the end of each while a socket is open, until the server or the
    /// person's Keychain says no.
    pub(crate) async fn keep_fresh(&self, keys: &Keys) {
        if self.0.ends == Ends::InAnHour {
            return;
        }
        loop {
            let now = self.0.device.world().now();
            let left = lock(&self.0.pass).as_ref().map_or(0, |pass| pass.left(now));
            let left = Duration::from_millis(u64::try_from(left).unwrap_or(0));
            tokio::time::sleep(left.clamp(PAUSE, LONGEST_PAUSE)).await;
            if !matches!(self.pass(keys).await, Ok(_) | Err(Unopened::Failed(_))) {
                return;
            }
        }
    }
}

/// What the server that gave this `session` gives for another of its addresses, as it does for one
/// that it tells itself. For tests with a real server, which tells none on a computer's own network.
#[cfg(feature = "testing")]
pub async fn learned_by(session: &Session, device: &DeviceKey, origin: &str) -> Option<Session> {
    let route = Route::paired_with(&session.origin, session.clone(), Some(device));
    let keys = Keys::alone(route.clone(), Trust::default());
    let by_key = route.own_by_key()?;
    by_key.pass(&keys).await.ok()?;
    let found = Found {
        origin: origin.to_owned(),
        tailscale: false,
        held: false,
        sure: false,
        account_only: false,
    };
    let yes = Yes::new(true);
    let teaching = by_key.asks_there(keys.trust(), &found, &yes).await;
    let learned = teaching.ok()?.learns(&keys).await.ok()?;
    let opened = by_key.learned(&learned, &Yes::default());
    Some(opened.session().clone())
}
