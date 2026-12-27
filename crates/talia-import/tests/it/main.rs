#![allow(clippy::unwrap_used, reason = "a test that cannot go on fails")]

mod antigravity;
mod busy;
/// A database as text, as upstream's side writes it.
#[path = "../../../talia-store/tests/it/dump.rs"]
mod dump;
mod full;
mod home;
mod legacy;
mod merge;
mod moves;
mod named;
mod newer;
mod no_project;
mod park;
mod refused;
mod source;
mod space;
mod switched_off;
mod target;
mod unreadable;
mod versions;
