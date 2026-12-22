//! Watching what the shells run, once a second while any runs
//! (`pollSubprocessActivity` upstream).

use std::sync::{Arc, Weak};
use std::time::Duration;

use talia_contracts_rpc as wire;
use talia_contracts_rpc::{TerminalAttachStreamEvent, lit};

use super::{Inner, Key, State, is_running};
use crate::process;
use crate::subprocess::Processes;

/// A shell is looked at this rarely once it has been idle for two looks.
const IDLE_TICKS: u32 = 30;
/// And this rarely while the same processes run and nothing is printed.
const STEADY_TICKS: u32 = 5;
const MAX_DELAY: Duration = Duration::from_secs(60);

/// What the last look at a shell saw, to look less often while nothing moves.
#[derive(Debug)]
pub(super) struct Quiet {
    mark: u64,
    /// The command and its processes, if one ran.
    running: Option<String>,
    /// The look before saw the same.
    unchanged: bool,
}

#[derive(Debug)]
struct Candidate {
    key: Key,
    epoch: u64,
    pid: i32,
    mark: u64,
    every: u32,
}

impl State {
    fn candidates(&self) -> Vec<Candidate> {
        let running = self.sessions.iter().filter(|(_, s)| is_running(s));
        running
            .filter_map(|(key, session)| {
                let mark = session.mark();
                let every = match &session.quiet {
                    Some(quiet) if quiet.unchanged && quiet.mark == mark => {
                        if quiet.running.is_none() {
                            IDLE_TICKS
                        } else {
                            STEADY_TICKS
                        }
                    }
                    _ => 1,
                };
                Some(Candidate {
                    key: key.clone(),
                    epoch: session.epoch,
                    pid: session.pid()?,
                    mark,
                    every,
                })
            })
            .collect()
    }
}

/// How long until the next look: longer after failures and slow reads.
fn delay(interval: Duration, failures: u32, took: Duration) -> Duration {
    let backed_off = interval.saturating_mul(1 << failures);
    backed_off.max(took.saturating_mul(4)).min(MAX_DELAY)
}

impl Inner {
    /// Starts looking, unless that already happens.
    pub(super) fn poll(self: &Arc<Self>, state: &mut State) {
        if !state.polling && !state.stopping {
            state.polling = true;
            self.tasks.spawn(run(Arc::downgrade(self)));
        }
    }

    fn apply(&self, candidates: &[Candidate], processes: &Processes) {
        let mut state = self.state();
        let now = self.now();
        for candidate in candidates {
            let Some(session) = state.sessions.get_mut(&candidate.key) else {
                continue;
            };
            if session.epoch != candidate.epoch || !is_running(session) {
                continue;
            }
            let previous = session.quiet.take();
            let running = processes.running(candidate.pid, session.shell.as_deref());
            let command = running.as_ref().and_then(|r| r.command.clone());
            let mut mark = candidate.mark;
            let mut event = None;
            if session.running_subprocess != running.is_some() || session.running_command != command
            {
                session.running_subprocess = running.is_some();
                session.running_command.clone_from(&command);
                let sequence = session.advance(now.clone());
                // Only this look's own event may move the mark unnoticed.
                mark += 1;
                event = Some(TerminalAttachStreamEvent::Activity(
                    wire::TerminalAttachStreamEventActivity {
                        thread_id: candidate.key.0.clone(),
                        terminal_id: candidate.key.1.clone(),
                        sequence: Some(Some(sequence)),
                        r#type: lit::Activity,
                        has_running_subprocess: session.running_subprocess,
                        label: session.label(),
                        cols: None,
                        rows: None,
                    },
                ));
            }
            if session.mark() == mark {
                let running = running.map(|r| format!("{command:?}:{:?}", r.processes));
                let unchanged = previous.is_some_and(|p| p.mark == mark && p.running == running);
                session.quiet = Some(Quiet {
                    mark,
                    running,
                    unchanged,
                });
            }
            if let Some(event) = event {
                state.publish(&candidate.key, &event);
                state.metadata_changed(&candidate.key);
            }
        }
    }

    fn forget_quiet(&self) {
        for session in self.state().sessions.values_mut() {
            session.quiet = None;
        }
    }
}

async fn run(inner: Weak<Inner>) {
    let mut failures = 0_u32;
    let mut skipped = 0;
    loop {
        let Some(this) = inner.upgrade() else {
            return;
        };
        let candidates = {
            let mut state = this.state();
            let candidates = state.candidates();
            if candidates.is_empty() || state.stopping {
                state.polling = false;
                return;
            }
            candidates
        };
        let every = candidates.iter().map(|c| c.every).min().unwrap_or(1);
        let mut took = Duration::ZERO;
        if skipped + 1 < every {
            skipped += 1;
            failures = 0;
        } else {
            skipped = 0;
            let started = this.env.clock.monotonic();
            let table = tokio::task::spawn_blocking(process::table).await;
            took = this.env.clock.monotonic().saturating_sub(started);
            match table.unwrap_or_else(|error| Err(std::io::Error::other(error))) {
                Ok(table) => {
                    failures = 0;
                    this.apply(&candidates, &Processes::new(table));
                }
                Err(error) => {
                    tracing::warn!(%error, "could not list processes for the terminals");
                    failures = (failures + 1).min(30);
                    this.forget_quiet();
                }
            }
        }
        let wait = this
            .env
            .clock
            .sleep(delay(this.config.subprocess_poll, failures, took));
        let stop = this.stop.clone();
        // Held across the sleep it would keep a forgotten manager alive.
        drop(this);
        tokio::select! {
            () = stop.cancelled() => return,
            () = wait => {}
        }
    }
}
