//! "Undo" of what was done to a thread of the list, and of a draft thrown away: what can be
//! undone now, and doing it. It stands at the foot of the sidebar, as in the web app.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::{LiveRegion, Tx};
use talia_native_client::Call;
use talia_native_client::notices::undo::{Claim, Done, LASTING, Step, plan};
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::Millis;

use super::Notice;
use crate::app::settings::Page;
use crate::app::threads::Draft;
use crate::app::threads::drafts::Discarded;
use crate::app::{App, Main};

struct Entry {
    done: Done,
    thread: String,
    steps: Vec<Step>,
    /// It was the open thread, which the undo goes back to.
    reopen: bool,
    /// What was thrown away, which is here and nowhere else: it goes when the offer does.
    kept: Option<Box<Discarded>>,
}

#[derive(Default)]
pub(super) struct Undos {
    list: Vec<Entry>,
    /// The newest action on each state of each thread that the server has not answered: an
    /// answer to an older one offers no undo.
    claims: HashMap<(Claim, String), u64>,
    last: u64,
    until: Option<Millis>,
    /// Something was added whose time has not begun.
    fresh: bool,
    /// What a screen reader is to be told.
    said: Vec<String>,
    /// What was last told of the offer.
    offered: Option<String>,
}

impl Undos {
    pub(super) fn due(&self) -> Option<Millis> {
        self.until
    }

    /// Until when it stands: of two servers' offers the one that ends last is the newest.
    fn stands(&self) -> Millis {
        if self.fresh {
            return Millis::MAX;
        }
        self.until.unwrap_or_default()
    }

    /// Tells a screen reader of a new offer, and of what was undone.
    pub(super) fn speak(&mut self, tx: &mut Tx) {
        let offered = offer(&self.list).map(|(done, count)| done.summary(count));
        if offered != self.offered {
            if let Some(summary) = &offered {
                tx.announce(format!("{summary}, Undo"), LiveRegion::Polite);
            }
            self.offered = offered;
        }
        for said in self.said.drain(..) {
            tx.announce(said, LiveRegion::Polite);
        }
    }
}

/// The newest action and how many threads it was just done to.
fn offer(list: &[Entry]) -> Option<(Done, usize)> {
    let done = list.last()?.done;
    let count = { list.iter().rev() }
        .take_while(|entry| entry.done == done)
        .count();
    Some((done, count))
}

/// An action that can be undone, until the server has answered it.
pub(crate) struct Undoable {
    token: u64,
    entry: Entry,
}

/// The entries that one press undoes: how many are still under way, and how many are undone.
struct Group {
    left: AtomicUsize,
    undone: AtomicUsize,
}

struct Undoing {
    entry: Entry,
    /// What was open when "Undo" was pressed.
    from: Option<String>,
    group: Arc<Group>,
}

impl App {
    /// The newest offer in the window, and its server, which need not be the one shown: `main` is.
    pub(crate) fn newest_undo(&self, main: &Main) -> Option<(Arc<str>, Done, usize)> {
        let offers = { self.every_screen(main) }
            .filter_map(|(server, screen)| Some((server, screen, screen.undo_offer()?)));
        let (server, _, (done, count)) =
            offers.max_by_key(|(_, screen, _)| screen.notices.undos.stands())?;
        Some((Arc::from(server), done, count))
    }

    /// Undoes the newest thread action of the window (`thread.undo`). False when there is none.
    pub(crate) fn undo_newest(&mut self) -> bool {
        let newest = self.main().and_then(|main| self.newest_undo(main));
        let Some((server, ..)) = newest else {
            return false;
        };
        { self.server_mut(&server) }.is_some_and(Main::undo_last_thread_action)
    }
}

impl Main {
    /// Before `done` is sent for the thread of `row`, which is still as it was.
    pub(crate) fn undoable(&mut self, done: Done, row: &ThreadRow, reopen: bool) -> Undoable {
        self.forget_undo(&row.id, &[done.claim()]);
        let undos = &mut self.notices.undos;
        undos.last += 1;
        let token = undos.last;
        undos.claims.insert((done.claim(), row.id.clone()), token);
        let entry = Entry {
            done,
            thread: row.id.clone(),
            steps: plan(done, row),
            reopen,
            kept: None,
        };
        Undoable { token, entry }
    }

    /// The server did it: it can be undone, unless something newer was done to the thread since.
    pub(crate) fn offer_undo(&mut self, undoable: Undoable) {
        let undos = &mut self.notices.undos;
        let claim = (undoable.entry.done.claim(), undoable.entry.thread.clone());
        if undos.claims.get(&claim) != Some(&undoable.token) {
            return;
        }
        undos.claims.remove(&claim);
        undos.list.push(undoable.entry);
        undos.fresh = true;
    }

    /// A draft of `thread` was thrown away: offers it back.
    pub(crate) fn offer_draft_back(&mut self, thread: &str, kept: Discarded) {
        self.forget_undo(thread, &[Claim::Discard]);
        let entry = Entry {
            done: Done::Discarded,
            thread: thread.to_owned(),
            steps: Vec::new(),
            reopen: false,
            kept: Some(Box::new(kept)),
        };
        let undos = &mut self.notices.undos;
        undos.list.push(entry);
        undos.fresh = true;
    }

    /// What is done to `thread` now ends these.
    pub(crate) fn forget_undo(&mut self, thread: &str, claims: &[Claim]) {
        let undos = &mut self.notices.undos;
        undos
            .claims
            .retain(|(claim, of), _| of != thread || !claims.contains(claim));
        undos
            .list
            .retain(|entry| entry.thread != thread || !claims.contains(&entry.done.claim()));
    }

    /// The new thread of that id that was thrown away and can still come back.
    pub(in crate::app) fn discarded_draft_mut(&mut self, id: &str) -> Option<&mut Draft> {
        let list = self.notices.undos.list.iter_mut();
        let mut kept = list.filter_map(|entry| entry.kept.as_deref_mut());
        kept.find_map(|one| one.new_thread_mut(id))
    }

    /// The offer, with what was thrown away, goes over to the screen that takes this one's
    /// place.
    pub(in crate::app) fn take_over_undos(&mut self, old: &mut Main) {
        self.notices.undos = std::mem::take(&mut old.notices.undos);
    }

    pub(super) fn expire_undos(&mut self, now: Millis) -> bool {
        let undos = &mut self.notices.undos;
        if std::mem::take(&mut undos.fresh) {
            undos.until = Some(now + LASTING);
            return true;
        }
        if undos.until.is_some_and(|until| until <= now) {
            undos.until = None;
            undos.list.clear();
            return true;
        }
        false
    }

    /// What "Undo" would undo now.
    #[must_use]
    pub fn undo_offer(&self) -> Option<(Done, usize)> {
        offer(&self.notices.undos.list)
    }

    /// Undoes this server's newest thread action, with those of its kind just before it. False when
    /// there is none.
    pub fn undo_last_thread_action(&mut self) -> bool {
        let Some((_, count)) = self.undo_offer() else {
            return false;
        };
        let list = &mut self.notices.undos.list;
        let group = list.split_off(list.len() - count);
        let shared = Arc::new(Group {
            left: AtomicUsize::new(count),
            undone: AtomicUsize::new(0),
        });
        let from = self.thread_id().map(str::to_owned);
        for entry in group {
            self.undo_step(Undoing {
                entry,
                from: from.clone(),
                group: Arc::clone(&shared),
            });
        }
        true
    }

    fn undo_step(&mut self, mut undoing: Undoing) {
        if let Some(kept) = undoing.entry.kept.take() {
            let refused = self.take_back_draft(kept).err();
            let done = refused.is_none();
            if let Some((why, kept)) = refused {
                self.notify(Notice::error(undoing.entry.done.failed()).text(why));
                // It is still the only place of those words: offered again.
                self.offer_draft_back(&undoing.entry.thread, *kept);
            }
            self.undid(&undoing, done);
            return;
        }
        if undoing.entry.steps.is_empty() {
            self.undid(&undoing, true);
            return;
        }
        let step = undoing.entry.steps.remove(0);
        let id = self.new_id("command");
        let command = step.command(&id, &undoing.entry.thread);
        self.call(Call::command(command), move |main, answer| match answer {
            Err(refusal) if !step.expired(&refusal.text) => {
                let notice = Notice::error(undoing.entry.done.failed());
                main.notify(notice.text(refusal.text));
                main.undid(&undoing, false);
            }
            _ => main.undo_step(undoing),
        });
    }

    fn undid(&mut self, undoing: &Undoing, done: bool) {
        let entry = &undoing.entry;
        if done {
            undoing.group.undone.fetch_add(1, Ordering::Relaxed);
            if entry.done == Done::Archived {
                if self.settings_page() == Some(Page::Archived) {
                    self.load_archive();
                }
                // Unless the user has gone elsewhere since.
                if entry.reopen && self.thread_id() == undoing.from.as_deref() {
                    self.open_thread(&entry.thread);
                }
            }
        }
        if undoing.group.left.fetch_sub(1, Ordering::Relaxed) == 1 {
            let undone = undoing.group.undone.load(Ordering::Relaxed);
            if undone > 0 {
                self.notices.undos.said.push(entry.done.undone(undone));
            }
        }
    }
}
