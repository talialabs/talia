//! A machine of the account among the saved servers ([`crate::store`]), so that everything about a
//! saved server is the same for it: its place in the list, its drafts, its copy.
//!
//! It is saved under an address that names the sign-in and is never resolved, as a machine over SSH
//! is ([`crate::ssh`]), and with a word in the place of the token that opens nothing. So a session
//! that is sent somewhere by mistake goes nowhere, and one of a sign-in that is over is known.

use super::service::Linked;
use crate::offline::digest;
use crate::store::{Session, Token};

const SCHEME: &str = "https://";
const TAIL: &str = ".connect.invalid";
/// In the place of a token.
const NONE: &str = "talia-connect";

pub(crate) fn no_token() -> Token {
    NONE.into()
}

fn origin(sign_in: &str) -> String {
    format!("{SCHEME}{}{TAIL}", &digest(sign_in)[..16])
}

/// Whether a saved address is that of a machine of a Talia Connect account.
#[must_use]
pub fn over_connect(origin: &str) -> bool {
    origin.starts_with(SCHEME) && origin.ends_with(TAIL)
}

/// Whether it is one of the sign-in with this id.
#[must_use]
pub fn is_of(saved: &str, sign_in: &str) -> bool {
    saved == origin(sign_in)
}

/// What is saved of a machine of the sign-in with this id.
#[must_use]
pub fn saved(sign_in: &str, linked: &Linked) -> Session {
    Session {
        origin: origin(sign_in),
        environment_id: linked.environment_id.clone(),
        label: linked.label.clone(),
        token: no_token(),
    }
}
