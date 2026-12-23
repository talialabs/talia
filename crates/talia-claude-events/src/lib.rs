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
mod background;
mod failure;
mod finish;
mod frames;
mod handle;
mod items;
mod notification;
mod output;
mod plans;
mod present;
mod session;
mod steers;
mod subagents;
mod suggestion;
mod text;
mod timer;
mod tools;
mod transcript;
mod turn;
mod usage;
mod wakes;
mod wakeups;
mod workflow;

pub use api::{
    Action, Config, ListedTask, Lookup, Models, NoLookup, NoModels, OpenedProcess, PermissionMode,
    ProcessExit, ProcessFailure, ProcessId, Steer, Step, TranscriptCursor, TranscriptRead, Turn,
    TurnError,
};
pub use background::Unmatched;
pub use session::{ClaudeEvents, Memory};
pub use subagents::{SubagentEnd, SubagentToStop};
pub use suggestion::{can_suggest_prompt, offerable};

pub use output::call_tool_result;
pub use usage::breakdown as context_split;

/// What every agent's events are written with: names of tools, paths in a patch
/// and the words of a message about finished background work.
pub mod shared {
    pub use crate::notification::{Kind, Report, notification};
    pub use crate::present::{
        dynamic_title, http_url, is_own_server, is_own_tool, normalize, quote_patch_path,
        streamed_field, words,
    };
}
