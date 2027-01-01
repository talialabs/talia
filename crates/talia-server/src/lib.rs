//! The server: it opens the state folder, assembles the features of
//! [`features`], and serves them over HTTP and `/ws`. It knows nothing about
//! what they do; a feature reaches a client by being in that list.

mod access;
mod before;
pub mod bootstrap;
pub mod commands;
pub mod connect;
mod core;
mod deadline;
mod features;
mod front;
pub mod help;
pub mod hints;
mod home;
pub mod launcher;
pub mod listing;
pub mod logfile;
pub mod login_path;
mod methods;
mod offline;
pub mod options;
pub mod path_reread;
mod private_network;
mod run;
mod runtime_state;
pub mod service;
pub mod service_env;
mod serving;
pub mod shell;
mod stopping;
mod test_session;
mod tracefile;
mod tunnel;
pub mod version;
mod watch;
mod ws;

pub use access::browse;
pub use features::features;
pub use run::{Error, run, system_env};
pub use serving::DESCRIPTORS;
pub use tracefile::{Recorder, TraceLines};
