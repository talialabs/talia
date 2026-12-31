//! The end of a turn is shown in one frame. The server tells of it in several messages: the
//! conversation, the list, and where a message waits in the queue the turn of that one. Shown as
//! they come, Stop stayed for some frames after "Working" had gone, and between two turns of a queue
//! everything that says that the agent works went away and came back.
//!
//! So what the server said is kept back until the rest is there, and never for longer than
//! [`Awaited`] may take: a list that says nothing, an older server and a slow line only cost that
//! time once.

use rune::WakeKey;
use talia_native_client::View;
use talia_native_client::connection::State as Connection;
use talia_native_client::doing::{Awaited, awaited, running};
use talia_native_client::thread::ThreadView;
use talia_native_client::time::Millis;

use super::Main;

pub(super) const WAKE: WakeKey = WakeKey::new(302);

/// For how long the end waits for its other half. It came one to three frames later, on a
/// server of this machine and on one 200 ms away: both are on the same line.
const REST: Millis = 100;

/// And for the turn of the next message in the queue, which the server began seven frames later.
/// Nothing is kept for longer, whatever else is missing by then.
const NEXT: Millis = 250;

/// A thread on the screen.
#[derive(PartialEq, Eq)]
pub(super) struct Turn {
    thread: String,
    /// The turn that runs in it.
    runs: Option<String>,
}

/// Whether a turn that ran in `before` is over in `now`, in a thread that is there in both.
pub(super) fn one_ended(before: &[Turn], now: &[Turn]) -> bool {
    before.iter().any(|was| {
        let is = now.iter().find(|is| is.thread == was.thread);
        was.runs.is_some() && is.is_some_and(|is| is.runs != was.runs)
    })
}

/// What the server said last, while it is kept back.
#[derive(Default)]
pub(crate) struct State(Option<Kept>);

struct Kept {
    view: View,
    awaited: Awaited,
    /// When the first of it came.
    since: Millis,
    until: Millis,
}

impl Main {
    /// What there is to show at `now`: `news`, or what was kept back until now. `at_once`:
    /// nothing is kept any longer.
    pub fn whole_ends(&mut self, news: Option<View>, now: Millis, at_once: bool) -> Option<View> {
        let kept = self.ends.0.take();
        let before = { kept.as_ref() }.map(|kept| (kept.awaited, kept.since, kept.until));
        let view = news.or(kept.map(|kept| kept.view))?;
        let Some(awaited) = self.ends_await(&view).filter(|_| !at_once) else {
            return Some(view);
        };
        let limit = match awaited {
            Awaited::Rest => REST,
            Awaited::Next => NEXT,
        };
        let since = before.map_or(now, |(_, since, _)| since);
        let until = match before {
            Some((same, _, until)) if same == awaited => until,
            // Now the next turn is there, and the list does not have that one yet.
            _ => (now + limit).min(since + NEXT),
        };
        // A clock that was set back must not keep it for longer.
        if !(since..until).contains(&now) {
            return Some(view);
        }
        self.ends.0 = Some(Kept {
            view,
            awaited,
            since,
            until,
        });
        None
    }

    pub(super) fn ends_due(&self) -> Option<Millis> {
        self.ends.0.as_ref().map(|kept| kept.until)
    }

    /// The threads that a pane shows with nothing over it. The server's view has more: one that is
    /// loaded before it is opened (`load_ahead.rs`). A side chat has a stream of its own.
    fn threads_in_panes(&self) -> impl Iterator<Item = &ThreadView> {
        let beside = { self.view.beside.values() }.map(|beside| &*beside.thread);
        let threads = self.view.thread.as_deref().into_iter().chain(beside);
        threads.filter(|thread| self.shows_thread(&thread.id))
    }

    /// Each thread on the screen, and the turn of it that runs.
    pub(super) fn turns_shown(&self) -> Vec<Turn> {
        let turn = |thread: &ThreadView| Turn {
            thread: thread.id.clone(),
            runs: running(thread).map(|run| run.id.clone()),
        };
        self.threads_in_panes().map(turn).collect()
    }

    /// What is missing in `view` of the end of a turn in a thread that is on the screen.
    fn ends_await(&self, view: &View) -> Option<Awaited> {
        let connected = |view: &View| matches!(view.connection, Connection::Connected { .. });
        if !connected(&self.view) || !connected(view) {
            return None;
        }
        let ends = |was: &ThreadView| {
            let id = was.id.as_str();
            let row = self.server_shell().thread(id)?;
            awaited((was, row), (view.thread_shown(id)?, view.shell.thread(id)?))
        };
        let all: Vec<Awaited> = self.threads_in_panes().filter_map(ends).collect();
        let next = all.contains(&Awaited::Next);
        all.first()
            .map(|_| if next { Awaited::Next } else { Awaited::Rest })
    }
}
