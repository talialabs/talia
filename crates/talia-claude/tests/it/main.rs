//! Integration tests of talia-claude. The expectations come from upstream's own
//! code: `tests/oracle/regenerate.sh`.

#![allow(clippy::unwrap_used, clippy::result_large_err)]

mod captured;
mod compaction;
mod elicitation;
#[path = "../../../talia-claude-events/tests/it/encode.rs"]
mod encode;
mod gate;
mod imported;
mod launch;
mod manifest;
mod only_reads;
mod own_questions;
mod ratings;
mod resume_files;
mod routes;
mod scope;
mod selections;
mod session;
mod session_init;
mod sign_in;
mod skills;
mod tail;
mod turns;
