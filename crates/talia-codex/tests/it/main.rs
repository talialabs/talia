//! The embedded data, as everything else that needs a running `codex` is
//! compared with upstream by `parity/run 16-codex 17-codex-items 18-codex-restart
//! 30-codex-account 50-codex-goals 51-codex-goal-restart 76-codex-mcp-apps`; and
//! what those cannot time.

#![allow(clippy::unwrap_used)]

mod again;
mod apps;
mod bare;
mod cases;
mod codex;
mod goals;
mod history;
mod login;
mod managed;
mod own_questions;
mod permissions;
mod play;
mod scope;
mod sign_in;
mod status;
mod stops;
mod unload;

#[test]
fn the_embedded_capabilities_are_read() {
    let _ = talia_codex::capabilities();
}
