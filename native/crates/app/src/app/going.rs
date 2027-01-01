//! From one thread to another, and the threads that were left, by which a page is left again.

use std::cell::RefCell;
use std::rc::Rc;

use rune::Tx;
use serde_json::json;
use talia_native_client::Call;

use super::notices::Notice;
use super::*;

/// The threads that were left, each once and with its server, the last one last. The window and
/// every server's screen hold the same list.
#[derive(Clone, Default)]
pub(super) struct Trail(Rc<RefCell<Vec<(String, String)>>>);

impl Trail {
    /// The user has gone on from this thread.
    fn left(&self, server: &str, thread: String) {
        let mut left = self.0.borrow_mut();
        left.retain(|(of, id)| of != server || *id != thread);
        left.push((server.to_owned(), thread));
    }

    /// The last thread of this server that was left and is still there.
    pub(super) fn last_thread(&self, server: &str, there: impl Fn(&str) -> bool) -> Option<String> {
        let left = self.0.borrow();
        let mut threads = { left.iter().rev() }.filter(|(of, _)| of == server);
        threads.find(|(_, id)| there(id)).map(|(_, id)| id.clone())
    }

    /// The server was removed.
    pub(super) fn forget(&self, server: &str) {
        self.0.borrow_mut().retain(|(of, _)| of != server);
    }
}

impl Main {
    pub fn open_thread(&mut self, id: &str) {
        self.chose_thread(id);
        self.clear_picks();
        // A side chat is shown beside its thread, as a tab of its panel.
        if let Some(parent) = self.side_parent(id) {
            self.open_thread(&parent);
            self.open_side_chat(id);
            return;
        }
        self.open_alone(id);
    }

    /// The other side of a fork's line. One that is not in the list is archived, and opens, or
    /// was deleted: that one is said to be gone, as in the web app.
    pub fn open_forked(&mut self, id: &str) {
        let shell = &self.view.shell;
        let there =
            !shell.loaded || shell.copied || shell.thread(id).is_some() || self.may_be_left_out(id);
        if there {
            self.open_thread(id);
            return;
        }
        let from = self.selected.clone();
        let id = id.to_owned();
        let asked = json!({"threadIds": [&id]});
        let call = Call::read("orchestration.getThreadLinkMetadata", asked);
        self.call(call, move |main, answer| {
            // The user has gone elsewhere since.
            if main.selected != from {
                return;
            }
            match answer {
                Ok(found) if found.get(&id).is_none() => {
                    main.notify(Notice::info("This thread is no longer available"));
                }
                _ => main.open_thread(&id),
            }
        });
    }

    /// Opens `id` in the main view, whatever it is.
    pub(crate) fn open_alone(&mut self, id: &str) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.open_alone(id));
            return;
        }
        self.close_page();
        if self.selected.as_deref() == Some(id) {
            self.leading(|main| main.show_tab_of(id));
            return;
        }
        self.actions_open = false;
        self.action_form = None;
        self.leading(|main| {
            if !main.go_to_other_pane(id) {
                main.switch(id);
            }
        });
    }

    /// In a pane with a window of a thread, such as the side panel: the one with its conversation,
    /// where another thread is opened.
    pub(super) fn other_talk(&self) -> Option<PaneId> {
        let thread = self.panel_thread()?;
        let own = |pane: &PaneId| *pane != self.pane();
        let side = || {
            let side = self.layout()?.side_of(&thread)?;
            self.pane_at(&side.id)
        };
        let held = self.held().is_some() || self.is_side_pane();
        self.pane_of(&thread.thread)
            .filter(|_| held)
            .or_else(side)
            .filter(own)
    }

    /// Runs what takes the user somewhere else, and notes the thread that they leave.
    pub(super) fn leading(&mut self, run: impl FnOnce(&mut Self)) {
        if std::mem::replace(&mut self.pages.moving, true) {
            run(self);
            return;
        }
        let left = self.front_thread();
        run(self);
        self.pages.moving = false;
        // What changes on a server without the keyboard is not where the user was.
        if !self.aside
            && !self.beside.behind
            && let Some(left) = left
            && self.front_thread().as_ref() != Some(&left)
        {
            self.trail.left(&self.machine, left);
        }
    }

    /// The thread of the pane with the keyboard. A tab beside a conversation is on it too, a page
    /// is not.
    fn front_thread(&self) -> Option<String> {
        self.with_pane(self.keyboard_pane(), |main| {
            let on_page = main.tab_page().is_some();
            main.thread_id().filter(|_| !on_page).map(str::to_owned)
        })?
    }

    /// Listed, or being written.
    pub(super) fn has_thread(&self, id: &str) -> bool {
        self.view.shell.thread(id).is_some() || self.threads.row(id).is_some()
    }

    /// "Open draft" of a message over the window, which can outlive the draft. A thread that is
    /// in no list takes no words: nothing would lead to them.
    pub(super) fn open_draft(&mut self, id: &str) {
        if self.has_thread(id) {
            self.open_thread(id);
        } else {
            self.say(None, "The draft was discarded.");
        }
    }

    /// Leaves the open thread; what was being written stays with it.
    pub(super) fn put_away(&mut self) {
        // Also of a pane that closes, whose card says nothing more.
        self.close_lineage_actions();
        self.dictation_leaves();
        // The field holds an answer: keep it with its question and take the message back.
        self.park();
        // A queued message being edited leaves the field with its thread.
        self.swap_queued_edit();
        self.leave_quotes();
        // The tab may show another thread at once, and its field is then never left.
        if self.title_rename().map(|one| &one.thread) == self.selected.as_ref() {
            self.commit_title_rename();
        }
        self.leave_background_work();
        self.leave_native_work();
        self.leave_pill();
        let draft = self.draft_words();
        let old = self.selected.take();
        self.leave_keys(old.as_deref());
        if let Some(confirm) = &self.rewind.confirm
            && Some(&confirm.thread) == old.as_ref()
        {
            self.rewind.confirm = None;
        }
        if let Some(old) = old
            && !draft.is_empty()
        {
            self.drafts.insert(old, draft);
        }
        self.set_draft_words("");
        self.notice = None;
        self.open.clear();
        self.cards.clear();
        self.secrets.clear();
        self.mcp.leave();
        self.handoff_cards.clear();
        self.link_cards.clear();
        self.turns.plan_menu = None;
        self.advance_at = None;
        self.followed.clear();
        if self.is_front() {
            self.threads.menu = None;
        }
    }

    pub(super) fn switch(&mut self, id: &str) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.switch(id));
            return;
        }
        self.bring(id, Self::show_tab_of);
    }

    /// The thread is the pane's, behind the new tab that it shows.
    pub(super) fn bring_behind(&mut self, id: &str) {
        self.bring(id, |_, _| ());
    }

    fn bring(&mut self, id: &str, show: impl FnOnce(&mut Self, &str)) {
        self.put_away();
        let kept = self.drafts.remove(id).unwrap_or_default();
        self.set_draft_words(&kept);
        // What may have arrived is said again for as long as its words are here.
        let no_files = self.attached_files().get(id).is_none_or(Vec::is_empty);
        if kept.is_empty() && no_files && self.field.pictures.get(id).is_none_or(Vec::is_empty) {
            self.doubts.remove(id);
        }
        self.settle_said_beside(id);
        self.notice = self.field_says(id);
        self.selected = Some(id.to_owned());
        // Another thread's list starts closed.
        self.turns.task_line_open = None;
        self.swap_queued_edit();
        self.follow_queued_edit(None);
        self.settle_requests();
        // One that was loaded ahead is drawn at once: its pictures are asked for as its own.
        self.load_pictures();
        self.refold();
        show(self, id);
        if self.is_front() {
            self.act(Action::Open(self.streamed_thread(id)));
            self.disarm_pulls();
        }
        self.tell_followed();
        self.watch_setup();
        self.load_shown_pull();
    }
}

impl App {
    /// Shows another server because the user goes to something there.
    pub(crate) fn go_to_machine(&mut self, server: &str, tx: &mut Tx) {
        self.leave_settings_for();
        self.leave_for(server);
        self.switch_machine(server, tx);
    }

    /// The user goes on to another server: the thread on the screen here is left.
    pub(crate) fn leave_for(&mut self, server: &str) {
        if self.machines.current.as_deref() != Some(server)
            && let Some(main) = self.main()
            && let Some(left) = main.front_thread()
        {
            main.trail.left(&main.machine, left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Trail;

    #[test]
    fn a_removed_server_takes_the_threads_that_were_left_with_it() {
        let trail = Trail::default();
        trail.left("a", "one".to_owned());
        trail.left("b", "two".to_owned());
        trail.forget("b");
        assert_eq!(trail.last_thread("b", |_| true), None);
        assert_eq!(trail.last_thread("a", |_| true).as_deref(), Some("one"));
    }
}
