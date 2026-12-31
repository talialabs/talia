//! Pairing with a server by its address and a code (`preparePairingRegistration` in upstream's
//! `connection/onboarding.ts`). What comes of it is bound to this device's key and renewed with it,
//! where the server can do that; else it is a plain token, as it always was.
//!
//! The code that a server prints when it starts is no ordinary one: with a proof it gives a session
//! for one hour, without one for thirty days, and nothing says before which kind it is. Upstream's
//! app has to be paired once more after that hour. Here the session is used at once to ask for a
//! code of the same rights that is changed for a plain token, so that such a pairing is what it was
//! before: thirty days, and good for whoever has the token.

use hyper::Method;
use serde_json::json;

use super::device::DeviceKey;
use super::machine::{Code, Given};
use super::proof::Key;
use super::refusal::Refusal;
use super::web::{Answer, By, NoAnswer, Sent, ask};
use crate::http::{self, HttpError};
use crate::pairing::Pairing;
use crate::store::{Ends, Session, Token};
use crate::transport::Trust;

/// Pairs with the server at an address. Whoever else than the `expected` one answers there gets no
/// code. Without a `device` it is a plain pairing. Waits for the server: not for the thread that
/// draws.
///
/// # Errors
/// When the server is not there or is another one, when it does not take the code, and when the
/// system gives no runtime.
pub fn pair_by_address_blocking(
    pairing: &Pairing,
    expected: Option<&str>,
    device: Option<&DeviceKey>,
) -> Result<Session, HttpError> {
    http::waits_for(
        pairing,
        pair_by_address(pairing, &Trust::default(), expected, device),
    )
}

pub(crate) async fn pair_by_address(
    pairing: &Pairing,
    trust: &Trust,
    expected: Option<&str>,
    device: Option<&DeviceKey>,
) -> Result<Session, HttpError> {
    let there = http::environment_expecting(pairing, trust, expected).await?;
    let renews = there.capabilities.access_token_renewal == Some(true);
    // The key is had before the code is sent: without it the code is still good for a plain pairing.
    let key = match device.filter(|_| renews) {
        Some(device) => device.key().await.ok().map(|key| (device, key)),
        None => None,
    };
    let Some((device, key)) = key else {
        return http::redeem(pairing, trust, there).await;
    };
    let at = At {
        origin: &pairing.origin,
        trust,
        device,
        key: &key,
    };
    let session = |token: Token| Session {
        origin: pairing.origin.clone(),
        environment_id: there.environment_id.clone(),
        label: there.label.clone(),
        token,
    };
    let answer = at.token(&http::redeeming(&pairing.code)).await;
    let answer = answer.map_err(|none| match none {
        NoAnswer::Silent => HttpError::Silent,
        NoAnswer::Proxy(why) => HttpError::Proxy(why),
        NoAnswer::Unreachable(why) => HttpError::Unreachable(pairing.origin.clone(), why),
    })?;
    if !answer.is_yes() {
        return Err(refused(&answer));
    }
    let given: Option<Given> = answer.json();
    let given = given.ok_or_else(|| HttpError::Unreadable("It gives no session.".to_owned()))?;
    let token = given.access_token.as_str();
    if !given.is_bound() {
        // It looked at no proof, so this is what it gives without one.
        return Ok(session(token.into()));
    }
    let bound = |token: &str, ends| session(Token::bound(&token.into(), ends));
    // Only the server knows whether it renews this one, and says so when it is asked to.
    match at.token(&Token::from(token).renewal()).await {
        Ok(answer) if says_no(&answer) => {}
        Ok(answer) => {
            let next = answer.json::<Given>();
            let next = next.filter(|next| answer.is_yes() && next.is_bound());
            let token = next.as_ref().map_or(token, |next| &next.access_token);
            return Ok(bound(token, Ends::Unused));
        }
        // It said nothing.
        Err(_) => return Ok(bound(token, Ends::Unused)),
    }
    let plain = at.plain(token, &given.scope).await;
    Ok(plain.map_or_else(|| bound(token, Ends::InAnHour), session))
}

fn refused(answer: &Answer) -> HttpError {
    let refusal = Refusal::of_address(answer.status, &answer.body);
    match hyper::StatusCode::from_u16(answer.status) {
        Ok(hyper::StatusCode::UNAUTHORIZED) if !refusal.bad_token => {
            HttpError::Unproven(refusal.to_string())
        }
        Ok(status) => match http::read_status(status, answer.body.clone()) {
            // Here there is no sign-in yet: it is the code that was turned down.
            Err(HttpError::SignInRefused) => HttpError::CodeRefused,
            Err(error) => error,
            Ok(_) => HttpError::Status(status),
        },
        Err(error) => HttpError::Unreadable(error.to_string()),
    }
}

/// Whether the server does not take the session itself, and not only this proof of the key. Over
/// plain HTTP somebody in between can say so too, and get a plain pairing: they could as well say
/// that this server renews nothing.
fn says_no(answer: &Answer) -> bool {
    !answer.is_yes() && Refusal::of_machine(answer.status, &answer.body).bad_token
}

/// The server that is being paired with, at the one address where anything is sent.
struct At<'a> {
    origin: &'a str,
    trust: &'a Trust,
    device: &'a DeviceKey,
    key: &'a Key,
}

impl At<'_> {
    async fn ask(
        &self,
        path: &str,
        token: Option<&str>,
        sent: Sent<'_>,
    ) -> Result<Answer, NoAnswer> {
        let address = format!("{}{path}", self.origin);
        let once = self.device.world().once();
        let proof = self.key.prove("POST", &address, token, &once);
        let proof = proof.map_err(|bad| NoAnswer::Unreachable(bad.to_string()))?;
        let by = By::Key {
            proof: &proof,
            token,
        };
        ask(self.trust, Method::POST, &address, by, sent).await
    }

    async fn token(&self, fields: &[(&str, &str)]) -> Result<Answer, NoAnswer> {
        self.ask("/oauth/token", None, Sent::Form(fields)).await
    }

    /// A plain token with the rights that `token` has, not one more. None when one of the two steps
    /// fails: neither is tried again, and no code stays good.
    async fn plain(&self, token: &str, scope: &str) -> Option<Token> {
        let scopes: Vec<&str> = scope.split_whitespace().collect();
        if scopes.is_empty() {
            return None;
        }
        let wanted = json!({ "scopes": scopes });
        let sent = Sent::Json(&wanted);
        let answer = self.ask("/api/auth/pairing-token", Some(token), sent);
        let answer = answer.await.ok().filter(Answer::is_yes)?;
        let code: Code = answer.json()?;
        let fields = http::redeeming(&code.credential);
        let address = format!("{}/oauth/token", self.origin);
        let sent = Sent::Form(&fields);
        let given = ask(self.trust, Method::POST, &address, By::Nobody, sent).await;
        let given = given.ok().filter(Answer::is_yes);
        let given = given.and_then(|answer| answer.json::<Given>());
        if let Some(given) = given.filter(|given| !given.is_bound()) {
            return Some(given.access_token.into());
        }
        // It may be unused. It is over in a few minutes if this does not get there.
        let unused = json!({ "id": code.id });
        let path = "/api/auth/pairing-links/revoke";
        let _ = self.ask(path, Some(token), Sent::Json(&unused)).await;
        None
    }
}
