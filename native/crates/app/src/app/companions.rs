//! What a thread opens beside its conversation, as tabs of their own: its terminals. The other
//! surfaces are still tabs of the panel ([`super::right`]).
//!
//! - The tab is of the layout, the shell behind it is of [`super::terminal`]. A tab can go away and
//!   its shell go on: ⌘J puts the tabs behind the conversation, and when another thread takes the
//!   conversation's place they are put away with it ([`follow`]) and come back with it.
//! - A pane that shows one has no conversation. [`Held`] says of which thread it is, and
//!   [`Main::thread_id`] is that thread there.

use talia_native_client::tabs::{
    At, Companion, Content, Destination, Direction, Ids, Layout, NoRoom, Placement, PutAway, Tab,
    Target, ThreadRef, companion_share,
};

use super::Main;
use super::right::Surface;

/// What a pane shows instead of a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub thread: String,
    pub surface: Surface,
}

/// What was put away with its conversation.
#[derive(Clone, Default, PartialEq)]
pub(super) struct State(pub PutAway);

fn terminal_of(surface: &str) -> Option<&str> {
    surface.strip_prefix("terminal:")
}

/// What a tab of the layout shows of a thread. None for what this version does not know.
pub(super) fn held_by(tab: &Tab) -> Option<Held> {
    let Content::Surface { thread, surface } = &tab.content else {
        return None;
    };
    Some(Held {
        thread: thread.thread.clone(),
        surface: Surface::Terminal(terminal_of(surface)?.to_owned()),
    })
}

/// The one of these tabs that is shown, or the last.
fn front(layout: &Layout, tabs: &[At]) -> Option<At> {
    let shown = |at: &&At| layout.pane_at(**at).active.as_ref() == Some(&layout.tab_at(**at).id);
    tabs.iter().find(shown).or(tabs.last()).copied()
}

/// Opens tabs of a thread below its conversation, or beside those that are there already.
fn put(
    layout: &mut Layout,
    thread: &ThreadRef,
    surfaces: Vec<String>,
    share: Option<f64>,
    focus: bool,
    ids: Ids,
) {
    let chat = layout.chat_of(thread, None);
    let there = front(layout, &layout.surfaces_of(thread));
    let below = |at| Destination::split(&layout.pane_at(at).id, Direction::Down);
    let placement = match (there, chat) {
        (Some(at), _) => Placement::After(layout.tab_at(at).id.clone()),
        (None, Some(at)) => Placement::At(below(at)),
        (None, None) => match layout.pane() {
            Some(pane) => Placement::At(Destination::end_of(&pane.id)),
            None => return,
        },
    };
    let tab = |surface| {
        let thread = thread.clone();
        Tab::new(Content::Surface { thread, surface }, ids)
    };
    let tabs: Vec<Tab> = surfaces.into_iter().map(tab).collect();
    let Some(last) = tabs.last().map(|tab| tab.id.clone()) else {
        return;
    };
    let chat = chat.map(|at| layout.tab_at(at).id.clone());
    layout.place_tabs(tabs, &placement, Some(&last), focus, ids);
    if let (None, Some(chat)) = (there, chat) {
        size(layout, &last, &chat, share);
    }
}

fn size(layout: &mut Layout, tab: &str, chat: &str, share: Option<f64>) {
    let kind = Companion::Terminal;
    let share = share.unwrap_or_else(|| companion_share(kind));
    layout.share(tab, chat, kind, share, NoRoom::Shrink, 0.0);
}

impl State {
    fn measure(&mut self, layout: &Layout, thread: &ThreadRef) {
        let chat = layout.chat_of(thread, None);
        let tab = front(layout, &layout.surfaces_of(thread));
        if let (Some(chat), Some(tab)) = (chat, tab) {
            let (tab, chat) = (&layout.tab_at(tab).id, &layout.tab_at(chat).id);
            let share = layout.share_of(tab, chat, Companion::Terminal, NoRoom::Shrink);
            self.0.share = share.or(self.0.share);
        }
    }

    /// Takes a thread's tabs away, to come back with its conversation.
    fn hide(&mut self, layout: &mut Layout, thread: &ThreadRef, ids: Ids) {
        let tabs = layout.surfaces_of(thread);
        let (mut closed, mut surfaces) = (Vec::new(), Vec::new());
        for at in tabs {
            let tab = layout.tab_at(at);
            if let Content::Surface { surface, .. } = &tab.content {
                closed.push(tab.id.clone());
                surfaces.push(surface.clone());
            }
        }
        if !closed.is_empty() {
            layout.close_all(&closed, ids);
            self.0.hidden.insert(thread.thread.clone(), surfaces);
        }
    }

    fn show(&mut self, layout: &mut Layout, thread: &ThreadRef, focus: bool, ids: Ids) {
        if let Some(surfaces) = self.0.hidden.remove(&thread.thread) {
            put(layout, thread, surfaces, self.0.share, focus, ids);
        }
    }

    fn forget(&mut self, thread: &str, surface: &str) {
        if let Some(surfaces) = self.0.hidden.get_mut(thread) {
            surfaces.retain(|one| one != surface);
            if surfaces.is_empty() {
                self.0.hidden.remove(thread);
            }
        }
    }

    /// Another thread's conversation has taken the place of one: what stood beside that goes with
    /// it, and what went with the new one comes back (`followLayoutCompanions`).
    pub(super) fn follow(&mut self, before: &Layout, layout: &mut Layout, ids: Ids) {
        let focused = layout.tab().map(|tab| tab.id.clone());
        let swaps = before.swaps(layout);
        for swap in &swaps {
            if let Target::Thread(from) = &swap.from {
                self.measure(before, from);
                self.hide(layout, from, ids);
            }
            if let Target::Thread(to) = &swap.to {
                self.show(layout, to, false, ids);
            }
        }
        if let Some(focused) = focused.filter(|_| !swaps.is_empty()) {
            layout.focus_tab(&focused, ids);
        }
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

    /// The terminals of a thread that have a tab, or had one that was put away.
    pub(super) fn terminals_of(&self, thread: &str) -> Vec<String> {
        let of = self.thread_ref(thread);
        let layout = self.layout();
        let shown = layout.into_iter().flat_map(|layout| {
            let tabs = layout.surfaces_of(&of).into_iter();
            tabs.filter_map(|at| match &layout.tab_at(at).content {
                Content::Surface { surface, .. } => Some(surface),
                _ => None,
            })
        });
        let hidden = self.companions().0.hidden.get(thread);
        { shown.chain(hidden.into_iter().flatten()) }
            .filter_map(|surface| Some(terminal_of(surface)?.to_owned()))
            .collect()
    }

    /// Shows a terminal of the open thread in its tab, which it gets if it has none.
    pub(super) fn open_terminal_tab(&mut self, terminal: &str) {
        let Some(thread) = self.thread_id().map(|id| self.thread_ref(id)) else {
            return;
        };
        let surface = Surface::Terminal(terminal.to_owned()).id();
        let content = Content::Surface {
            thread: thread.clone(),
            surface: surface.clone(),
        };
        self.arrange_companions(|companions, layout, ids| {
            if let Some(at) = layout.find_content(&content) {
                let tab = layout.tab_at(at).id.clone();
                layout.focus_tab(&tab, ids);
                return;
            }
            companions.forget(&thread.thread, &surface);
            // Those that went away with the conversation come back too.
            companions.show(layout, &thread, false, ids);
            put(
                layout,
                &thread,
                vec![surface],
                companions.0.share,
                true,
                ids,
            );
        });
    }

    /// ⌘J: the terminals go below their conversation, or behind it when they are there
    /// (`toggleThreadTerminalPane`). False when the thread has none.
    pub(super) fn toggle_terminal_tabs(&mut self) -> bool {
        let Some(thread) = self.thread_id().map(|id| self.thread_ref(id)) else {
            return false;
        };
        if self.terminals_of(&thread.thread).is_empty() {
            return false;
        }
        self.arrange_companions(|companions, layout, ids| {
            let tabs = layout.surfaces_of(&thread);
            let Some(shown) = front(layout, &tabs) else {
                companions.show(layout, &thread, true, ids);
                return;
            };
            let tab = layout.tab_at(shown).id.clone();
            let on_screen = layout.visible().any(|one| one.id == tab);
            let Some(chat) = layout.chat_of(&thread, None) else {
                // Without its conversation there is no place to put it behind.
                if on_screen {
                    companions.hide(layout, &thread, ids);
                } else {
                    layout.focus_tab(&tab, ids);
                }
                return;
            };
            let below = shown.is_same_column(chat) && shown.pane == chat.pane + 1;
            let tabs = tabs.iter().map(|at| layout.tab_at(*at).id.clone());
            let tabs: Vec<_> = tabs.collect();
            let talk = layout.tab_at(chat).id.clone();
            let pane = layout.pane_at(chat).id.clone();
            if below && on_screen {
                companions.measure(layout, &thread);
                let index = Some(chat.tab + 1);
                layout.move_tabs(&tabs, &Destination::Pane { pane, index }, ids);
                layout.focus_tab(&talk, ids);
            } else {
                if !below {
                    let to = Destination::split(&pane, Direction::Down);
                    layout.move_tabs(&tabs, &to, ids);
                    size(layout, &tab, &talk, companions.0.share);
                }
                layout.focus_tab(&tab, ids);
            }
        });
        true
    }

    /// The tab of a terminal goes; what is behind it is not touched.
    pub(super) fn drop_terminal_tab(&mut self, thread: &str, surface: &str) {
        let content = Content::Surface {
            thread: self.thread_ref(thread),
            surface: surface.to_owned(),
        };
        let thread = thread.to_owned();
        self.arrange_companions(|companions, layout, ids| {
            companions.forget(&thread, surface);
            if let Some(at) = layout.find_content(&content) {
                let tab = layout.tab_at(at).id.clone();
                layout.close(&tab, ids);
            }
        });
    }

    /// The thread is put away: its terminals go with it, and come back when it is opened again.
    pub(super) fn hide_companions(&mut self, thread: &str) {
        let of = self.thread_ref(thread);
        let there = { self.layout() }.is_some_and(|layout| !layout.surfaces_of(&of).is_empty());
        if there {
            self.arrange_companions(|companions, layout, ids| companions.hide(layout, &of, ids));
        }
    }
}
