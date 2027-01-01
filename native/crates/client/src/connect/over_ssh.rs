//! What a server that is reached over SSH gives this device for its other addresses, as the one that
//! Tailscale has.
//!
//! Over SSH this device has a plain token: whoever has it is let in. So it goes nowhere but into the
//! tunnel, and at another address it is of no use. With it the server is asked for a session that is
//! good for the key of this device alone (`ownKeyThumbprint`, talia's own and not upstream's). The code
//! for that comes and is used inside of the tunnel; what then goes to the other address opens the
//! server with this device's key only. The server lets it do what the first one may and ends it with
//! that (`crates/talia-auth/src/given.rs`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::by_key::{
    ByKey, LIVES_FOR, RENEWED_FOR, Teaching, Unlearned, answers_there, asks_for_code, gives_back,
};
use super::device::DeviceKey;
use super::machine::{Code, Given, PATIENCE, Yes};
use super::proof::Key;
use crate::http;
use crate::keys::{Keys, Route};
use crate::routes::{Found, Kind};
use crate::ssh::over_ssh;
use crate::store::{Ends, GivenBy, Learned, Session, Token};
use crate::time::Millis;
use crate::transport::Trust;

/// What gives this device a session for each address that a server tells itself.
#[derive(Clone)]
pub(crate) enum Giver {
    /// A session at an address that the person paired, which is bound to this device's key.
    ByKey(ByKey),
    OverSsh(OverSsh),
}

/// The plain session of a server that is reached over SSH. Every clone is the same one.
#[derive(Clone)]
pub(crate) struct OverSsh(Arc<Of>);

struct Of {
    /// The address that it is saved under, which is none (`Target::saved_origin`).
    saved: String,
    session: Session,
    device: DeviceKey,
}

impl Giver {
    /// The saved address of the way that it goes with.
    pub(crate) fn saved(&self) -> &str {
        match self {
            Self::ByKey(by_key) => &by_key.session().origin,
            Self::OverSsh(own) => &own.0.saved,
        }
    }

    /// See [`ByKey::pairing`].
    pub(crate) fn pairing(&self) -> String {
        match self {
            Self::ByKey(by_key) => by_key.pairing(),
            Self::OverSsh(own) => own.0.session.token.digest(),
        }
    }

    /// See [`ByKey::teaches`]. What the server can do is known of the connection.
    pub(crate) fn teaches(&self) -> bool {
        match self {
            Self::ByKey(by_key) => by_key.teaches(),
            Self::OverSsh(_) => true,
        }
    }

    /// See [`ByKey::learned`].
    pub(crate) fn learned(&self, learned: &Learned, yes: &Yes) -> ByKey {
        match self {
            Self::ByKey(by_key) => by_key.learned(learned, yes),
            Self::OverSsh(own) => own.at(&learned.found, yes, learned.token.clone()),
        }
    }

    /// See [`ByKey::unopened`].
    pub(crate) fn unopened(&self, found: &Found, yes: &Yes) -> ByKey {
        match self {
            Self::ByKey(by_key) => by_key.unopened(found, yes),
            Self::OverSsh(own) => own.at(found, yes, Token::default()),
        }
    }

    pub(crate) fn device(&self) -> &DeviceKey {
        match self {
            Self::ByKey(by_key) => by_key.device(),
            Self::OverSsh(own) => &own.0.device,
        }
    }

    pub(crate) fn now(&self) -> Millis {
        match self {
            Self::ByKey(by_key) => by_key.now(),
            Self::OverSsh(own) => own.0.device.world().now(),
        }
    }

    /// Whether the server has ended one by now that was `last` renewed on that day.
    pub(crate) fn has_ended(&self, last: Millis) -> bool {
        self.now() - last > LIVES_FOR + RENEWED_FOR
    }

    /// See [`ByKey::asks_there`].
    pub(crate) async fn asks_there(
        &self,
        trust: &Trust,
        found: &Found,
        yes: &Yes,
    ) -> Result<Teaching, Unlearned> {
        if let Self::ByKey(by_key) = self {
            return by_key.asks_there(trust, found, yes).await;
        }
        let at = self.unopened(found, yes);
        let there = answers_there(&at, trust, found).await?;
        Ok(Teaching {
            own: self.clone(),
            scopes: Vec::new(),
            found: found.clone(),
            at,
            there,
        })
    }
}

impl OverSsh {
    /// None for a server that is not reached over SSH, and where this computer has no key.
    pub(crate) fn of(saved: &str, session: &Session, device: Option<&DeviceKey>) -> Option<Self> {
        let is_plain = !session.token.is_empty() && session.token.as_bound().is_none();
        let device = device.filter(|_| over_ssh(saved) && is_plain)?;
        Some(Self(Arc::new(Of {
            saved: saved.to_owned(),
            session: session.clone(),
            device: device.clone(),
        })))
    }

    fn at(&self, found: &Found, yes: &Yes, token: Token) -> ByKey {
        ByKey::beside(&self.0.session, &self.0.device, found, yes, token)
    }

    /// Has the session for `found`.
    pub(super) async fn learns(&self, found: Found, keys: &Keys) -> Result<Learned, Unlearned> {
        let label = match found.kind() {
            Kind::Tailnet => "talia over SSH, for Tailscale",
            _ => "talia over SSH, for another address",
        };
        let (token, given) = self.has_one(label, keys).await?;
        Ok(Learned {
            found,
            own: self.0.saved.clone(),
            pairing: self.0.session.token.digest(),
            last: self.0.device.world().now(),
            token,
            given: Some(given),
        })
    }

    /// A session for this device's key. All of it goes over `keys`, the connection inside of SSH.
    async fn has_one(&self, label: &str, keys: &Keys) -> Result<(Token, GivenBy), Unlearned> {
        let device = &self.0.device;
        // Made now if this device has none so far.
        let key = device.key().await.map_err(|_| Unlearned::Later)?;
        let wanted = json!({"ownKeyThumbprint": key.thumbprint(), "label": label});
        let code = asks_for_code(keys, wanted).await?;
        // One that does not say so would outlast the first.
        let Some(by) = code.ends_with.clone() else {
            return Err(gives_back(keys, &code).await);
        };
        let redeemed = tokio::time::timeout(PATIENCE, self.redeems(&key, keys, &code)).await;
        let Ok(Some((token, session))) = redeemed else {
            return Err(gives_back(keys, &code).await);
        };
        Ok((token, GivenBy { session, by }))
    }

    /// The session, and what the server calls it.
    async fn redeems(&self, key: &Key, keys: &Keys, code: &Code) -> Option<(Token, String)> {
        let origin = keys.origin();
        let address = format!("{origin}/oauth/token");
        let once = self.0.device.world().once();
        let proof = key.prove("POST", &address, None, &once).ok()?;
        let fields = http::redeeming(&code.credential);
        let (status, body) = keys.exchange(&origin, &proof, &fields).await.ok()?;
        let given = serde_json::from_slice::<Given>(&body).ok();
        let given = given.filter(|given| status.is_success() && given.is_bound())?;
        Some((given.access_token.into(), given.session_id?))
    }
}

/// How long the server is waited for at one address when these are ended.
const TO_END: Duration = Duration::from_secs(10);

/// The session inside of SSH and what the server gave with it for its other addresses, taken from the
/// store before that way or the whole server goes ([`crate::store::Store::given_over_ssh`]): the server
/// is told that it is over.
pub struct GivenOver {
    pub(crate) environment_id: String,
    /// None: it could not be read.
    pub(crate) session: Option<Session>,
    pub(crate) ways: Vec<Learned>,
}

impl GivenOver {
    /// Ends the session inside of SSH, and with it all that the server gave with it. It cannot end
    /// itself, so one of those does it: at the `door` that leads there over SSH, while there is one, or
    /// at its own address. Where there is none of them, one is had at the door for that alone. Where
    /// nobody is reached they end by themselves, thirty days after the session over SSH was made at the
    /// latest. Waits: not for the thread that draws.
    pub fn end_blocking(self, device: &DeviceKey, door: Option<&str>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let Ok(runtime) = runtime {
            runtime.block_on(self.end(device, door, &Trust::default()));
            // Dropping it would wait for a name lookup that is still under way.
            runtime.shutdown_background();
        }
    }

    pub(crate) async fn end(self, device: &DeviceKey, door: Option<&str>, trust: &Trust) {
        let mut ended: Vec<&str> = Vec::new();
        let by_door = { self.ways.iter() }.filter_map(|one| Some((one, Some(door?))));
        let by_itself = self.ways.iter().map(|one| (one, None));
        for (one, door) in by_door.chain(by_itself) {
            let Some(given) = &one.given else {
                continue;
            };
            if ended.contains(&&*given.by) {
                continue;
            }
            let Some(route) = self.route(one, door, device) else {
                continue;
            };
            let keys = Keys::alone(route, trust.clone());
            let what = json!({"sessionId": given.by});
            let asked = http::own_json(&keys, "/api/auth/clients/revoke", Some(what));
            if matches!(tokio::time::timeout(TO_END, asked).await, Ok(Ok(_))) {
                ended.push(&given.by);
            }
        }
        let (Some(session), Some(door)) = (&self.session, door) else {
            return;
        };
        let its = session.token.digest();
        let is_its = |one: &Learned| {
            let given = one.given.as_ref();
            one.pairing == its && given.is_some_and(|given| ended.contains(&&*given.by))
        };
        if !self.ways.iter().any(is_its) {
            let _ = tokio::time::timeout(TO_END, end_alone(session, door, device, trust)).await;
        }
    }

    fn route(&self, one: &Learned, door: Option<&str>, device: &DeviceKey) -> Option<Route> {
        let session = Session {
            origin: door.unwrap_or(&one.found.origin).to_owned(),
            environment_id: self.environment_id.clone(),
            label: String::new(),
            token: Token::bound(&one.token, Ends::Unused),
        };
        if let Some(door) = door {
            return Some(Route::paired_with(door, session, Some(device)));
        }
        // The person may have taken their yes to it back.
        if one.found.asks() {
            return None;
        }
        let at = ByKey::beside(
            &session,
            device,
            &one.found,
            &Yes::default(),
            one.token.clone(),
        );
        Some(Route::learned(&one.found, at))
    }
}

/// Ends the `session` inside of SSH where nothing was given with it: with one that is made for that
/// and ends with it. An older server gives none, and there it ends by itself.
async fn end_alone(session: &Session, door: &str, device: &DeviceKey, trust: &Trust) -> Option<()> {
    let at_door = |token: Token| Session {
        origin: door.to_owned(),
        token,
        ..session.clone()
    };
    let inside = at_door(session.token.clone());
    let own = OverSsh::of(&session.origin, &inside, Some(device))?;
    let route = Route::paired_with(&session.origin, inside, Some(device));
    let keys = Keys::alone(route, trust.clone());
    let who = keys.who_is_there().await.ok()?;
    if !who.capabilities.gives_over_ssh() {
        return None;
    }
    let label = "talia over SSH, to end it";
    let (token, given) = own.has_one(label, &keys).await.ok()?;
    let one = at_door(Token::bound(&token, Ends::Unused));
    let keys = Keys::alone(Route::paired_with(door, one, Some(device)), trust.clone());
    let what = json!({"sessionId": given.by});
    let asked = http::own_json(&keys, "/api/auth/clients/revoke", Some(what)).await;
    asked.ok().map(|_| ())
}

/// What the server that gave this `session` gives for another of its addresses, as over SSH. For tests
/// with a real server. `saved` is the address that the way over SSH is saved under.
#[cfg(feature = "testing")]
pub async fn given_by(
    session: &Session,
    saved: &str,
    device: &DeviceKey,
    origin: &str,
) -> Option<Session> {
    let route = Route::paired_with(saved, session.clone(), Some(device));
    let keys = Keys::alone(route.clone(), Trust::default());
    let giver = route.giver()?;
    let found = Found {
        origin: origin.to_owned(),
        tailscale: false,
        held: false,
        sure: false,
        account_only: false,
    };
    let yes = Yes::new(true);
    let teaching = giver.asks_there(keys.trust(), &found, &yes).await;
    let learned = teaching.ok()?.learns(&keys).await.ok()?;
    let opened = giver.learned(&learned, &Yes::default());
    Some(opened.session().clone())
}
