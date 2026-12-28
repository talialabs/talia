//! What a thread has open besides its conversation: its terminals, a diff, a file, a page.
//!
//! - Each is a tab of the layout, what it shows is of the module it is about ([`super::changes`],
//!   [`super::file_tools`], [`super::terminal`] …), by its thread or its own id and not by the pane.
//!   So a tab can go to the side panel and back, or away with its thread, and nothing in it is lost.
//! - Where they stand, and that they go and come with their thread, is of the layout
//!   ([`Layout::settle`]); here is which of these places each kind opens in ([`State::usual`]).
//!   What the user has put away himself stays away ([`PutAway::folded`]).
//! - A pane that shows one has no conversation. [`Held`] says of which thread it is, and
//!   [`Main::thread_id`] is that thread there. [`Main::follow_turned`] asks for what it needs.

use talia_native_client::layout_prefs::{LayoutPrefs, SidePanePlacement, TerminalPlacement};
use talia_native_client::tabs::{
    Companion, Content, Destination, Ids, Layout, NewTabAt, Open, Pane, Placement, PutAway, Tab,
    Target, ThreadRef, Where, companion_share,
};

use super::right::Surface;
use super::{Main, PaneId};

/// What a pane shows instead of a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub thread: String,
    pub surface: Surface,
}

/// What was put away with the threads, how Settings › Layout places things, whether they are to get
/// their sizes anew, and whether the side panel waits for the end of a press.
#[derive(Clone, Default, PartialEq)]
pub(super) struct State(pub PutAway, pub LayoutPrefs, pub bool, pub bool);

/// What a press of a corner's button brought up came before this. Known until the keyboard is moved
/// in another way, by the keys of the tabs: one that is put away has another id when it is back.
#[derive(Default)]
pub(super) struct Turned {
    terminals: Option<Before>,
    panel: Option<Before>,
    front: Option<Front>,
    /// A button's press is being done, which moves the keyboard itself.
    turning: bool,
}

struct Before {
    thread: ThreadRef,
    /// The tab with the keyboard.
    keyboard: String,
    /// The one in front among the thread's own tabs.
    side: Option<String>,
    /// The side panel was not there.
    folded: bool,
}

/// The terminal that was in front when they were put away.
struct Front {
    thread: ThreadRef,
    key: String,
    /// It was a tab over the conversation, where they do not belong: the next press shows it
    /// there. Until the keyboard is moved in another way.
    over: bool,
}

impl Before {
    fn of(layout: &Layout, thread: &ThreadRef) -> Option<Self> {
        Some(Self {
            thread: thread.clone(),
            keyboard: layout.tab()?.content.key(),
            side: { layout.side_of(thread) }
                .and_then(Pane::shown)
                .map(|tab| tab.content.key()),
            folded: layout.panel_of(thread).is_none(),
        })
    }
}

/// The tab with this key, if it is in front in its pane.
fn in_front(layout: &Layout, key: &str) -> Option<String> {
    let mut shown = layout.visible();
    let tab = shown.find(|tab| tab.content.key() == key)?;
    Some(tab.id.clone())
}

fn is_terminal(surface: &str) -> bool {
    surface.starts_with("terminal:")
}

fn surface_of(tab: &Tab) -> Option<&str> {
    match &tab.content {
        Content::Surface { surface, .. } => Some(surface),
        _ => None,
    }
}

fn content(thread: &ThreadRef, surface: &str) -> Content {
    Content::Surface {
        thread: thread.clone(),
        surface: surface.to_owned(),
    }
}

fn find(layout: &Layout, thread: &ThreadRef, surface: &str) -> Option<String> {
    let at = layout.find_content(&content(thread, surface))?;
    Some(layout.tab_at(at).id.clone())
}

fn is_shown(layout: &Layout, tab: &str) -> bool {
    layout.visible().any(|one| one.id == tab)
}

/// The terminals of a thread that ⌘J is about, which puts them at `to`: those below its
/// conversation or among its tabs, and in the panel only where that is their place.
fn drawer(layout: &Layout, thread: &ThreadRef, to: Where) -> Vec<(String, Where)> {
    let all = layout.surfaces_of(thread).into_iter();
    let all = all.map(|at| layout.tab_at(at));
    all.filter(|tab| surface_of(tab).is_some_and(is_terminal))
        .filter_map(|tab| Some((tab.id.clone(), layout.stands(&tab.id)?)))
        .filter(|(_, stands)| to == Where::Panel || *stands != Where::Panel)
        .collect()
}

fn placed(prefs: &LayoutPrefs, surface: &str) -> Where {
    if is_terminal(surface) {
        return match prefs.terminal_placement {
            TerminalPlacement::AttachedBelow => Where::Below,
            TerminalPlacement::NewTab => Where::Tabs,
            TerminalPlacement::NewColumn => Where::Panel,
        };
    }
    match prefs.side_pane_placement {
        SidePanePlacement::BesideChat | SidePanePlacement::NewColumn => Where::Panel,
        SidePanePlacement::NewTab => Where::Tabs,
    }
}

impl State {
    /// The side panel's share where nobody has moved its edge, and that of what is below.
    fn usual_shares(&self) -> (f64, f64) {
        let of = |kind| {
            self.1
                .drawn_share(kind)
                .unwrap_or_else(|| companion_share(kind))
        };
        (of(Companion::Panel), of(Companion::Terminal))
    }

    pub(super) fn below_share(&self) -> f64 {
        self.0.share.unwrap_or(self.usual_shares().1)
    }

    /// Notes how large the user left things, before a change.
    pub(super) fn measure(&mut self, layout: &Layout) {
        let usual = self.usual_shares();
        self.0.measure(layout, self.1.shared_width, usual);
    }

    /// Each thread has its own tabs and the side panel is of the one that is worked in, whatever
    /// was done.
    pub(super) fn settle(&mut self, before: &Layout, layout: &mut Layout, ids: Ids) {
        let below = self.below_share();
        layout.settle(before, &mut self.0, below, self.3, ids);
    }

    /// Gives the panel its width, once the columns share the room.
    pub(super) fn take_sizes(&mut self, before: &Layout, layout: &mut Layout) {
        let again = std::mem::take(&mut self.2);
        let usual = self.usual_shares();
        if again || layout.panel_changed(before) {
            let of = layout.panel().and_then(|panel| panel.thread());
            let share = of.and_then(|of| self.0.panel_share_of(of, self.1.shared_width));
            layout.size_panel(share.unwrap_or(usual.0));
        }
        if again {
            let sides = layout.sides().filter_map(|side| side.talk().cloned());
            for thread in sides.collect::<Vec<_>>() {
                layout.size_below(&thread, self.below_share());
            }
        }
    }

    /// Where a surface opens that is in no place yet ("Terminals open", "The side panel's things
    /// open").
    fn usual(&self, surface: &str) -> Where {
        placed(&self.1, surface)
    }

    /// What a tab of the layout shows of a thread. None for what this version does not know.
    pub(super) fn held_by(&self, tab: &Tab) -> Option<Held> {
        self.held_in(&tab.content)
    }

    pub(super) fn held_in(&self, content: &Content) -> Option<Held> {
        let Content::Surface { thread, surface } = content else {
            return None;
        };
        Some(Held {
            thread: thread.thread.clone(),
            surface: self.read(surface)?,
        })
    }

    fn read(&self, surface: &str) -> Option<Surface> {
        Surface::read(surface, self.0.names.get(surface))
    }

    /// The file is not replaced by the next one opened.
    pub(super) fn keep(&mut self, tab: &Tab) {
        if let Content::Surface { thread, surface } = &tab.content
            && self.0.previews.get(&thread.key()) == Some(surface)
        {
            self.0.previews.remove(&thread.key());
        }
    }

    /// Keeps what the id of a surface does not say.
    fn note(&mut self, surface: &Surface) {
        if let Some(more) = surface.more() {
            self.0.names.insert(surface.id(), more);
        }
    }

    /// The surfaces of a thread that are put away.
    fn away(&self, thread: &ThreadRef) -> impl Iterator<Item = &str> {
        let side = self.0.sides.get(&thread.key()).into_iter();
        side.flat_map(|side| side.contents())
            .filter_map(|one| match one {
                Content::Surface { surface, .. } => Some(surface.as_str()),
                _ => None,
            })
    }

    fn is_away(&self, thread: &ThreadRef, surface: &str) -> bool {
        self.away(thread).any(|one| one == surface)
    }

    /// The thread is on the screen, with what it had open, also in a folded panel if it is `away`.
    fn bring(&mut self, layout: &mut Layout, thread: &ThreadRef, away: bool, ids: Ids) {
        let before = layout.clone();
        if layout.side_of(thread).is_none() {
            let chat = Content::Chat(Target::Thread(thread.clone()));
            layout.show_thread(chat, ids);
            self.settle(&before, layout, ids);
        }
        // What was put away may have come back with the thread.
        if away && self.0.sides.contains_key(&thread.key()) {
            self.unfold(layout, thread, ids);
        }
    }

    /// The panel of a thread comes back as it was, and the thread is the one that is worked in.
    fn unfold(&mut self, layout: &mut Layout, thread: &ThreadRef, ids: Ids) {
        let before = layout.clone();
        self.0.folded.remove(&thread.key());
        if let Some(side) = layout.side_of(thread).map(|side| side.id.clone()) {
            layout.focus_pane(&side, ids);
        }
        self.settle(&before, layout, ids);
    }

    /// It is no longer among what is put away.
    fn forget(&mut self, thread: &ThreadRef, surface: &str) {
        if let Some(side) = self.0.sides.get_mut(&thread.key()) {
            let key = content(thread, surface).key();
            for group in side.groups_mut() {
                group.all.retain(|one| one.key() != key);
            }
            if side.contents().next().is_none() {
                self.0.sides.remove(&thread.key());
                self.0.folded.remove(&thread.key());
            }
        }
    }

    /// The thread's terminals go behind its conversation, which comes to the front of its tabs, or
    /// what was there before they came.
    fn put_terminals_away(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        before: Option<&Before>,
        ids: Ids,
    ) {
        let to = self.usual("terminal:");
        let all = drawer(layout, thread, to);
        let Some(chat) = layout.chat_of(thread, None) else {
            return;
        };
        let talk = layout.tab_at(chat).id.clone();
        let side = layout.pane_at(chat);
        let is_other = |tab: &&Tab| !all.iter().any(|(one, _)| *one == tab.id);
        let was = before.and_then(|before| before.side.as_ref());
        let front = side.shown().filter(is_other).or_else(|| {
            let mut others = side.tabs.iter().filter(is_other);
            others.find(|tab| Some(&tab.content.key()) == was)
        });
        let front = front.map_or(talk, |tab| tab.id.clone());
        let behind = Destination::Pane {
            pane: side.id.clone(),
            index: Some(chat.tab + 1),
        };
        for from in [Where::Below, Where::Panel] {
            let there = all.iter().filter(|(_, stands)| *stands == from);
            let there: Vec<_> = there.map(|(tab, _)| tab.clone()).collect();
            layout.move_tabs(&there, &behind, ids);
        }
        // The panel came for them only.
        let stood = all.iter().any(|(_, stands)| *stands == Where::Panel);
        if stood && before.is_some_and(|before| before.folded) {
            layout.fold_panel(thread, &mut self.0);
        }
        layout.focus_tab(&front, ids);
    }

    /// The thread's terminals come where they belong, with the one in front that was.
    fn bring_terminals(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        front: Option<&Front>,
        ids: Ids,
    ) {
        let to = self.usual("terminal:");
        let was = |layout: &Layout, all: &[(String, Where)]| {
            let mut tabs = all.iter().map(|(tab, _)| tab);
            let key = |tab: &str| Some(layout.tab_at(layout.find_tab(tab)?).content.key());
            let was = tabs
                .find(|tab| front.is_some_and(|it| key(tab.as_str()).as_ref() == Some(&it.key)));
            was.cloned()
        };
        if front.is_some_and(|front| front.over)
            && let Some(tab) = was(layout, &drawer(layout, thread, to))
        {
            layout.focus_tab(&tab, ids);
            return;
        }
        if to == Where::Panel && self.0.folded.contains(&thread.key()) {
            self.unfold(layout, thread, ids);
        }
        let all = drawer(layout, thread, to);
        let at = |place: Where| -> Vec<String> {
            let there = all.iter().filter(|(_, stands)| *stands == place);
            there.map(|(tab, _)| tab.clone()).collect()
        };
        let there = at(to);
        // The one in front there can be behind the pane that is drawn alone.
        let shown = there.iter().find(|tab| is_shown(layout, tab)).cloned();
        let last = { shown.or_else(|| was(layout, &all)) }
            .or_else(|| there.last().cloned())
            .or_else(|| all.last().map(|(tab, _)| tab.clone()));
        for from in [Where::Tabs, Where::Below] {
            if from != to && there.is_empty() {
                layout.move_windows(&at(from), to, self.below_share(), ids);
            }
        }
        if let Some(last) = last {
            layout.focus_tab(&last, ids);
        }
    }

    /// The user opens a surface: its tab gets the keyboard, or it gets one. `launcher`: the new tab
    /// it was chosen in, whose place it takes.
    fn open(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        surface: &str,
        launcher: Option<&str>,
        ids: Ids,
    ) {
        self.bring(layout, thread, self.is_away(thread, surface), ids);
        let is_launcher = |layout: &Layout, tab: &str| {
            let at = layout.find_tab(tab);
            at.is_some_and(|at| layout.tab_at(at).content.is_launcher())
        };
        let launcher = launcher.filter(|tab| is_launcher(layout, tab));
        let mut to = self.usual(surface);
        if let Some(tab) = find(layout, thread, surface) {
            // A tab that would cover the conversation one reads goes beside it.
            let chat = layout.chat_of(thread, None).map(|at| layout.tab_at(at));
            let covers = chat.is_some_and(|chat| is_shown(layout, &chat.id));
            let covers = covers && layout.stands(&tab) == Some(Where::Tabs);
            if covers && to == Where::Panel && launcher.is_none() {
                layout.move_windows(std::slice::from_ref(&tab), to, 0.0, ids);
            }
            layout.focus_tab(&tab, ids);
            if let Some(launcher) = launcher {
                layout.close(launcher, ids);
            }
            return;
        }
        // A new tab of the panel that is in front there is to be filled, from elsewhere too.
        let empty = { layout.panel_of(thread) }
            .and_then(|panel| panel.shown())
            .filter(|tab| to == Where::Panel && tab.content.is_launcher())
            .map(|tab| tab.id.clone());
        if let Some(launcher) = launcher.or(empty.as_deref()) {
            layout.replace(launcher, content(thread, surface), false, ids);
            layout.focus_tab(launcher, ids);
            return;
        }
        if is_terminal(surface) {
            // Another one goes where those are: beside the one with the keyboard, or below.
            let stands = |tab: &str| layout.stands(tab);
            let focused = layout
                .tab()
                .filter(|tab| tab.content.thread() == Some(thread));
            let focused = focused.filter(|tab| surface_of(tab).is_some_and(is_terminal));
            let focused = focused.and_then(|tab| stands(&tab.id));
            let below = { drawer(layout, thread, to) }
                .iter()
                .any(|(_, at)| *at == Where::Below);
            to = focused.unwrap_or(if below { Where::Below } else { to });
        }
        let at = match to {
            Where::Tabs => self.1.new_tab_at(),
            _ => NewTabAt::AfterCurrent,
        };
        layout.open_window(content(thread, surface), to, at, self.below_share(), ids);
    }

    /// Goes to a page of a thread, or opens it among its tabs, or in the place of `launcher`. One of
    /// no thread comes into the pane with the keyboard.
    pub(super) fn open_page(
        &mut self,
        layout: &mut Layout,
        page: Content,
        launcher: Option<&str>,
        at: NewTabAt,
        ids: Ids,
    ) {
        if let Some(thread) = page.thread().cloned() {
            let key = page.key();
            let away = self.0.sides.get(&thread.key());
            let away = away.is_some_and(|side| side.contents().any(|one| one.key() == key));
            self.bring(layout, &thread, away, ids);
        }
        if let Some(there) = layout.find_content(&page) {
            let there = layout.tab_at(there).id.clone();
            layout.focus_tab(&there, ids);
            if let Some(launcher) = launcher {
                layout.close(launcher, ids);
            }
            return;
        }
        if let Some(launcher) = launcher.filter(|tab| layout.find_tab(tab).is_some()) {
            layout.replace(launcher, page, false, ids);
            layout.focus_tab(launcher, ids);
        } else if page.thread().is_some() {
            layout.open_window(page, Where::Tabs, at, 0.0, ids);
        } else {
            let blank = layout.tab().filter(|tab| tab.content.is_launcher());
            match blank.map(|tab| tab.id.clone()) {
                Some(blank) => layout.replace(&blank, page, false, ids),
                None => layout.open(page, Open::InPane, at, ids),
            }
        }
    }

    /// The agent, or the server, has opened a surface: it stands behind what is shown of the
    /// thread, and is put away with the rest where nothing is.
    fn add(&mut self, layout: &mut Layout, thread: &ThreadRef, surface: &str, ids: Ids) {
        if self.is_away(thread, surface) || find(layout, thread, surface).is_some() {
            return;
        }
        let terminal = is_terminal(surface);
        let to = if terminal {
            Where::Tabs
        } else {
            self.usual(surface)
        };
        let here = layout.side_of(thread).is_some();
        let others = drawer(layout, thread, Where::Below);
        let after = match to {
            Where::Panel => layout
                .panel_of(thread)
                .and_then(|panel| panel.active.clone()),
            // After its other terminals, or behind the conversation, where ⌘J takes it from.
            _ => {
                others
                    .last()
                    .filter(|_| terminal)
                    .map(|(tab, _)| tab.clone())
            }
            .or_else(|| {
                let chat = layout.chat_of(thread, None)?;
                Some(layout.tab_at(chat).id.clone())
            }),
        };
        if let Some(after) = after.filter(|_| here) {
            let tab = Tab::new(content(thread, surface), ids);
            layout.place_tabs(vec![tab], &Placement::After(after), None, false, ids);
            return;
        }
        let side = self.0.side_mut(thread);
        let to = match to {
            Where::Tabs if !side.below.all.is_empty() => Where::Below,
            to => to,
        };
        let group = side.group_mut(to);
        let first = group.all.is_empty();
        group.all.push(content(thread, surface));
        if first && to == Where::Panel {
            self.0.folded.insert(thread.key());
        }
    }

    /// Takes the place of the first of `instead` that has a tab, or is put away; the others of them
    /// go. False when none has a tab.
    fn take_place(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        surface: &str,
        instead: &[String],
        ids: Ids,
    ) -> bool {
        let tabs = instead.iter().filter(|one| *one != surface);
        let mut tabs = tabs.filter_map(|one| find(layout, thread, one));
        let (first, others): (_, Vec<_>) = (tabs.next(), tabs.collect());
        let there = find(layout, thread, surface).is_some();
        for one in instead.iter().filter(|one| *one != surface) {
            let known = there || first.is_some() || self.is_away(thread, surface);
            if known || !self.replace_away(thread, one, surface) {
                self.forget(thread, one);
            }
        }
        let Some(first) = first else {
            return false;
        };
        if there {
            layout.close(&first, ids);
        } else {
            self.forget(thread, surface);
            layout.replace(&first, content(thread, surface), false, ids);
        }
        for other in others {
            layout.close(&other, ids);
        }
        true
    }

    /// Among what is put away one becomes another. False when it is not there.
    fn replace_away(&mut self, thread: &ThreadRef, old: &str, new: &str) -> bool {
        let (old, new) = (content(thread, old).key(), content(thread, new));
        let Some(side) = self.0.sides.get_mut(&thread.key()) else {
            return false;
        };
        for group in side.groups_mut() {
            if let Some(one) = group.all.iter_mut().find(|one| one.key() == old) {
                if group.front.as_ref() == Some(&old) {
                    group.front = Some(new.key());
                }
                *one = new;
                return true;
            }
        }
        false
    }
}

impl Main {
    /// What the pane shows instead of a conversation.
    #[must_use]
    pub fn held(&self) -> Option<&Held> {
        self.held.as_ref()
    }

    /// The terminal the pane shows.
    #[must_use]
    pub fn held_terminal(&self) -> Option<&str> {
        match &self.held()?.surface {
            Surface::Terminal(terminal) => Some(terminal),
            _ => None,
        }
    }

    /// The surfaces of a thread that have a tab, or had one that was put away.
    pub(super) fn surfaces_of(&self, thread: &str) -> Vec<Surface> {
        let of = self.thread_ref(thread);
        let layout = self.layout();
        let tabs = layout.into_iter().flat_map(|layout| {
            let tabs = layout.surfaces_of(&of).into_iter();
            tabs.filter_map(|at| surface_of(layout.tab_at(at)))
        });
        { tabs.chain(self.companions().away(&of)) }
            .filter_map(|surface| self.companions().read(surface))
            .collect()
    }

    /// The surfaces of all threads that `which` picks: the thread and the surface's id.
    pub(super) fn surfaces_where(&self, which: impl Fn(&Surface) -> bool) -> Vec<(String, String)> {
        let tabs = self.layout().into_iter().flat_map(Layout::tabs);
        let tabs = tabs.filter_map(|tab| self.held_of(tab));
        let own = &self.tabs.environment;
        let away = { self.companions().0.sides.values() }.flat_map(|side| side.contents());
        let away = away.filter(|one| one.environment() == Some(own));
        let away = away.filter_map(|one| self.companions().held_in(one));
        { tabs.chain(away) }
            .filter(|held| which(&held.surface))
            .map(|held| (held.thread, held.surface.id()))
            .collect()
    }

    /// The terminals of a thread that have a tab, or had one that was put away.
    pub(super) fn terminals_of(&self, thread: &str) -> Vec<String> {
        let all = self.surfaces_of(thread).into_iter();
        all.filter_map(|surface| match surface {
            Surface::Terminal(terminal) => Some(terminal),
            _ => None,
        })
        .collect()
    }

    /// Those of them that belong below the conversation, and not to the side panel.
    pub(super) fn drawer_of(&self, thread: &str) -> Vec<String> {
        let (of, to) = (self.thread_ref(thread), self.terminals_go());
        let side = self.companions().0.sides.get(&of.key());
        let panel = side.filter(|_| to == Where::Panel);
        let panel = panel.into_iter().flat_map(|side| &side.panel.all);
        let away: Vec<&str> = { side.into_iter() }
            .flat_map(|side| side.tabs.all.iter().chain(&side.below.all))
            .chain(panel)
            .filter_map(|one| match one {
                Content::Surface { surface, .. } => Some(surface.as_str()),
                _ => None,
            })
            .collect();
        let there = self.layout().map(|layout| {
            let tabs = drawer(layout, &of, to).into_iter();
            let tabs = tabs.filter_map(|(tab, _)| Some(layout.tab_at(layout.find_tab(&tab)?)));
            tabs.filter_map(surface_of).collect()
        });
        let there: Vec<&str> = there.unwrap_or_default();
        { there.into_iter().chain(away) }
            .filter_map(|surface| Some(surface.strip_prefix("terminal:")?.to_owned()))
            .collect()
    }

    /// The tab of terminals of a thread that is in front, or was when they were put away.
    pub(super) fn front_terminal(&self, thread: &str) -> Option<String> {
        let of = self.thread_ref(thread);
        let all = self.drawer_of(thread);
        let key = |terminal: &String| content(&of, &format!("terminal:{terminal}")).key();
        let shown = |terminal: &&String| {
            self.layout().is_some_and(|layout| {
                layout
                    .visible()
                    .any(|tab| tab.content.key() == key(terminal))
            })
        };
        let side = self.companions().0.sides.get(&of.key());
        let front = |terminal: &&String| {
            side.is_some_and(|side| {
                [&side.below, &side.tabs]
                    .iter()
                    .any(|one| one.front == Some(key(terminal)))
            })
        };
        { all.iter().find(shown) }
            .or_else(|| all.iter().find(front))
            .or(all.last())
            .cloned()
    }

    /// The pane that shows this surface of a thread. There is never more than one.
    pub(crate) fn pane_showing(&self, thread: &str, surface: &str) -> Option<PaneId> {
        let shows = |main: &Self| {
            let held = main.held()?;
            (held.thread == thread && held.surface.id() == surface).then(|| main.pane())
        };
        self.of_all_panes(shows).into_iter().flatten().next()
    }

    /// Something of the open thread that `which` picks is on the screen.
    #[must_use]
    pub fn shows_beside(&self, which: impl Fn(&Surface) -> bool) -> bool {
        let thread = self.thread_id();
        let shows = |main: &Self| {
            { main.held() }
                .is_some_and(|held| Some(&*held.thread) == thread && which(&held.surface))
        };
        self.of_all_panes(shows).contains(&true)
    }

    /// Keeps what a tab's surface says of itself now, such as a new name.
    pub(super) fn note_surface(&mut self, surface: &Surface) {
        self.arrange_companions(|companions, _, _| companions.note(surface));
    }

    /// Opens a surface of a thread, in the place of the new tab it was chosen in if it was.
    pub(super) fn open_tab_of(&mut self, thread: &str, surface: &Surface, launcher: Option<&str>) {
        let thread = self.thread_ref(thread);
        self.arrange_companions(|companions, layout, ids| {
            let id = surface.id();
            companions.note(surface);
            // What is opened by itself is kept.
            if companions.0.previews.get(&thread.key()) == Some(&id) {
                companions.0.previews.remove(&thread.key());
            }
            companions.open(layout, &thread, &id, launcher, ids);
        });
    }

    /// Gives a thread a surface without showing it.
    pub(super) fn add_tab_of(&mut self, thread: &str, surface: &Surface) {
        let thread = self.thread_ref(thread);
        self.arrange_companions(|companions, layout, ids| {
            companions.note(surface);
            companions.add(layout, &thread, &surface.id(), ids);
        });
    }

    /// Gives a thread a terminal that the server has: a tab after its other terminals, or behind
    /// its conversation, where ⌘J puts them and takes them from.
    pub(super) fn add_terminal_tab(&mut self, thread: &str, terminal: String) {
        self.add_tab_of(thread, &Surface::Terminal(terminal));
    }

    /// Terminals of the open thread that all stand behind its conversation come below it again:
    /// one that is opened among them would come up over it. In a new tab it has its place.
    pub(super) fn bring_terminals_back(&mut self) {
        let focused = self.layout().and_then(Layout::tab);
        if focused.is_some_and(|tab| tab.content.is_launcher()) {
            return;
        }
        let Some(thread) = self.thread_id().map(|id| self.thread_ref(id)) else {
            return;
        };
        let shown = self.layout().is_some_and(|layout| {
            let mut tabs = drawer(layout, &thread, self.terminals_go()).into_iter();
            tabs.any(|(tab, _)| is_shown(layout, &tab))
        });
        if !shown {
            // Over the conversation is for the button's second press alone.
            if let Some(front) = &mut self.tabs.turned.front {
                front.over = false;
            }
            self.toggle_terminal_tabs();
        }
    }

    /// Shows a surface of a thread, without giving it the keyboard.
    pub(super) fn reveal_tab_of(&mut self, thread: &str, surface: &Surface) {
        let thread = self.thread_ref(thread);
        self.take_row();
        let worked = self.layout().and_then(Layout::pane).and_then(Pane::thread);
        let elsewhere = worked != Some(&thread);
        let reveal = |companions: &mut State, layout: &mut Layout, ids: Ids| {
            companions.note(surface);
            if layout.side_of(&thread).is_none() {
                companions.add(layout, &thread, &surface.id(), ids);
                return;
            }
            // The panel is of the thread that is worked in: another one's waits in its own.
            let id = surface.id();
            let waits = elsewhere && layout.panel_of(&thread).is_none();
            if waits && companions.usual(&id) == Where::Panel {
                let there = find(layout, &thread, &id);
                if there.as_ref().is_some_and(|tab| is_shown(layout, tab)) {
                    return;
                }
                if let Some(behind) = there {
                    layout.close(&behind, ids);
                }
                companions.0.reveal(&thread, content(&thread, &id));
                return;
            }
            let focused = layout.tab().map(|tab| tab.id.clone());
            companions.open(layout, &thread, &id, None, ids);
            if let Some(focused) = focused {
                layout.focus_tab(&focused, ids);
            }
        };
        self.behind(|main| main.arrange_companions(reveal));
    }

    /// Opens a surface in the place of the first of `instead` that has a tab. The keyboard goes
    /// there with `focus`. `preview`: the next file opened that way takes its place.
    pub(super) fn open_tab_instead(
        &mut self,
        thread: &str,
        surface: &Surface,
        instead: &[String],
        preview: Option<bool>,
        focus: bool,
    ) {
        let of = self.thread_ref(thread);
        let id = surface.id();
        self.arrange_companions(|companions, layout, ids| {
            companions.note(surface);
            let known = find(layout, &of, &id).is_some();
            let previews = &mut companions.0.previews;
            match preview {
                // One that is kept stays kept.
                Some(true) if !known => {
                    previews.insert(of.key(), id.clone());
                }
                Some(false) if previews.get(&of.key()) == Some(&id) => {
                    previews.remove(&of.key());
                }
                _ => {}
            }
            let placed = companions.take_place(layout, &of, &id, instead, ids);
            if focus {
                companions.open(layout, &of, &id, None, ids);
            } else if !placed {
                companions.add(layout, &of, &id, ids);
            }
        });
    }

    /// The file tab of a thread that the next file takes the place of.
    pub(super) fn preview_of(&self, thread: &str) -> Option<&String> {
        self.companions()
            .0
            .previews
            .get(&self.thread_ref(thread).key())
    }

    #[must_use]
    pub fn is_preview(&self, held: &Held) -> bool {
        self.preview_of(&held.thread) == Some(&held.surface.id())
    }

    /// Where "Terminals open" puts them.
    fn terminals_go(&self) -> Where {
        placed(&self.layout_prefs(), "terminal:")
    }

    /// ⌘J: the terminals go below their conversation, or where else "Terminals open" says, or
    /// behind it when one is drawn (`toggleThreadTerminalPane`, which first puts one that is drawn
    /// elsewhere where it belongs). False when the thread has none.
    pub(super) fn toggle_terminal_tabs(&mut self) -> bool {
        let Some(thread) = self.panel_thread() else {
            return false;
        };
        if self.drawer_of(&thread.thread).is_empty() {
            return false;
        }
        let to = self.terminals_go();
        let all = { self.layout() }.map_or_else(Vec::new, |layout| drawer(layout, &thread, to));
        let mut drawn: Vec<_> = { all.iter() }
            .filter(|(tab, _)| self.is_drawn_tab(tab))
            .collect();
        drawn.sort_by_key(|(_, stands)| *stands != to);
        let drawn = drawn.first().map(|(tab, _)| tab);
        // One that is a tab over the conversation, and none where they belong.
        let over = to != Where::Tabs && all.iter().all(|(_, stands)| *stands == Where::Tabs);
        let keyboard = self.layout().and_then(Layout::tab);
        let keyboard = keyboard.map(|tab| tab.content.key());
        let front = self.tabs.turned.front.take();
        let front = front.filter(|front| front.thread == thread);
        let before = self.tabs.turned.terminals.take();
        let before = before.filter(|before| before.thread == thread);
        let mut put_away = None;
        self.arrange_companions(|companions, layout, ids| {
            if let Some(drawn) = drawn {
                put_away = layout.find_tab(drawn).map(|at| Front {
                    thread: thread.clone(),
                    key: layout.tab_at(at).content.key(),
                    over,
                });
                let before = before.as_ref();
                companions.put_terminals_away(layout, &thread, before, ids);
                give_back(layout, keyboard.as_deref(), before, ids);
            } else {
                companions.bring_terminals(layout, &thread, front.as_ref(), ids);
            }
        });
        self.tabs.turned.front = put_away;
        true
    }

    /// The thread of the pane: also under a page, and in the side panel.
    pub(super) fn panel_thread(&self) -> Option<ThreadRef> {
        let own = self.thread_id().map(|id| self.thread_ref(id));
        own.or_else(|| {
            let place = self
                .layout()?
                .panes_shown()
                .find(|pane| pane.id == self.place());
            place?
                .thread()
                .filter(|of| of.environment == self.tabs.environment)
                .cloned()
        })
    }

    /// The pane that the buttons of the window's corner act in: that of the thread the keyboard
    /// is with, or else of the only conversation on the screen.
    pub(crate) fn panel_pane(&self) -> Option<PaneId> {
        if self.empty_panel_of().is_some() {
            return self.launcher_pane();
        }
        let own = self.panel_thread().map(|_| self.pane());
        own.or_else(|| self.card_pane())
    }

    /// The tab in front in the side panel, while that is of the pane's thread.
    fn panel_tab(&self) -> Option<&Tab> {
        let thread = self.panel_thread()?;
        self.layout()?.panel_of(&thread)?.shown()
    }

    /// What is on the screen of the pane's thread besides its conversation.
    pub(super) fn surfaces_shown(&self) -> Vec<String> {
        let Some((thread, layout)) = self.panel_thread().zip(self.layout()) else {
            return Vec::new();
        };
        let tabs = layout.visible().filter(
            |tab| matches!(&tab.content, Content::Surface { thread: of, .. } if *of == thread),
        );
        tabs.filter_map(surface_of).map(str::to_owned).collect()
    }

    /// The side panel is on the screen, with something of the pane's thread.
    #[must_use]
    pub fn side_pane_shown(&self) -> bool {
        self.panel_tab().is_some_and(|tab| self.draws_tab(&tab.id))
    }

    /// The terminals of the pane's thread are on the screen, below its conversation.
    #[must_use]
    pub fn drawer_shown(&self) -> bool {
        let Some((thread, layout)) = self.panel_thread().zip(self.layout()) else {
            return false;
        };
        let mut tabs = drawer(layout, &thread, self.terminals_go()).into_iter();
        tabs.any(|(tab, _)| self.is_drawn_tab(&tab))
    }

    /// The button of the corner: what stands beside the conversation fills the window, or every
    /// pane is shown again.
    pub(crate) fn toggle_panel_fill(&mut self) {
        self.toggle_side_fill(|_| {});
    }

    /// The tab is in front in its pane, and that is drawn.
    fn is_drawn_tab(&self, tab: &str) -> bool {
        self.layout().is_some_and(|layout| is_shown(layout, tab)) && self.draws_tab(tab)
    }

    /// A shown tab is drawn: its pane is not behind the one that has the window alone.
    fn draws_tab(&self, tab: &str) -> bool {
        !self.shows_one_pane() || self.focused_tab().is_some_and(|one| one.id == *tab)
    }

    /// The pane is the side panel: what "+" adds there is one of its tabs.
    pub(crate) fn is_side_pane(&self) -> bool {
        self.layout()
            .is_some_and(|layout| layout.is_panel(self.place()))
    }

    /// What stands beside the conversation has the keyboard in a window where the web app lays it
    /// over the conversation as a sheet: Escape is for it.
    #[must_use]
    pub(crate) fn panel_covers(&self) -> bool {
        self.is_sheet_wide() && { self.panel_tab().map(|tab| &tab.id) }
            .is_some_and(|side| self.focused_tab().is_some_and(|tab| tab.id == *side))
    }

    /// ⌥⌘B: the side panel goes away, or comes back as it was left (`toggleThreadSidePane`). False
    /// when the thread has nothing to show there.
    pub(crate) fn toggle_side_tabs(&mut self) -> bool {
        let Some(thread) = self.panel_thread() else {
            return true;
        };
        let mut done = true;
        let drawn = self.side_pane_shown();
        let keyboard = self.layout().and_then(Layout::tab);
        let keyboard = keyboard.map(|tab| tab.content.key());
        let before = self.tabs.turned.panel.take();
        let before = before.filter(|before| before.thread == thread);
        // A browser's page in front floats; set first, so that its socket goes on through the fold.
        let put_away = { self.panel_tab() }
            .filter(|_| drawn)
            .and_then(|tab| surface_of(tab).map(str::to_owned));
        self.float_on_close(&thread.thread, put_away.as_deref());
        self.arrange_companions(|companions, layout, ids| {
            if drawn {
                layout.fold_panel(&thread, &mut companions.0);
                give_back(layout, keyboard.as_deref(), before.as_ref(), ids);
                return;
            }
            companions.unfold(layout, &thread, ids);
            let shown = { layout.panel_of(&thread) }.and_then(|panel| panel.active.clone());
            if let Some(tab) = shown {
                layout.focus_tab(&tab, ids);
            } else if companions.usual("") == Where::Tabs {
                done = turn_windows(layout, &thread, ids);
            } else {
                done = false;
            }
        });
        done
    }

    /// The button of the side panel, or its key: it goes away or comes back; where nothing ever
    /// was, it is what can be opened, or the tab of "Side pane opens on".
    pub(crate) fn turn_side_pane(&mut self) {
        let before = self.before().filter(|_| !self.side_pane_shown());
        self.turning(|main| {
            if !main.toggle_side_tabs() {
                main.open_side_pane();
            }
        });
        if before.is_some() {
            self.tabs.turned.panel = before;
        }
    }

    /// The button of the terminals, or its key. False where a shell has no folder.
    pub(super) fn turn_terminals(&mut self) -> bool {
        let before = self.before().filter(|_| !self.drawer_shown());
        let done = self.turning(Self::toggle_or_open_terminal);
        if before.is_some() {
            self.tabs.turned.terminals = before;
        }
        done
    }

    fn before(&self) -> Option<Before> {
        Before::of(self.layout()?, &self.panel_thread()?)
    }

    fn turning<T>(&mut self, press: impl FnOnce(&mut Self) -> T) -> T {
        // One that would fill the window with the keyboard and now stands beside others: put away
        // like this, it does not cover them when it is back.
        let beside = { self.layout() }.filter(|_| !self.is_filled());
        let keys = beside.into_iter().flat_map(Layout::visible);
        let keys = keys.map(|tab| tab.content.key());
        let beside: Vec<_> = keys.filter(|key| self.fills(key)).collect();
        self.tabs.turned.turning = true;
        let done = press(self);
        self.tabs.turned.turning = false;
        for key in beside {
            if !{ self.layout() }.is_some_and(|layout| in_front(layout, &key).is_some()) {
                self.set_fills(key, false);
            }
        }
        done
    }

    /// The keyboard was moved from `before`: where a button took it from is no way back any more.
    pub(super) fn forget_turned(&mut self, before: Option<&Layout>) {
        // What is chosen in the empty side panel takes its tab: nothing has moved.
        let of = |layout: &Layout| layout.tab().map(|tab| tab.id.clone());
        let now = self.tabs.layout.as_ref().and_then(of);
        let turned = &mut self.tabs.turned;
        if !turned.turning && before.and_then(of) != now {
            turned.terminals = None;
            turned.panel = None;
            if let Some(front) = &mut turned.front {
                front.over = false;
            }
        }
    }

    /// The tab in front in the side panel gets the keyboard. False when there is none.
    pub(crate) fn focus_side_tab(&mut self) -> bool {
        let Some(tab) = self.panel_tab().map(|tab| tab.id.clone()) else {
            return false;
        };
        self.arrange_companions(|_, layout, ids| layout.focus_tab(&tab, ids));
        true
    }

    /// A surface of the open thread is on the screen, in this pane or another.
    pub(crate) fn in_sight(&self, surface: &Surface) -> bool {
        let Some(thread) = self.panel_thread() else {
            return false;
        };
        let key = content(&thread, &surface.id()).key();
        self.layout()
            .is_some_and(|layout| layout.visible().any(|tab| tab.content.key() == key))
    }

    /// The key of one surface: goes to its tab where that is hidden behind another; where it is
    /// on the screen, the panel goes away, or the conversation comes before it
    /// (`toggleThreadSurfaceTab`). False when it has no tab.
    pub(crate) fn toggle_tab_of(&mut self, surface: &Surface) -> bool {
        let Some(thread) = self.panel_thread() else {
            return true;
        };
        let id = surface.id();
        let mut done = true;
        let put_away = self.layout().and_then(|layout| {
            let tab = find(layout, &thread, &id)?;
            (is_shown(layout, &tab) && self.draws_tab(&tab)).then(|| id.clone())
        });
        let drawn = put_away.is_some();
        self.float_on_close(&thread.thread, put_away.as_deref());
        self.arrange_companions(|companions, layout, ids| {
            if companions.is_away(&thread, &id) {
                companions.unfold(layout, &thread, ids);
            }
            let Some(tab) = find(layout, &thread, &id) else {
                done = false;
                return;
            };
            if !drawn {
                layout.focus_tab(&tab, ids);
                return;
            }
            if layout.stands(&tab) == Some(Where::Panel) {
                layout.fold_panel(&thread, &mut companions.0);
                return;
            }
            let chat = layout.chat_of(&thread, None);
            if let Some(talk) = chat.map(|at| layout.tab_at(at).id.clone()) {
                layout.focus_tab(&talk, ids);
            }
        });
        done
    }

    /// The tab of the window that the pane shows, where that is not in the side panel: it covers
    /// the conversation, or stands below it.
    pub(super) fn window_off_panel(&self) -> Option<String> {
        let tab = self.tab_pane()?.shown()?.id.clone();
        (self.window_stands(&tab)? != Where::Panel).then_some(tab)
    }

    /// The conversation comes before this window, which stays among the tabs of its thread.
    pub(super) fn show_talk_before(&mut self, tab: &str) {
        let Some(thread) = self.panel_thread() else {
            return;
        };
        self.arrange_companions(|companions, layout, ids| {
            if layout.stands(tab) == Some(Where::Below) {
                let below = companions.below_share();
                layout.move_windows(&[tab.to_owned()], Where::Tabs, below, ids);
            }
            let chat = layout.chat_of(&thread, None);
            if let Some(talk) = chat.map(|at| layout.tab_at(at).id.clone()) {
                layout.focus_tab(&talk, ids);
            }
        });
    }

    /// The empty side panel, which offers what can be opened there.
    pub(crate) fn open_empty_panel(&mut self) {
        let Some(thread) = self.panel_thread() else {
            return;
        };
        if placed(&self.layout_prefs(), "") == Where::Tabs {
            self.new_tab();
            return;
        }
        self.arrange_companions(|companions, layout, ids| {
            let launcher = Content::panel_launcher(&thread, ids);
            let at = NewTabAt::AfterCurrent;
            layout.open_window(launcher, Where::Panel, at, companions.below_share(), ids);
        });
    }

    /// "+" of the side panel: a tab after the shown one that offers what can be opened there.
    pub(super) fn add_to_panel(&mut self) {
        let Some(thread) = self.panel_thread() else {
            return;
        };
        let at = self.layout_prefs().new_tab_at();
        self.arrange_companions(|_, layout, ids| {
            if let Some(there) = layout.empty_panel(&thread) {
                let tab = layout.tab_at(there).id.clone();
                layout.focus_tab(&tab, ids);
                return;
            }
            layout.open(Content::panel_launcher(&thread, ids), Open::InPane, at, ids);
        });
    }

    /// Puts windows of a thread among its tabs, into the side panel or below its conversation.
    /// They are what they were: only their tabs have moved.
    pub fn move_windows(&mut self, tabs: &[String], to: Where) {
        let of = self.layout().and_then(|layout| {
            let tab = layout.tab_at(layout.find_tab(tabs.first()?)?);
            tab.content.thread().cloned()
        });
        let Some(thread) = of else { return };
        self.rearrange_with(|companions, layout, ids| {
            if to == Where::Panel {
                companions.unfold(layout, &thread, ids);
            }
            layout.move_windows(tabs, to, companions.below_share(), ids);
        });
    }

    /// Where the tab stands, for a window of a thread. None for a conversation, and what is of no
    /// thread.
    #[must_use]
    pub fn window_stands(&self, tab: &str) -> Option<Where> {
        let layout = self.layout()?;
        let content = &layout.tab_at(layout.find_tab(tab)?).content;
        let window = !matches!(content, Content::Chat(_)) && content.thread().is_some();
        layout.stands(tab).filter(|_| window)
    }

    /// The new tab in front goes to the other place, so that what is chosen in it opens there. The
    /// pane it is in then.
    pub(crate) fn turn_launcher(&mut self) -> Option<PaneId> {
        let tab = self.shown_launcher()?.to_owned();
        let stands = self.window_stands(&tab)?;
        self.move_windows(std::slice::from_ref(&tab), other(stands));
        let shows = |main: &Self| (main.shown_launcher() == Some(&tab)).then(|| main.pane());
        self.of_all_panes(shows).into_iter().flatten().next()
    }

    /// The tab of the open thread's side that it had in front when it left the screen.
    pub(super) fn front_left(&self, thread: &str) -> Option<String> {
        let side = self
            .companions()
            .0
            .sides
            .get(&self.thread_ref(thread).key())?;
        side.tabs.front.clone()
    }

    /// The tab of a surface goes; what is behind it is not touched. What it was, if it was there.
    pub(super) fn drop_tab_of(&mut self, thread: &str, surface: &str) -> Option<Surface> {
        let mut open = self.surfaces_of(thread).into_iter();
        let was = open.find(|one| one.id() == surface)?;
        let of = self.thread_ref(thread);
        self.arrange_companions(|companions, layout, ids| {
            companions.forget(&of, surface);
            let previews = &mut companions.0.previews;
            if previews.get(&of.key()).is_some_and(|one| one == surface) {
                previews.remove(&of.key());
            }
            if let Some(tab) = find(layout, &of, surface) {
                layout.close(&tab, ids);
            }
        });
        Some(was)
    }
}

/// Something was put away. The keyboard stays where it was, and goes back to where it was before if
/// it was in that: `before` the press that brought it up. Else the conversation keeps it.
fn give_back(layout: &mut Layout, keyboard: Option<&str>, before: Option<&Before>, ids: Ids) {
    let stays = keyboard.and_then(|key| in_front(layout, key));
    let back = before.and_then(|before| in_front(layout, &before.keyboard));
    if let Some(tab) = stays.or(back) {
        layout.focus_tab(&tab, ids);
    }
}

/// ⌥⌘B where what stands beside a conversation opens in tabs: from one of these to the conversation,
/// and back to the last of them. False when there is none.
fn turn_windows(layout: &mut Layout, thread: &ThreadRef, ids: Ids) -> bool {
    let Some(chat) = layout.chat_of(thread, None) else {
        return false;
    };
    let talk = layout.tab_at(chat).id.clone();
    let side = layout.pane_at(chat);
    let shown = side.shown().filter(|tab| tab.id != talk);
    if let Some((tab, empty)) = shown.map(|tab| (tab.id.clone(), tab.content.is_launcher())) {
        if empty {
            layout.close(&tab, ids);
        }
        layout.focus_tab(&talk, ids);
        return true;
    }
    let window = |tab: &&Tab| surface_of(tab).is_some_and(|one| !is_terminal(one));
    let last = side.tabs.iter().rfind(window).map(|tab| tab.id.clone());
    if let Some(last) = &last {
        layout.focus_tab(last, ids);
    }
    last.is_some()
}

/// Where "the other place" is: the side panel from the tabs, the tabs from there.
#[must_use]
pub fn other(stands: Where) -> Where {
    match stands {
        Where::Tabs | Where::Below => Where::Panel,
        Where::Panel => Where::Tabs,
    }
}
