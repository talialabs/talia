//! What a screen reader is told (`ThreadActivityAnnouncer`, `BackgroundThreadAnnouncer`) and the
//! window's title (`resolveWindowTitle`), put to the window as the threads and the list change.
//! Every thread on the screen says its own turn, once, however many panes there are; the others are
//! told of by the list.

use std::collections::HashMap;
use std::sync::Arc;

use rune::{LiveRegion, Tx, WakeKey};
use talia_native_client::alerts;
use talia_native_client::connection::State as Connection;
use talia_native_client::notices::detail::{self, Detail, Level, Speaker};
use talia_native_client::notices::spoken::{self, Activity, Others, Turn};
use talia_native_client::shell::{ShellView, ThreadRow, ThreadState};
use talia_native_client::thread::{RunStatus, ThreadView};
use talia_native_client::time::Millis;

use crate::app::pane::PaneId;
use crate::app::{App, Main};

const APP: &str = "talia";
/// The wake-up for a step that waits until the reader has said what was before it.
const WAKE: WakeKey = WakeKey::new(210);
const ANNOUNCEMENTS: &str = "screenReaderAnnouncements";
const TITLED: &str = "screenReaderWindowTitle";

#[derive(Default)]
pub struct Spoken {
    /// The threads on the screen, and what is remembered of the turn of each.
    open: HashMap<String, Speaker>,
    others: Others,
    /// What was last looked at, so that a poll with nothing new does no work.
    looked: Option<Looked>,
    title: String,
}

/// A thread on the screen: the pane it is in, and its conversation once it is loaded.
struct Shown {
    pane: PaneId,
    id: String,
    thread: Option<Arc<ThreadView>>,
}

/// What everything said comes from.
struct Looked {
    shell: Arc<ShellView>,
    shown: Vec<Shown>,
    open: Option<String>,
    covered: bool,
    live: bool,
    level: Level,
    /// The window's title is the one for a screen reader.
    titled: bool,
}

impl Looked {
    fn is(&self, other: &Self) -> bool {
        let same = |one: &Shown, two: &Shown| {
            one.id == two.id
                && match (&one.thread, &two.thread) {
                    (Some(one), Some(two)) => Arc::ptr_eq(one, two),
                    (None, None) => true,
                    _ => false,
                }
        };
        Arc::ptr_eq(&self.shell, &other.shell)
            && self.shown.len() == other.shown.len()
            && self.shown.iter().zip(&other.shown).all(|(a, b)| same(a, b))
            && self.open == other.open
            && self.covered == other.covered
            && self.live == other.live
            && self.level == other.level
            && self.titled == other.titled
    }
}

/// Whether the conversation has not caught up with the list (`isDetailBehindShell`): reading such a
/// frame would replay what already happened.
pub(crate) fn behind(thread: &ThreadView, row: &ThreadRow) -> bool {
    let (run, status) = row.facts.run();
    // One cancelled before it began never ran, and the conversation may not have it.
    let Some(run) = run.filter(|_| status != Some("cancelled")) else {
        return false;
    };
    let listed = spoken::outcome(status).is_some() || status == Some("rolled_back");
    let Some(held) = thread.runs.iter().rfind(|one| one.id == run) else {
        return true;
    };
    listed
        != matches!(
            held.status,
            RunStatus::Completed
                | RunStatus::Interrupted
                | RunStatus::Failed
                | RunStatus::RolledBack
        )
}

impl Main {
    /// The turn of the pane's thread, once the thread is there to be read.
    fn turn(&self) -> Option<Turn> {
        self.thread()?;
        let row = self.thread_row()?;
        let approval = self.approvals().next();
        let question = self.question();
        let status = if approval.is_some() {
            Activity::Approval
        } else if question.is_some() || row.state == ThreadState::NeedsInput {
            Activity::Input
        } else if row.is_running() {
            Activity::Working
        } else {
            Activity::Idle
        };
        let request = approval
            .map(|approval| approval.request.clone())
            .or_else(|| question.map(|question| question.request.clone()));
        let (run, run_status) = row.facts.run();
        Some(Turn {
            status,
            request,
            run: run.map(str::to_owned),
            run_status: run_status.map(str::to_owned),
        })
    }

    /// The threads whose conversation is on the screen.
    fn threads_shown(&self) -> Vec<Shown> {
        let mut shown: Vec<Shown> = Vec::new();
        for pane in self.panes() {
            let of_pane = self.with_pane(pane, |main| {
                let id = main.selected.clone().filter(|_| main.held().is_none())?;
                let thread = main.own_thread().filter(|thread| thread.loaded);
                Some(Shown {
                    pane,
                    id,
                    thread: thread.cloned(),
                })
            });
            if let Some(of_pane) = of_pane.flatten()
                && !shown.iter().any(|one| one.id == of_pane.id)
            {
                shown.push(of_pane);
            }
        }
        shown
    }

    /// The thread of the pane with the keyboard and its project, which a page or Settings over it
    /// leave unnamed; with what the thread is doing for a screen reader.
    fn window_title(&self, covered: bool, titled: bool) -> String {
        // While the screen is shown to others the window has the app's name alone (`appInit.tsx`).
        if self.device().on(crate::broadcast_view::ON) {
            return APP.to_owned();
        }
        let open = self.thread_id().filter(|_| !covered);
        let row = open.and_then(|id| self.view.shell.thread(id));
        let project = row.map(|row| row.project.as_str());
        let thread = row.map(|row| row.title.as_str());
        let status = row.and_then(|row| match row.shown_state() {
            ThreadState::NeedsApproval => Some("Needs approval"),
            ThreadState::NeedsInput => Some("Needs your input"),
            ThreadState::Working | ThreadState::Starting => Some("Working"),
            _ => None,
        });
        spoken::window_title(APP, project, thread, titled.then_some(status))
    }

    /// Reads out what the turn of one thread on the screen has that is new.
    fn speak_thread(&mut self, shown: &Shown, level: Level, now: Millis, tx: &mut Tx) {
        let tail =
            { self.notices.spoken.open.get(&shown.id) }.and_then(|speaker| speaker.tail(level));
        let heard = self.with_pane(shown.pane, |main| {
            let row = main.thread_row()?;
            // One that its provider's program runs takes no messages and says nothing of itself.
            if row.runs_under.is_some() {
                return None;
            }
            let turn = main.turn()?;
            let thread = main.thread()?;
            let detail = match level {
                Level::Status => Detail::default(),
                _ => detail::turn_detail(&thread.items, Some(&row.cwd), tail),
            };
            // The status alone comes from the list, which is not behind.
            let late = level != Level::Status && behind(thread, row);
            Some((turn, detail, late))
        });
        let Some((turn, detail, late)) = heard.flatten() else {
            return;
        };
        let speaker = self
            .notices
            .spoken
            .open
            .entry(shown.id.clone())
            .or_default();
        for said in speaker.hear(level, turn, &detail, late, now) {
            tx.announce(said, LiveRegion::Polite);
        }
    }

    /// Says the steps that waited long enough.
    fn speak_waiting(&mut self, now: Millis, tx: &mut Tx) {
        for speaker in self.notices.spoken.open.values_mut() {
            if let Some(step) = speaker.tick(now) {
                tx.announce(step, LiveRegion::Polite);
            }
        }
    }

    /// Says what has happened since the last look.
    fn speak(&mut self, now: Millis, tx: &mut Tx) {
        let covered = self.settings_page().is_some() || self.page().is_some();
        let level = self.device().value(ANNOUNCEMENTS);
        let looked = Looked {
            shell: Arc::clone(&self.view.shell),
            shown: if covered {
                Vec::new()
            } else {
                self.threads_shown()
            },
            open: self.thread_id().map(str::to_owned),
            covered,
            live: matches!(self.view.connection, Connection::Connected { .. })
                && self.view.shell.loaded,
            level: Level::of(level.as_str().unwrap_or_default()),
            titled: self.device().on(TITLED),
        };
        let before = self.notices.spoken.looked.as_ref();
        if before.is_some_and(|before| before.is(&looked)) {
            self.speak_waiting(now, tx);
            return;
        }
        let title = self.window_title(looked.covered, looked.titled);
        if title != self.notices.spoken.title {
            tx.set_title(title.clone());
            self.notices.spoken.title = title;
        }
        // What left the screen is new again when it comes back.
        self.notices
            .spoken
            .open
            .retain(|id, _| looked.shown.iter().any(|shown| shown.id == *id));
        for shown in &looked.shown {
            self.speak_thread(shown, looked.level, now, tx);
        }
        self.speak_waiting(now, tx);
        if looked.live {
            let threads = alerts::spoken(&looked.shell.threads, now);
            let on_screen: Vec<&str> = looked.shown.iter().map(|one| one.id.as_str()).collect();
            let (memory, said) = spoken::others(&self.notices.spoken.others, &threads, &on_screen);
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
        let due = main.notices.spoken.open.values().filter_map(Speaker::due);
        if let Some(due) = due.min() {
            tx.wake_at_unix_key(WAKE, due);
        }
    }
}
