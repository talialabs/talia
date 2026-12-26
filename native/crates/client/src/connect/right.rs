//! The right to link a machine, for the app's own sign-in at it, when the person presses the switch
//! there. A pairing link gives a sign-in without it, and talia's server adds it to the one that
//! asks if that was paired as this app (`crates/talia-auth/src/connect_right.rs`). It decides; what
//! it said before of how this sign-in stands ([`Right`]) only says what is worth asking. An older
//! sign-in is never given it: another one takes its place first (`anew.rs`).

use super::account::Inner;
use super::anew::sign_in_anew;
use super::link::{Failure, Step, Tell, Told, machine};
use super::switch::{LinkState, NO_CONFIGURE, Right};
use crate::keys::Keys;

const RIGHT: &str = "/api/talia/connect-right";
const NOT_GIVEN: &str = "This app was not allowed to switch Talia Connect on for the machine";
const NEW_STAYS: &str = "The app has a new sign-in there and works with it. Turn the switch on \
    again to go on.";

/// Asks for the right, for the sign-in of these keys.
async fn ask(keys: &Keys) -> Result<(), Failure> {
    let answer = machine(keys, RIGHT, None).await;
    answer.map(drop).map_err(|not| not.failure(NOT_GIVEN))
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
            Some(Right::SignIn) if replaces => {
                tell(Told::Step(Step::Renewing));
                // The client goes over to it once this press is through.
                let renewed = |ways| tell(Told::Renewed(ways));
                let anew = sign_in_anew(&self.store, there, renewed).await?;
                tell(Told::Step(Step::Allowing));
                // It is saved and stays, whatever the machine says to this.
                ask(&anew).await.map_err(|failure| failure.and(NEW_STAYS))?;
                Ok(anew)
            }
            _ => Err(Failure::new(NO_CONFIGURE)),
        }
    }
}
