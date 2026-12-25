//! What talia's window does otherwise than the web app: the tabs are those of one thread.
//!
//! - A *side* is a pane with one conversation. Its other tabs are windows of that thread: its
//!   terminals, files, pages. A second thread is never a tab of it; it gets a side of its own.
//! - *Below* a side, in its column, may stand a pane with windows of the same thread.
//! - The *side panel* is the last column, one for the window. It shows windows of the thread one is
//!   working in, and changes with it ([`Workspace::panel`]).
//!
//! [`Layout::settle`] makes this so after every change: what has no place now is put away with its
//! thread ([`PutAway::sides`]), and what was put away with a thread that is on the screen comes
//! back. Nothing that is put away is closed.

use super::kept::{Group, PutAway, Side};
use super::*;

/// Where a window of a thread stands, or is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// A tab beside its conversation's own.
    Tabs,
    Panel,
    /// Under its conversation.
    Below,
}

impl Content {
    /// The thread it belongs to.
    #[must_use]
    pub fn thread(&self) -> Option<&ThreadRef> {
        match self {
            Self::Chat(Target::Thread(thread))
            | Self::Surface { thread, .. }
            | Self::Page {
                thread: Some(thread),
                ..
            }
            | Self::Launcher {
                context: Some(Target::Thread(thread)),
                ..
            } => Some(thread),
            _ => None,
        }
    }

    fn is_chat(&self) -> bool {
        matches!(self, Self::Chat(_))
    }

    /// A window of a thread, which is put away with it. A new tab is not.
    fn is_window(&self) -> bool {
        matches!(self, Self::Surface { .. } | Self::Page { .. })
    }
}

fn chat(thread: &ThreadRef) -> Content {
    Content::Chat(Target::Thread(thread.clone()))
}

impl Tab {
    fn is_of(&self, thread: &ThreadRef) -> bool {
        self.content.thread() == Some(thread)
    }
}

impl Pane {
    /// The thread whose conversation is a tab of it.
    #[must_use]
    pub fn talk(&self) -> Option<&ThreadRef> {
        let mut chats = self.tabs.iter().filter(|tab| tab.content.is_chat());
        chats.find_map(|tab| tab.content.thread())
    }

    fn has_chat(&self) -> bool {
        self.tabs.iter().any(|tab| tab.content.is_chat())
    }

    /// The thread it shows something of.
    #[must_use]
    pub fn thread(&self) -> Option<&ThreadRef> {
        let shown = self.shown().and_then(|tab| tab.content.thread());
        let shown = shown.filter(|thread| self.talk().is_none_or(|talk| talk == *thread));
        shown.or_else(|| self.talk())
    }
}

/// Reading.
impl Layout {
    /// The side panel, while it is on the screen.
    #[must_use]
    pub fn panel(&self) -> Option<&Pane> {
        let workspace = self.workspace();
        let id = workspace.panel.as_ref()?;
        workspace.panes().find(|pane| pane.id == *id)
    }

    #[must_use]
    pub fn is_panel(&self, pane: &str) -> bool {
        self.panel().is_some_and(|panel| panel.id == pane)
    }

    /// The side panel, if it is this thread's.
    #[must_use]
    pub fn panel_of(&self, thread: &ThreadRef) -> Option<&Pane> {
        self.panel().filter(|panel| panel.thread() == Some(thread))
    }

    /// The pane with the thread's conversation among its tabs.
    #[must_use]
    pub fn side_of(&self, thread: &ThreadRef) -> Option<&Pane> {
        let mut panes = self.workspace().panes();
        panes.find(|pane| pane.talk() == Some(thread))
    }

    /// The pane under the thread's conversation.
    #[must_use]
    pub fn below(&self, thread: &ThreadRef) -> Option<&Pane> {
        let side = self.side_of(thread)?;
        let column = self.column_at(self.find_pane(&side.id)?);
        let of = |pane: &&Pane| !pane.has_chat() && pane.thread() == Some(thread);
        column.panes.iter().find(of)
    }

    /// The panes with a conversation, or with nothing yet, from the left: not the panel, nor what
    /// is below a conversation.
    pub fn sides(&self) -> impl Iterator<Item = &Pane> {
        let panes = self.workspace().panes();
        panes.filter(|pane| {
            let company = !pane.has_chat() && pane.thread().is_some();
            !self.is_panel(&pane.id) && !company
        })
    }

    /// Where a tab stands.
    #[must_use]
    pub fn stands(&self, tab: &str) -> Option<Where> {
        let pane = self.pane_at(self.find_tab(tab)?);
        Some(if self.is_panel(&pane.id) {
            Where::Panel
        } else if !pane.has_chat() && pane.thread().is_some() {
            Where::Below
        } else {
            Where::Tabs
        })
    }

    /// The side a thread that is opened goes into: the one with the keyboard, or the one whose
    /// window has it.
    #[must_use]
    pub fn front_side(&self) -> Option<&Pane> {
        let focused = self.pane()?;
        if self.sides().any(|side| side.id == focused.id) {
            return Some(focused);
        }
        let of = focused.thread().and_then(|thread| self.side_of(thread));
        of.or_else(|| self.sides().next())
    }

    /// The panel's share of itself and a column of the others.
    #[must_use]
    pub fn panel_share(&self) -> Option<f64> {
        let panel = self.panel()?.id.clone();
        let (mut own, mut others, mut count) = (0.0, 0.0, 0.0);
        for column in &self.workspace().columns {
            if column.panes.iter().any(|pane| pane.id == panel) {
                own = column.width;
            } else {
                others += column.width;
                count += 1.0;
            }
        }
        (count > 0.0 && own > 0.0).then(|| own / (own + others / count))
    }

    /// Below's share of itself and the conversation above.
    #[must_use]
    pub fn below_share(&self, thread: &ThreadRef) -> Option<f64> {
        let (below, side) = (self.below(thread)?.size, self.side_of(thread)?.size);
        Some(below / (below + side))
    }
}

fn differs(one: f64, other: f64) -> bool {
    (one - other).abs() > 2e-3
}

impl Layout {
    /// The panel gets this share, the others keep theirs among themselves.
    pub fn size_panel(&mut self, share: f64) {
        let Some(panel) = self.panel().map(|pane| pane.id.clone()) else {
            return;
        };
        let shown = self.shown_index();
        let columns = &mut self.workspaces[shown].columns;
        let is_panel = |column: &Column| column.panes.iter().any(|pane| pane.id == panel);
        let total: f64 = columns.iter().map(|column| column.width).sum();
        let others: f64 = { columns.iter() }
            .filter(|column| !is_panel(column))
            .map(|column| column.width)
            .sum();
        let count = columns.len() as f64 - 1.0;
        if count < 1.0 || others <= 0.0 {
            return;
        }
        let share = share.clamp(0.15, 0.85);
        let own = total * share / (share + count * (1.0 - share));
        for column in columns {
            column.width = if is_panel(column) {
                own
            } else {
                column.width * (total - own) / others
            };
        }
    }

    /// What is below the conversation gets this share.
    pub fn size_below(&mut self, thread: &ThreadRef, share: f64) {
        let sizes = self.below(thread).zip(self.side_of(thread));
        let Some((below, side)) = sizes else { return };
        let pair = below.size + side.size;
        let (below, side) = (below.id.clone(), side.id.clone());
        let share = share.clamp(0.15, 0.85);
        for pane in self.panes_mut() {
            if pane.id == below {
                pane.size = pair * share;
            } else if pane.id == side {
                pane.size = pair * (1.0 - share);
            }
        }
    }

    /// The panel shows another thread's windows than before, or beside other columns.
    #[must_use]
    pub fn panel_changed(&self, before: &Self) -> bool {
        let of = |layout: &Self| {
            let thread = layout.panel()?.thread().cloned();
            Some((thread, layout.workspace().columns.len()))
        };
        of(self).is_some_and(|now| of(before) != Some(now))
    }
}

impl PutAway {
    /// How large the person left the panel and what is below, measured before a change. `usual` is
    /// what they have when nobody touched them.
    pub fn measure(&mut self, layout: &Layout, shared: bool, usual: (f64, f64)) {
        let panel = layout.panel().and_then(Pane::thread);
        if let Some((thread, now)) = panel.zip(layout.panel_share())
            && differs(now, self.panel_share_of(thread, shared).unwrap_or(usual.0))
        {
            if shared {
                self.panel_share = Some(now);
            } else {
                self.panel_shares.insert(thread.key(), now);
            }
        }
        let below = layout.sides().filter_map(Pane::talk);
        let mut below = below.filter_map(|thread| layout.below_share(thread));
        let was = self.share.unwrap_or(usual.1);
        if let Some(now) = below.find(|now| differs(*now, was)) {
            self.share = Some(now);
        }
    }

    #[must_use]
    pub fn panel_share_of(&self, thread: &ThreadRef, shared: bool) -> Option<f64> {
        if shared {
            self.panel_share
        } else {
            self.panel_shares.get(&thread.key()).copied()
        }
    }

    /// What is put away of a thread, to add to it.
    pub fn side_mut(&mut self, thread: &ThreadRef) -> &mut Side {
        self.sides.entry(thread.key()).or_default()
    }

    /// It is in front in the panel of its thread when the person goes there.
    pub fn reveal(&mut self, thread: &ThreadRef, content: Content) {
        let key = content.key();
        let panel = &mut self.side_mut(thread).panel;
        if !panel.all.iter().any(|one| one.key() == key) {
            panel.all.push(content);
        }
        panel.front = Some(key);
        self.folded.remove(&thread.key());
    }

    /// These go away with their thread. `front`: the one that was shown.
    fn put(&mut self, thread: &ThreadRef, to: Where, tabs: Vec<Tab>, front: Option<&str>) {
        let place = tabs.iter().position(|tab| tab.content.is_chat());
        let shown = { tabs.iter() }.find(|tab| Some(tab.id.as_str()) == front);
        let shown = shown.map(|tab| tab.content.key());
        let mut windows: Vec<Content> = { tabs.into_iter() }
            .map(|tab| tab.content)
            .filter(Content::is_window)
            .collect();
        if windows.is_empty() {
            return;
        }
        let group = self.side_mut(thread).group_mut(to);
        let is_new = |one: &Content| !windows.iter().any(|window| window.key() == one.key());
        // Some may have been added meanwhile, which were not on the screen yet.
        let mut added = std::mem::take(&mut group.all);
        added.retain(is_new);
        windows.append(&mut added);
        group.all = windows;
        group.front = shown.or(group.front.take());
        group.chat = place.unwrap_or(0);
    }

    fn take(&mut self, thread: &ThreadRef, from: Where) -> Group {
        let key = thread.key();
        let Some(side) = self.sides.get_mut(&key) else {
            return Group::default();
        };
        let group = std::mem::take(side.group_mut(from));
        if side.is_empty() {
            self.sides.remove(&key);
        }
        group
    }
}

/// The rule.
impl Layout {
    /// What holds after every change, see the top of this file. `below` is the share that what
    /// comes below a conversation gets. With `hold` the panel stays as it is although one goes to
    /// another thread: the press that does it is not over yet, and nothing moves under the pointer.
    pub fn settle(&mut self, before: &Self, put: &mut PutAway, below: f64, hold: bool, ids: Ids) {
        for pane in self.panes_mut() {
            for tab in &mut pane.tabs {
                tab.hold = Hold::Kept;
            }
        }
        self.find_panel(ids);
        let worked = self.pane().and_then(Pane::thread).cloned();
        self.leave_closed(before, put);
        self.part_threads(before, put);
        self.sort_company(put, ids);
        self.keep_keyboard(worked.as_ref());
        self.normalize_shown(ids);
        self.bring_back(put, below, ids);
        if !hold
            || self.panel().is_some_and(|panel| {
                let side = panel.thread().and_then(|thread| self.side_of(thread));
                side.is_none() || panel.tabs.is_empty()
            })
        {
            self.follow_work(put, ids);
        }
        self.one_page_of_a_kind();
        self.normalize(ids);
    }

    fn shown_mut(&mut self) -> &mut Workspace {
        let shown = self.shown_index();
        &mut self.workspaces[shown]
    }

    /// The pane with the keyboard may have gone: that of its thread has it then.
    fn keep_keyboard(&mut self, worked: Option<&ThreadRef>) {
        let there = |pane: &Pane| {
            let of = pane.thread();
            let lone = self.is_panel(&pane.id) && of.is_some_and(|of| self.side_of(of).is_none());
            !pane.tabs.is_empty() && !lone
        };
        if self.pane().is_some_and(there) {
            return;
        }
        let to = worked.and_then(|thread| self.side_of(thread));
        let to = to.or_else(|| self.sides().find(|side| !side.tabs.is_empty()));
        self.shown_mut().focused = to.map(|side| side.id.clone());
    }

    /// Without the blank that [`Layout::normalize`] fills an empty workspace with.
    fn normalize_shown(&mut self, ids: Ids) {
        if self.workspace().panes().any(|pane| !pane.tabs.is_empty()) {
            self.normalize(ids);
        }
    }

    /// The panel is alone in the last column. A pane with a conversation is none.
    fn find_panel(&mut self, ids: Ids) {
        let Some(id) = self.panel().map(|pane| pane.id.clone()) else {
            self.shown_mut().panel = None;
            return;
        };
        let Some(at) = self.find_pane(&id) else {
            return;
        };
        let workspace = self.shown_mut();
        if workspace.columns[at.column].panes[at.pane].has_chat() {
            workspace.panel = None;
            return;
        }
        if workspace.columns[at.column].panes.len() == 1 {
            let column = workspace.columns.remove(at.column);
            workspace.columns.push(column);
            return;
        }
        let mut panel = workspace.columns[at.column].panes.remove(at.pane);
        panel.size = 1.0;
        let width = workspace.columns[at.column].width;
        workspace.columns.push(Column::of(panel, width, ids));
    }

    /// The conversation was closed: its side goes, with all that stands with it.
    fn leave_closed(&mut self, before: &Self, put: &mut PutAway) {
        for was in before.workspace().panes() {
            let Some(thread) = was.talk().cloned() else {
                continue;
            };
            if self.chat_of(&thread, None).is_some() {
                continue;
            }
            let place = was.tabs.iter().position(|tab| tab.content.is_chat());
            let panel = self.panel().map(|panel| panel.id.clone());
            for pane in self.panes_mut() {
                let to = if Some(&pane.id) == panel.as_ref() {
                    Where::Panel
                } else if pane.id == was.id {
                    Where::Tabs
                } else {
                    Where::Below
                };
                let front = pane.active.clone();
                let own = take_out(pane, |tab| tab.is_of(&thread));
                let had = own.iter().any(|tab| tab.content.is_window());
                put.put(&thread, to, own, front.as_deref());
                if had && to == Where::Tabs {
                    let group = &mut put.side_mut(&thread).tabs;
                    group.chat = place.unwrap_or(0);
                    // It was in front when it was closed, and is when the thread is back.
                    if was.shown().is_some_and(|tab| tab.content.is_chat()) {
                        group.front = Some(chat(&thread).key());
                    }
                }
            }
        }
        // The keyboard goes to what is left, not to the panel of what is gone.
        self.shown_mut()
            .columns
            .retain(|column| column.panes.iter().any(|pane| !pane.tabs.is_empty()));
    }

    /// A pane with conversations keeps one, and the windows of that thread.
    fn part_threads(&mut self, before: &Self, put: &mut PutAway) {
        let there: Vec<ThreadRef> = { self.tabs() }
            .filter(|tab| tab.content.is_chat())
            .filter_map(|tab| tab.content.thread().cloned())
            .collect();
        for pane in self.shown_mut().panes_mut() {
            let shown = pane.shown().and_then(|tab| tab.content.thread());
            let has = |thread: &&ThreadRef| {
                let mut tabs = pane.tabs.iter();
                tabs.any(|tab| tab.content.is_chat() && tab.is_of(thread))
            };
            let Some(owner) = shown.filter(has).or(pane.talk()).cloned() else {
                continue;
            };
            let was = before.find_pane(&pane.id).map(|at| before.pane_at(at));
            let was = was.and_then(|was| was.active.clone());
            for other in others(pane, &owner) {
                let own = take_out(pane, |tab| tab.is_of(&other));
                let whole = own.iter().any(|tab| tab.content.is_chat());
                let to = if !whole && there.contains(&other) {
                    Where::Panel
                } else {
                    Where::Tabs
                };
                put.put(&other, to, own, was.as_deref());
            }
            adopt(pane, &owner);
        }
    }

    /// Panes without a conversation: below their own, or in the panel, or with it brought back.
    fn sort_company(&mut self, put: &mut PutAway, ids: Ids) {
        let panel = self.panel().map(|panel| panel.id.clone());
        let place = |layout: &Self, thread: &ThreadRef| {
            layout.chat_of(thread, None).map(|at| (at.column, at.pane))
        };
        let panes: Vec<String> = { self.workspace().panes() }
            .filter(|pane| !pane.has_chat() && Some(&pane.id) != panel.as_ref())
            .map(|pane| pane.id.clone())
            .collect();
        for id in panes {
            let Some(at) = self.find_pane(&id) else {
                continue;
            };
            let Some(owner) = self.pane_at(at).thread().cloned() else {
                continue;
            };
            for other in others(self.pane_at(at), &owner) {
                let own = take_out(self.pane_at_mut(at), |tab| tab.is_of(&other));
                put.put(&other, Where::Tabs, own, None);
            }
            adopt(self.pane_at_mut(at), &owner);
            let has_window = { self.pane_at(at).tabs.iter() }.any(|tab| tab.content.is_window());
            match place(self, &owner) {
                Some((column, _)) if column == at.column => {}
                // A new tab of a thread that is elsewhere is a side with nothing in it yet.
                _ if !has_window => {
                    for tab in &mut self.pane_at_mut(at).tabs {
                        if let Content::Launcher { context, .. } = &mut tab.content {
                            *context = None;
                        }
                    }
                }
                Some(_) => {
                    let front = self.pane_at(at).active.clone();
                    let own = take_out(self.pane_at_mut(at), |_| true);
                    put.put(&owner, Where::Panel, own, front.as_deref());
                    put.folded.remove(&owner.key());
                }
                // It stood below one that has gone.
                None if self.column_at(at).panes.len() > 1 => {
                    let front = self.pane_at(at).active.clone();
                    let own = take_out(self.pane_at_mut(at), |_| true);
                    put.put(&owner, Where::Below, own, front.as_deref());
                }
                None => {
                    let talk = Tab::new(chat(&owner), ids);
                    self.pane_at_mut(at).tabs.insert(0, talk);
                }
            }
        }
    }

    /// What was put away with the threads that are on the screen.
    fn bring_back(&mut self, put: &mut PutAway, share: f64, ids: Ids) {
        let threads: Vec<ThreadRef> = self
            .sides()
            .filter_map(|side| side.talk().cloned())
            .collect();
        for thread in threads {
            let group = put.take(&thread, Where::Tabs);
            if let Some(at) = self.chat_of(&thread, None) {
                let place = group.chat.min(group.all.len());
                let mut before = group.all;
                let after = before.split_off(place);
                let pane = self.pane_at_mut(at);
                let after = after.into_iter().map(|one| Tab::new(one, &mut *ids));
                let after: Vec<Tab> = after.collect();
                pane.tabs.splice(at.tab + 1..at.tab + 1, after);
                let before = before.into_iter().map(|one| Tab::new(one, &mut *ids));
                let before: Vec<Tab> = before.collect();
                pane.tabs.splice(at.tab..at.tab, before);
            }
            let group = put.take(&thread, Where::Below);
            if group.all.is_empty() {
                continue;
            }
            let (tabs, front) = group.tabs(ids);
            if let Some(below) = self.below(&thread).map(|pane| pane.id.clone()) {
                if let Some(at) = self.find_pane(&below) {
                    self.pane_at_mut(at).tabs.extend(tabs);
                }
                continue;
            }
            let Some(at) = self.chat_of(&thread, None) else {
                continue;
            };
            let half = self.pane_at(at).size / 2.0;
            self.pane_at_mut(at).size = half;
            let below = Pane {
                id: ids("pane"),
                active: front,
                tabs,
                size: half,
            };
            let column = &mut self.shown_mut().columns[at.column];
            column.panes.insert(at.pane + 1, below);
            self.size_below(&thread, share);
        }
    }

    /// The panel is of the thread that is worked in, and goes where that has nothing for it.
    fn follow_work(&mut self, put: &mut PutAway, ids: Ids) {
        let of = self.pane().and_then(Pane::thread).cloned();
        let panel = self.panel().map(|pane| pane.id.clone());
        if let Some(at) = panel.as_ref().and_then(|panel| self.find_pane(panel)) {
            let pane = self.pane_at_mut(at);
            if let Some(of) = &of {
                adopt(pane, of);
            }
            let front = pane.active.clone();
            let mut threads: Vec<ThreadRef> = Vec::new();
            for thread in pane.tabs.iter().filter_map(|tab| tab.content.thread()) {
                if of.as_ref() != Some(thread) && !threads.contains(thread) {
                    threads.push(thread.clone());
                }
            }
            for other in threads {
                let own = take_out(pane, |tab| tab.is_of(&other));
                put.put(&other, Where::Panel, own, front.as_deref());
            }
            if of.is_none() {
                pane.tabs.clear();
            }
        }
        let Some(of) = of else { return };
        // Something in it: it is not folded.
        if self.panel().is_some_and(|panel| !panel.tabs.is_empty()) {
            put.folded.remove(&of.key());
        }
        if put.folded.contains(&of.key()) {
            return;
        }
        let group = put.take(&of, Where::Panel);
        if group.all.is_empty() {
            return;
        }
        let (tabs, front) = group.tabs(ids);
        if let Some(at) = panel.and_then(|panel| self.find_pane(&panel)) {
            let pane = self.pane_at_mut(at);
            if pane.tabs.is_empty() {
                pane.active = front;
            }
            pane.tabs.extend(tabs);
            return;
        }
        let pane = Pane {
            id: ids("pane"),
            active: front,
            tabs,
            size: 1.0,
        };
        let column = Column::of(pane, 1.0, ids);
        let workspace = self.shown_mut();
        workspace.panel = Some(column.panes[0].id.clone());
        workspace.columns.push(column);
    }

    /// A server shows a page of a kind once: of two in sight the one that is worked with stays.
    fn one_page_of_a_kind(&mut self) {
        let mut seen: Vec<(String, PageKind)> = Vec::new();
        let first = self.workspace().focused.clone();
        let second = self.workspace().panel.clone();
        let mut order: Vec<String> = { self.workspace().panes() }
            .map(|pane| pane.id.clone())
            .collect();
        order.sort_by_key(|id| (Some(id) != first.as_ref(), Some(id) != second.as_ref()));
        for id in order {
            let Some(at) = self.find_pane(&id) else {
                continue;
            };
            let pane = self.pane_at_mut(at);
            let Some(Content::Page {
                kind,
                thread: Some(thread),
                ..
            }) = pane.shown().map(|tab| &tab.content)
            else {
                continue;
            };
            let page = (thread.environment.clone(), *kind);
            if !seen.contains(&page) {
                seen.push(page);
                continue;
            }
            let talk = pane.tabs.iter().find(|tab| tab.content.is_chat());
            if let Some(talk) = talk.map(|tab| tab.id.clone()) {
                pane.active = Some(talk);
            }
        }
    }
}

/// The other threads that a pane has tabs of.
fn others(pane: &Pane, owner: &ThreadRef) -> Vec<ThreadRef> {
    let mut others = Vec::new();
    for thread in pane.tabs.iter().filter_map(|tab| tab.content.thread()) {
        if thread != owner && !others.contains(thread) {
            others.push(thread.clone());
        }
    }
    others
}

/// Takes tabs out of a pane, which shows the one in their place then.
fn take_out(pane: &mut Pane, wanted: impl Fn(&Tab) -> bool) -> Vec<Tab> {
    let going: Vec<String> = { pane.tabs.iter() }
        .filter(|tab| wanted(tab))
        .map(|tab| tab.id.clone())
        .collect();
    pane.active = super::change::next_active(pane, &going);
    pane.tabs
        .extract_if(.., |tab| going.contains(&tab.id))
        .collect()
}

/// A page or a new tab of no thread becomes one of the thread it stands with.
fn adopt(pane: &mut Pane, owner: &ThreadRef) {
    for tab in &mut pane.tabs {
        match &mut tab.content {
            Content::Page { thread, .. } if thread.is_none() => *thread = Some(owner.clone()),
            Content::Launcher { context, .. } if context.is_none() => {
                *context = Some(Target::Thread(owner.clone()));
            }
            _ => {}
        }
    }
    // It may have had that page already.
    let mut keys = Vec::new();
    let twins: Vec<String> = { pane.tabs.iter() }
        .filter(|tab| {
            let key = tab.content.key();
            let twin = keys.contains(&key);
            keys.push(key);
            twin
        })
        .map(|tab| tab.id.clone())
        .collect();
    if !twins.is_empty() {
        take_out(pane, |tab| twins.contains(&tab.id));
    }
}

/// What a person does. [`Layout::settle`] follows each.
impl Layout {
    /// Shows a thread: goes to it where it is on the screen, and puts it into the front side in
    /// the place of what is there where it is not.
    pub fn show_thread(&mut self, content: Content, ids: Ids) {
        if let Some(there) = self.find_content(&content) {
            let tab = self.tab_at(there).id.clone();
            self.focus_tab(&tab, ids);
            return;
        }
        let Some(side) = self.front_side() else {
            self.open(content, Open::NewColumn, NewTabAt::End, ids);
            return;
        };
        let (pane, empty) = (side.id.clone(), !side.has_chat());
        let launcher = side
            .shown()
            .filter(|tab| empty && tab.content.is_launcher());
        if let Some(launcher) = launcher.map(|tab| tab.id.clone()) {
            self.replace(&launcher, content, false, ids);
            self.focus_tab(&launcher, ids);
            return;
        }
        let to = Destination::end_of(&pane);
        self.place(content, &to, ids);
    }

    /// A thread, or an empty new tab, beside the front side. One that is there goes there whole.
    pub fn open_side(&mut self, content: Content, side: Direction, ids: Ids) {
        let Some(front) = self.front_side().map(|pane| pane.id.clone()) else {
            self.show_thread(content, ids);
            return;
        };
        let to = Destination::Split {
            pane: front,
            side,
            exact: true,
        };
        self.place_side(content, &to, ids);
    }

    fn place_side(&mut self, content: Content, to: &Destination, ids: Ids) {
        let side = content.thread().filter(|_| content.is_chat());
        let side = side.and_then(|thread| self.side_of(thread));
        match side.map(|side| side.tabs.iter().map(|tab| tab.id.clone())) {
            Some(tabs) => {
                let tabs: Vec<String> = tabs.collect();
                self.move_side(&tabs, to, ids);
            }
            None => self.place(content, to, ids),
        }
    }

    /// [`Layout::move_focused`] sideways. A conversation does not leave its windows for a column of
    /// its own.
    pub fn shift(&mut self, direction: Direction, ids: Ids) {
        let before = self.clone();
        let talks = self.tab().is_some_and(|tab| tab.content.is_chat());
        self.move_focused(direction, ids);
        if talks && self.workspace().columns.len() > before.workspace().columns.len() {
            *self = before;
        }
    }

    /// The tabs of a side go elsewhere, and what is below its conversation with them.
    fn move_side(&mut self, tabs: &[String], to: &Destination, ids: Ids) {
        let Some(at) = self.find(|tab| tabs.contains(&tab.id)) else {
            return;
        };
        let (own, share) = (self.pane_at(at), self.pane_at(at).talk());
        if matches!(to, Destination::Split { pane, .. } if *pane == own.id) {
            return;
        }
        let below = share.and_then(|thread| self.below(thread));
        let below = below.map(|pane| (pane.active.clone(), pane.clone()));
        let share = share.and_then(|thread| self.below_share(thread));
        let shown = own.active.clone();
        self.move_tabs(tabs, to, ids);
        if let Some((front, below)) = below {
            let ids_of: Vec<String> = below.tabs.iter().map(|tab| tab.id.clone()).collect();
            let under = shown.as_deref().and_then(|tab| self.find_tab(tab));
            let under = under.map(|at| Destination::split(&self.pane_at(at).id, Direction::Down));
            if let Some(under) = under {
                self.move_tabs(&ids_of, &under, ids);
                if let Some(front) = front {
                    self.focus_tab(&front, ids);
                }
                let thread = below.thread().cloned();
                if let Some((thread, share)) = thread.zip(share) {
                    self.size_below(&thread, share);
                }
            }
        }
        if let Some(shown) = shown {
            self.focus_tab(&shown, ids);
        }
    }

    /// Moves windows of a thread, and shows them there.
    pub fn move_windows(&mut self, tabs: &[String], to: Where, below: f64, ids: Ids) {
        let Some(at) = self.find(|tab| tabs.contains(&tab.id)) else {
            return;
        };
        let Some(thread) = self.tab_at(at).content.thread().cloned() else {
            return;
        };
        let windows: Vec<String> = { self.pane_at(at).tabs.iter() }
            .filter(|tab| tabs.contains(&tab.id) && !tab.content.is_chat())
            .map(|tab| tab.id.clone())
            .collect();
        let Some(side) = self.side_of(&thread).map(|side| side.id.clone()) else {
            return;
        };
        if to != Where::Tabs {
            self.uncover(&thread, &windows);
        }
        match to {
            Where::Tabs => {
                let chat = self.chat_of(&thread, None);
                let index = chat.map(|chat| self.after_shown(chat));
                let to = Destination::Pane { pane: side, index };
                self.move_tabs(&windows, &to, ids);
            }
            Where::Panel => {
                if let Some(panel) = self.panel_of(&thread).map(|panel| panel.id.clone()) {
                    self.move_tabs(&windows, &Destination::end_of(&panel), ids);
                    return;
                }
                let workspace = self.workspace();
                let to = Destination::Column {
                    index: workspace.columns.len(),
                    workspace: workspace.id.clone(),
                };
                self.move_tabs(&windows, &to, ids);
                self.is_new_panel(&windows);
            }
            Where::Below => {
                if let Some(there) = self.below(&thread).map(|pane| pane.id.clone()) {
                    self.move_tabs(&windows, &Destination::end_of(&there), ids);
                    return;
                }
                self.move_tabs(&windows, &Destination::split(&side, Direction::Down), ids);
                self.size_below(&thread, below);
            }
        }
    }

    /// These leave the tabs of their thread: the conversation is what one sees there then.
    fn uncover(&mut self, thread: &ThreadRef, windows: &[String]) {
        let Some(at) = self.chat_of(thread, None) else {
            return;
        };
        let talk = self.tab_at(at).id.clone();
        let pane = self.pane_at_mut(at);
        if pane
            .active
            .as_ref()
            .is_some_and(|tab| windows.contains(tab))
        {
            pane.active = Some(talk);
        }
    }

    fn after_shown(&self, at: At) -> usize {
        let pane = self.pane_at(at);
        let shown = pane.active.as_deref().and_then(|tab| pane.index_of(tab));
        shown.map_or(pane.tabs.len(), |shown| shown + 1)
    }

    /// The pane of these tabs is the panel now. What the one before had goes with its thread:
    /// [`Layout::settle`] finds a pane without a conversation.
    fn is_new_panel(&mut self, tabs: &[String]) {
        if let Some(at) = self.find(|tab| tabs.contains(&tab.id)) {
            let pane = self.pane_at(at).id.clone();
            self.shown_mut().panel = Some(pane);
        }
    }

    /// Opens a window of a thread that is on the screen, and shows it. After those that are there.
    pub fn open_window(&mut self, content: Content, to: Where, at: NewTabAt, below: f64, ids: Ids) {
        let Some(thread) = content.thread().cloned() else {
            return;
        };
        let Some(side) = self.side_of(&thread).map(|side| side.id.clone()) else {
            return;
        };
        let there = match to {
            Where::Tabs => Some(side.clone()),
            Where::Panel => self.panel_of(&thread).map(|pane| pane.id.clone()),
            Where::Below => self.below(&thread).map(|pane| pane.id.clone()),
        };
        if let Some(pane) = there {
            let index = self
                .find_pane(&pane)
                .filter(|_| at == NewTabAt::AfterCurrent);
            let index = index.map(|at| self.after_shown(at));
            self.place(content, &Destination::Pane { pane, index }, ids);
            return;
        }
        if to == Where::Below {
            self.place(content, &Destination::split(&side, Direction::Down), ids);
            self.size_below(&thread, below);
            return;
        }
        let key = content.key();
        let workspace = self.workspace();
        let to = Destination::Column {
            index: workspace.columns.len(),
            workspace: workspace.id.clone(),
        };
        self.place(content, &to, ids);
        let new = self.find(|tab| tab.content.key() == key);
        if let Some(new) = new.map(|at| self.tab_at(at).id.clone()) {
            self.is_new_panel(&[new]);
        }
    }

    /// The panel of a thread goes away, to come back with [`PutAway::folded`] taken from it.
    pub fn fold_panel(&mut self, thread: &ThreadRef, put: &mut PutAway) {
        let Some(at) = { self.panel_of(thread) }.and_then(|pane| self.find_pane(&pane.id)) else {
            return;
        };
        let pane = self.pane_at_mut(at);
        let front = pane.active.clone();
        let tabs = take_out(pane, |_| true);
        put.put(thread, Where::Panel, tabs, front.as_deref());
        put.folded.insert(thread.key());
        let side = self.side_of(thread).map(|side| side.id.clone());
        let workspace = self.shown_mut();
        workspace.panel = None;
        workspace.columns.remove(at.column);
        if side.is_some() {
            workspace.focused = side;
        }
    }
}

/// Dragging.
impl Layout {
    /// Where a drop lands by these rules, None where it does nothing. [`Drop::Edge`] on the right
    /// is the panel for a window of a thread.
    #[must_use]
    pub fn rests(&self, dragged: Dragged, drop: &Drop) -> Option<Drop> {
        let is_side = |id: &str| self.sides().any(|side| side.id == id);
        let content = match dragged {
            Dragged::Tabs(tabs) => {
                let at = self.find(|tab| tabs.contains(&tab.id))?;
                let has_chat = |at: At| {
                    let mut own = self.pane_at(at).tabs.iter();
                    own.any(|tab| tabs.contains(&tab.id) && tab.content.is_chat())
                };
                if has_chat(at) {
                    return self.side_rests(at, tabs, drop);
                }
                if self.pane_at(at).thread().is_none() {
                    // A new tab, or a page, of no thread stays among its own.
                    let own = |pane: &str| *pane == self.pane_at(at).id;
                    let stays = matches!(drop, Drop::Into { pane, .. } if own(pane));
                    return Some(drop.clone())
                        .filter(|drop| stays && self.is_useful(dragged, drop));
                }
                &self.tab_at(at).content
            }
            Dragged::Content(content) => content,
        };
        if content.is_chat() {
            let there = content.thread().and_then(|thread| self.side_of(thread));
            return match (drop, there) {
                (Drop::Into { pane, .. }, None) => is_side(pane).then(|| Drop::Into {
                    pane: pane.clone(),
                    index: None,
                }),
                (Drop::Into { .. }, Some(_)) => None,
                (Drop::Side { pane, .. }, None) => is_side(pane).then(|| drop.clone()),
                (Drop::Edge(Edge::Bottom), _) => None,
                (Drop::Edge(_), None) => Some(drop.clone()),
                (_, Some(there)) => {
                    let at = self.find_pane(&there.id)?;
                    self.side_rests(at, &[], drop)
                }
            };
        }
        if content.is_launcher() && matches!(dragged, Dragged::Content(_)) {
            return match drop {
                Drop::Edge(Edge::Bottom) => None,
                Drop::Edge(_) => Some(drop.clone()),
                Drop::Into { pane, .. } | Drop::Side { pane, .. } => {
                    is_side(pane).then(|| drop.clone())
                }
            };
        }
        let drop = self.window_rests(dragged, content, drop)?;
        self.is_useful(dragged, &drop).then_some(drop)
    }

    /// A window goes only where its thread is.
    fn window_rests(&self, dragged: Dragged, content: &Content, drop: &Drop) -> Option<Drop> {
        let end = |pane: &Pane| Drop::Into {
            pane: pane.id.clone(),
            index: None,
        };
        let from = match dragged {
            Dragged::Tabs(tabs) => self.find(|tab| tabs.contains(&tab.id)),
            Dragged::Content(_) => None,
        };
        let from = from.map(|at| self.pane_at(at).id.as_str());
        let over = match drop {
            Drop::Into { pane, .. } | Drop::Side { pane, .. } => {
                Some(self.pane_at(self.find_pane(pane)?))
            }
            Drop::Edge(_) => None,
        };
        // An entry of the list goes to whichever thread it is let go at.
        let thread = match (content.thread(), over) {
            (Some(thread), _) => thread,
            (None, Some(over)) => over.thread()?,
            (None, None) => self.front_side()?.talk()?,
        };
        let panel = self.panel_of(thread);
        let to_panel = || panel.map_or(Drop::Edge(Edge::Right), end);
        let Some(over) = over else {
            return matches!(drop, Drop::Edge(Edge::Right)).then(to_panel);
        };
        if over.thread() != Some(thread) {
            return None;
        }
        let Drop::Side { side, .. } = drop else {
            return Some(drop.clone());
        };
        if !over.has_chat() {
            return (from != Some(over.id.as_str())).then(|| end(over));
        }
        match side {
            Direction::Down => Some(self.below(thread).map_or_else(|| drop.clone(), end)),
            Direction::Right if from.is_none_or(|from| from == over.id) => Some(to_panel()),
            _ if from == Some(over.id.as_str()) => None,
            _ => Some(end(over)),
        }
    }

    /// The conversation's tab takes its whole side along.
    fn side_rests(&self, at: At, tabs: &[String], drop: &Drop) -> Option<Drop> {
        let own = self.pane_at(at);
        let all: Vec<String> = own.tabs.iter().map(|tab| tab.id.clone()).collect();
        let sides: Vec<&Pane> = self.sides().collect();
        match drop {
            Drop::Into { pane, .. } if *pane == own.id => {
                Some(drop.clone()).filter(|drop| self.is_useful(Dragged::Tabs(tabs), drop))
            }
            Drop::Into { .. } => None,
            Drop::Side { pane, .. } => {
                let other = *pane != own.id && sides.iter().any(|side| side.id == *pane);
                other.then(|| drop.clone())
            }
            Drop::Edge(Edge::Bottom) => None,
            Drop::Edge(edge) => {
                if sides.len() < 2 {
                    return None;
                }
                let columns = &self.workspace().columns;
                let last = columns.len() - 1 - usize::from(self.panel().is_some());
                let end = if *edge == Edge::Left { 0 } else { last };
                let alone = { columns[at.column].panes.iter() }
                    .all(|pane| pane.id == own.id || !pane.has_chat());
                let there = at.column == end && alone;
                (!there && !all.is_empty()).then(|| drop.clone())
            }
        }
    }

    /// Puts what is dragged where [`Layout::rests`] says.
    pub fn let_go(&mut self, dragged: Dragged, drop: &Drop, below: f64, ids: Ids) {
        let Some(drop) = self.rests(dragged, drop) else {
            return;
        };
        let workspace = self.workspace();
        // Left of the panel, which stays the last.
        let last = workspace.columns.len() - usize::from(self.panel().is_some());
        let column = |edge: Edge| Destination::Column {
            workspace: workspace.id.clone(),
            index: if edge == Edge::Left { 0 } else { last },
        };
        let to = match &drop {
            Drop::Edge(edge) => Some(column(*edge)),
            drop => self.landing(drop),
        };
        let Some(to) = to else { return };
        let (tabs, content) = match dragged {
            Dragged::Tabs(tabs) => (tabs, None),
            Dragged::Content(content) => (&[][..], Some(content.clone())),
        };
        if let Some(content) = content {
            if content.is_chat() || content.is_launcher() {
                self.place_side(content, &to, ids);
                return;
            }
            // A page, for the thread it is let go at.
            let thread = match &drop {
                Drop::Into { pane, .. } | Drop::Side { pane, .. } => {
                    let at = self.find_pane(pane);
                    at.and_then(|at| self.pane_at(at).thread())
                }
                Drop::Edge(_) => self.front_side().and_then(Pane::talk),
            };
            let content = content.of_thread(thread.cloned());
            match drop {
                Drop::Edge(_) => {
                    self.open_window(content, Where::Panel, NewTabAt::End, below, ids);
                }
                Drop::Side { .. } => {
                    self.open_window(content, Where::Below, NewTabAt::End, below, ids);
                }
                Drop::Into { .. } => self.place(content, &to, ids),
            }
            return;
        }
        let Some(at) = self.find(|tab| tabs.contains(&tab.id)) else {
            return;
        };
        let pane = self.pane_at(at);
        let is_chat = |tab: &Tab| tabs.contains(&tab.id) && tab.content.is_chat();
        let whole = pane.tabs.iter().any(is_chat);
        match drop {
            Drop::Into { pane, .. } => {
                let of = self.tab_at(at).content.thread().cloned();
                let leaves = self.pane_at(at).id != pane;
                if let Some(of) = of.filter(|_| leaves) {
                    self.uncover(&of, tabs);
                }
                self.move_tabs(tabs, &to, ids);
            }
            _ if whole => {
                let all: Vec<String> = pane.tabs.iter().map(|tab| tab.id.clone()).collect();
                self.move_side(&all, &to, ids);
            }
            Drop::Edge(_) => self.move_windows(tabs, Where::Panel, below, ids),
            Drop::Side { .. } => self.move_windows(tabs, Where::Below, below, ids),
        }
    }
}

impl Content {
    /// The same page for this thread.
    #[must_use]
    pub fn of_thread(self, of: Option<ThreadRef>) -> Self {
        match self {
            Self::Page { kind, href, .. } => Self::Page {
                kind,
                href,
                thread: of,
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests;
