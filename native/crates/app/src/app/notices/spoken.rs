//! What a screen reader is told (`ThreadActivityAnnouncer`, `BackgroundThreadAnnouncer`) and the
//! window's title (`resolveWindowTitle`), put to the window as the thread and the list change.

use std::sync::Arc;

use rune::{LiveRegion, Tx};
use talia_native_client::alerts;
use talia_native_client::connection::State as Connection;
use talia_native_client::notices::spoken::{self, Activity, Memory, Others, Turn};
use talia_native_client::shell::{ShellView, ThreadState};
use talia_native_client::thread::ThreadView;
use talia_native_client::time::Millis;

use crate::app::{App, Main};

const APP: &str = "talia";

#[derive(Default)]
pub struct Spoken {
    /// The open thread, and what is remembered of its turn.
    open: Option<(String, Memory)>,
    others: Others,
    /// What was last looked at, so that a poll with nothing new does no work.
    looked: Option<Looked>,
    title: String,
}

/// What everything said comes from.
struct Looked {
    shell: Arc<ShellView>,
    thread: Option<Arc<ThreadView>>,
    open: Option<String>,
    covered: bool,
    live: bool,
}

impl Looked {
    fn is(&self, other: &Self) -> bool {
        let same_thread = match (&self.thread, &other.thread) {
            (Some(one), Some(two)) => Arc::ptr_eq(one, two),
            (None, None) => true,
            _ => false,
        };
        Arc::ptr_eq(&self.shell, &other.shell)
            && same_thread
            && self.open == other.open
            && self.covered == other.covered
            && self.live == other.live
    }
}

impl Main {
    /// The open thread's turn, once the thread is there to be read.
    fn turn(&self) -> Option<(String, Turn)> {
        let thread = self.thread()?;
        let row = self.thread_row()?;
        let approval = self.approvals().next();
        let question = self.question();
        let status = if approval.is_some() {
            Activity::Approval
        } else if question.is_some() || row.state == ThreadState::NeedsInput {
            Activity::Input
        } else if row.state.is_running() {
            Activity::Working
        } else {
            Activity::Idle
        };
        let request = approval
            .map(|approval| approval.request.clone())
            .or_else(|| question.map(|question| question.request.clone()));
        let (run, run_status) = row.facts.run();
        let turn = Turn {
            status,
            request,
            run: run.map(str::to_owned),
            run_status: run_status.map(str::to_owned),
        };
        Some((thread.id.clone(), turn))
    }

    /// The open thread and its project, which a page or Settings over it leave unnamed.
    fn window_title(&self, covered: bool) -> String {
        let open = self.thread_id().filter(|_| !covered);
        let row = open.and_then(|id| self.view.shell.thread(id));
        let project = row.map(|row| row.project.as_str());
        let thread = row.map(|row| row.title.as_str());
        spoken::window_title(APP, project, thread)
    }

    /// Says what has happened since the last look.
    fn speak(&mut self, now: Millis, tx: &mut Tx) {
        let looked = Looked {
            shell: Arc::clone(&self.view.shell),
            thread: self.view.thread.clone(),
            open: self.thread_id().map(str::to_owned),
            covered: self.settings_page().is_some() || self.page().is_some(),
            live: matches!(self.view.connection, Connection::Connected { .. })
                && self.view.shell.loaded,
        };
        let before = self.notices.spoken.looked.as_ref();
        if before.is_some_and(|before| before.is(&looked)) {
            return;
        }
        let title = self.window_title(looked.covered);
        if title != self.notices.spoken.title {
            tx.set_title(title.clone());
            self.notices.spoken.title = title;
        }
        let turn = self.turn().filter(|_| !looked.covered);
        let kept = self.notices.spoken.open.take();
        self.notices.spoken.open = turn.map(|(id, turn)| {
            let before = kept.as_ref().filter(|(of, _)| *of == id);
            let (memory, said) = spoken::open(before.map(|(_, memory)| memory), turn);
            if let Some(said) = said {
                tx.announce(said, LiveRegion::Polite);
            }
            (id, memory)
        });
        if looked.live {
            let threads = alerts::spoken(&looked.shell.threads, now);
            let open = looked.open.as_deref().filter(|_| !looked.covered);
            let (memory, said) = spoken::others(&self.notices.spoken.others, &threads, open);
            if let Some(said) = said {
                tx.announce(said, LiveRegion::Polite);
            }
            self.notices.spoken.others = memory;
        } else {
            // What the list says after a reconnect is not news.
            self.notices.spoken.others.clear();
        }
        self.notices.spoken.looked = Some(looked);
    }
}

/// Run with every poll.
pub(super) fn poll(app: &mut App, now: Millis, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.speak(now, tx);
    }
}
