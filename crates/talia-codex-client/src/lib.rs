//! `codex app-server`: the process and the JSON-RPC spoken over its pipes
//! (upstream's `packages/effect-codex-app-server`). It knows the wire and
//! nothing of threads, turns or events; payloads stay JSON.

mod client;
mod error;
mod process;
#[doc(hidden)]
pub mod stderr;

pub use client::{Client, Handler, Params, RequestId};
pub use error::{Error, RequestError, TransportOperation, codes};
pub use process::{Command, Connection, Control, Env, ExitStatus, PROCESS_MARKER, spawn};
pub use stderr::excerpt;
