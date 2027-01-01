//! Talia Connect in this app: a person signs in once, and every machine of their account can be
//! reached from here without a pairing link.
//!
//! - [`sign_in`] gets the account's tokens by the browser of this computer; [`Account`] keeps and
//!   renews them.
//! - [`computer`] is what the list of the account's apps calls this one.
//! - [`proof`] is this app's own key. What the service and the machines give is bound to it.
//! - [`service`] asks the account service: which machines there are, how they are, a way to one.
//! - [`machine`] is a session with one machine that this account opens, for [`crate::keys`].
//! - [`roster`] is the list of the account's machines for a view, and [`saved`] how one of them is
//!   kept among the saved servers.
//! - [`requests`] are machines that ask to be let into the account from their own side.
//! - [`link`] puts a machine into the account and takes it out; [`switch`] is the row that does so.
//! - [`guide`] is where the guide for trouble helps with what.
//! - The files are the store's ([`crate::store`]), as every other secret of this app.

mod account;
mod at_home;
mod by_address;
mod by_key;
mod computer;
mod device;
pub(crate) mod guide;
mod link;
mod machine;
mod outage;
mod over_ssh;
mod place;
mod proof;
mod reads;
mod refusal;
pub mod requests;
mod roster;
mod saved;
mod service;
mod sign_in;
mod switch;
#[cfg(test)]
pub(crate) mod tests;
mod web;

use std::sync::Arc;

use crate::time::Millis;

pub use account::{Account, SignIn};
pub use at_home::{AtHome, Port as PortAtHome};
pub use by_address::pair_by_address_blocking;
#[cfg(feature = "testing")]
pub use by_key::learned_by;
pub(crate) use by_key::{ByKey, LIVES_FOR, Unlearned};
pub use device::DeviceKey;
pub(crate) use link::begin;
pub use link::{Ask, Failure, Heard, Step as LinkStep, Told};
pub use machine::Machine;
pub(crate) use machine::{Pass, Unwanted, Yes};
pub use over_ssh::GivenOver;
#[cfg(feature = "testing")]
pub use over_ssh::given_by;
pub(crate) use over_ssh::{Giver, OverSsh};
pub use place::Place;
pub use refusal::{Kind, Refusal};
pub use requests::{Decision, HostNotice, HostRequest, HostRequests, Noticed};
pub use roster::{Apps, Listed, Reach, Roster};
pub(crate) use saved::no_token;
pub use saved::{is_of, over_connect, saved};
pub use service::{Linked, Status};
pub use sign_in::Step;
pub use switch::{
    Command, Control, Facts, Hold, Known, LinkState, May, Reachability, Row, looks_like_a_tunnel,
};

type Clock = dyn Fn() -> Millis + Send + Sync;
type Dice = dyn Fn(&mut [u8]) + Send + Sync;
type Names = dyn Fn() -> computer::Computer + Send + Sync;

/// Where the time, what nobody may guess and the name of the computer come from.
#[derive(Clone)]
pub(crate) struct World {
    now: Arc<Clock>,
    random: Arc<Dice>,
    /// It may take a moment.
    computer: Arc<Names>,
}

impl World {
    /// This computer's.
    pub(crate) fn real() -> Self {
        Self {
            now: Arc::new(|| jiff::Timestamp::now().as_millisecond()),
            random: Arc::new(|bytes| {
                // Without randomness anybody could guess a sign-in's way back.
                #[expect(clippy::expect_used, reason = "no system this runs on is without it")]
                getrandom::fill(bytes).expect("the system's random numbers");
            }),
            computer: Arc::new(computer::Computer::here),
        }
    }

    pub(crate) fn now(&self) -> Millis {
        (self.now)()
    }

    fn computer(&self) -> computer::Computer {
        (self.computer)()
    }

    /// `bytes` random bytes in base64url.
    fn word(&self, bytes: usize) -> String {
        use base64::Engine as _;
        let mut word = vec![0; bytes];
        (self.random)(&mut word);
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(word)
    }

    /// For one proof. Its id is a random UUID, as upstream's.
    pub(crate) fn once(&self) -> proof::Once {
        let mut bytes = [0; 16];
        (self.random)(&mut bytes);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let (a, b, c, d) = (&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20]);
        proof::Once {
            id: format!("{a}-{b}-{c}-{d}-{}", &hex[20..]),
            now: self.now(),
        }
    }
}
