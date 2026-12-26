//! A session that pairing by an address gave and that is bound to this device's key
//! (`authorizeDirectDpop` in upstream's `authorization/service.ts`). [`crate::keys`] sends with it as
//! it does with a plain one, to its own address alone.
//!
//! The server renews it for any token it had, ended or not. So the one that pairing gave is what is
//! saved, once, and what follows it is only in memory: no file and no Keychain is written each hour,
//! and two running apps do not take it from each other. Upstream saves each.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::account::lock;
use super::device::DeviceKey;
use super::machine::{Given, LONGEST_PAUSE, PATIENCE, PAUSE, Pass};
use super::refusal::Refusal;
use crate::failure::{Cause, Failure, Hop, Stop};
use crate::keys::{self, Keys, Unopened};
use crate::store::{Ends, Session, Token};

/// Every clone is the same one.
#[derive(Clone)]
pub(crate) struct ByKey(Arc<Of>);

struct Of {
    session: Session,
    /// That of the session, as the server gave it.
    token: Token,
    ends: Ends,
    device: DeviceKey,
    /// The server has said once whether it renews this one.
    is_answered: AtomicBool,
    pass: Mutex<Option<Pass>>,
    /// Held while the next one is asked for: once at a time.
    asking: tokio::sync::Mutex<()>,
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
            is_answered: AtomicBool::new(false),
            pass: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
        })))
    }

    /// As it is saved.
    pub(crate) fn session(&self) -> &Session {
        &self.0.session
    }

    fn held(&self) -> Option<Pass> {
        let now = self.0.device.world().now();
        lock(&self.0.pass).clone().filter(|pass| pass.is_good(now))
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
