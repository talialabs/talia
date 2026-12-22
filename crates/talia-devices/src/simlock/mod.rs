//! A Simlock gateway as a host of devices.

mod catalog;
mod host;

pub(crate) use host::{OnLeaseEnded, RENEW_INTERVAL, SimlockContext, SimlockHost};
#[cfg(test)]
mod tests;
