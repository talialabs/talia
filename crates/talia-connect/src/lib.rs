//! Talia Connect, the machine's side. An account service knows which machines
//! an account has and gives each a tunnel; this crate is what a machine does
//! for that: it keeps the link and answers the service.
//!
//! The service vouches for the account. Who gets in is decided here: the
//! service asks for a code for one device ([`ConnectFeature`]), and
//! `talia-auth` makes one that only that device can use.
//!
//! Upstream: T3 Connect, `apps/server/src/cloud/`.

mod asked;
mod feature;
mod files;
mod http;
mod jwt;

pub use feature::ConnectFeature;
pub use files::{FileError, Files, Link};
