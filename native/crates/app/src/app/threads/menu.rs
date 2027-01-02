//! The menu of a thread's row and what its entries do (`useThreadActionMenu`,
//! `useThreadActions`). Deleting is apart.

use crate::app::notices::{Notice, Undoable};
use std::sync::Arc;

use rune::{PointerPress, TextEdit, Tx};
use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::notices::undo::{Claim, Done};
use talia_native_client::shell::order::{Step, Told};
use talia_native_client::shell::{Section, ShellView, ThreadRow};
use talia_native_client::threads::actions::{self, Offers, RowAction};
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::tidy::Pick;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal};

use crate::app::{App, Main};

/// The menu of a row while it is open.
pub struct RowMenu {
    thread: String,
    at: PointerPress,
    /// The times "Snooze" offers, as of when the menu opened.
    pub presets: Vec<Preset>,
    /// The entry whose list is open beside the menu.
    pub open: Option<Submenu>,
    /// The times alone, as the clock button of a row opens them.
    pub only_times: bool,
    /// Of a row the search found: for that thread alone, and without "Rename".
    pub found: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submenu {
    Snooze,
    Copy,
    /// What moves it to another project or into a group.
    Organize,
    /// The groups that several selected threads can join.
    Group,
}

/// What of a thread is put on the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    Link,
    ThreadId,
    Branch,
    Path,
}

/// The title of a thread while it is being written over in the list.
pub struct Rename {
    pub thread: String,
    pub text: TextEdit,
    original: String,
}

impl Main {
    pub(in crate::app) fn listed(&self, id: &str) -> Option<&Arc<ThreadRow>> {
        self.view.shell.threads.iter().find(|row| row.id == id)
    }

    pub fn open_row_menu(&mut self, thread: &str, at: PointerPress, now: Millis) {
        self.threads.menu = None;
        self.close_menu();
        self.close_tab_menu();
        // One that is still being started has no menu: nothing in it could be done yet.
        if self.listed(thread).is_none() {
            return;
        }
        self.threads.row_menu = Some(RowMenu {
            thread: thread.to_owned(),
            at,
            presets: snooze::presets(self.server_config().value(), now),
            open: None,
            only_times: false,
            found: false,
        });
    }

    /// [`Main::open_row_menu`] on a row that the search found.
    pub fn open_found_menu(&mut self, thread: &str, at: PointerPress, now: Millis) {
        self.open_row_menu(thread, at, now);
        if let Some(menu) = &mut self.threads.row_menu {
            menu.found = true;
        }
    }

    pub fn open_snooze_menu(&mut self, thread: &str, at: (f32, f32), now: Millis) {
        let at = PointerPress { x: at.0, y: at.1 };
        self.open_row_menu(thread, at, now);
        if let Some(menu) = &mut self.threads.row_menu {
            menu.only_times = true;
        }
    }

    pub fn show_submenu(&mut self, which: Submenu, open: bool) {
        if let Some(menu) = &mut self.threads.row_menu {
            if open {
                menu.open = Some(which);
            } else if menu.open == Some(which) {
                menu.open = None;
            }
        }
    }

    /// What the menu of a row can offer here.
    #[must_use]
    pub fn offers(&self) -> Offers {
        let capabilities = &self.server_config().value()["environment"]["capabilities"];
        Offers {
            titles: capabilities["threadTitleRegeneration"].as_bool() == Some(true),
            links: !self.origin.is_empty(),
        }
    }

    /// What an entry that copies puts on the clipboard.
    pub fn copied(&mut self, thread: &str, what: Copied) -> Option<String> {
        self.close_row_menu();
        let row = self.listed(thread)?;
        let text = match what {
            Copied::Link => Some(actions::thread_link(
                &self.origin,
                &self.quotes.environment,
                thread,
            )),
            Copied::ThreadId => Some(thread.to_owned()),
            Copied::Branch => row.branch.clone(),
            Copied::Path => Some(row.cwd.clone()).filter(|path| !path.is_empty()),
        };
        if text.is_none() && what == Copied::Path {
            let notice = Notice::error("Path unavailable");
            self.notify(notice.text("This thread does not have a workspace path to copy."));
        }
        text
    }

    pub fn close_row_menu(&mut self) {
        self.threads.row_menu = None;
        self.close_title_menu();
        // Whether this session may change anything.
        self.ask_what_is_allowed();
        self.close_tab_menu();
    }

    /// The row whose menu is open, where, and the menu.
    #[must_use]
    pub fn row_menu(&self) -> Option<(&ThreadRow, PointerPress, &RowMenu)> {
        let menu = self.threads.row_menu.as_ref()?;
        Some((self.listed(&menu.thread)?, menu.at, menu))
    }

    /// The button of the line under a put-away conversation. It takes no second press while the
    /// first is under way.
    pub(crate) fn press_put_away(&mut self, thread: &str, action: RowAction) {
        if self.is_press_under_way(thread, action) || self.listed(thread).is_none() {
            return;
        }
        // First: an answer that needs no server comes at once.
        self.threads.bringing_back.push((thread.to_owned(), action));
        self.row_action(thread, action);
    }

    #[must_use]
    pub(crate) fn is_press_under_way(&self, thread: &str, action: RowAction) -> bool {
        let mut under_way = self.threads.bringing_back.iter();
        under_way.any(|(one, does)| one == thread && *does == action)
    }

    /// Whether the user has dismissed this wake, though the server may not have said so yet.
    #[must_use]
    pub(crate) fn is_dismissed(&self, row: &ThreadRow) -> bool {
        self.threads.dismissed.get(&row.id) == Some(&row.marks.updated)
    }

    /// An entry of the menu, or its key.
    pub fn row_action(&mut self, thread: &str, action: RowAction) {
        self.own_input();
        self.threads.row_menu = None;
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        if action == RowAction::Rename {
            self.start_rename(&row);
            return;
        }
        if action == RowAction::Delete {
            self.ask_delete(&row);
            return;
        }
        if action == RowAction::RegenerateTitle {
            self.regenerate_title(thread);
            return;
        }
        if action == RowAction::Archive && self.device().on("confirmThreadArchive") {
            self.ask_archive(row);
            return;
        }
        // Several at once are asked about before the first of them.
        if action == RowAction::Unpin
            && !self.sends_together()
            && self.device().on("confirmThreadUnpin")
        {
            self.ask_unpin(row, None);
            return;
        }
        let command = self.new_id("command");
        let payload = match action {
            RowAction::Pin => Some(self.pin_on_top(&command, thread)),
            _ => action.command(&command, thread),
        };
        let Some(payload) = payload else {
            return;
        };
        if action == RowAction::MarkUnread {
            self.show_unseen(thread);
            if let Some(pane) = self.pane_of(thread) {
                self.in_pane(pane, |main| main.visits.mark_unread(thread));
            }
        }
        self.send_row_action(&row, action, payload, true, |_, _| {});
    }

    /// Pins the thread above all others (`pinThread` without a key).
    fn pin_on_top(&self, command: &str, thread: &str) -> Value {
        match self.key_above_pins(thread) {
            Some(key) => actions::pin_at(command, thread, &key),
            None => actions::pin(command, thread),
        }
    }

    /// Tells the server one step of a drop. What the row's menu does too is done as from there, so
    /// that it can be undone and an open thread that is settled gives way; nothing is asked first.
    /// `then` hears whether the server took it.
    pub(in crate::app) fn send_drop_step(
        &mut self,
        step: &Step,
        then: impl FnOnce(&mut Self, bool) + 'static,
    ) {
        let action = match &step.told {
            Told::Unpin => Some(RowAction::Unpin),
            Told::Settle => Some(RowAction::Settle),
            Told::Unsettle => Some(RowAction::Unsettle),
            Told::Unsnooze => Some(RowAction::Wake),
            Told::Pin(_) | Told::PinTop => Some(RowAction::Pin),
            Told::PinnedKey(_) | Told::ActiveKey(_) | Told::Group(_) => None,
        };
        let command = self.new_id("command");
        let row = self.listed(&step.thread).map(Arc::clone);
        if let Some((action, row)) = action.zip(row) {
            let payload = match &step.told {
                Told::PinTop => self.pin_on_top(&command, &step.thread),
                _ => step.command(&command),
            };
            // The list stands as the drop leaves it already (`drag.rs`).
            self.send_row_action(&row, action, payload, false, then);
            return;
        }
        if matches!(step.told, Told::PinnedKey(_)) {
            self.forget_undo(&step.thread, &[Claim::Pin]);
        }
        let failed = step.failed();
        self.call(
            Call::command(step.command(&command)),
            move |main, answer| {
                let taken = answer.is_ok();
                if let Err(refusal) = answer {
                    main.notify(Notice::error(failed).text(refusal.text));
                }
                then(main, taken);
            },
        );
    }

    /// Archives a thread the user has said yes to.
    pub(in crate::app) fn archive_asked(&mut self, thread: &str) {
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        let command = self.new_id("command");
        if let Some(payload) = RowAction::Archive.command(&command, thread) {
            self.send_row_action(&row, RowAction::Archive, payload, true, |_, _| {});
        }
    }

    /// Unpins a thread the user has said yes to.
    pub(in crate::app) fn unpin_asked(&mut self, thread: &str) {
        let listed = self.listed(thread).filter(|row| row.pinned);
        let Some(row) = listed.map(Arc::clone) else {
            return;
        };
        let command = self.new_id("command");
        if let Some(payload) = RowAction::Unpin.command(&command, thread) {
            self.send_row_action(&row, RowAction::Unpin, payload, true, |_, _| {});
        }
    }

    /// A time of the "Snooze" entry.
    pub fn snooze(&mut self, thread: &str, preset: &Preset, now: Millis) {
        self.close_row_menu();
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        let Some(until) = preset.until(now) else {
            let notice = Notice::error("Could not snooze thread");
            self.notify(notice.text("That snooze time has passed. Choose another time."));
            return;
        };
        let command = self.new_id("command");
        let payload = actions::snooze(&command, thread, &until);
        self.send_row_action(&row, RowAction::Snooze, payload, true, |_, _| {});
    }

    /// The user has read that it woke: it is told as seen, which is all the word goes by.
    pub fn dismiss_woke(&mut self, thread: &str) {
        self.threads.row_menu = None;
        let Some(row) = self.listed(thread).map(Arc::clone) else {
            return;
        };
        let command = self.new_id("command");
        let payload = actions::visit(&command, thread, &row.marks.updated, false);
        let told = row.marks.updated.clone();
        self.threads.dismissed.insert(row.id.clone(), told);
        let id = row.id.clone();
        self.call(Call::command(payload).repeatable(), move |main, answer| {
            if let Err(refusal) = answer {
                main.threads.dismissed.remove(&id);
                let why = refusal_words(&refusal);
                main.notify(Notice::error("Could not dismiss Woke").text(why));
            }
        });
    }

    /// Whether this thread is on its way out of the list from under the user, who is moved off it
    /// once the server has answered.
    pub(crate) fn departs(&self, thread: &str) -> bool {
        (self.threads.parting.as_ref()).is_some_and(|it| it.thread == thread)
    }

    /// It is being put away, and its tab closes with the server's answer.
    pub(crate) fn leaves_soon(&self, thread: &str) -> bool {
        self.departs(thread) || self.threads.parking.contains(thread)
    }

    /// `at_once`: the list shows it before the server has answered. `then` hears whether the
    /// server took it.
    fn send_row_action(
        &mut self,
        row: &Arc<ThreadRow>,
        action: RowAction,
        payload: Value,
        at_once: bool,
        then: impl FnOnce(&mut Self, bool) + 'static,
    ) {
        // Whether the open thread leaves the list. One of a server that is not shown is not open
        // in the window.
        let leaves = matches!(
            action,
            RowAction::Settle | RowAction::Snooze | RowAction::Archive
        ) && !self.aside
            && self.thread_id() == Some(row.id.as_str());
        if matches!(
            action,
            RowAction::Settle | RowAction::Snooze | RowAction::Archive
        ) {
            self.threads.parking.insert(row.id.clone());
            self.threads.stays.remove(&row.id);
        } else if matches!(
            action,
            RowAction::Unsettle | RowAction::Wake | RowAction::Pin
        ) && self.threads.parking.remove(&row.id)
        {
            // Taken back before the server had answered: nobody goes on from it.
            self.threads.stays.insert(row.id.clone());
            self.threads.parting.take_if(|it| it.thread == row.id);
        }
        if action == RowAction::Archive {
            self.threads.archiving.insert(row.id.clone());
        } else if leaves {
            // Where the user goes then is taken from the list as it still is.
            self.threads.parting = Some(Parting {
                thread: row.id.clone(),
                project: row.project_id.clone(),
                after: self.own_after(&row.id),
                list: Arc::clone(&self.view.shell),
                with: self.threads.leaving.clone(),
                batch: Vec::new(),
                looked: false,
                answered: false,
            });
        }
        let leaving = self.threads.parking.contains(&row.id);
        let (id, project) = (row.id.clone(), row.project_id.clone());
        let batch = self.sending_batch(row, action);
        let undo = self.before_row_action(row, action, leaves);
        let answered = move |main: &mut Self, answer: Result<Value, Refusal>| {
            main.threads.archiving.remove(&id);
            main.threads.parking.remove(&id);
            (main.threads.bringing_back).retain(|(one, does)| *one != id || *does != action);
            let refused = answer.err().map(|refusal| refusal.text);
            let failed = main.row_answered(batch, &id, action, refused);
            then(main, !failed);
            if failed {
                if action == RowAction::Pin {
                    main.forget_pin(&id);
                }
                main.threads.parting.take_if(|it| it.thread == id);
                if leaving {
                    main.threads.stays.remove(&id);
                }
                return;
            }
            // An archived thread has no place in the list whose change could be undone.
            if action == RowAction::Archive {
                main.forget_undo(&id, &[Claim::Settle, Claim::Snooze, Claim::Pin]);
            }
            if let Some(undo) = undo {
                main.offer_undo(undo);
            }
            if !matches!(
                action,
                RowAction::Settle | RowAction::Snooze | RowAction::Archive
            ) {
                return;
            }
            if main.threads.stays.remove(&id) {
                return;
            }
            // The app goes on from it: the next one may be of another server.
            if let Some(parting) = &mut main.threads.parting
                && parting.thread == id
            {
                parting.answered = true;
                return;
            }
            // Unless the user has gone elsewhere since. An archived one gives way to a new thread.
            main.close_thread_tab(&id, |main| {
                if leaves && action == RowAction::Archive {
                    main.new_thread_in(&project);
                }
            });
        };
        if at_once {
            self.triage_at_once(payload, answered);
        } else {
            self.triage(payload, answered);
        }
    }

    /// What `action` ends of what could be undone (`useThreadActions`), and how to undo it.
    fn before_row_action(
        &mut self,
        row: &ThreadRow,
        action: RowAction,
        open: bool,
    ) -> Option<Undoable> {
        let ends: &[Claim] = match action {
            RowAction::Pin => &[Claim::Pin, Claim::Settle, Claim::Snooze],
            RowAction::Unpin => &[Claim::Pin],
            // Settling supersedes undos that would un-settle it.
            RowAction::Settle => &[Claim::Settle, Claim::Pin, Claim::Snooze],
            RowAction::Unsettle => &[Claim::Settle],
            RowAction::Snooze | RowAction::Wake => &[Claim::Snooze],
            RowAction::Archive => &[Claim::Archive],
            _ => &[],
        };
        self.forget_undo(&row.id, ends);
        let done = match action {
            RowAction::Settle => Done::Settled,
            RowAction::Snooze => Done::Snoozed,
            RowAction::Unpin => Done::Unpinned,
            RowAction::Archive => Done::Archived,
            _ => return None,
        };
        Some(self.undoable(done, row, open && done == Done::Archived))
    }

    /// `mod+shift+s` and `mod+shift+p` on the open thread. True when the letter was one of them.
    pub fn thread_key(&mut self, typed: &str) -> bool {
        let Some(row) = self.thread_id().and_then(|id| self.listed(id)) else {
            return false;
        };
        let action = match typed {
            "s" | "S" if row.settled => RowAction::Unsettle,
            "s" | "S" => RowAction::Settle,
            "p" | "P" if row.pinned => RowAction::Unpin,
            "p" | "P" => RowAction::Pin,
            _ => return false,
        };
        let id = row.id.clone();
        self.row_action(&id, action);
        true
    }

    /// The threads the list shows after this one, from the top again after the last.
    fn own_after(&self, id: &str) -> Vec<(Option<Arc<str>>, String)> {
        let order = self.listed_order();
        let Some(at) = order.iter().position(|one| one == id) else {
            return Vec::new();
        };
        let after = order[at + 1..].iter().chain(&order[..at]);
        after.map(|one| (None, one.clone())).collect()
    }

    /// Whether the user can go on to this thread: it is in the list, and neither settled nor
    /// snoozed nor on its way there.
    fn takes_over(&self, id: &str) -> bool {
        let row = self.view.shell.thread(id);
        row.is_some_and(|row| matches!(row.section, Section::Active | Section::Working))
            && !self.threads.parking.contains(id)
            && !self.leaves_too(id)
    }

    /// The open one goes on to none of those that are put away by the same press, whichever
    /// server they are on and whichever of them is answered first.
    pub(in crate::app) fn part_with(&mut self, picks: &[Pick]) {
        if let Some(parting) = &mut self.threads.parting
            && picks.iter().any(|pick| pick.thread == parting.thread)
        {
            parting.batch = picks.to_vec();
        }
    }

    /// Does the same to each of several threads; one of them is not what is opened next.
    pub(in crate::app) fn on_leaving(&mut self, ids: &[String], act: impl Fn(&mut Self, &str)) {
        self.threads.leaving = ids.to_vec();
        self.gather();
        for id in ids {
            act(self, id);
        }
        self.part_together();
        self.threads.leaving.clear();
    }

    /// Whether this thread is the one a person looks at.
    pub(crate) fn reads_thread(&self, id: &str) -> bool {
        self.thread_id() == Some(id) && !self.covered()
    }

    fn start_rename(&mut self, row: &ThreadRow) {
        self.threads.rename = Some(Rename {
            thread: row.id.clone(),
            text: TextEdit::new(row.title.clone()),
            original: row.title.clone(),
        });
    }

    #[must_use]
    pub fn renaming(&self) -> Option<&Rename> {
        self.threads.rename.as_ref()
    }

    pub fn renaming_text(&mut self) -> Option<&mut TextEdit> {
        self.threads.rename.as_mut().map(|rename| &mut rename.text)
    }

    pub fn cancel_rename(&mut self) {
        self.threads.rename = None;
    }

    pub fn commit_rename(&mut self) {
        let Some(rename) = self.threads.rename.take() else {
            return;
        };
        self.rename_thread(rename.thread, &rename.text.text, &rename.original);
    }

    /// Gives the thread what was written over its title, from the list or from the title itself.
    pub(in crate::app) fn rename_thread(&mut self, thread: String, text: &str, original: &str) {
        let title = text.trim().to_owned();
        if title.is_empty() {
            self.notify(Notice::warning("Thread title cannot be empty"));
            return;
        }
        if title == original {
            return;
        }
        let command = self.new_id("command");
        let payload = actions::rename(&command, &thread, &title);
        self.triage_at_once(payload, |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(RowAction::Rename.failed()).text(refusal.text));
            }
        });
    }
}

/// The open thread that was told to be settled or snoozed, until the user has gone on from it
/// (`planForwardNavigation`).
pub(in crate::app) struct Parting {
    thread: String,
    project: String,
    /// Those after it in the list as it was then, the nearest first and from the top again; each
    /// with its server where that may be another.
    after: Vec<(Option<Arc<str>>, String)>,
    /// The list of its server as it was then.
    list: Arc<ShellView>,
    /// Those of its server that are put away with it.
    with: Vec<String>,
    /// Those of every server that are put away by the same press.
    batch: Vec<Pick>,
    /// The list of all servers has been looked at.
    looked: bool,
    /// The server has taken the command.
    answered: bool,
}

impl App {
    /// Before anything is heard, so that the list is still the one the press was made in: what
    /// comes after a thread that was told to leave it, over all servers.
    pub(crate) fn look_past_parting(&mut self) {
        let Some(main) = self.main_mut() else { return };
        let waiting = main.threads.parting.as_ref();
        let Some(parting) = waiting.filter(|it| !it.looked && !it.answered) else {
            return;
        };
        let (thread, list) = (parting.thread.clone(), Arc::clone(&parting.list));
        // Its row is among the settled ones already.
        let shown = std::mem::replace(&mut main.view.shell, list);
        let after = { self.main() }.and_then(|main| self.listed_after(main, &thread));
        if let Some(main) = self.main_mut() {
            main.view.shell = shown;
        }
        self.go_on_to(after);
    }

    /// Where the user goes from the open thread that was just told to leave the list.
    pub(in crate::app) fn go_on_to(&mut self, after: Option<Vec<(Arc<str>, String)>>) {
        let parting = self
            .main_mut()
            .and_then(|main| main.threads.parting.as_mut());
        let Some(parting) = parting else { return };
        parting.looked = true;
        if let Some(after) = after {
            let after = after.into_iter().map(|(server, id)| (Some(server), id));
            parting.after = after.collect();
        }
    }

    /// Goes on from an open thread that has left the list: to the next of the list of all
    /// servers, and where none is left to a new thread. True when one had to.
    pub(crate) fn go_on_from_parted(&mut self, tx: &mut Tx) -> bool {
        let front = self.shown_server().to_owned();
        let others = self.machines.every_parked_by_id();
        let others = others.map(|(id, _)| id.to_owned());
        let servers: Vec<String> = std::iter::once(front.clone()).chain(others).collect();
        let mut any = false;
        for server in servers {
            let main = self.server_mut(&server);
            let parted = main.and_then(|main| main.threads.parting.take_if(|it| it.answered));
            let Some(parting) = parted else { continue };
            any = true;
            let next = parting.after.iter().find_map(|(of, id)| {
                let of = of.as_deref().unwrap_or(&server);
                // One without the keyboard stays with its own threads.
                let goes_along =
                    of == server && parting.with.contains(id) || { parting.batch.iter() }
                        .any(|one| *one.server == *of && one.thread == *id);
                let may = (server == front || of == server) && !goes_along;
                let there = may.then(|| self.server_screen(of))??;
                there.takes_over(id).then(|| (of.to_owned(), id.clone()))
            });
            let mut elsewhere = None;
            if let Some(main) = self.server_mut(&server) {
                // With other tabs the one beside it is shown, and nothing is gone to.
                main.close_thread_tab(&parting.thread, |main| match next {
                    Some((of, id)) if of == server => main.open_thread(&id),
                    next => {
                        main.new_thread_in(&parting.project);
                        elsewhere = next;
                    }
                });
            }
            if let Some((of, id)) = elsewhere {
                self.open_there(&of, tx, |main| main.open_thread(&id));
                crate::composer::focus_shown(self, tx);
            }
        }
        any
    }
}

impl App {
    /// A name that is being typed over a thread's stays when the keyboard goes elsewhere at once.
    pub(crate) fn keep_typed_names(&mut self) {
        if let Some(main) = self.main_mut() {
            main.commit_rename();
            main.commit_title_rename();
        }
        for (_, main) in self.machines.parked_mut() {
            main.commit_rename();
            main.commit_title_rename();
        }
    }

    /// Makes the title of a row a field, of whichever server (a double press on the row, F2), and
    /// gives it the keyboard; not where the session may not change threads (`startThreadRename`).
    pub(crate) fn rename_row(&mut self, server: &str, thread: &str, tx: &mut Tx) {
        self.rename_next = None;
        let Some(main) = self.server_mut(server) else {
            return;
        };
        let renamed = main.renaming().is_some_and(|it| it.thread == thread);
        if renamed || main.session_denies_operate() {
            return;
        }
        let Some(row) = main.listed(thread).map(Arc::clone) else {
            return;
        };
        main.own_input();
        main.start_rename(&row);
        tx.focus_when_shown(crate::sidebar::RENAME, false);
    }
}
