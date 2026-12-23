//! A Simlock gateway as a host of devices.

mod catalog;
mod host;

/// `encodeURIComponent` and `decodeURIComponent`, which other hosts need too.
pub(crate) use catalog::{decode, encode};

pub(crate) use host::{OnLeaseEnded, RENEW_INTERVAL, SimlockContext, SimlockHost};
#[cfg(test)]
mod tests;
