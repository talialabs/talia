//! "Undo" of what was done to a thread of the list, and of a draft thrown away: what can be
//! undone now, and doing it. It stands at the foot of the sidebar, as in the web app.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use rune::{LiveRegion, Tx};
use talia_native_client::notices::undo::{Claim, Done, LASTING, Step, plan};
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::Millis;

use super::Notice;
use crate::app::outbox::{Token, cancelled_on_device};
use crate::app::settings::Page;
use crate::app::threads::Draft;
use crate::app::threads::drafts::Discarded;
use crate::app::{App, Main};
use talia_native_client::places::files::File;

/// Numbers the entries of the whole window in the order in which they were offered: each server
/// keeps its own, and the newest of all of them is the one to undo.
static ORDER: AtomicU64 = AtomicU64::new(0);

fn next_order() -> u64 {
    ORDER.fetch_add(1, Ordering::Relaxed) + 1
}

struct Entry {
    order: u64,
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
    /// The newest offer has `mod+z`, also in a text field, until another key is pressed.
    claims_key: bool,
    /// What a screen reader is to be told.
    said: Vec<String>,
    /// What was last told of the offer.
    offered: Option<String>,
}

impl Undos {
    pub(super) fn due(&self) -> Option<Millis> {
        self.until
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
    /// All its steps are shown at once; the last one's place in the server's log ends that.
    shown: Token,
    sequence: Option<i64>,
}

/// An action, and how many of its entries each server has.
type Shares = (Done, Vec<(Arc<str>, usize)>);

impl Group {
    fn of(count: usize) -> Arc<Self> {
        Arc::new(Self {
            left: AtomicUsize::new(count),
            undone: AtomicUsize::new(0),
        })
    }
}

impl App {
    /// The newest action of the window, and how many of its entries each server has. The web app
    /// has one list for all servers, so one "Undo" brings back all that was done at once.
    fn newest_group(&self, main: &Main) -> Option<Shares> {
        let screens: Vec<(&str, &[Entry])> = { self.every_screen(main) }
            .map(|(server, screen)| (server, screen.notices.undos.list.as_slice()))
            .collect();
        let lists = screens.iter().filter_map(|(_, list)| list.last());
        let done = lists.max_by_key(|entry| entry.order)?.done;
        // What is older than the newest entry of another action is not of this one.
        let other = { screens.iter() }
            .filter_map(|(_, list)| list.iter().rev().find(|entry| entry.done != done))
            .map(|entry| entry.order)
            .max()
            .unwrap_or(0);
        let shares = screens.iter().filter_map(|(server, list)| {
            let count = { list.iter().rev() }
                .take_while(|entry| entry.done == done && entry.order > other)
                .count();
            (count > 0).then(|| (Arc::from(*server), count))
        });
        Some((done, shares.collect()))
    }

    /// What "Undo" would undo now, on whichever servers it was done. `main`: the shown screen.
    pub(crate) fn newest_undo(&self, main: &Main) -> Option<(Done, usize)> {
        let (done, shares) = self.newest_group(main)?;
        Some((done, shares.iter().map(|(_, count)| count).sum()))
    }

    /// Undoes the newest thread action of the window (`thread.undo`). False when there is none.
    pub(crate) fn undo_newest(&mut self) -> bool {
        let newest = self.main().and_then(|main| self.newest_group(main));
        let Some((_, shares)) = newest else {
            return false;
        };
        let group = Group::of(shares.iter().map(|(_, count)| count).sum());
        for (server, count) in shares {
            if let Some(main) = self.server_mut(&server) {
                main.undo_entries(count, &group);
            }
        }
        true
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
            order: 0,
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
        let mut entry = undoable.entry;
        entry.order = next_order();
        undos.list.push(entry);
        undos.fresh = true;
        undos.claims_key = true;
    }

    /// A draft of `thread` was thrown away: offers it back.
    pub(crate) fn offer_draft_back(&mut self, thread: &str, kept: Discarded) {
        self.forget_undo(thread, &[Claim::Discard]);
        let entry = Entry {
            order: next_order(),
            done: Done::Discarded,
            thread: thread.to_owned(),
            steps: Vec::new(),
            reopen: false,
            kept: Some(Box::new(kept)),
        };
        let undos = &mut self.notices.undos;
        undos.list.push(entry);
        undos.fresh = true;
        undos.claims_key = true;
    }

    /// What is done to `thread` now ends these.
    pub(crate) fn forget_undo(&mut self, thread: &str, claims: &[Claim]) {
        let undos = &mut self.notices.undos;
        undos
            .claims
            .retain(|(claim, of), _| of != thread || !claims.contains(claim));
        let gone: Vec<Entry> = undos
            .list
            .extract_if(.., |entry| {
                entry.thread == thread && claims.contains(&entry.done.claim())
            })
            .collect();
        self.release_kept(&gone);
    }

    /// These can be undone no more: what a thrown away draft held is thrown away for good.
    fn release_kept(&mut self, gone: &[Entry]) {
        for kept in gone.iter().filter_map(|entry| entry.kept.as_deref()) {
            self.release_uploads(kept.files());
        }
    }

    /// The files of what was thrown away and can still come back.
    pub(in crate::app) fn discarded_files(&self) -> impl Iterator<Item = &File> {
        let list = self.notices.undos.list.iter();
        list.filter_map(|entry| entry.kept.as_deref())
            .flat_map(Discarded::files)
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

    /// Whether what is offered here still has `mod+z` wherever the keyboard is
    /// (`threadUndoClaimsShortcut`).
    pub(in crate::app) fn undo_claims_key(&self) -> bool {
        let undos = &self.notices.undos;
        undos.claims_key && !undos.list.is_empty()
    }

    /// Another key was pressed: `mod+z` is the text field's again.
    pub(in crate::app) fn release_undo_key(&mut self) {
        self.notices.undos.claims_key = false;
    }

    /// Something was just offered here.
    pub(super) fn undo_is_fresh(&self) -> bool {
        self.notices.undos.fresh
    }

    /// The web app has one time for its one list: an offer on another server starts it again
    /// for what stands here.
    pub(super) fn restart_undos(&mut self) {
        let undos = &mut self.notices.undos;
        undos.fresh |= !undos.list.is_empty();
    }

    pub(super) fn expire_undos(&mut self, now: Millis) -> bool {
        let undos = &mut self.notices.undos;
        if std::mem::take(&mut undos.fresh) {
            undos.until = Some(now + LASTING);
            return true;
        }
        if undos.until.is_some_and(|until| until <= now) {
            undos.until = None;
            let gone = std::mem::take(&mut undos.list);
            self.release_kept(&gone);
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
        self.undo_entries(count, &Group::of(count));
        true
    }

    /// Undoes this server's newest `count` entries, which are part of `group`.
    fn undo_entries(&mut self, count: usize, group: &Arc<Group>) {
        let list = &mut self.notices.undos.list;
        let entries = list.split_off(list.len().saturating_sub(count));
        let from = self.thread_id().map(str::to_owned);
        self.gather();
        for entry in entries {
            let steps = entry.steps.iter();
            let steps: Vec<_> = steps.map(|step| step.command("", &entry.thread)).collect();
            let shown = self.foresee(&entry.thread, &steps);
            self.undo_step(Undoing {
                entry,
                from: from.clone(),
                group: Arc::clone(group),
                shown,
                sequence: None,
            });
        }
        self.part_together();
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
        self.triage(command, move |main, answer| match answer {
            Err(refusal) if !step.expired(&refusal.text) => {
                let notice = Notice::error(undoing.entry.done.failed());
                main.notify(notice.text(refusal.text));
                main.undid(&undoing, false);
            }
            answer => {
                if let Ok(answer) = answer {
                    undoing.sequence = undoing.sequence.max(answer["sequence"].as_i64());
                    if cancelled_on_device(&answer) {
                        main.restore_after_cancel(&mut undoing);
                    }
                }
                main.undo_step(undoing);
            }
        });
    }

    /// The settle never left this computer, so there is nothing of it to take back: only a
    /// snooze that was waiting too, and went with it, is asked for again
    /// (`restoresAfterDeviceCancel`).
    fn restore_after_cancel(&self, undoing: &mut Undoing) {
        let row = self.listed(&undoing.entry.thread);
        let held = row.and_then(|row| row.snoozed_until());
        let steps = &mut undoing.entry.steps;
        steps.retain(|step| matches!(step, Step::Snooze(at) if held != Some(at.as_str())));
    }

    fn undid(&mut self, undoing: &Undoing, done: bool) {
        let entry = &undoing.entry;
        if done {
            self.foreseen(undoing.shown, undoing.sequence);
            undoing.group.undone.fetch_add(1, Ordering::Relaxed);
            if entry.done == Done::Archived {
                if self.own_settings_page() == Some(Page::Archived) {
                    self.load_archive();
                }
                // Unless the user has gone elsewhere since.
                if entry.reopen && self.thread_id() == undoing.from.as_deref() {
                    self.open_thread(&entry.thread);
                }
            }
        } else {
            self.not_foreseen(undoing.shown);
        }
        if undoing.group.left.fetch_sub(1, Ordering::Relaxed) == 1 {
            let undone = undoing.group.undone.load(Ordering::Relaxed);
            if undone > 0 {
                self.notices.undos.said.push(entry.done.undone(undone));
            }
        }
    }
}

impl App {
    /// Another key, or a paste: `mod+z` is the text field's again, on every server's screen.
    pub(crate) fn release_undo_keys(&mut self) {
        if let Some(main) = self.main_mut() {
            main.release_undo_key();
        }
        self.machines
            .every_parked()
            .for_each(Main::release_undo_key);
    }
}
