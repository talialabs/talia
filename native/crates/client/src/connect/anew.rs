//! Another sign-in of the app at a machine, in the place of its own there: on a press alone, and it
//! may do exactly what the one before may. An older sign-in was not made by pairing, and a server
//! gives some things only to one that was. Such a one may do all that a paired one may, so the app
//! uses it to pair itself once more, with a key of its own.
//!
//! Until the new one is saved nothing has changed: a code nobody used runs out, and a session nobody
//! saved is ended. After that both are good, and the app ends the one before once it goes by the new
//! one (`replaced_sign_in.rs` in the app).

use hyper::StatusCode;
use serde::Deserialize;
use serde_json::json;

use super::link::{Failure, NO_ANSWER, Not, RETURNS, machine};
use crate::http::session_of;
use crate::keys::{Keys, Unopened};
use crate::store::{Session, Store};

const NO_RENEWAL: &str = "The app could not sign in to the machine anew";
const NOT_OWN: &str = "The app has no sign-in of its own at this machine.";
const NOT_SAVED: &str =
    "The app's sign-in at this machine was changed meanwhile. Try again in a moment.";
/// Nothing is left of it.
const AS_BEFORE: &str = "Nothing was changed.";
/// It could not be ended.
const LEFT: &str = "A sign-in that is not used is left there: revoke it under Authorized clients.";
const MAY_BE_LEFT: &str = "If a sign-in that is not used is listed under Authorized clients there, \
    revoke it.";

/// `AuthPairingCredentialResult`. No `Debug`: it opens the machine.
#[derive(Deserialize)]
struct Code {
    credential: String,
}

/// Ends the session of a sign-in that is saved nowhere. Gives what is to be said then.
async fn undone(keys: &Keys, session_id: &str) -> &'static str {
    let body = json!({ "sessionId": session_id });
    match machine(keys, "/api/auth/clients/revoke", Some(&body)).await {
        Ok(_) | Err(Not::Said(StatusCode::NOT_FOUND, _)) => AS_BEFORE,
        Err(_) => LEFT,
    }
}

/// Why `new` is not what `old` was: it may do neither less nor more.
fn differs(old: &[String], new: &[String]) -> Option<String> {
    let first = |of: &[String], not_in: &[String]| {
        let mut missing = of.iter().filter(|scope| !not_in.contains(scope));
        missing.next().cloned()
    };
    let less =
        first(old, new).map(|scope| format!("the new sign-in may not do all of it ({scope})."));
    less.or_else(|| {
        first(new, old).map(|scope| format!("the new sign-in could do more ({scope})."))
    })
}

/// Puts another sign-in in the place of the app's own one that `there` goes by, and gives the same
/// way by the new one, once it is connected. `saved` is told the ways that go by it as soon as they
/// do on the disk: the client has to go over to it, which this does not do.
pub(crate) async fn sign_in_anew(
    store: &Store,
    there: &Keys,
    saved: impl FnOnce(Vec<Session>),
) -> Result<Keys, Failure> {
    let id = there.environment_id();
    let old = there.own_token().ok_or_else(|| Failure::new(NOT_OWN))?;
    // Only the one that this app has saved, which may be another by now.
    let (reads, saved_for, token) = (store.clone(), id.clone(), old.clone());
    let is_saved = tokio::task::spawn_blocking(move || reads.goes_by(&saved_for, &token));
    if !is_saved.await.unwrap_or(false) {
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
    if let Some(why) = differs(&scopes, &may) {
        let left = undone(there, &new).await;
        return Err(Failure::because(NO_RENEWAL, &why).and(left));
    }
    let (writes, token) = (store.clone(), made.token);
    let saving =
        tokio::task::spawn_blocking(move || writes.replace_sign_in(&id, &old, &token, &session));
    let kept = saving.await.map_err(std::io::Error::other);
    let failure = match kept.and_then(|kept| kept) {
        Ok(renewed) if !renewed.is_empty() => {
            saved(renewed);
            // A connection that was lost meanwhile comes back by itself.
            let _ = tokio::time::timeout(RETURNS, made.keys.connected()).await;
            return Ok(made.keys);
        }
        Ok(_) => Failure::new(NOT_SAVED),
        Err(error) => {
            let why = format!("it could not be saved: {error}.");
            Failure::because(NO_RENEWAL, &why)
        }
    };
    Err(failure.and(undone(there, &new).await))
}
