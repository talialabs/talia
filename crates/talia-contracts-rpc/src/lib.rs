//! The types of upstream's RPC methods, on top of `talia-contracts`.
//!
//! Each method of upstream's `WsRpcGroup` is a unit struct implementing
//! [`Rpc`], which names its `Payload`, `Success` and `Error` types. For a
//! stream, `Success` is the type of one item.
//!
//! Everything in `talia-contracts` is re-exported here, so a crate that
//! depends on this one needs only one path for both.

#[rustfmt::skip]
pub mod generated;

pub use self::generated::*;
pub use talia_contracts::*;

#[cfg(test)]
mod tests {
    #[test]
    fn every_decoding_default_decodes() {
        assert!(super::generated::defaults::evaluate_all() > 0);
    }
}
