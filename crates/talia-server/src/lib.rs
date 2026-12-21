//! The server: it opens the state folder, assembles the features of
//! [`features`], and serves them over HTTP and `/ws`. It knows nothing about
//! what they do; a feature reaches a client by being in that list.

mod core;
mod features;
mod front;
mod methods;
pub mod options;
mod run;
mod runtime_state;
mod test_session;
mod watch;
mod ws;

pub use features::FEATURES;
pub use run::{Error, run};
