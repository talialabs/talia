//! Talia Connect, the machine's side. An account service knows which machines
//! an account has and gives each a tunnel; this crate is what a machine does
//! for that: it signs in, is linked, keeps the tunnel and answers the service.
//!
//! The service vouches for the account. Who gets in is decided here: the
//! service asks for a code for one device, and `talia-auth` makes one that only
//! that device can use.
//!
//! `talia connect` ([`command`]) signs in and writes down what is wanted; the
//! server ([`ConnectFeature`]) follows that. An app that is signed in to the
//! server can bring a link too, or the machine asks an account to add it
//! (`talia connect --for`).
//!
//! Upstream: T3 Connect, `apps/server/src/cloud/`.

mod address;
mod asked;
mod client;
pub mod command;
mod dead;
mod desk;
mod feature;
mod files;
mod guide;
mod home;
mod hooks;
mod http;
mod internet;
mod jwt;
mod keeper;
mod link;
mod outage;
mod overdue;
mod place;
mod reach;
mod request;
mod service;
mod sign_in;
mod signatures;
mod uptime;
mod waker;
mod web;

pub use address::{NoAddressNow, open_address};
pub use feature::{ConnectFeature, Names};
pub use files::{FileError, Files, Link, Preferences, Standing, Tunnel, Wish};
pub use place::{NoPlace, Place};
pub use reach::{Endpoint, Outside};
pub use request::{Address, NoAddress};
pub use service::{Kind, ServiceError};
pub use sign_in::{CALLBACK_PORT, Screen, SignInError};
pub use signatures::{Account, NoPushSignature, PushSignature, PushSignatures, PushToken};
pub use web::NoAnswer;
