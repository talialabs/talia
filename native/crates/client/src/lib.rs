//! Talks to a talia server the way its web app does, and folds what the server says into views that a
//! window can draw. There is no UI type in here, and nothing here blocks the caller.
//!
//! - [`pairing`] reads the link the server prints; [`store`] keeps the session it was exchanged for.
//! - [`rpc`] is one socket: requests, streams, acknowledgements and pings.
//! - [`connection`] decides when to connect and how long to wait after a failure.
//! - [`shell`] and [`thread`] fold the two streams; [`timeline`] turns a thread into rows.
//! - [`requests`] are approvals and questions; [`output`] is what a command or a tool printed.
//! - [`client`] runs all of that on a thread of its own and publishes the newest [`View`]s.

pub mod activity;
pub mod alerts;
pub mod attached;
pub mod background;
pub mod browser;
pub mod catalog;
pub mod changes;
pub mod client;
pub mod code_blocks;
pub mod commands;
pub mod commits;
pub mod connection;
pub mod devices;
pub mod dictation;
pub mod file_link;
pub mod find;
pub mod forks;
pub mod http;
pub mod handoff;
pub mod issues;
/// What the ranking of [`palette`] needs of JavaScript's strings: the server's file.
#[path = "../../../../crates/talia-search/src/js.rs"]
#[allow(
    dead_code,
    reason = "the server uses parts of it that a client does not"
)]
mod js;
pub mod keyboard;
pub mod limits;
pub mod machines;
pub mod model_names;
pub mod output;
pub mod pages;
pub mod pairing;
pub mod palette;
pub mod places;
pub mod pull_list;
pub mod pull_query;
pub mod quotes;
pub mod reactions;
pub mod read_aloud;
pub mod requests;
pub mod retry;
pub mod rewind;
pub mod rpc;
pub mod saved_views;
pub mod schedule_form;
pub mod scheduled;
pub mod send;
pub mod settings;
pub mod shell;
pub mod sign_in;
pub mod store;
mod term;
pub mod terminal;
pub mod thread;
pub mod thread_pulls;
pub mod threads;
pub mod time;
pub mod timeline;
pub mod titles;
pub mod transport;
pub mod turns;
pub mod usage;
pub mod vcs;
pub mod wire;
pub mod work;
pub mod workflows;

pub use client::{
    Action, Call, Client, Event, Follow, NOT_CONNECTED, NOT_REACHED, News, RunView, Script, View,
    new_id,
};
pub use pairing::Pairing;
pub use rpc::Refusal;
pub use store::{Machine, Session, Store};
pub use transport::Trust;
