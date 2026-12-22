//! What a terminal would show of a command's output: the server's own files, so that a running
//! command reads here as it is stored there. They use nothing but the standard library.

#![allow(
    dead_code,
    reason = "the server uses parts of them that a client does not"
)]

#[path = "../../../../crates/talia-thread-stream/src/command_output/line.rs"]
mod line;
#[path = "../../../../crates/talia-thread-stream/src/command_output/screen.rs"]
mod screen;
#[path = "../../../../crates/talia-thread-stream/src/command_output/sgr.rs"]
mod sgr;
#[path = "../../../../crates/talia-thread-stream/src/command_output/tables.rs"]
mod tables;
#[path = "../../../../crates/talia-thread-stream/src/command_output/tail.rs"]
mod tail;
#[path = "../../../../crates/talia-thread-stream/src/command_output/unicode.rs"]
mod unicode;

pub(crate) use screen::{Screen, normalize};
