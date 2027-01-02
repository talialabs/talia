//! What there is once for each thread on the screen. [`Main`] is read and written as if these were
//! its own fields: they are those of the pane that is worked for, which is the one with the
//! keyboard unless something says otherwise.
//!
//! - Only [`Main::in_pane`] and [`Main::with_pane`] say otherwise, and only until what they run is
//!   done. So whoever changes something for a thread asks [`Main::pane_of`] for its pane first.
//! - Which panes there are follows from the tabs: one for each pane of the layout that is shown
//!   ([`Main::sync_panes`]). Nothing else makes or closes one.
//! - An answer of the server runs in the pane that asked, whichever has the keyboard by then
//!   ([`Main::answer_in`]).

use std::cell::{Cell, RefCell};

use talia_native_client::threads::visit::Visits;
use talia_native_client::vcs::Changes;
use talia_native_parts::searched::Search;

use super::companions::Held;
use super::right::Surface;
use super::*;

/// The pane with this id, on the screen that is shown or on one that was put aside.
fn held_by<'a>(
    screen: &'a mut Screen,
    machines: &'a mut machines::State,
    id: PaneId,
) -> Option<&'a mut Pane> {
    crate::pane_view::routed();
    match screen {
        Screen::Main(main) if main.has_pane(id) => main.pane_mut(id),
        _ => { machines.every_parked() }
            .filter(|main| !main.aside)
            .find_map(|main| main.pane_mut(id)),
    }
}

/// One pane of one server, for as long as it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(u64);

pub struct Pane {
    id: PaneId,
    /// The pane of the layout it stands for; none before the first tab.
    pub(super) place: String,
    /// It is gone, and only what is being done in it still runs.
    closed: bool,
    /// The thread the user chose. The view follows a moment later.
    pub(super) selected: Option<String>,
    /// What it shows instead of a conversation; nothing is `selected` then.
    pub(super) held: Option<Held>,
    /// What it showed so when that was last asked for ([`Main::follow_turned`]).
    asked_for: Option<Held>,
    /// The file it shows, by the thread's folder and its path.
    pub(super) file: Option<(String, String)>,
    /// The file whose folders were opened in the tree beside it.
    pub(super) revealed: Option<String>,
    /// Too narrow for both: the file the tree is shown in place of.
    pub(crate) browsing: Option<String>,
    /// It was last drawn too narrow for a file and the tree beside it.
    pub(crate) one_at_a_time: Cell<bool>,
    /// The file that was last drawn, whether the tree was in its place, and how often another one
    /// came after that ([`Main::file_turn`]).
    pub(super) file_drawn: RefCell<(String, bool, u32)>,
    pub rows: Vec<Entry>,
    /// Made with `rows`, by [`Main::refold`] alone; read by [`Main::whole`].
    pub(super) whole: fold::Whole,
    /// How the rows under it go up, where a turn's work has closed.
    pub(super) work_closes: Option<super::fold_closes::Closing>,
    /// Another one whenever `rows` is.
    pub revision: u64,
    /// Folds and tool calls the user has opened, by the key of the row.
    pub open: HashSet<String>,
    /// Whether a sent message is tall enough to be folded, by item, once its words were laid out.
    pub tall: HashMap<String, bool>,
    /// The rooms in which the steps of unfolded groups scroll.
    pub group_rooms: crate::group_box::State,
    /// The collapsible parts of an answer that were pressed, a bit each, by item.
    pub details: HashMap<String, u64>,
    pub draft: TextEdit,
    pub notice: Option<String>,
    /// The words of a failure over the field of which all is shown.
    pub told_whole: Option<String>,
    /// What stands over the message field.
    pub pill: pill::State,
    /// The list that is open under the message field, and where the list of models is.
    pub(crate) menu: Option<crate::field::Menu>,
    /// The side chat from whose field the list was opened; none for the thread's own.
    pub(crate) menu_of: Option<String>,
    /// The list of branches was opened by the button that stays under the field, so it floats
    /// there also while the details card, which has a branch's row too, is shown.
    pub(crate) menu_under: bool,
    /// The line of the open list the keyboard is on, by its key: it is the one marked.
    pub(crate) line_focused: Option<String>,
    pub(crate) models: model_picker::State,
    /// What was done on the card of an approval that waits, by request.
    pub(super) cards: HashMap<String, Card>,
    /// When a key last answered an approval, by the window's clock.
    pub(super) answered_by_key: Option<f64>,
    /// When a field was given back to the message, or got the keyboard after an approval, and what
    /// was in it then: the thread's own field under none, a side chat's under its thread. No words
    /// where half an answer came into the message: Return waits then, whatever was typed since.
    pub(super) field_back: HashMap<Option<String>, (f64, Option<String>)>,
    /// The message has got an answer under it that was not sent.
    pub(super) half_answered: bool,
    /// A key picked a choice: the keyboard goes along to the next question.
    pub(super) picked_by_key: bool,
    /// The approval whose going gives the message field the keyboard.
    pub(super) compose_after: Option<String>,
    /// What is typed into the secret cards.
    pub secrets: secrets::Secrets,
    pub mcp: mcp_sign_in::McpSignIns,
    pub handoff_cards: handoff_request::Handoffs,
    pub link_cards: link::Links,
    /// The request whose question the pill asks now, and what is typed as the answer.
    pub(super) asking: Option<String>,
    pub answer_field: TextEdit,
    /// When a chosen answer goes on to the next question.
    pub(super) advance_at: Option<Millis>,
    /// The line that says the messages are still coming.
    pub(super) sync_line: sync_line::SyncLine,
    /// The status of the thread's folder.
    pub(super) checkout: Option<commits::Checkout>,
    /// How far the thread's folder is, while a new worktree is made and set up.
    pub(super) setup: Option<threads::setup::Watch>,
    /// What the server has been told of the thread having been looked at.
    pub(super) visits: Visits,
    /// Items whose output is asked for because open details show it.
    pub(super) followed: HashSet<String>,
    pub conversation: conversation::State,
    /// The next prompt that is heard for its thread.
    pub(super) suggestion: Option<ways::Suggestion>,
    pub seen: viewer::Seen,
    pub quotes: quotes::State,
    /// The block of a workflow's own thread.
    pub(super) opening: workflows::opening::State,
    pub turns: turns::State,
    pub writing: writing::State,
    /// Where one is in the thread, and the find in it.
    pub navigate: navigate::State,
    /// Where the table of the file it shows is scrolled to.
    pub(super) table: file_tools::table::State,
    /// The PDF it shows.
    pub(super) doc: Option<pdf::Doc>,
    /// The browser tab it shows, or the device.
    pub page: browser::Shown,
    /// What that tab asks of the person, and the menus of its panel.
    pub extras: browser_extras::State,
    pub device: devices::Shown,
    /// What it last saw of its thread, for the panels that open by themselves.
    pub(super) panels_watch: Option<talia_native_client::proactive::Watch>,
}

impl Pane {
    /// The pane of the layout it stands for.
    #[must_use]
    pub fn place(&self) -> &str {
        &self.place
    }

    /// The thread whose conversation it shows.
    #[must_use]
    pub fn thread(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// What was asked for its conversation can still be said there.
    fn shows(&self, asker: &Asker) -> bool {
        self.held.is_none() && self.selected == asker.thread
    }

    fn new() -> Self {
        static PANES: AtomicU64 = AtomicU64::new(0);
        let id = PANES.fetch_add(1, Ordering::Relaxed);
        Self {
            id: PaneId(id),
            place: String::new(),
            closed: false,
            selected: None,
            held: None,
            asked_for: None,
            file: None,
            revealed: None,
            browsing: None,
            one_at_a_time: Cell::new(false),
            file_drawn: RefCell::default(),
            rows: Vec::new(),
            whole: Default::default(),
            work_closes: None,
            // Rows are keyed by this count: two panes, or two servers, must not share one.
            revision: id << 32,
            open: HashSet::new(),
            tall: HashMap::new(),
            group_rooms: Default::default(),
            details: HashMap::new(),
            draft: TextEdit::new(""),
            notice: None,
            told_whole: None,
            pill: pill::State::default(),
            menu: None,
            menu_of: None,
            menu_under: false,
            line_focused: None,
            models: model_picker::State::default(),
            cards: HashMap::new(),
            answered_by_key: None,
            compose_after: None,
            field_back: HashMap::new(),
            half_answered: false,
            picked_by_key: false,
            secrets: secrets::Secrets::default(),
            mcp: mcp_sign_in::McpSignIns::default(),
            handoff_cards: handoff_request::Handoffs::default(),
            link_cards: link::Links::default(),
            asking: None,
            answer_field: TextEdit::default(),
            advance_at: None,
            sync_line: sync_line::SyncLine::default(),
            checkout: None,
            setup: None,
            visits: Visits::default(),
            followed: HashSet::new(),
            conversation: conversation::State::default(),
            suggestion: None,
            seen: viewer::Seen::default(),
            quotes: quotes::State::default(),
            opening: workflows::opening::State::default(),
            turns: turns::State::default(),
            writing: writing::State::default(),
            navigate: navigate::State::default(),
            table: file_tools::table::State::default(),
            doc: None,
            page: browser::Shown::default(),
            extras: browser_extras::State::default(),
            device: devices::Shown::default(),
            panels_watch: None,
        }
    }
}

pub(super) struct Panes {
    /// Never empty. One that is closed stays until nothing is done in it any more.
    all: Vec<Pane>,
    /// The place in `all` of the one that is worked for.
    at: Cell<usize>,
    /// And of the one with the keyboard.
    front: usize,
    /// How many [`Main::in_pane`] are under way.
    depth: usize,
    /// What is opened does not take the keyboard along: the user has not asked for it just now.
    behind: bool,
    /// Whose answer is being heard, where that is not what the pane shows now.
    late: Option<Asker>,
    /// The threads the client was told are on the screen.
    told: Vec<String>,
    /// One was closed: what it followed may be followed no longer.
    ended: bool,
    /// The one under the pointer.
    hovered: Option<PaneId>,
}

/// Who asked the server for something.
#[derive(Clone)]
pub(super) struct Asker {
    pane: PaneId,
    thread: Option<String>,
}

/// A pane is worked for until this is given back.
pub(crate) struct Entered {
    pane: PaneId,
    back: usize,
    /// Its server is not the one with the keyboard, and has its place for as long.
    lent: Option<Lent>,
}

/// A server has the place of the one with the keyboard ([`App::lend`]).
pub(crate) struct Lent {
    pub(super) to: String,
    pub(super) home: String,
    /// Whose place was lent before.
    pub(super) before: Option<String>,
}

impl App {
    /// [`Main::in_pane`] for a handler, which gets the whole app and may show another server. A
    /// pane of a server beside the one with the keyboard is entered on that server.
    pub(crate) fn enter_pane(&mut self, id: PaneId) -> Option<Entered> {
        let lent = if self.is_fronted(id) {
            None
        } else {
            Some(self.lend(id)?)
        };
        let panes = &mut self.main_mut()?.panes;
        let at = panes.find(id)?;
        Some(Entered {
            lent,
            ..panes.enter(at)
        })
    }

    /// A text of a pane, for the field that edits it: whoever types gets the text itself, so this
    /// cannot be done in the pane as a press is.
    pub fn text_in(
        &mut self,
        id: PaneId,
        text: impl FnOnce(&mut Pane) -> Option<&mut TextEdit>,
    ) -> &mut TextEdit {
        let pane = held_by(&mut self.screen, &mut self.machines, id);
        pane.and_then(text).unwrap_or(&mut self.nowhere)
    }

    /// The same for what the search of a list in a pane writes.
    pub(crate) fn search_in(
        &mut self,
        id: PaneId,
        search: impl FnOnce(&mut Pane) -> &mut Search,
    ) -> &mut Search {
        let pane = held_by(&mut self.screen, &mut self.machines, id);
        pane.map(search).unwrap_or(&mut self.no_list)
    }

    pub(crate) fn leave_pane(&mut self, entered: Entered) {
        // None when the server was removed.
        {
            let shown = match &mut self.screen {
                Screen::Main(main) => Some(&mut **main),
                Screen::Pairing(_) => None,
            };
            let mut all = shown.into_iter().chain(self.machines.every_parked());
            let of = |main: &&mut Main| main.panes.all.iter().any(|pane| pane.id == entered.pane);
            if let Some(main) = all.find(of) {
                main.panes.leave(&entered);
            }
        }
        if let Some(lent) = entered.lent {
            self.give_back(lent);
        }
        // What was done in the pane may have brought another server's tab to the front.
        self.settle_tabs();
        self.wake_for_asks();
    }
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            all: vec![Pane::new()],
            at: Cell::new(0),
            front: 0,
            depth: 0,
            behind: false,
            late: None,
            told: Vec::new(),
            ended: false,
            hovered: None,
        }
    }
}

impl Panes {
    fn find(&self, id: PaneId) -> Option<usize> {
        let mut all = self.all.iter();
        all.position(|pane| pane.id == id && !pane.closed)
    }

    /// The one with the keyboard, where its server has it.
    pub(super) fn front(&self) -> &Pane {
        &self.all[self.front]
    }

    fn open(&self) -> impl Iterator<Item = &Pane> {
        self.all.iter().filter(|pane| !pane.closed)
    }

    /// The one place where another pane is worked for. [`Panes::leave`] goes back.
    fn enter(&mut self, at: usize) -> Entered {
        self.depth += 1;
        Entered {
            pane: self.all[at].id,
            back: self.at.replace(at),
            lent: None,
        }
    }

    fn leave(&mut self, entered: &Entered) {
        self.depth -= 1;
        self.at.set(entered.back);
        self.sweep();
    }

    /// Takes the closed ones away, when nothing is done in any.
    fn sweep(&mut self) {
        if self.depth > 0 {
            return;
        }
        let front = self.all[self.front].id;
        self.all.retain(|pane| !pane.closed || pane.id == front);
        self.front = self
            .all
            .iter()
            .position(|pane| pane.id == front)
            .unwrap_or(0);
        self.at.set(self.front);
    }
}

impl std::ops::Deref for Main {
    type Target = Pane;

    fn deref(&self) -> &Pane {
        &self.panes.all[self.panes.at.get()]
    }
}

impl std::ops::DerefMut for Main {
    fn deref_mut(&mut self) -> &mut Pane {
        &mut self.panes.all[self.panes.at.get()]
    }
}

impl Main {
    /// The pane that is worked for.
    #[must_use]
    pub fn pane(&self) -> PaneId {
        self.id
    }

    /// Whether a pane is one of this server's.
    pub(super) fn has_pane(&self, id: PaneId) -> bool {
        self.panes.find(id).is_some()
    }

    /// What waits for a second press in the pane with the keyboard waits no longer.
    pub(super) fn lose_the_keyboard(&mut self) {
        self.at_pane(self.panes.front, Self::lose_keyboard);
    }

    /// A pane as it is, for what borrows from it.
    #[must_use]
    pub fn pane_ref(&self, id: PaneId) -> Option<&Pane> {
        Some(&self.panes.all[self.panes.find(id)?])
    }

    /// The key of what a pane draws.
    #[must_use]
    pub fn pane_key(&self) -> String {
        format!("pane:{}", self.place)
    }

    /// [`Main::pane_key`] of the one with the keyboard: also a handler that runs in another one
    /// may have given it away just now.
    #[must_use]
    pub fn keyboard_key(&self) -> String {
        format!("pane:{}", self.panes.all[self.panes.front].place)
    }

    #[must_use]
    pub fn keyboard_pane(&self) -> PaneId {
        self.panes.all[self.panes.front].id
    }

    /// What that pane shows instead of a conversation.
    #[must_use]
    pub fn keyboard_surface(&self) -> Option<&Surface> {
        Some(&self.panes.all[self.panes.front].held.as_ref()?.surface)
    }

    /// The thread it is of.
    pub(super) fn keyboard_thread(&self) -> Option<&str> {
        let front = &self.panes.all[self.panes.front];
        { front.selected.as_deref() }.or_else(|| Some(&front.held.as_ref()?.thread))
    }

    /// Whether the person sees a dialog of this thread: its pane has the keyboard, and nothing lies
    /// over it.
    pub(super) fn is_in_sight(&self, thread: &str) -> bool {
        let here = !self.aside && !self.beside.behind && !self.panes_covered();
        here && self.keyboard_thread() == Some(thread)
    }

    /// The terminal in use there.
    #[must_use]
    pub fn keyboard_terminal(&self) -> Option<&str> {
        let held = self.panes.all[self.panes.front].held.as_ref()?;
        match &held.surface {
            Surface::Terminal(tab) => Some(self.active_in(&held.thread, tab)),
            _ => None,
        }
    }

    /// The key of the pane's scrolled rows.
    #[must_use]
    pub fn scroll_key(&self) -> String {
        format!("{}/panel/{}", self.pane_key(), crate::thread::SCROLL)
    }

    /// The pointer is over this pane and nothing that lies on it.
    pub(crate) fn hover_pane(&mut self, id: PaneId, over: bool) {
        if over {
            self.panes.hovered = Some(id);
        } else if self.panes.hovered == Some(id) {
            self.panes.hovered = None;
        }
    }

    pub(crate) fn is_hovered(&self, id: PaneId) -> bool {
        self.panes.hovered == Some(id)
    }

    /// Every pane on the screen.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        self.panes.open().map(|pane| pane.id).collect()
    }

    /// The pane that is worked for has the keyboard.
    #[must_use]
    pub fn is_front(&self) -> bool {
        self.panes.at.get() == self.panes.front
    }

    pub(super) fn has_keyboard(&self, pane: PaneId) -> bool {
        self.panes.all[self.panes.front].id == pane
    }

    /// The pane that stands for this one of the layout.
    pub(crate) fn pane_at(&self, place: &str) -> Option<PaneId> {
        let mut open = self.panes.open();
        open.find(|pane| pane.place == place).map(|pane| pane.id)
    }

    /// The pane that shows a thread's conversation. There is never more than one.
    #[must_use]
    pub fn pane_of(&self, thread: &str) -> Option<PaneId> {
        let mut open = self.panes.open();
        let shows = |pane: &&Pane| pane.selected.as_deref() == Some(thread);
        open.find(shows).map(|pane| pane.id)
    }

    pub(super) fn is_on_screen(&self, place: &str) -> bool {
        self.panes.open().any(|pane| pane.place == place)
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        let at = self.panes.find(id)?;
        Some(&mut self.panes.all[at])
    }

    /// Runs something as if this pane were the only one. Nothing runs when it is gone.
    pub fn in_pane<T>(&mut self, id: PaneId, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let at = self.panes.find(id)?;
        Some(self.at_pane(at, run))
    }

    fn at_pane<T>(&mut self, at: usize, run: impl FnOnce(&mut Self) -> T) -> T {
        let entered = self.panes.enter(at);
        let result = run(self);
        self.panes.leave(&entered);
        result
    }

    /// [`Main::in_pane`] for one that only looks, such as what draws the pane.
    pub fn with_pane<T>(&self, id: PaneId, look: impl FnOnce(&Self) -> T) -> Option<T> {
        struct Back<'a>(&'a Cell<usize>, usize);
        impl Drop for Back<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let at = self.panes.find(id)?;
        let _back = Back(&self.panes.at, self.panes.at.replace(at));
        Some(look(self))
    }

    /// The pane with the conversation of the pane's thread: for what stands beside one it is
    /// another. Without one it is the pane itself.
    #[must_use]
    pub fn talk_pane(&self) -> PaneId {
        let of = self.held().and_then(|held| self.pane_of(&held.thread));
        of.unwrap_or(self.id)
    }

    /// Changes the message that is written for a thread, wherever that is: in the field of its
    /// pane, or as it is kept while its conversation is not on the screen.
    pub(super) fn in_message_of(&mut self, thread: &str, change: impl FnOnce(&mut Self)) {
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, change);
            return;
        }
        let words = self.drafts.remove(thread).unwrap_or_default();
        let mut field = Pane::new();
        field.closed = true;
        let server = &self.quotes.environment;
        field.quotes.environment.clone_from(server);
        self.panes.all.push(field);
        let words = self.at_pane(self.panes.all.len() - 1, |main| {
            main.set_draft_words(&words);
            change(main);
            let words = main.draft_words();
            main.set_draft_words("");
            words
        });
        if !words.is_empty() {
            self.drafts.insert(thread.to_owned(), words);
        }
    }

    /// The open panes but the one that is worked for.
    pub(super) fn other_panes(&self) -> impl Iterator<Item = &Pane> {
        let own = self.id;
        self.panes.open().filter(move |pane| pane.id != own)
    }

    /// In every pane with a conversation, one after another.
    pub(super) fn each_pane(&mut self, mut run: impl FnMut(&mut Self)) {
        for id in self.panes() {
            self.in_pane(id, |main| {
                if main.held.is_none() {
                    run(main);
                }
            });
        }
    }

    /// And also in those that show something else.
    pub(super) fn every_pane(&mut self, mut run: impl FnMut(&mut Self)) {
        for id in self.panes() {
            self.in_pane(id, &mut run);
        }
    }

    /// What every pane with a conversation says to a question.
    pub(super) fn of_panes<T>(&self, mut look: impl FnMut(&Self) -> T) -> Vec<T> {
        let look = |main: &Self| main.held.is_none().then(|| look(main));
        self.of_all_panes(look).into_iter().flatten().collect()
    }

    /// And also those that show something else.
    pub(super) fn of_all_panes<T>(&self, mut look: impl FnMut(&Self) -> T) -> Vec<T> {
        let panes = self.panes().into_iter();
        panes
            .filter_map(|id| self.with_pane(id, &mut look))
            .collect()
    }

    /// What is opened while this runs does not take the keyboard to its pane.
    pub(super) fn behind<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.panes.behind, true);
        let result = run(self);
        self.panes.behind = before;
        result
    }

    /// The pane whose layout pane is to keep the keyboard, whatever is opened now. What a server
    /// does while another one has the keyboard leaves it there, unless a person asked for it.
    pub(super) fn keeps_keyboard(&self) -> Option<String> {
        if self.is_quiet() {
            let focused = self.tabs.layout.as_ref().and_then(|layout| layout.pane());
            return focused.map(|pane| pane.id.clone());
        }
        (self.panes.behind && !self.is_front())
            .then(|| self.panes.all[self.panes.front].place.clone())
    }

    /// What this server does now was not asked for where the person is.
    pub(super) fn is_quiet(&self) -> bool {
        (self.aside || self.beside.behind) && !self.beside.asked
    }

    /// Who asks now: the pane, with what it shows.
    pub(super) fn asker(&self) -> Asker {
        self.panes.late.clone().unwrap_or_else(|| Asker {
            pane: self.id,
            thread: self.thread_id().map(str::to_owned),
        })
    }

    /// Runs what waited for an answer in the pane that asked. When that is gone, or shows another
    /// thread by now, nothing of it is changed: what is said is said over the window, and words
    /// that come back are kept for their thread.
    pub(super) fn answer_in(&mut self, asker: Asker, run: impl FnOnce(&mut Self)) {
        let there = self.panes.find(asker.pane);
        self.behind(|main| match there {
            Some(at) if main.panes.all[at].shows(&asker) => main.at_pane(at, run),
            Some(at) => main.at_pane(at, |main| {
                let said = main.notice.take();
                main.answer_late(asker, run);
                main.notice = said;
            }),
            None => {
                let mut nobody = Pane::new();
                nobody.closed = true;
                let server = &main.quotes.environment;
                nobody.quotes.environment.clone_from(server);
                main.panes.all.push(nobody);
                main.at_pane(main.panes.all.len() - 1, |main| {
                    main.answer_late(asker, run)
                });
            }
        });
    }

    /// Leaves what was said in `notice` empty.
    fn answer_late(&mut self, asker: Asker, run: impl FnOnce(&mut Self)) {
        let thread = asker.thread.clone();
        let before = self.panes.late.replace(asker);
        run(self);
        self.panes.late = before;
        if let Some(words) = self.notice.take() {
            self.say_in(thread.as_deref(), words);
        }
        if self.closed && !self.draft.text.is_empty() {
            let words = self.draft_words();
            self.set_draft_words("");
            if let Some(thread) = thread {
                self.put_back(&thread, words);
            }
        }
    }

    /// Says something about a thread: at its field where that is on the screen, else over the
    /// window with its name.
    pub(super) fn say_in(&mut self, thread: Option<&str>, words: String) {
        if let Some(pane) = thread.and_then(|thread| self.pane_of(thread)) {
            self.in_pane(pane, |main| main.say_here(words));
            return;
        }
        let title = thread.and_then(|id| {
            let listed = self.view.shell.thread(id).map(|row| &**row);
            listed.or_else(|| self.threads.row(id))
        });
        let title = title.map(|row| row.title.clone());
        let notice = Notice::error(words);
        self.notify(match title {
            Some(title) => notice.text(title),
            None => notice,
        });
    }

    /// What was said in a pane without a message field is said at the field of its thread, or over
    /// the window.
    pub(super) fn pass_notices_on(&mut self) {
        self.every_pane(|main| {
            let Some(thread) = main.held().map(|held| held.thread.clone()) else {
                return;
            };
            if let Some(words) = main.notice.take() {
                main.say_in(Some(&thread), words);
            }
        });
    }

    /// Runs what heard something of a stream: in the pane that asked for it, or in the one with
    /// the keyboard, as most streams are of the server and outlive the pane.
    pub(super) fn hear_in(&mut self, pane: PaneId, run: impl FnOnce(&mut Self)) {
        let at = self.panes.find(pane).unwrap_or(self.panes.front);
        self.behind(|main| main.at_pane(at, run));
    }

    /// Gives another pane the keyboard.
    pub fn focus_pane(&mut self, id: PaneId) {
        if let Some(place) = self.pane_mut(id).map(|pane| pane.place.clone()) {
            self.focus_place(&place);
        }
    }

    /// Makes the panes those of the layout that is shown: closes and opens them, and shows in each
    /// the thread of its tab. The one that is worked for is left to whoever changes its tab.
    pub(super) fn sync_panes(&mut self) {
        self.tabs.synced = self.tabs.seen;
        let Some((places, focused)) = self.tab_places() else {
            return;
        };
        if places.is_empty() {
            self.stand_blank();
            return;
        }
        self.note_last_tab(&focused);
        // The only pane goes along to another place.
        if !places.contains(&self.place) && !self.is_on_screen(&focused) {
            self.place.clone_from(&focused);
        }
        let left = self.panes.all[self.panes.front].id;
        for pane in self.panes() {
            self.in_pane(pane, |main| {
                if !places.contains(&main.place) {
                    main.end_pane();
                }
            });
        }
        for place in &places {
            if !self.is_on_screen(place) {
                let mut pane = Pane::new();
                pane.place.clone_from(place);
                pane.quotes.environment.clone_from(&self.quotes.environment);
                self.panes.all.push(pane);
            }
        }
        let mut all = self.panes.all.iter();
        if let Some(front) = all.position(|pane| !pane.closed && pane.place == focused) {
            self.panes.front = front;
        }
        self.panes.sweep();
        let was = { self.with_pane(left, |main| main.thread_id().map(str::to_owned)) }.flatten();
        for pane in self.panes() {
            self.in_pane(pane, |main| main.held = main.tab_held());
        }
        let front = self.panes.all[self.panes.front].id;
        if front != left {
            self.in_pane(left, Self::lose_keyboard);
            let thread = self.with_pane(front, |main| main.thread_id().map(str::to_owned));
            if let Some(thread) = thread.flatten().filter(|id| Some(id) != was.as_ref()) {
                self.act(Action::Open(self.streamed_thread(&thread)));
            }
        }
        // A page has no thread behind it.
        if self.tab_page().is_some() {
            if self.selected.is_some() {
                self.leave_thread();
            } else if front == left && self.is_front() && was.is_some() {
                self.act(Action::Open(None));
            }
        }
        self.follow_tabs_behind();
        self.forget_unseen_runs();
        self.tell_followed();
        self.follow_turned();
        self.sync_pages();
    }

    /// No tab of this server is on the screen: it has one pane, which shows nothing and has no
    /// place among those that are drawn.
    fn stand_blank(&mut self) {
        let blank =
            |pane: &Pane| pane.place.is_empty() && pane.selected.is_none() && pane.held.is_none();
        if self.panes.open().count() == 1 && self.panes.open().all(blank) {
            self.sync_pages();
            return;
        }
        let left = self.panes.all[self.panes.front].id;
        self.in_pane(left, Self::lose_keyboard);
        let gone = self.panes();
        for pane in &gone {
            self.in_pane(*pane, |main| {
                main.end_pane();
                main.selected = None;
            });
        }
        let mut pane = Pane::new();
        pane.quotes.environment.clone_from(&self.quotes.environment);
        self.panes.all.push(pane);
        self.panes.front = self.panes.all.len() - 1;
        self.panes.sweep();
        self.act(Action::Open(None));
        self.forget_unseen_runs();
        self.tell_followed();
        self.follow_turned();
        self.sync_pages();
    }

    /// The panes that show something else than before ask for what that needs, and let go of what
    /// they had. One whose conversation is still being left waits for that.
    pub(super) fn follow_turned(&mut self) {
        let turned = |main: &Self| {
            let settled = main.held.is_none() || main.selected.is_none();
            (settled && main.asked_for != main.held).then(|| main.id)
        };
        let turned: Vec<_> = self.of_all_panes(turned).into_iter().flatten().collect();
        // Before any of them asks: that may open something itself.
        for pane in &turned {
            self.in_pane(*pane, |main| {
                let now = main.held.clone();
                let before = std::mem::replace(&mut main.asked_for, now);
                match before.map(|one| (one.surface, one.thread)) {
                    Some((Surface::Diff, thread)) => main.close_diff_menu(&thread),
                    // It may have gone to another pane, which asks for its pictures itself.
                    Some((Surface::Side(chat), _)) => main.seen.leaves(&chat),
                    _ => {}
                }
            });
        }
        if !turned.is_empty() {
            self.disarm_pulls();
        }
        let ended = std::mem::take(&mut self.panes.ended);
        for pane in &turned {
            self.in_pane(*pane, |main| {
                if main.held.is_some() {
                    main.follow_checkout();
                }
                main.follow_surface();
            });
        }
        if ended && turned.is_empty() {
            self.sync_browser();
            self.sync_devices();
            self.refold_side();
        }
    }

    /// Shows the thread of the tab with the keyboard, and in the pane that is worked for, which is
    /// another one, the thread that is its tab now.
    pub(super) fn follow_front(&mut self) {
        self.at_pane(self.panes.front, |main| {
            main.follow_tab();
            main.follow_tabs_behind();
        });
    }

    /// Shows in the other panes the thread of their tab.
    fn follow_tabs_behind(&mut self) {
        let here = self.id;
        let others = self.of_all_panes(|main| (main.id, main.tab_thread()));
        let others: Vec<_> = { others.into_iter() }
            .filter(|(pane, _)| *pane != here)
            .collect();
        // What is written goes with its thread: all of them are left before one is taken up.
        if self.selected.is_some() && others.iter().any(|(_, thread)| *thread == self.selected) {
            self.put_away();
        }
        for (pane, thread) in &others {
            self.in_pane(*pane, |main| {
                // What a new tab was opened from stays behind it, as long as it is a tab there.
                let stays = main.selected == *thread
                    || main.on_new_tab()
                        && main.selected.as_ref().is_none_or(|id| main.has_tab(id));
                if !stays {
                    main.put_away();
                    main.refold();
                }
            });
        }
        for (pane, thread) in others {
            self.in_pane(pane, |main| {
                if let Some(thread) = thread.filter(|id| main.selected.as_ref() != Some(id)) {
                    main.behind(|main| main.switch(&thread));
                }
            });
        }
    }

    /// The threads on the screen: the open one, and those of the other panes.
    pub(super) fn threads_on_screen(&self) -> impl Iterator<Item = &Arc<ThreadView>> {
        let beside = { self.panes.told.iter() }.filter_map(|id| self.view.beside.get(id));
        self.view.thread.iter().chain(beside.map(|one| &one.thread))
    }

    /// Tells the client which threads are on the screen, when they are several.
    pub(super) fn tell_followed(&mut self) {
        let mut threads = Vec::new();
        if self.panes.open().count() > 1 {
            let shown = self.of_all_panes(|main| main.streamed_thread(main.thread_id()?));
            for thread in shown.into_iter().flatten() {
                if !threads.contains(&thread) {
                    threads.push(thread);
                }
            }
        }
        if self.panes.told != threads {
            self.panes.told.clone_from(&threads);
            self.act(Action::OnScreen(threads));
        }
    }

    /// What waits for a second press here waits no longer.
    fn lose_keyboard(&mut self) {
        self.menu = None;
        self.commits.question = None;
        self.rewind.confirm = None;
        self.commits.menu = false;
        self.commits.editors_open = None;
        self.close_file_head();
        self.disarm_pulls();
        self.threads.menu = None;
        // Nor are a card's dialog and lists, and what is typed into a dialog is not kept unseen.
        self.mcp.close();
        self.link_cards.leave();
        self.handoff_cards.close_lists();
    }

    /// The pane is gone: what is written in it is kept, and what it follows ends.
    fn end_pane(&mut self) {
        self.put_away();
        self.held = None;
        // Before it is closed: what is typed in its file is written.
        self.follow_file_tools();
        self.closed = true;
        self.panes.ended = true;
        self.follow_checkout();
        self.watch_setup();
        self.watch_shown_tab();
        self.watch_device(None);
        self.follow_suggestion();
        self.sync_device_tools();
        self.sync_device_fold();
    }

    /// What the server has sent of the pane's thread.
    pub(super) fn own_thread(&self) -> Option<&Arc<ThreadView>> {
        let id = self.thread_id()?;
        let front = self.view.thread.as_ref().filter(|thread| thread.id == id);
        front.or_else(|| Some(&self.view.beside.get(id)?.thread))
    }

    /// The view's own parts are those of the pane with the keyboard, also of a thread that is only
    /// begun; those of the others are beside it.
    fn is_in_view(&self) -> bool {
        let own = self.thread_id();
        match &self.view.thread {
            Some(shown) => Some(&*shown.id) == own,
            None => self.is_front() && own.is_none_or(|id| !self.view.beside.contains_key(id)),
        }
    }

    /// The changes in its folder.
    pub(crate) fn own_changes(&self) -> Option<&Changes> {
        let followed = self.followed_changes();
        // A new thread's folder is followed by itself, also while the thread takes it over.
        match self.written_row() {
            Some(row) => { followed.filter(|one| one.cwd == row.cwd) }
                .or_else(|| self.view.folders.get(&row.cwd)),
            None => followed,
        }
    }

    /// Those that came with the pane's thread.
    fn followed_changes(&self) -> Option<&Changes> {
        if self.is_in_view() {
            return self.view.changes.as_ref();
        }
        let beside = self.view.beside.get(self.thread_id()?)?;
        beside.changes.as_ref()
    }

    /// The changes in `cwd` as the details card shows them: those of its thread, and until the server
    /// has told them, what it last told of that folder. Only to be looked at: what is done about the
    /// changes goes by [`Self::own_changes`].
    pub(crate) fn shown_changes(&self, cwd: &str) -> Option<&Changes> {
        let own = self.own_changes().filter(|changes| changes.cwd == cwd);
        own.or_else(|| {
            let connected = matches!(self.view.connection, Connection::Connected { .. });
            let waits = connected && !self.has_no_repository();
            self.counted.get(cwd).filter(|_| waits)
        })
    }

    /// Another view came: what it says of the folders is kept for when one is opened again.
    pub(super) fn keep_counts(&mut self) {
        let beside = self.view.beside.values();
        let told = beside.filter_map(|one| one.changes.as_ref());
        let told = told.chain(&self.view.changes);
        for changes in told.chain(self.view.folders.values()) {
            if self.counted.get(&changes.cwd) != Some(changes) {
                self.counted.insert(changes.cwd.clone(), changes.clone());
            }
        }
    }

    /// Whether the server has said that its folder is in no repository.
    pub(crate) fn has_no_repository(&self) -> bool {
        // Of a new thread's folder the refs that were read of it say so.
        if let Some(draft) = self.new_draft() {
            return draft.refs.as_ref().is_some_and(|refs| !refs.is_repo);
        }
        if self.is_in_view() {
            return self.view.no_repository;
        }
        let beside = self.thread_id().and_then(|id| self.view.beside.get(id));
        beside.is_some_and(|beside| beside.no_repository)
    }

    /// What an open row of it has asked for.
    pub(crate) fn own_detail(&self, item: &str) -> Option<&Arc<Detail>> {
        if self.is_in_view() {
            return self.view.details.get(item);
        }
        self.view.beside.get(self.thread_id()?)?.details.get(item)
    }

    /// A row of its thread was opened or closed.
    pub(super) fn act_details(&mut self, item: String, open: bool) {
        let action = match self.selected.clone() {
            Some(thread) if !self.is_front() => Action::DetailsOf { thread, item, open },
            _ => Action::Details { item, open },
        };
        self.act(action);
    }
}
