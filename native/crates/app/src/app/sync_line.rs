//! Whether the line that says the messages of a thread are still coming is shown
//! (`resolveThreadSyncPhase` and `stepDelayedStatus` upstream).

use rune::WakeKey;
use talia_native_client::connection::State;
use talia_native_client::time::Millis;

use crate::app::Main;

pub(crate) const WAKE: WakeKey = WakeKey::new(230);

/// How long it takes to show, so that a quick read does not flash a line, and how long it then
/// stays at least.
const DELAY: Millis = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Nothing of the thread is here yet.
    Loading,
    /// A copy is here, and the server has not yet said that it has everything.
    Syncing,
}

#[derive(Default)]
pub(crate) struct SyncLine {
    /// The thread all of this is about.
    thread: String,
    /// When what is waited for gets its line.
    due: Option<Millis>,
    /// The line, and until when it stays even if there is nothing left to wait for.
    shown: Option<(Phase, Millis)>,
}

impl SyncLine {
    /// Whether what is shown changed, and when to look again.
    fn step(&mut self, thread: &str, phase: Option<Phase>, now: Millis) -> (bool, Option<Millis>) {
        let before = self.shown.map(|(phase, _)| phase);
        if self.thread != thread {
            thread.clone_into(&mut self.thread);
            (self.due, self.shown) = (None, None);
        }
        match (self.shown, phase) {
            (None, None) => self.due = None,
            (None, Some(phase)) => {
                let due = *self.due.get_or_insert(now + DELAY);
                if due <= now {
                    (self.due, self.shown) = (None, Some((phase, now + DELAY)));
                }
            }
            (Some((_, until)), None) if until <= now => self.shown = None,
            (Some((old, _)), Some(phase)) if old != phase => {
                self.shown = Some((phase, now + DELAY));
            }
            (Some(_), _) => {}
        }
        let after = self.shown.map(|(phase, _)| phase);
        let until = self.shown.map(|(_, until)| until).filter(|at| *at > now);
        (before != after, self.due.or(until))
    }
}

impl Main {
    fn awaited(&self) -> Option<Phase> {
        // A thread of which the server's list knows nothing has no messages to wait for.
        let thread = self.thread_id()?;
        if self.view.shell.thread(thread).is_none() && !self.is_unlisted(thread) {
            return None;
        }
        match self.thread() {
            None => Some(Phase::Loading),
            Some(thread) if thread.problem.is_some() => None,
            Some(thread) => thread.behind.then_some(Phase::Syncing),
        }
    }

    pub(crate) fn sync_line_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let thread = self.thread_id().unwrap_or_default().to_owned();
        let phase = self.awaited();
        self.sync_line.step(&thread, phase, now)
    }

    /// What the line says, when there is one. Without a connection nothing is coming, which is
    /// said elsewhere, and a failed read has a line of its own.
    pub(crate) fn sync_words(&self) -> Option<&'static str> {
        let (phase, _) = self.sync_line.shown?;
        let connected = matches!(self.view.connection, State::Connected { .. });
        let failed = self.thread().is_some_and(|thread| thread.problem.is_some());
        let about = self.thread_id() == Some(self.sync_line.thread.as_str());
        (connected && about && !failed).then_some(match phase {
            Phase::Loading => "Loading messages...",
            Phase::Syncing => "Syncing messages...",
        })
    }
}
