//! The right to link a machine, for the app's own sign-in at it, when the person presses the switch
//! there. A pairing link gives a sign-in without it, and talia's server adds it to the one that
//! asks if that was paired as this app (`crates/talia-auth/src/connect_right.rs`). It decides; what
//! it said before of how this sign-in stands ([`Right`]) only says what is worth asking.
//!
//! An older sign-in was not made by pairing, and is never given the right. It may do all that a
//! paired one may, so the app uses it to pair itself once more, with the standard scopes and a key
//! of its own, and goes on with that one. Until the new one is saved nothing has changed: a code
//! nobody used runs out, and a session nobody saved is ended. After that both are good, and the app
//! ends the one before once it goes by the new one (`replaced_sign_in.rs` in the app).

use hyper::StatusCode;
use serde::Deserialize;
use serde_json::json;

use super::account::Inner;
use super::link::{Failure, NO_ANSWER, Not, RETURNS, Step, Tell, Told, machine};
use super::switch::{LinkState, NO_CONFIGURE, Right};
use crate::http::session_of;
use crate::keys::{Keys, Unopened};

const RIGHT: &str = "/api/talia/connect-right";
const NOT_GIVEN: &str = "This app was not allowed to switch Talia Connect on for the machine";
const NO_RENEWAL: &str = "The app could not sign in to the machine anew";
const NOT_SAVED: &str = "This sign-in was changed meanwhile. Turn the switch on again in a moment.";
/// Nothing is left of it.
const AS_BEFORE: &str = "Nothing was changed.";
/// It could not be ended.
const LEFT: &str = "A sign-in that is not used is left there: revoke it under Authorized clients.";
const MAY_BE_LEFT: &str = "If a sign-in that is not used is listed under Authorized clients there, \
    revoke it.";
const NEW_STAYS: &str = "The app has a new sign-in there and works with it. Turn the switch on \
    again to go on.";

/// `AuthPairingCredentialResult`. No `Debug`: it opens the machine.
#[derive(Deserialize)]
struct Code {
    credential: String,
}

/// Asks for the right, for the sign-in of these keys.
async fn ask(keys: &Keys) -> Result<(), Failure> {
    let answer = machine(keys, RIGHT, None).await;
    answer.map(drop).map_err(|not| not.failure(NOT_GIVEN))
}

/// Ends the session of a sign-in that is saved nowhere. Gives what is to be said then.
async fn undone(keys: &Keys, session_id: &str) -> &'static str {
    let body = json!({ "sessionId": session_id });
    match machine(keys, "/api/auth/clients/revoke", Some(&body)).await {
        Ok(_) | Err(Not::Said(StatusCode::NOT_FOUND, _)) => AS_BEFORE,
        Err(_) => LEFT,
    }
}

impl Inner {
    /// The way to link the machine with: the one of `there`, by a sign-in that has the right by now.
    /// `state` is what the machine has just said to `there`. `replaces`: the sign-in may give its
    /// place to another one.
    pub(super) async fn with_right(
        &self,
        state: &LinkState,
        there: &Keys,
        replaces: bool,
        tell: &Tell,
    ) -> Result<Keys, Failure> {
        // Not over the account: that is no sign-in of the app's own.
        if there.own_token().is_none() {
            return Err(Failure::new(NO_CONFIGURE));
        }
        match state.right {
            Some(Right::Press) => {
                tell(Told::Step(Step::Allowing));
                ask(there).await?;
                Ok(there.clone())
            }
            Some(Right::SignIn) if replaces => self.anew(there, tell).await,
            _ => Err(Failure::new(NO_CONFIGURE)),
        }
    }

    /// Another sign-in in the place of the one of `there`, which is given the right.
    async fn anew(&self, there: &Keys, tell: &Tell) -> Result<Keys, Failure> {
        tell(Told::Step(Step::Renewing));
        let id = there.environment_id();
        let old = there
            .own_token()
            .ok_or_else(|| Failure::new(NO_CONFIGURE))?;
        // Only the one that this app has saved, which may be another by now.
        let (store, saved_for, token) = (self.store.clone(), id.clone(), old.clone());
        let saved = tokio::task::spawn_blocking(move || store.goes_by(&saved_for, &token));
        if !saved.await.unwrap_or(false) {
            return Err(Failure::new(NOT_SAVED));
        }
        let unmade = |why: &str| Failure::because(NO_RENEWAL, why).and(AS_BEFORE);
        let mine = session_of(there).await;
        let (session, scopes) = mine.map_err(|error| unmade(&error.to_string()))?;
        // Without a word of its own the server gives a code the standard scopes, and no more.
        let code = machine(there, "/api/auth/pairing-token", Some(&json!({}))).await;
        let code = code.map_err(|not| not.failure(NO_RENEWAL).and(AS_BEFORE))?;
        let code: Code = serde_json::from_slice(&code).map_err(|_| unmade(NO_ANSWER))?;
        let made = there.trade_code(&code.credential).await;
        let made = made.map_err(|why| {
            // Whether there is a session now is not known where the answer was lost.
            let left = match why {
                Unopened::SignIn => AS_BEFORE,
                _ => MAY_BE_LEFT,
            };
            Failure::because(NO_RENEWAL, &why.words()).and(left)
        })?;

        // From here on there is one that is to be saved or ended.
        let other = session_of(&made.keys).await;
        let (new, may) = other.map_err(|error| {
            // Its id is not known, so it cannot be ended.
            Failure::because(NO_RENEWAL, &error.to_string()).and(LEFT)
        })?;
        if let Some(lacks) = scopes.iter().find(|scope| !may.contains(scope)) {
            let why = format!("the new sign-in may not do all of it ({lacks}).");
            let left = undone(there, &new).await;
            return Err(Failure::because(NO_RENEWAL, &why).and(left));
        }
        let (store, saved_for, token) = (self.store.clone(), id, made.token);
        let saving = tokio::task::spawn_blocking(move || {
            store.replace_sign_in(&saved_for, &old, &token, &session)
        });
        let saved = saving.await.map_err(std::io::Error::other);
        let words = match saved.and_then(|saved| saved) {
            Ok(replaced) if !replaced.renewed.is_empty() => {
                // The client goes over to it once this press is through.
                tell(Told::Renewed(replaced.renewed));
                tell(Told::Step(Step::Allowing));
                // A connection that was lost meanwhile comes back by itself.
                let _ = tokio::time::timeout(RETURNS, made.keys.connected()).await;
                return match ask(&made.keys).await {
                    Ok(()) => Ok(made.keys),
                    Err(failure) => Err(failure.and(NEW_STAYS)),
                };
            }
            Ok(_) => Failure::new(NOT_SAVED),
            Err(error) => {
                let why = format!("it could not be saved: {error}.");
                Failure::because(NO_RENEWAL, &why)
            }
        };
        Err(words.and(undone(there, &new).await))
    }
}
