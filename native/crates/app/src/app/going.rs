//! From one thread or page to another, back and forward. The places are of every server: the web
//! app has one history for its page, whatever server a thread is of.

use std::cell::RefCell;
use std::rc::Rc;

use rune::Tx;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::tabs::Content;

use super::beside::Ask;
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

/// Where the user has been, in one row for the window: each place with its server. The window and
/// every server's screen hold the same one.
#[derive(Clone, Default)]
pub(super) struct Trail(Rc<RefCell<Visited>>);

#[derive(Default)]
struct Visited {
    past: Vec<(String, Place)>,
    ahead: Vec<(String, Place)>,
}

impl Visited {
    fn side(&mut self, back: bool) -> &mut Vec<(String, Place)> {
        if back {
            &mut self.past
        } else {
            &mut self.ahead
        }
    }
}

impl Trail {
    /// The user has gone on from this place: there is no way forward any more.
    fn left(&self, server: &str, place: Place) {
        let mut visited = self.0.borrow_mut();
        visited.past.push((server.to_owned(), place));
        visited.ahead.clear();
    }

    /// Keeps a place to go to, back or forward.
    fn keep(&self, back: bool, server: &str, place: Place) {
        let mut visited = self.0.borrow_mut();
        visited.side(back).push((server.to_owned(), place));
    }

    /// The next place that way, which stays there.
    fn next(&self, back: bool) -> Option<(String, Place)> {
        self.0.borrow_mut().side(back).last().cloned()
    }

    fn drop_next(&self, back: bool) {
        self.0.borrow_mut().side(back).pop();
    }

    fn any(&self, back: bool, run: impl FnMut((&str, &Place)) -> bool) -> bool {
        let mut visited = self.0.borrow_mut();
        let places = visited.side(back).iter();
        places.map(|(server, place)| (&**server, place)).any(run)
    }

    /// The last thread of this server that was left and is still there.
    pub(super) fn last_thread(&self, server: &str, there: impl Fn(&str) -> bool) -> Option<String> {
        let visited = self.0.borrow();
        visited.past.iter().rev().find_map(|one| match one {
            (of, Place::Thread(id)) if of == server && there(id) => Some(id.clone()),
            _ => None,
        })
    }

    /// The server was removed: none of its places is gone to again.
    pub(super) fn forget(&self, server: &str) {
        let mut visited = self.0.borrow_mut();
        visited.past.retain(|(of, _)| of != server);
        visited.ahead.retain(|(of, _)| of != server);
    }
}

impl Place {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Thread(one), Self::Thread(other)) => one == other,
            (Self::Page(one, of), Self::Page(other, by)) => {
                one == other && of.thread() == by.thread()
            }
            _ => false,
        }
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

    /// Runs what takes the user somewhere else: the way back leads to where they were.
    pub(super) fn leading(&mut self, run: impl FnOnce(&mut Self)) {
        if std::mem::replace(&mut self.pages.moving, true) {
            run(self);
            return;
        }
        let left = self.front_place();
        run(self);
        self.pages.moving = false;
        // What changes on a server without the keyboard is not where the user was.
        if !self.aside
            && !self.beside.behind
            && let Some(left) = left
            && !self.front_place().is_some_and(|now| now.is(&left))
        {
            self.trail.left(&self.machine, left);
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
        !self.pane_place().is_some_and(|here| here.is(to)) && self.has_place(to)
    }

    /// Threads can have been removed since.
    fn has_place(&self, place: &Place) -> bool {
        match place {
            Place::Thread(id) => self.has_thread(id),
            Place::Page(page, _) => *page != Page::Workflows || self.workflows_on(),
        }
    }

    /// Whether there is something to go back to, or forward again. A place of another server is
    /// looked for when that server is shown.
    #[must_use]
    pub fn can_go(&self, back: bool) -> bool {
        self.trail.any(back, |(server, place)| {
            server != self.machine || self.leads(place)
        })
    }

    /// To the thread or the page that was open before, or the one gone back from. For one of
    /// another server the window is asked.
    pub fn go(&mut self, back: bool) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.go(back));
            return;
        }
        while let Some((server, place)) = self.trail.next(back) {
            if server != self.machine {
                self.ask_window(Ask::Travel { back });
                return;
            }
            self.trail.drop_next(back);
            if !self.leads(&place) {
                continue;
            }
            if let Some(left) = self.pane_place() {
                self.trail.keep(!back, &self.machine, left);
            }
            self.come_to(place);
            return;
        }
    }

    /// Shows a place gone back or forward to, which leaves none behind.
    fn come_to(&mut self, place: Place) {
        if let Some(pane) = self.other_talk() {
            self.in_pane(pane, |main| main.come_to(place));
            return;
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

impl App {
    /// Shows another server because the user goes to something there.
    pub(crate) fn go_to_machine(&mut self, server: &str, tx: &mut Tx) {
        self.leave_settings_for();
        self.leave_for(server);
        self.switch_machine(server, tx);
    }

    /// The user goes on to another server: what was on the screen here is where they were.
    pub(crate) fn leave_for(&mut self, server: &str) {
        if self.machines.current.as_deref() != Some(server)
            && let Some(main) = self.main()
            && let Some(left) = main.front_place()
        {
            main.trail.left(&main.machine, left);
        }
    }

    /// Back or forward to a place of another server.
    pub(super) fn travel(&mut self, back: bool, tx: &mut Tx) {
        let trail = self.window.trail.clone();
        let Some(main) = self.main() else {
            return;
        };
        let (from, here) = (main.machine.clone(), main.front_place());
        while let Some((server, place)) = trail.next(back) {
            if server == from {
                // The ones of other servers before it led nowhere.
                if let Some(main) = self.main_mut() {
                    main.go(back);
                }
                return;
            }
            trail.drop_next(back);
            let there = self.machines.parked(&server);
            if !there.is_some_and(|there| there.has_place(&place)) {
                continue;
            }
            if let Some(here) = here {
                trail.keep(!back, &from, here);
            }
            self.show_there(&server, Some(tx), |main| main.come_to(place));
            return;
        }
    }
}
