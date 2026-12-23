//! The connector with a stand-in for `cloudflared`: a script that writes down
//! how it was started and says what the test wrote for it to say. Nothing here
//! reaches Cloudflare.
#![allow(clippy::unwrap_used)]

mod connector;
mod install;
mod support;
