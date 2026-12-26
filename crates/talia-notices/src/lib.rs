//! Notices on phones (Web Push): the browser of a device gets one when a thread
//! needs its person or is done, also while the page is closed. The contract with
//! the page and the account service is in
//! `docs/design/as-built/talia-connect.md`, "Notices on the phone".
//!
//! This machine decides (`watch`, `awareness`, `decide`), seals the text for one
//! browser (`seal`) and sends it to that browser's push service (`push`). The
//! account service only signs, and never sees an address or a text.

mod awareness;
mod book;
mod decide;
mod desk;
mod feature;
mod notice;
mod push;
mod routes;
mod seal;
mod services;
mod signer;
mod watch;

pub use feature::NoticesFeature;
pub use services::PushServices;
