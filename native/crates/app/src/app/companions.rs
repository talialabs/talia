//! What a thread opens beside its conversation, as tabs of their own: its terminals below it, and
//! everything else, such as a diff or a file, right of it.
//!
//! - The tab is of the layout, what it shows is of the module it is about ([`super::changes`],
//!   [`super::file_tools`], [`super::terminal`] …), by its thread or its own id and not by the pane.
//!   So a tab can go to another pane, or away and come back, and nothing in it is lost.
//! - When another thread takes the conversation's place they are put away with it
//!   ([`State::follow`]) and come back with it. What the user has put away himself stays away
//!   ([`PutAway::folded`]).
//! - A pane that shows one has no conversation. [`Held`] says of which thread it is, and
//!   [`Main::thread_id`] is that thread there. [`Main::follow_turned`] asks for what it needs.

use std::collections::BTreeMap;

use talia_native_client::layout_prefs::LayoutPrefs;
use talia_native_client::tabs::{
    At, Companion, Content, Destination, Ids, Layout, NoRoom, Open, Placement, PutAway, Tab,
    Target, ThreadRef, companion_share,
};

use super::right::Surface;
use super::{Main, PaneId};

/// What a pane shows instead of a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub thread: String,
    pub surface: Surface,
}

/// What was put away with its conversation, and how Settings › Layout places it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct State(pub PutAway, pub LayoutPrefs, Vec<Beside>);

/// How wide what was just put beside a conversation is to be, of the two.
#[derive(Clone, PartialEq)]
struct Beside {
    tab: String,
    chat: String,
    share: f64,
}

fn terminal_of(surface: &str) -> Option<&str> {
    surface.strip_prefix("terminal:")
}

/// The terminals of a thread stand together, but for those that were opened in its side pane, where
/// the rest does. `thread` is its [`ThreadRef::key`].
fn kind_of(in_panel: &BTreeMap<String, Vec<String>>, thread: &str, surface: &str) -> Companion {
    let of = in_panel.get(thread);
    let panel = of.is_some_and(|all| all.iter().any(|one| one == surface));
    if terminal_of(surface).is_some() && !panel {
        Companion::Terminal
    } else {
        Companion::Panel
    }
}

fn surface_of(tab: &Tab) -> Option<&str> {
    match &tab.content {
        Content::Surface { surface, .. } => Some(surface),
        _ => None,
    }
}

fn is_shown(layout: &Layout, at: At) -> bool {
    layout.pane_at(at).active.as_ref() == Some(&layout.tab_at(at).id)
}

/// The one of these tabs that is shown, or the last.
fn front(layout: &Layout, tabs: &[At]) -> Option<At> {
    let shown = |at: &&At| is_shown(layout, **at);
    tabs.iter().find(shown).or(tabs.last()).copied()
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

impl State {
    fn kind_of(&self, thread: &ThreadRef, surface: &str) -> Companion {
        kind_of(&self.0.in_panel, &thread.key(), surface)
    }

    /// The tabs of a thread that stand together.
    fn tabs_of(&self, layout: &Layout, thread: &ThreadRef, kind: Companion) -> Vec<At> {
        let mut tabs = layout.surfaces_of(thread);
        tabs.retain(|at| {
            let surface = surface_of(layout.tab_at(*at));
            surface.is_some_and(|surface| self.kind_of(thread, surface) == kind)
        });
        tabs
    }

    /// The terminals of a thread are tabs of its conversation's pane, and none of them is shown.
    fn are_behind(&self, layout: &Layout, thread: &ThreadRef) -> bool {
        let tabs = self.tabs_of(layout, thread, Companion::Terminal);
        let Some(chat) = layout.chat_of(thread, None).filter(|_| !tabs.is_empty()) else {
            return false;
        };
        { tabs.into_iter() }.all(|at| at.is_same_pane(chat) && !is_shown(layout, at))
    }

    /// What stands beside a thread's conversation, in front in its pane: a surface, or the empty
    /// side pane.
    fn beside(&self, layout: &Layout, thread: &ThreadRef) -> Option<At> {
        const KIND: Companion = Companion::Panel;
        let chat = layout.chat_of(thread, None)?;
        let tabs = self.tabs_of(layout, thread, KIND).into_iter();
        tabs.chain(layout.empty_panel(thread))
            .find(|at| is_shown(layout, *at) && self.1.holds(layout, *at, chat, KIND))
    }

    /// A tab that is to come to the front in the pane of its conversation would cover it: while
    /// the conversation is in sight there it goes beside it, to what stands there.
    fn keep_talk_in_sight(&mut self, layout: &mut Layout, thread: &ThreadRef, tab: &str, ids: Ids) {
        const KIND: Companion = Companion::Panel;
        let (at, chat) = (layout.find_tab(tab), layout.chat_of(thread, None));
        let Some((at, chat)) = at.zip(chat).filter(|_| self.1.is_attached(KIND)) else {
            return;
        };
        let surface = surface_of(layout.tab_at(at));
        let panel = surface.is_some_and(|surface| self.kind_of(thread, surface) == KIND);
        if !panel || !at.is_same_pane(chat) || !is_shown(layout, chat) {
            return;
        }
        if let Some(there) = self.beside(layout, thread) {
            let to = Destination::Pane {
                pane: layout.pane_at(there).id.clone(),
                index: Some(there.tab + 1),
            };
            layout.move_tab(tab, &to, ids);
            return;
        }
        let talk = layout.tab_at(chat).id.clone();
        let to = self.1.destination(layout, chat, KIND);
        layout.move_tab(tab, &to, ids);
        self.size(layout, thread, tab, &talk, KIND);
    }

    /// The empty side panes of a thread go, by the ids of their tabs.
    fn close_empty(layout: &mut Layout, empty: Option<String>, ids: Ids) {
        if let Some(tab) = empty {
            layout.close(&tab, ids);
        }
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

    /// How large the user left it: what stands beside has one width for all threads, or one for
    /// each ("Shared panel width").
    fn share(&self, thread: &ThreadRef, kind: Companion) -> Option<f64> {
        match kind {
            Companion::Terminal => self.0.share,
            Companion::Panel if self.1.shared_width => self.0.panel_share,
            Companion::Panel => self.0.panel_shares.get(&thread.key()).copied(),
        }
    }

    /// Opens tabs of a thread beside its conversation, or after those that are there already.
    /// Without `active` a pane that is there keeps showing what it shows.
    fn put(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        surfaces: &[String],
        active: Option<&str>,
        focus: bool,
        ids: Ids,
    ) {
        let Some(kind) = surfaces.first().map(|one| self.kind_of(thread, one)) else {
            return;
        };
        let chat = layout.chat_of(thread, None);
        let prefs = self.1.clone();
        let mut there = self.tabs_of(layout, thread, kind);
        if kind == Companion::Panel {
            // After those of the conversation's own pane it would cover the conversation.
            let talk =
                chat.filter(|chat| focus && prefs.is_attached(kind) && is_shown(layout, *chat));
            there.retain(|at| talk.is_none_or(|talk| !at.is_same_pane(talk)));
            if there.is_empty() {
                there.extend(layout.empty_panel(thread));
            }
        }
        let there = front(layout, &there);
        let beside = |at| prefs.destination(layout, at, kind);
        // In the chat's own pane it stands behind the chat, unless the user asked for it.
        let behind =
            there.is_none() && !focus && matches!(chat.map(beside), Some(Destination::Pane { .. }));
        let placement = match (there, chat) {
            (Some(at), _) => Placement::After(layout.tab_at(at).id.clone()),
            (None, Some(at)) => Placement::At(beside(at)),
            (None, None) => match layout.pane() {
                Some(pane) => Placement::At(Destination::end_of(&pane.id)),
                None => return,
            },
        };
        let tabs = surfaces.iter();
        let tabs: Vec<Tab> = tabs
            .map(|one| Tab::new(content(thread, one), &mut *ids))
            .collect();
        let active = active.and_then(|active| surfaces.iter().position(|one| one == active));
        let active = active.and_then(|index| Some(tabs.get(index)?.id.clone()));
        let active = active.filter(|_| !behind);
        let first = tabs.first().map(|tab| tab.id.clone());
        let chat = chat.map(|at| layout.tab_at(at).id.clone());
        layout.place_tabs(tabs, &placement, active.as_deref(), focus, ids);
        if let (None, Some(chat), Some(first)) = (there, chat, first)
            && self.1.is_attached(kind)
        {
            self.size(layout, thread, &first, &chat, kind);
        }
    }

    /// A new column gets an even share of the room after the change, so the width is given to it
    /// after that ([`State::take_sizes`]).
    fn size(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        tab: &str,
        chat: &str,
        kind: Companion,
    ) {
        let drawn = self
            .share(thread, kind)
            .or_else(|| self.1.drawn_share(kind));
        let share = drawn.unwrap_or_else(|| companion_share(kind));
        match kind {
            Companion::Terminal => layout.share(tab, chat, kind, share, NoRoom::Shrink, 0.0),
            Companion::Panel => self.2.push(Beside {
                tab: tab.to_owned(),
                chat: chat.to_owned(),
                share,
            }),
        }
    }

    /// Gives what was put beside a conversation its width, once the columns share the room.
    pub(super) fn take_sizes(&mut self, layout: &mut Layout) {
        for Beside { tab, chat, share } in std::mem::take(&mut self.2) {
            layout.share(&tab, &chat, Companion::Panel, share, NoRoom::Shrink, 0.0);
        }
    }

    /// Remembers how large the tabs are beside their conversation.
    fn measure(&mut self, layout: &Layout, thread: &ThreadRef, kind: Companion) {
        let chat = layout.chat_of(thread, None);
        let empty = layout.empty_panel(thread);
        let empty = empty.filter(|_| kind == Companion::Panel);
        let tab = front(layout, &self.tabs_of(layout, thread, kind)).or(empty);
        if let (Some(chat), Some(tab)) = (chat, tab) {
            let (tab, chat) = (&layout.tab_at(tab).id, &layout.tab_at(chat).id);
            let share = layout.share_of(tab, chat, kind, NoRoom::Shrink);
            let Some(share) = share else { return };
            match kind {
                Companion::Terminal => self.0.share = Some(share),
                Companion::Panel if self.1.shared_width => self.0.panel_share = Some(share),
                Companion::Panel => {
                    self.0.panel_shares.insert(thread.key(), share);
                }
            }
        }
    }

    /// Takes a thread's tabs away, to come back with its conversation.
    fn hide(&mut self, layout: &mut Layout, thread: &ThreadRef, kind: Companion, ids: Ids) {
        let tabs = self.tabs_of(layout, thread, kind);
        let Some(shown) = front(layout, &tabs) else {
            return;
        };
        let surface = |at: At| surface_of(layout.tab_at(at)).map(str::to_owned);
        let closed: Vec<_> = { tabs.iter() }
            .map(|at| layout.tab_at(*at).id.clone())
            .collect();
        let surfaces: Vec<_> = tabs.iter().filter_map(|at| surface(*at)).collect();
        let key = thread.key();
        let in_panel = &self.0.in_panel;
        let fronts = self.0.fronts.entry(key.clone()).or_default();
        fronts.retain(|one| kind_of(in_panel, &key, one) != kind);
        fronts.extend(surface(shown));
        let hidden = self.0.hidden.entry(thread.key()).or_default();
        // The agent may have added some meanwhile, which are not on the screen yet.
        hidden.retain(|one| !surfaces.contains(one));
        hidden.splice(0..0, surfaces);
        let gone = |tab: &Tab| closed.contains(&tab.id);
        layout.close_where(gone, ids);
    }

    fn hidden(&self, thread: &str, kind: Companion) -> Vec<String> {
        let hidden = self.0.hidden.get(thread).into_iter().flatten();
        let of = |one: &&String| kind_of(&self.0.in_panel, thread, one) == kind;
        hidden.filter(of).cloned().collect()
    }

    /// Brings back what was put away, with `active` in front, or what was there before.
    fn show(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        kind: Companion,
        active: Option<&str>,
        focus: bool,
        ids: Ids,
    ) {
        let surfaces = self.hidden(&thread.key(), kind);
        if kind == Companion::Terminal && self.0.behind.remove(&thread.key()) && !focus {
            self.put_behind(layout, thread, &surfaces, ids);
            return;
        }
        let mut fronts = self.0.fronts.get(&thread.key()).into_iter().flatten();
        let was = fronts.find(|one| surfaces.contains(one)).cloned();
        for surface in &surfaces {
            self.forget(&thread.key(), surface);
        }
        if kind == Companion::Panel {
            self.0.folded.remove(&thread.key());
        }
        let active = active.map(str::to_owned).or(was);
        let active = active.or_else(|| surfaces.last().cloned());
        self.put(layout, thread, &surfaces, active.as_deref(), focus, ids);
    }

    /// Terminals of a thread stand behind its conversation, which stays as it is.
    fn put_behind(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        surfaces: &[String],
        ids: Ids,
    ) {
        let Some(chat) = layout.chat_of(thread, None) else {
            return;
        };
        for surface in surfaces {
            self.forget(&thread.key(), surface);
        }
        let after = Placement::After(layout.tab_at(chat).id.clone());
        let tabs = { surfaces.iter() }
            .map(|one| Tab::new(content(thread, one), &mut *ids))
            .collect();
        layout.place_tabs(tabs, &after, None, false, ids);
    }

    /// It is no longer among what is put away.
    fn forget(&mut self, thread: &str, surface: &str) {
        for of in [&mut self.0.hidden, &mut self.0.fronts] {
            if let Some(surfaces) = of.get_mut(thread) {
                surfaces.retain(|one| one != surface);
                if surfaces.is_empty() {
                    of.remove(thread);
                }
            }
        }
        if self.hidden(thread, Companion::Panel).is_empty() {
            self.0.folded.remove(thread);
        }
    }

    /// The user opens a surface: its tab gets the keyboard, or it gets one. What was put away
    /// comes back with it. `launcher`: the new tab it was chosen in, whose place it takes.
    fn open(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        surface: &str,
        launcher: Option<&str>,
        ids: Ids,
    ) {
        let launcher = launcher.filter(|tab| {
            let at = layout.find_tab(tab);
            at.is_some_and(|at| layout.tab_at(at).content.is_launcher())
        });
        // The empty side pane is there to be filled, also from the conversation.
        let empty = layout
            .empty_panel(thread)
            .map(|at| layout.tab_at(at).id.clone());
        let panel = self.kind_of(thread, surface) == Companion::Panel;
        let filled = launcher.is_some() && launcher == empty.as_deref();
        let launcher = launcher.or(empty.as_deref().filter(|_| panel));
        if let Some(tab) = find(layout, thread, surface) {
            self.keep_talk_in_sight(layout, thread, &tab, ids);
            layout.focus_tab(&tab, ids);
            if let Some(launcher) = launcher {
                layout.close(launcher, ids);
            }
            return;
        }
        if let Some(launcher) = launcher {
            self.forget(&thread.key(), surface);
            if filled && !panel {
                let terminals = self.0.in_panel.entry(thread.key()).or_default();
                terminals.push(surface.to_owned());
            }
            layout.replace(launcher, content(thread, surface), false, ids);
            layout.focus_tab(launcher, ids);
            return;
        }
        let hidden = self.0.hidden.entry(thread.key()).or_default();
        if !hidden.iter().any(|one| one == surface) {
            hidden.push(surface.to_owned());
        }
        let kind = self.kind_of(thread, surface);
        self.show(layout, thread, kind, Some(surface), true, ids);
    }

    /// The agent, or the server, has opened a surface: it stands behind what is shown of the
    /// thread, and is put away with the rest where nothing is.
    fn add(&mut self, layout: &mut Layout, thread: &ThreadRef, surface: &str, ids: Ids) {
        let kind = self.kind_of(thread, surface);
        let hidden = self.hidden(&thread.key(), kind);
        if hidden.iter().any(|one| one == surface) || find(layout, thread, surface).is_some() {
            return;
        }
        let empty = kind == Companion::Panel && layout.empty_panel(thread).is_some();
        if empty || !self.tabs_of(layout, thread, kind).is_empty() {
            self.put(layout, thread, &[surface.to_owned()], None, false, ids);
            return;
        }
        if hidden.is_empty() && kind == Companion::Panel {
            self.0.folded.insert(thread.key());
        }
        let hidden = self.0.hidden.entry(thread.key()).or_default();
        hidden.push(surface.to_owned());
    }

    /// Takes the place of the first of `instead` that has a tab; the others of them go. False when
    /// none has one.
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
        for one in instead.iter().filter(|one| *one != surface) {
            self.forget(&thread.key(), one);
        }
        let there = find(layout, thread, surface).is_some();
        let Some(first) = first else {
            return false;
        };
        if there {
            layout.close(&first, ids);
        } else {
            self.forget(&thread.key(), surface);
            layout.replace(&first, content(thread, surface), false, ids);
        }
        for other in others {
            layout.close(&other, ids);
        }
        true
    }

    /// Another thread's conversation has taken the place of one: what stood beside that goes with
    /// it, and what went with the new one comes back (`followLayoutCompanions`). The same where a
    /// page or a new tab was in front of the old one, which the web app does not see.
    pub(super) fn follow(&mut self, before: &Layout, layout: &mut Layout, ids: Ids) {
        let focused = layout.tab().map(|tab| tab.id.clone());
        let swaps = before.swaps(layout).into_iter();
        let swaps = swaps.map(|swap| (vec![swap.from], swap.to));
        let arrivals = before.arrivals(layout).into_iter();
        let arrivals = arrivals.map(|arrival| (arrival.behind, arrival.to));
        let changes: Vec<_> = swaps.chain(arrivals).collect();
        for (gone, to) in &changes {
            for kind in [Companion::Panel, Companion::Terminal] {
                for from in gone {
                    if let Target::Thread(from) = from {
                        if kind == Companion::Terminal && self.are_behind(before, from) {
                            self.0.behind.insert(from.key());
                        }
                        self.measure(before, from, kind);
                        self.hide(layout, from, kind, ids);
                        // Which it was is known as long as its conversation is there.
                        let empty = before.empty_panel(from);
                        let empty = empty.map(|at| before.tab_at(at).id.clone());
                        Self::close_empty(layout, empty, ids);
                    }
                }
                if let Target::Thread(to) = to {
                    let folded = self.0.folded.contains(&to.key());
                    if kind == Companion::Terminal || !folded {
                        self.show(layout, to, kind, None, false, ids);
                    }
                }
            }
        }
        if let Some(focused) = focused.filter(|_| !changes.is_empty()) {
            layout.focus_tab(&focused, ids);
        }
    }

    /// Puts all of these beside the conversation, as they are, with the shown one in front.
    fn gather(
        &mut self,
        layout: &mut Layout,
        thread: &ThreadRef,
        kind: Companion,
        chat: At,
        ids: Ids,
    ) {
        let tabs = self.tabs_of(layout, thread, kind);
        let Some(shown) = front(layout, &tabs) else {
            return;
        };
        let shown = layout.tab_at(shown).id.clone();
        let talk = layout.tab_at(chat).id.clone();
        let mut to = self.1.destination(layout, chat, kind);
        // Those of one pane go together.
        let mut left: Vec<String> = { tabs.iter() }
            .map(|at| layout.tab_at(*at).id.clone())
            .collect();
        while let Some(at) = left.first().and_then(|first| layout.find_tab(first)) {
            let here = |tab: &String| layout.pane_at(at).tabs.iter().any(|one| one.id == *tab);
            let (group, rest): (Vec<_>, Vec<_>) = left.into_iter().partition(here);
            layout.move_tabs(&group, &to, ids);
            if let Some(at) = group.first().and_then(|first| layout.find_tab(first)) {
                to = Destination::end_of(&layout.pane_at(at).id);
            }
            left = rest;
        }
        if self.1.is_attached(kind) {
            self.size(layout, thread, &shown, &talk, kind);
        }
        layout.focus_tab(&shown, ids);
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
        let hidden = self.companions().0.hidden.get(&of.key());
        let hidden = hidden.into_iter().flatten().map(String::as_str);
        { tabs.chain(hidden) }
            .filter_map(|surface| self.companions().read(surface))
            .collect()
    }

    /// The surfaces of all threads that `which` picks: the thread and the surface's id.
    pub(super) fn surfaces_where(&self, which: impl Fn(&Surface) -> bool) -> Vec<(String, String)> {
        let tabs = self.layout().into_iter().flat_map(Layout::tabs);
        let tabs = tabs.filter_map(|tab| self.held_of(tab));
        let own = self.thread_ref("").key();
        let hidden = self.companions().0.hidden.iter();
        let hidden = hidden.filter_map(|(key, all)| Some((key.strip_prefix(&own)?, all)));
        let hidden = hidden.flat_map(|(thread, all)| {
            let read = move |one: &String| {
                Some(Held {
                    thread: thread.to_owned(),
                    surface: self.companions().read(one)?,
                })
            };
            all.iter().filter_map(read)
        });
        { tabs.chain(hidden) }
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

    /// Those of them that belong below the conversation, and not to its side pane.
    pub(super) fn drawer_of(&self, thread: &str) -> Vec<String> {
        let of = self.thread_ref(thread);
        let mut all = self.terminals_of(thread);
        all.retain(|terminal| {
            let surface = Surface::Terminal(terminal.clone()).id();
            self.companions().kind_of(&of, &surface) == Companion::Terminal
        });
        all
    }

    /// The tab of terminals of a thread that is in front, or was when they were put away.
    pub(super) fn front_terminal(&self, thread: &str) -> Option<String> {
        const KIND: Companion = Companion::Terminal;
        let of = self.thread_ref(thread);
        let shown = self.layout().and_then(|layout| {
            let at = front(layout, &self.companions().tabs_of(layout, &of, KIND))?;
            surface_of(layout.tab_at(at)).map(str::to_owned)
        });
        let surface = shown.or_else(|| {
            let mut fronts = self.companions().0.fronts.get(&of.key())?.iter();
            let kind = |one: &str| self.companions().kind_of(&of, one);
            fronts.find(|one| kind(one) == KIND).cloned()
        })?;
        Some(surface.strip_prefix("terminal:")?.to_owned())
    }

    /// The pane that shows this surface of a thread. There is never more than one.
    pub(super) fn pane_showing(&self, thread: &str, surface: &str) -> Option<PaneId> {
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
        const KIND: Companion = Companion::Terminal;
        let thread = self.thread_ref(thread);
        let surface = Surface::Terminal(terminal);
        self.arrange_companions(|companions, layout, ids| {
            let first = companions.hidden(&thread.key(), KIND).is_empty()
                && companions.tabs_of(layout, &thread, KIND).is_empty();
            if first && layout.chat_of(&thread, None).is_some() {
                companions.put_behind(layout, &thread, &[surface.id()], ids);
            } else {
                companions.add(layout, &thread, &surface.id(), ids);
            }
        });
    }

    /// Terminals of the open thread that are all put away stand beside its conversation again:
    /// one that is opened among them would come up over it. In a new tab it has its place.
    pub(super) fn bring_terminals_back(&mut self) {
        let focused = self.layout().and_then(|layout| layout.tab());
        if focused.is_some_and(|tab| tab.content.is_launcher()) {
            return;
        }
        let Some(thread) = self.thread_id().map(|id| self.thread_ref(id)) else {
            return;
        };
        let shown = self.layout().is_some_and(|layout| {
            let tabs = self
                .companions()
                .tabs_of(layout, &thread, Companion::Terminal);
            tabs.into_iter().any(|at| is_shown(layout, at))
        });
        if !shown {
            self.toggle_terminal_tabs();
        }
    }

    /// Shows a surface of a thread, without giving it the keyboard.
    pub(super) fn reveal_tab_of(&mut self, thread: &str, surface: &Surface) {
        let thread = self.thread_ref(thread);
        self.arrange_companions(|companions, layout, ids| {
            let focused = layout.tab().map(|tab| tab.id.clone());
            companions.note(surface);
            companions.open(layout, &thread, &surface.id(), None, ids);
            if let Some(focused) = focused {
                layout.focus_tab(&focused, ids);
            }
        });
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

    /// ⌘J: the terminals go below their conversation, or behind it when they are there
    /// (`toggleThreadTerminalPane`). False when the thread has none.
    pub(super) fn toggle_terminal_tabs(&mut self) -> bool {
        const KIND: Companion = Companion::Terminal;
        let Some(thread) = self.thread_id().map(|id| self.thread_ref(id)) else {
            return false;
        };
        if self.drawer_of(&thread.thread).is_empty() {
            return false;
        }
        self.arrange_companions(|companions, layout, ids| {
            let tabs = companions.tabs_of(layout, &thread, KIND);
            let Some(shown) = front(layout, &tabs) else {
                companions.show(layout, &thread, KIND, None, true, ids);
                return;
            };
            let tab = layout.tab_at(shown).id.clone();
            let on_screen = layout.visible().any(|one| one.id == tab);
            let Some(chat) = layout.chat_of(&thread, None) else {
                // Without its conversation there is no place to put it behind.
                if on_screen {
                    companions.hide(layout, &thread, KIND, ids);
                } else {
                    layout.focus_tab(&tab, ids);
                }
                return;
            };
            if !companions.1.holds(layout, shown, chat, KIND) {
                companions.gather(layout, &thread, KIND, chat, ids);
            } else if on_screen {
                companions.measure(layout, &thread, KIND);
                let tabs = tabs.iter().map(|at| layout.tab_at(*at).id.clone());
                let tabs: Vec<_> = tabs.collect();
                let talk = layout.tab_at(chat).id.clone();
                let pane = layout.pane_at(chat).id.clone();
                let index = Some(chat.tab + 1);
                layout.move_tabs(&tabs, &Destination::Pane { pane, index }, ids);
                layout.focus_tab(&talk, ids);
            } else {
                layout.focus_tab(&tab, ids);
            }
        });
        true
    }

    /// The tab that stands beside the thread's conversation, in front in its pane.
    fn beside_talk(&self, thread: &ThreadRef) -> Option<&Tab> {
        let layout = self.layout()?;
        let shown = self.companions().beside(layout, thread)?;
        Some(layout.tab_at(shown))
    }

    /// The thread that the side pane of the keyboard's pane is about: an empty one is no pane of
    /// its thread.
    fn panel_thread(&self) -> Option<ThreadRef> {
        let own = self.thread_id().map(|id| self.thread_ref(id));
        own.or_else(|| self.empty_panel_of().cloned())
    }

    /// The pane that the buttons of the window's corner act in: that of the thread the keyboard
    /// is with, or else of the only conversation on the screen.
    pub(crate) fn panel_pane(&self) -> Option<PaneId> {
        if self.empty_panel_of().is_some() {
            return self.launcher_pane();
        }
        let own = self.thread_id().map(|_| self.pane());
        own.or_else(|| self.card_pane())
    }

    /// Something stands beside the conversation of the pane's thread, on the screen.
    #[must_use]
    pub fn side_pane_shown(&self) -> bool {
        let thread = self.panel_thread();
        let tab = thread.and_then(|thread| self.beside_talk(&thread));
        tab.is_some_and(|tab| self.draws_tab(&tab.id))
    }

    /// The terminals of the pane's thread are on the screen, below its conversation.
    #[must_use]
    pub fn drawer_shown(&self) -> bool {
        let Some((thread, layout)) = self.thread_id().zip(self.layout()) else {
            return false;
        };
        let thread = self.thread_ref(thread);
        let tabs = { self.companions() }.tabs_of(layout, &thread, Companion::Terminal);
        { tabs.into_iter() }.any(|at| is_shown(layout, at) && self.draws_tab(&layout.tab_at(at).id))
    }

    /// The button of the corner: what stands beside the conversation fills the window, or every
    /// pane is shown again.
    pub(crate) fn toggle_panel_fill(&mut self) {
        self.toggle_side_fill(|_| {});
    }

    /// A shown tab is drawn: its pane is not behind the one that has the window alone.
    fn draws_tab(&self, tab: &str) -> bool {
        !self.shows_one_pane() || self.focused_tab().is_some_and(|one| one.id == *tab)
    }

    /// The pane's own tab stands beside a conversation: what "+" adds there is one of them.
    pub(crate) fn is_side_pane(&self) -> bool {
        if self.empty_panel_of().is_some() {
            return true;
        }
        let Some(held) = self.held() else {
            return false;
        };
        let of = self.thread_ref(&held.thread);
        let talks = |tab: &Tab| matches!(tab.content, Content::Chat(_));
        let kind = self.companions().kind_of(&of, &held.surface.id());
        kind == Companion::Panel
            && !{ self.tab_pane() }.is_some_and(|pane| pane.tabs.iter().any(talks))
    }

    /// What stands beside the conversation has the keyboard in a window where the web app lays it
    /// over the conversation as a sheet: Escape is for it.
    #[must_use]
    pub(crate) fn panel_covers(&self) -> bool {
        let thread = self.panel_thread();
        self.is_sheet_wide()
            && thread
                .and_then(|thread| self.beside_talk(&thread).map(|tab| &tab.id))
                .is_some_and(|side| self.focused_tab().is_some_and(|tab| tab.id == *side))
    }

    /// ⌥⌘B: what stands beside the conversation goes away, or comes back as it was left
    /// (`toggleThreadSidePane`). False when the thread has nothing to show there.
    pub(crate) fn toggle_side_tabs(&mut self) -> bool {
        const KIND: Companion = Companion::Panel;
        let Some(thread) = self.panel_thread() else {
            return true;
        };
        let mut done = true;
        let drawn = self.side_pane_shown();
        // A browser's page in front floats; set first, so that its socket goes on through the fold.
        let put_away = { self.beside_talk(&thread) }
            .filter(|_| drawn)
            .and_then(|tab| surface_of(tab).map(str::to_owned));
        self.float_on_close(&thread.thread, put_away.as_deref());
        self.arrange_companions(|companions, layout, ids| {
            let chat = layout.chat_of(&thread, None);
            if let Some((beside, chat)) = companions.beside(layout, &thread).zip(chat) {
                if drawn {
                    let talk = layout.tab_at(chat).id.clone();
                    companions.fold(layout, &thread, ids);
                    layout.focus_tab(&talk, ids);
                } else {
                    let tab = layout.tab_at(beside).id.clone();
                    layout.focus_tab(&tab, ids);
                }
                return;
            }
            if !companions.tabs_of(layout, &thread, KIND).is_empty() {
                // Without its conversation there is nothing to put it beside.
                if let Some(chat) = chat {
                    companions.gather(layout, &thread, KIND, chat, ids);
                }
                return;
            }
            if companions.hidden(&thread.key(), KIND).is_empty() {
                done = false;
            } else {
                companions.show(layout, &thread, KIND, None, true, ids);
            }
        });
        done
    }

    /// The tab that stands beside the conversation and is seen gets the keyboard. False when
    /// there is none.
    pub(super) fn focus_side_tab(&mut self) -> bool {
        let Some(thread) = self.panel_thread() else {
            return false;
        };
        let mut found = false;
        self.arrange_companions(|companions, layout, ids| {
            if let Some(shown) = companions.beside(layout, &thread) {
                let tab = layout.tab_at(shown).id.clone();
                layout.focus_tab(&tab, ids);
                found = true;
            }
        });
        found
    }

    /// A surface of the open thread is on the screen, in this pane or another.
    pub(crate) fn in_sight(&self, surface: &Surface) -> bool {
        let Some(thread) = self.thread_id().map(|id| self.thread_ref(id)) else {
            return false;
        };
        let content = content(&thread, &surface.id());
        self.layout().is_some_and(|layout| {
            let at = layout.find_content(&content);
            at.is_some_and(|at| layout.visible().any(|one| one.id == layout.tab_at(at).id))
        })
    }

    /// The key of one surface: goes to its tab where that is hidden behind another; where it is
    /// on the screen, all that stands beside the conversation goes away
    /// (`toggleThreadSurfaceTab`). False when it has no tab.
    pub(crate) fn toggle_tab_of(&mut self, surface: &Surface) -> bool {
        let Some(thread) = self.panel_thread() else {
            return true;
        };
        let id = surface.id();
        let mut done = true;
        let put_away = self.layout().and_then(|layout| {
            let tab = &layout
                .tab_at(layout.find_content(&content(&thread, &id))?)
                .id;
            let shown = layout.visible().any(|one| one.id == *tab);
            (shown && self.draws_tab(tab)).then(|| id.clone())
        });
        let drawn = put_away.is_some();
        self.float_on_close(&thread.thread, put_away.as_deref());
        self.arrange_companions(|companions, layout, ids| {
            let Some(at) = layout.find_content(&content(&thread, &id)) else {
                done = false;
                return;
            };
            let tab = layout.tab_at(at).id.clone();
            if !drawn {
                companions.keep_talk_in_sight(layout, &thread, &tab, ids);
                layout.focus_tab(&tab, ids);
                return;
            }
            let chat = layout.chat_of(&thread, None);
            let talk = chat.map(|at| layout.tab_at(at).id.clone());
            companions.fold(layout, &thread, ids);
            if let Some(talk) = talk {
                layout.focus_tab(&talk, ids);
            }
        });
        done
    }

    /// The empty side pane beside the conversation, which offers what can be opened there.
    pub(crate) fn open_empty_panel(&mut self) {
        const KIND: Companion = Companion::Panel;
        let Some(thread) = self.panel_thread() else {
            return;
        };
        self.arrange_companions(|companions, layout, ids| {
            let Some(chat) = layout.chat_of(&thread, None) else {
                return;
            };
            let talk = layout.tab_at(chat).id.clone();
            let to = companions.1.destination(layout, chat, KIND);
            layout.place(Content::panel_launcher(&thread, ids), &to, ids);
            let tab = layout.tab().map(|tab| tab.id.clone());
            if let Some(tab) = tab.filter(|_| companions.1.is_attached(KIND)) {
                companions.size(layout, &thread, &tab, &talk, KIND);
            }
        });
    }

    /// "+" of the side pane: a tab after the shown one that offers what can be opened there.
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

    /// The tab of a surface goes; what is behind it is not touched. What it was, if it was there.
    pub(super) fn drop_tab_of(&mut self, thread: &str, surface: &str) -> Option<Surface> {
        let mut open = self.surfaces_of(thread).into_iter();
        let was = open.find(|one| one.id() == surface)?;
        let of = self.thread_ref(thread);
        self.arrange_companions(|companions, layout, ids| {
            companions.forget(&of.key(), surface);
            if let Some(terminals) = companions.0.in_panel.get_mut(&of.key()) {
                terminals.retain(|one| one != surface);
                if terminals.is_empty() {
                    companions.0.in_panel.remove(&of.key());
                }
            }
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

    /// The thread is put away: what is open of it goes with it, and comes back when it is opened
    /// again.
    pub(super) fn hide_companions(&mut self, thread: &str) {
        let of = self.thread_ref(thread);
        let there = { self.layout() }.is_some_and(|layout| {
            !layout.surfaces_of(&of).is_empty() || layout.empty_panel(&of).is_some()
        });
        if there {
            self.arrange_companions(|companions, layout, ids| {
                let empty = layout.empty_panel(&of);
                let empty = empty.map(|at| layout.tab_at(at).id.clone());
                State::close_empty(layout, empty, ids);
                for kind in [Companion::Panel, Companion::Terminal] {
                    companions.hide(layout, &of, kind, ids);
                }
            });
        }
    }
}

impl State {
    /// The threads that have something standing beside their conversation on the screen.
    fn beside_shown(&self, layout: &Layout) -> Vec<ThreadRef> {
        let mut threads = Vec::new();
        for tab in layout.visible() {
            if let Content::Surface { thread, surface } = &tab.content
                && self.kind_of(thread, surface) == Companion::Panel
                && !threads.contains(thread)
            {
                threads.push(thread.clone());
            }
        }
        threads
    }

    /// Remembers the widths on the screen, before "Shared panel width" is switched.
    pub(super) fn measure_widths(&mut self, layout: &Layout) {
        for thread in self.beside_shown(layout) {
            self.measure(layout, &thread, Companion::Panel);
        }
    }

    /// Draws what is on the screen as wide as the switch now says.
    pub(super) fn take_widths(&mut self, layout: &mut Layout) {
        if !self.1.is_attached(Companion::Panel) {
            return;
        }
        for thread in self.beside_shown(layout) {
            let tabs = self.tabs_of(layout, &thread, Companion::Panel);
            let chat = layout.chat_of(&thread, None);
            if let (Some(tab), Some(chat)) = (front(layout, &tabs), chat) {
                let tab = layout.tab_at(tab).id.clone();
                let chat = layout.tab_at(chat).id.clone();
                self.size(layout, &thread, &tab, &chat, Companion::Panel);
            }
        }
    }

    /// The user puts away what stands beside a conversation.
    fn fold(&mut self, layout: &mut Layout, thread: &ThreadRef, ids: Ids) {
        self.measure(layout, thread, Companion::Panel);
        let empty = layout.empty_panel(thread);
        let empty = empty.map(|at| layout.tab_at(at).id.clone());
        Self::close_empty(layout, empty, ids);
        self.hide(layout, thread, Companion::Panel, ids);
        self.0.folded.insert(thread.key());
    }
}
