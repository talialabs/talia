//! Claude's messages in, adapter events out: the part of upstream's
//! `ClaudeAdapter.ts` that needs no process, no files and no clock.
//!
//! [`ClaudeEvents`] is one adapter session. The process side (`talia-claude`)
//! owns the CLI and calls, from one task and in the order things happen:
//!
//! 1. [`ClaudeEvents::process_opened`] when a CLI was started,
//! 2. [`ClaudeEvents::start_turn`], and then writes the prompt to the CLI,
//! 3. [`ClaudeEvents::message`] for every line of the CLI,
//! 4. [`ClaudeEvents::tick`] at [`ClaudeEvents::next_wakeup`],
//! 5. [`ClaudeEvents::interrupt`] before it interrupts and closes the CLI,
//! 6. [`ClaudeEvents::process_exited`] when the CLI is gone.
//!
//! Every call returns a [`Step`]: events to send on, then things to do.

mod api;
mod assistant;
mod failure;
mod finish;
mod frames;
mod handle;
mod items;
mod output;
mod plans;
mod present;
mod session;
mod steers;
mod subagents;
mod text;
mod tools;
mod turn;
mod usage;

pub use api::{
    Action, Config, ListedTask, Lookup, Models, NoLookup, NoModels, OpenedProcess, PermissionMode,
    ProcessExit, ProcessFailure, ProcessId, Steer, Step, Turn, TurnError,
};
pub use session::ClaudeEvents;
