//! Opening and moving: where a tab goes, and what makes way for it.

use super::change::next_active;
use super::*;

/// Where a moved or a dropped tab goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// Into a pane, at this place or at its end.
    Pane { pane: String, index: Option<usize> },
    /// Beside a pane, or above or below it.
    Split {
        pane: String,
        side: Direction,
        /// Right there, also between a chat and the columns of its surfaces.
        exact: bool,
    },
    /// Into a new column at this place.
    Column { workspace: String, index: usize },
}

impl Destination {
    #[must_use]
    pub fn end_of(pane: &str) -> Self {
        Self::Pane {
            pane: pane.to_owned(),
            index: None,
        }
    }

    #[must_use]
    pub fn split(pane: &str, side: Direction) -> Self {
        Self::Split {
            pane: pane.to_owned(),
            side,
            exact: false,
        }
    }
}

/// Where new tabs go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    At(Destination),
    /// Right after this tab.
    After(String),
}

/// Where [`Layout::open`] puts what is not open yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Open {
    #[default]
    InPane,
    NewColumn,
    SplitDown,
}

/// The setting "New tabs".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewTabAt {
    #[default]
    AfterCurrent,
    End,
}

/// A place among the tabs of a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    At(usize),
    AfterCurrent,
    End,
}

impl From<Option<usize>> for Position {
    fn from(index: Option<usize>) -> Self {
        index.map_or(Self::End, Self::At)
    }
}

impl From<NewTabAt> for Position {
    fn from(at: NewTabAt) -> Self {
        match at {
            NewTabAt::AfterCurrent => Self::AfterCurrent,
            NewTabAt::End => Self::End,
        }
    }
}

impl Layout {
    /// Puts a tab into a pane and shows it there. A lone launcher makes way for it.
    fn insert(&mut self, pane: &str, tab: Tab, at: Position, focus: bool, ids: Ids) {
        let Some(found) = self.find_pane(pane) else {
            return;
        };
        let fills = self.workspace_at(found).gives_way_to(&tab);
        let into = self.pane_at_mut(found);
        if fills {
            into.tabs.clear();
        }
        let end = into.tabs.len();
        let index = match at {
            Position::At(index) => index.min(end),
            Position::End => end,
            Position::AfterCurrent => {
                let current = into.active.as_deref().and_then(|id| into.index_of(id));
                current.map_or(end, |current| current + 1)
            }
        };
        into.active = Some(tab.id.clone());
        into.tabs.insert(index, tab);
        if focus {
            self.focus_pane(pane, ids);
        }
    }

    fn insert_column(
        &mut self,
        workspace: &str,
        index: usize,
        column: Column,
        focus: bool,
        ids: Ids,
    ) {
        let first = column.panes[0].id.clone();
        let into = { self.workspaces.iter_mut() }.find(|one| one.id == workspace);
        if let Some(into) = into {
            let mut tabs = column.panes.iter().flat_map(|pane| &pane.tabs);
            if tabs.any(|tab| into.gives_way_to(tab)) {
                into.columns = vec![column];
            } else {
                let index = index.min(into.columns.len());
                into.columns.insert(index, column);
            }
        }
        self.normalize(ids);
        if focus {
            self.focus_pane(&first, ids);
        }
    }

    /// The last of the columns right after this one that hold only surfaces of its threads: a new
    /// column does not come between a chat and its side pane (`companionRunEnd`).
    fn end_of_company(&self, at: At) -> usize {
        let threads: Vec<&ThreadRef> = { self.column_at(at).panes.iter() }
            .flat_map(|pane| &pane.tabs)
            .filter_map(|tab| match &tab.content {
                Content::Chat(Target::Thread(thread)) => Some(thread),
                _ => None,
            })
            .collect();
        let is_company = |column: &&Column| {
            let mut tabs = column.panes.iter().flat_map(|pane| &pane.tabs);
            tabs.all(|tab| {
                let of = match &tab.content {
                    Content::Surface { thread, .. } => Some(thread),
                    content => content.empty_panel_of(),
                };
                of.is_some_and(|thread| threads.contains(&thread))
            })
        };
        let after = self.workspace_at(at).columns.iter().skip(at.column + 1);
        at.column + after.take_while(is_company).count()
    }

    fn split_pane(
        &mut self,
        pane: &str,
        side: Direction,
        tab: Tab,
        focus: bool,
        exact: bool,
        ids: Ids,
    ) {
        let Some(at) = self.find_pane(pane) else {
            return;
        };
        if self.workspace_at(at).gives_way_to(&tab) {
            self.insert(pane, tab, Position::End, focus, ids);
            return;
        }
        if matches!(side, Direction::Left | Direction::Right) {
            let index = match side {
                Direction::Left => at.column,
                _ if exact || matches!(tab.content, Content::Surface { .. }) => at.column + 1,
                _ => self.end_of_company(at) + 1,
            };
            let column = Column::of(Pane::of(tab, 1.0, ids), 1.0, ids);
            let workspace = self.workspace_at(at).id.clone();
            self.insert_column(&workspace, index, column, focus, ids);
            return;
        }
        let size = self.pane_at(at).size / 2.0;
        let new = Pane::of(tab, size, ids);
        let id = new.id.clone();
        self.pane_at_mut(at).size = size;
        let index = at.pane + usize::from(side == Direction::Down);
        let column = &mut self.workspaces[at.workspace].columns[at.column];
        column.panes.insert(index, new);
        if focus {
            self.focus_pane(&id, ids);
        }
    }

    /// Opens a tab, or goes to the one that shows this already (`openLayoutTab`).
    pub fn open(&mut self, content: Content, open: Open, at: NewTabAt, ids: Ids) {
        if let Some(there) = self.find_content(&content) {
            let tab = self.tab_at(there).id.clone();
            self.focus_tab(&tab, ids);
            return;
        }
        let tab = Tab::new(content, ids);
        let Some(pane) = self.pane().map(|pane| pane.id.clone()) else {
            self.append_column(tab, ids);
            return;
        };
        match open {
            Open::SplitDown => self.split_pane(&pane, Direction::Down, tab, true, false, ids),
            Open::NewColumn => {
                let Some(found) = self.find_pane(&pane) else {
                    return;
                };
                let index = self.end_of_company(found) + 1;
                let workspace = self.workspace_at(found).id.clone();
                let column = Column::of(Pane::of(tab, 1.0, ids), 1.0, ids);
                self.insert_column(&workspace, index, column, true, ids);
            }
            Open::InPane => self.insert(&pane, tab, at.into(), true, ids),
        }
    }

    fn append_column(&mut self, tab: Tab, ids: Ids) {
        let column = Column::of(Pane::of(tab, 1.0, ids), 1.0, ids);
        let workspace = self.workspace();
        let (id, index) = (workspace.id.clone(), workspace.columns.len());
        self.insert_column(&id, index, column, true, ids);
    }

    /// Another content in the same tab (`replaceLayoutTabContent`). With `ghost` the tab becomes
    /// its pane's ghost; without, a ghost stays one, but nobody's.
    pub fn replace(&mut self, tab: &str, content: Content, ghost: bool, ids: Ids) {
        let Some(at) = self.find_tab(tab) else { return };
        // A draft that has become a thread: the launchers opened from it follow.
        if let (Content::Chat(Target::Draft(draft)), Content::Chat(now)) =
            (&self.tab_at(at).content, &content)
        {
            let draft = Target::Draft(draft.clone());
            for tab in self.panes_mut().flat_map(|pane| &mut pane.tabs) {
                if let Content::Launcher { context, .. } = &mut tab.content
                    && context.as_ref() == Some(&draft)
                {
                    *context = Some(now.clone());
                }
            }
        }
        let key = content.key();
        let twin = self.find(|one| one.id != tab && one.content.key() == key);
        if let Some(twin) = twin {
            self.pane_at_mut(twin).tabs.remove(twin.tab);
        }
        let pane = { self.panes_mut() }.find(|pane| pane.index_of(tab).is_some());
        let Some(pane) = pane else { return };
        if ghost {
            pane.tabs.retain(|one| one.id == tab || !one.is_ghost());
        }
        if let Some(one) = pane.tabs.iter_mut().find(|one| one.id == tab) {
            let other_page = matches!(
                (&one.content, &content),
                (Content::Page { href: old, .. }, Content::Page { href: new, .. }) if old != new
            );
            if one.content.key() != key || other_page {
                one.content = content;
                if ghost || one.is_ghost() {
                    one.hold = Hold::Ghost;
                }
            }
        }
        self.normalize(ids);
    }

    /// Makes this the pane's only ghost, after that tab or at the end. The ghost before it gives up
    /// its place and its id.
    fn place_ghost(
        &mut self,
        pane: &str,
        after: Option<&str>,
        content: Content,
        hold: Hold,
        ids: Ids,
    ) {
        let Some(at) = self.find_pane(pane) else {
            return;
        };
        let into = self.pane_at_mut(at);
        let old = into.tabs.iter().position(Tab::is_ghost);
        let id = old.map(|old| into.tabs.remove(old).id);
        let ghost = Tab {
            id: id.unwrap_or_else(|| ids("tab")),
            content,
            hold,
        };
        let after = after.and_then(|after| into.index_of(after));
        let index = after.map_or(into.tabs.len(), |after| after + 1);
        into.active = Some(ghost.id.clone());
        into.tabs.insert(index, ghost);
        self.focus_pane(pane, ids);
    }

    /// What a click in the sidebar does: goes to the tab that shows this, or opens it as the pane's
    /// ghost (`showLayoutContent`).
    pub fn show(&mut self, content: Content, ids: Ids) {
        if self.find_content(&content).is_some() || content.is_launcher() {
            self.open(content, Open::InPane, NewTabAt::AfterCurrent, ids);
            return;
        }
        let Some(at) = self.anchor() else {
            let mut ghost = Tab::new(content, ids);
            ghost.hold = Hold::Ghost;
            self.append_column(ghost, ids);
            return;
        };
        let tab = self.tab_at(at);
        let id = tab.id.clone();
        if tab.content.is_launcher() || tab.is_ghost() {
            self.replace(&id, content, true, ids);
            self.focus_tab(&id, ids);
            return;
        }
        let pane = self.pane_at(at).id.clone();
        self.place_ghost(&pane, Some(&id), content, Hold::Ghost, ids);
    }

    /// Opens a tab that stays, right after the one a plain open goes to, or keeps the one that shows
    /// this (`openLayoutKeptTab`).
    pub fn open_kept(&mut self, content: Content, ids: Ids) {
        if let Some(there) = self.find_content(&content) {
            let tab = self.tab_at(there).id.clone();
            self.keep(&tab);
            self.focus_tab(&tab, ids);
            return;
        }
        let Some(at) = self.anchor() else {
            self.open(content, Open::InPane, NewTabAt::AfterCurrent, ids);
            return;
        };
        let tab = self.tab_at(at);
        if tab.content.is_launcher() {
            let id = tab.id.clone();
            self.replace(&id, content, false, ids);
            self.focus_tab(&id, ids);
            return;
        }
        let pane = self.pane_at(at).id.clone();
        let tab = Tab::new(content, ids);
        self.insert(&pane, tab, Position::At(at.tab + 1), true, ids);
    }

    /// Opens a thread that belongs to another one as the ghost after it. False when that one has no
    /// tab (`openLayoutGhostChat`).
    pub fn open_child(&mut self, parent: &ThreadRef, target: Target, ids: Ids) -> bool {
        let content = Content::Chat(target);
        if let Some(there) = self.find_content(&content) {
            let tab = self.tab_at(there).id.clone();
            self.focus_tab(&tab, ids);
            return true;
        }
        let Some(at) = self.chat_of(parent, None) else {
            return false;
        };
        let opener = match self.tab_at(at).hold.clone() {
            Hold::Ghost => {
                self.pane_at_mut(at).tabs[at.tab].hold = Hold::Kept;
                parent.clone()
            }
            Hold::GhostOf(opener) => opener,
            Hold::Kept => parent.clone(),
        };
        let after = self.chat_of(&opener, None);
        let after = after.filter(|after| after.is_same_pane(at));
        let after = after.map(|after| self.tab_at(after).id.clone());
        let pane = self.pane_at(at).id.clone();
        let hold = Hold::GhostOf(opener);
        self.place_ghost(&pane, after.as_deref(), content, hold, ids);
        true
    }

    /// Whether there is such a place.
    fn has(&self, to: &Destination) -> bool {
        match to {
            Destination::Pane { pane, .. } | Destination::Split { pane, .. } => {
                self.find_pane(pane).is_some()
            }
            Destination::Column { workspace, .. } => {
                self.workspaces.iter().any(|one| one.id == *workspace)
            }
        }
    }

    /// Moves a tab (`moveLayoutTab`). It is an ordinary one from then on.
    pub fn move_tab(&mut self, tab: &str, to: &Destination, ids: Ids) {
        let Some(at) = self.find_tab(tab) else { return };
        let count = self.pane_at(at).tabs.len();
        let here = self.pane_at(at).id.clone();
        match to {
            Destination::Pane { pane, index } if *pane == here => {
                let index = index.unwrap_or(count - 1);
                if index != at.tab {
                    let into = self.pane_at_mut(at);
                    let mut moved = into.tabs.remove(at.tab);
                    moved.hold = Hold::Kept;
                    into.tabs.insert(index.min(into.tabs.len()), moved);
                }
                self.focus_tab(tab, ids);
                return;
            }
            // Its only tab beside itself.
            Destination::Split { pane, .. } if *pane == here && count == 1 => return,
            _ if !self.has(to) => return,
            _ => {}
        }
        let width = self.column_at(at).width;
        let moved = self.detach(at, &[tab.to_owned()], to);
        self.attach(moved, Some(tab.to_owned()), to, width, ids);
    }

    /// Moves several tabs of one pane together, in their order (`moveLayoutTabs`).
    pub fn move_tabs(&mut self, tabs: &[String], to: &Destination, ids: Ids) {
        let Some(at) = self.find(|tab| tabs.contains(&tab.id)) else {
            return;
        };
        let pane = self.pane_at(at);
        let moving: Vec<String> = { pane.tabs.iter() }
            .filter(|tab| tabs.contains(&tab.id))
            .map(|tab| tab.id.clone())
            .collect();
        if let [only] = &*moving {
            self.move_tab(only, to, ids);
            return;
        }
        let (count, here) = (pane.tabs.len(), pane.id.clone());
        match to {
            Destination::Pane { pane: into, index } if *into == here => {
                let is_moving = |tab: &Tab| moving.contains(&tab.id);
                let mut rest = pane.tabs.clone();
                let mut group: Vec<Tab> = rest.extract_if(.., |tab| is_moving(tab)).collect();
                group.iter_mut().for_each(|tab| tab.hold = Hold::Kept);
                let index = index.unwrap_or(rest.len()).min(rest.len());
                rest.splice(index..index, group);
                let same = |(one, other): (&Tab, &Tab)| one.id == other.id;
                if rest.iter().zip(&pane.tabs).all(same) {
                    return;
                }
                self.pane_at_mut(at).tabs = rest;
                self.focus_pane(&here, ids);
                return;
            }
            Destination::Split { pane: into, .. } if *into == here && count == moving.len() => {
                return;
            }
            _ if !self.has(to) => return,
            _ => {}
        }
        let active = pane.active.clone().filter(|active| moving.contains(active));
        let active = active.or_else(|| moving.first().cloned());
        let width = self.column_at(at).width;
        let moved = self.detach(at, &moving, to);
        self.attach(moved, active, to, width, ids);
    }

    /// Takes tabs out of their pane, which stays for now, also without any: the destination is given
    /// as it was before.
    fn detach(&mut self, at: At, tabs: &[String], to: &Destination) -> Vec<Tab> {
        let pane = self.pane_at(at);
        let size = pane.size;
        // Into a pane of the same column: that one takes the room.
        if let Destination::Pane { pane: into, .. } = to
            && pane.tabs.len() == tabs.len()
            && let Some(into) = self.find_pane(into)
            && into.is_same_column(at)
        {
            self.pane_at_mut(into).size += size;
        }
        let pane = self.pane_at_mut(at);
        pane.active = next_active(pane, tabs);
        let mut moved: Vec<Tab> = { &mut pane.tabs }
            .extract_if(.., |tab| tabs.contains(&tab.id))
            .collect();
        moved.iter_mut().for_each(|tab| tab.hold = Hold::Kept);
        moved
    }

    /// Puts tabs that were taken out somewhere else and gives them the keyboard.
    fn attach(
        &mut self,
        tabs: Vec<Tab>,
        active: Option<String>,
        to: &Destination,
        width: f64,
        ids: Ids,
    ) {
        match to {
            Destination::Pane { pane, index } => {
                let Some(at) = self.find_pane(pane) else {
                    return;
                };
                let workspace = self.workspace_at(at);
                let fills = tabs.iter().any(|tab| workspace.gives_way_to(tab));
                let into = self.pane_at_mut(at);
                if fills {
                    into.tabs.clear();
                }
                let end = into.tabs.len();
                let index = index.unwrap_or(end).min(end);
                into.tabs.splice(index..index, tabs);
                into.active = active;
                self.focus_pane(pane, ids);
                self.normalize(ids);
            }
            Destination::Split { pane, side, exact } => {
                let mut tabs = tabs.into_iter();
                let Some(first) = tabs.next() else { return };
                let id = first.id.clone();
                self.split_pane(pane, *side, first, true, *exact, ids);
                if let Some(at) = self.find_tab(&id) {
                    let into = self.pane_at_mut(at);
                    into.tabs.retain(|tab| tab.id == id);
                    into.tabs.extend(tabs);
                    into.active = active;
                }
                self.normalize(ids);
            }
            Destination::Column { workspace, index } => {
                let pane = Pane {
                    id: ids("pane"),
                    tabs,
                    active,
                    size: 1.0,
                };
                let column = Column::of(pane, width, ids);
                self.insert_column(workspace, *index, column, true, ids);
            }
        }
    }

    /// Shows this there: moves the tab that shows it, or opens one (`placeLayoutContent`).
    pub fn place(&mut self, content: Content, to: &Destination, ids: Ids) {
        if let Some(there) = self.find_content(&content) {
            let tab = self.tab_at(there).id.clone();
            self.move_tab(&tab, to, ids);
            self.focus_tab(&tab, ids);
            return;
        }
        if !self.has(to) {
            return;
        }
        let tab = Tab::new(content, ids);
        self.put(tab, to, true, ids);
        self.normalize(ids);
    }

    /// One new tab somewhere.
    fn put(&mut self, tab: Tab, to: &Destination, focus: bool, ids: Ids) {
        match to {
            Destination::Pane { pane, index } => {
                self.insert(pane, tab, (*index).into(), focus, ids)
            }
            Destination::Split { pane, side, exact } => {
                self.split_pane(pane, *side, tab, focus, *exact, ids);
            }
            Destination::Column { workspace, index } => {
                let column = Column::of(Pane::of(tab, 1.0, ids), 1.0, ids);
                self.insert_column(workspace, *index, column, focus, ids);
            }
        }
    }

    /// Puts new tabs somewhere as a group (`placeLayoutTabs`). `active` is the one that is shown
    /// there; without one a pane that had tabs keeps showing its own. Without `focus` the keyboard
    /// stays where it is: something the agent opened.
    pub fn place_tabs(
        &mut self,
        tabs: Vec<Tab>,
        placement: &Placement,
        active: Option<&str>,
        focus: bool,
        ids: Ids,
    ) {
        let to = match placement {
            Placement::At(to) => to.clone(),
            Placement::After(tab) => {
                let Some(at) = self.find_tab(tab) else { return };
                Destination::Pane {
                    pane: self.pane_at(at).id.clone(),
                    index: Some(at.tab + 1),
                }
            }
        };
        let mut tabs = tabs.into_iter();
        let Some(first) = tabs.next().filter(|_| self.has(&to)) else {
            return;
        };
        let before = self.clone();
        let id = first.id.clone();
        self.put(first, &to, focus, ids);
        let Some(at) = self.find_tab(&id) else {
            *self = before;
            return;
        };
        let into = self.pane_at_mut(at);
        let had_tabs = matches!(to, Destination::Pane { .. }) && into.tabs.len() > 1;
        into.tabs.splice(at.tab + 1..at.tab + 1, tabs);
        let shown = active.filter(|active| into.index_of(active).is_some());
        let shown_before = before.find_pane(&into.id).filter(|_| had_tabs);
        let shown_before = shown_before.and_then(|at| before.pane_at(at).active.clone());
        into.active = shown
            .map(str::to_owned)
            .or(shown_before)
            .or_else(|| Some(id.clone()));
        self.normalize(ids);
        if focus {
            let shown = active.filter(|active| self.find_tab(active).is_some());
            let shown = shown.unwrap_or(&id).to_owned();
            self.focus_tab(&shown, ids);
        } else {
            self.keep_focus(&before);
        }
    }

    /// The keyboard goes back to where it was, as far as that is still there.
    fn keep_focus(&mut self, before: &Self) {
        for workspace in &mut self.workspaces {
            let was = { before.workspaces.iter() }
                .find(|one| one.id == workspace.id)
                .and_then(|one| one.focused.as_ref());
            if let Some(was) = was
                && { workspace.panes() }.any(|pane| pane.id == *was)
            {
                workspace.focused = Some(was.clone());
            }
        }
        if self.workspaces.iter().any(|one| one.id == before.focused) {
            self.focused.clone_from(&before.focused);
        }
    }

    /// Moves the column with the keyboard past its neighbour, or its pane up or down. At the edge a
    /// tab that is not alone gets a column of its own (`moveLayoutFocused`).
    pub fn move_focused(&mut self, direction: Direction, ids: Ids) {
        let Some(at) = self.pane().and_then(|pane| self.find_pane(&pane.id)) else {
            return;
        };
        let columns = &mut self.workspaces[at.workspace].columns;
        let back = matches!(direction, Direction::Left | Direction::Up);
        let other = |at: usize, count: usize| {
            let to = if back {
                at.checked_sub(1)
            } else {
                Some(at + 1)
            };
            to.filter(|to| *to < count)
        };
        if matches!(direction, Direction::Up | Direction::Down) {
            let panes = &mut columns[at.column].panes;
            if let Some(to) = other(at.pane, panes.len()) {
                panes.swap(at.pane, to);
            }
            return;
        }
        if let Some(to) = other(at.column, columns.len()) {
            columns.swap(at.column, to);
            return;
        }
        let pane = &columns[at.column].panes[at.pane];
        if columns[at.column].panes.len() == 1 && pane.tabs.len() == 1 {
            return;
        }
        let index = if back { 0 } else { columns.len() };
        if let Some(tab) = pane.active.clone() {
            let workspace = self.workspace_at(at).id.clone();
            self.move_tab(&tab, &Destination::Column { workspace, index }, ids);
        }
    }

    /// Takes the pane with the keyboard out of its column, or, if it is alone there, joins it to
    /// the column on that side (`pullLayoutPane`).
    pub fn pull(&mut self, right: bool, ids: Ids) {
        let Some(at) = self.pane().and_then(|pane| self.find_pane(&pane.id)) else {
            return;
        };
        let columns = &mut self.workspaces[at.workspace].columns;
        if columns[at.column].panes.len() > 1 {
            let mut pane = columns[at.column].panes.remove(at.pane);
            pane.size = 1.0;
            let column = Column::of(pane, columns[at.column].width, ids);
            columns.insert(at.column + usize::from(right), column);
            self.normalize(ids);
            return;
        }
        let into = if right {
            Some(at.column + 1)
        } else {
            at.column.checked_sub(1)
        };
        let Some(into) = into.filter(|into| *into < columns.len()) else {
            return;
        };
        let mut pane = columns[at.column].panes.remove(at.pane);
        let panes = &mut columns[into].panes;
        let joined = (panes.len() + 1) as f64;
        for one in &mut *panes {
            one.size = (one.size * (joined - 1.0)) / joined;
        }
        pane.size = 1.0 / joined;
        panes.push(pane);
        self.normalize(ids);
    }
}
