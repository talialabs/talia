//! Talks to a talia server the way its web app does, and folds what the server says into views that a
//! window can draw. There is no UI type in here, and nothing here blocks the caller.
//!
//! - [`pairing`] reads the link the server prints; [`store`] keeps the session it was exchanged for.
//! - [`rpc`] is one socket: requests, streams, acknowledgements and pings.
//! - [`connection`] decides when to connect and how long to wait after a failure.
//! - [`shell`] and [`thread`] fold the two streams; [`timeline`] turns a thread into rows.
//! - [`requests`] are approvals and questions; [`output`] is what a command or a tool printed.
//! - [`client`] runs all of that on a thread of its own and publishes the newest [`View`]s.

pub mod catalog;
pub mod client;
pub mod commands;
pub mod connection;
pub mod http;
pub mod limits;
pub mod model_names;
pub mod output;
pub mod pairing;
pub mod requests;
pub mod rpc;
pub mod send;
pub mod settings;
pub mod shell;
pub mod store;
mod term;
pub mod thread;
pub mod time;
pub mod timeline;
pub mod titles;
pub mod vcs;
pub mod wire;

pub use client::{Action, Client, Event, RunView, Script, View};
pub use pairing::Pairing;
pub use store::{Session, Store};
