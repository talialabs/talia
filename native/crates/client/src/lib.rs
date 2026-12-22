//! Talks to a talia server the way its web app does, and folds what the server says into views that a
//! window can draw. There is no UI type in here, and nothing here blocks the caller.
//!
//! - [`pairing`] reads the link the server prints; [`store`] keeps the session it was exchanged for.
//! - [`rpc`] is one socket: requests, streams, acknowledgements and pings.
//! - [`connection`] decides when to connect and how long to wait after a failure.
//! - [`shell`] and [`thread`] fold the two streams; [`timeline`] turns a thread into rows.
//! - [`client`] runs all of that on a thread of its own and publishes the newest [`View`]s.

pub mod client;
pub mod commands;
pub mod connection;
pub mod http;
pub mod pairing;
pub mod rpc;
pub mod shell;
pub mod store;
pub mod thread;
pub mod time;
pub mod timeline;
pub mod vcs;
pub mod wire;

pub use client::{Action, Client, Event, View};
pub use pairing::Pairing;
pub use store::{Session, Store};
