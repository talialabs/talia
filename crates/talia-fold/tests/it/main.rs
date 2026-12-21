// Test helpers are not `#[test]` functions, where clippy allows `unwrap`.
#![allow(clippy::unwrap_used)]

// A database as text, as `talia-store` compares it with upstream's.
#[path = "../../../talia-store/tests/it/dump.rs"]
mod dump;

mod parity;
