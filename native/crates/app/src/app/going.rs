//! From one thread or page to another, back and forward.

use serde_json::json;
use talia_native_client::Call;
use talia_native_client::tabs::Content;

use super::notices::Notice;
use super::pages::Page;
use super::*;

/// Where the user has been.
#[derive(Clone, Debug)]
pub(super) enum Place {
    Thread(String),
    /// With what was chosen on it.
    Page(Page, Content),
}

impl Place {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Thread(one), Self::Thread(other)) => one == other,
            (Self::Page(one, _), Self::Page(other, _)) => one == other,
            _ => false,
        }
    }
}

impl Main {
    pub fn open_thread(&mut self, id: &str) {
        self.chose_thread();
        self.clear_picks();
        self.open_its_place();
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

    /// In a terminal's pane: that of its thread's conversation, where another thread is opened.
    pub(super) fn other_talk(&self) -> Option<PaneId> {
        self.pane_of(&self.held()?.thread)
    }

    /// Runs what takes the user somewhere else: the way back leads to where they were.
    pub(super) fn leading(&mut self, run: impl FnOnce(&mut Self)) {
        if std::mem::replace(&mut self.pages.moving, true) {
            run(self);
            return;
        }
        let left = self.front_place();
        run(self);
        self.pages.moving = false;
        if let Some(left) = left
            && !self.front_place().is_some_and(|now| now.is(&left))
        {
            self.past.push(left);
            self.ahead.clear();
        }
    }

    /// What the pane with the keyboard shows. A tab beside a conversation is on its thread too.
    fn front_place(&self) -> Option<Place> {
        self.with_pane(self.keyboard_pane(), Self::pane_place)?
    }

    fn pane_place(&self) -> Option<Place> {
        if let Some(page) = self.tab_page() {
            return Some(Place::Page(page, self.page_tab(page)?.1));
        }
        Some(Place::Thread(self.thread_id()?.to_owned()))
    }

    /// It is there to go to, and is not where the user is.
    fn leads(&self, to: &Place) -> bool {
        !self.pane_place().is_some_and(|here| here.is(to))
            && match to {
                // Threads can have been removed since.
                Place::Thread(id) => self.has_thread(id),
                Place::Page(page, _) => *page != Page::Workflows || self.workflows_on(),
            }
    }

    /// Whether there is something to go back to, or forward again.
    #[must_use]
    pub fn can_go(&self, back: bool) -> bool {
        let there = if back { &self.past } else { &self.ahead };
        there.iter().any(|place| self.leads(place))
    }

    /// To the thread or the page that was open before, or the one gone back from.
    pub fn go(&mut self, back: bool) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.go(back));
            return;
        }
        loop {
            let from = if back {
                &mut self.past
            } else {
                &mut self.ahead
            };
            let Some(place) = from.pop() else { return };
            if !self.leads(&place) {
                continue;
            }
            if let Some(left) = self.pane_place() {
                let to = if back {
                    &mut self.ahead
                } else {
                    &mut self.past
                };
                to.push(left);
            }
            self.close_page();
            let before = std::mem::replace(&mut self.pages.moving, true);
            match place {
                Place::Thread(id) => {
                    if !self.go_to_other_pane(&id) {
                        self.switch(&id);
                    }
                }
                Place::Page(page, chosen) => self.show_page_tab(page, Some(chosen)),
            }
            self.pages.moving = before;
            return;
        }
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
        self.dictation_leaves();
        // The field holds an answer: keep it with its question and take the message back.
        self.park();
        // A queued message being edited leaves the field with its thread.
        self.swap_queued_edit();
        self.leave_quotes();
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
        self.settle_requests();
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
