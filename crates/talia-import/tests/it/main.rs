#![allow(clippy::unwrap_used, reason = "a test that cannot go on fails")]

mod antigravity;
/// A database as text, as upstream's side writes it.
#[path = "../../../talia-store/tests/it/dump.rs"]
mod dump;
mod home;
mod legacy;
mod park;
mod source;
mod switched_off;
mod target;
