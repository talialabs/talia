//! Tabs and split panes: which threads, pages and surfaces of threads are open, in which panes, and
//! what every change does to them (the web app's `layoutModel.ts`; the tests replay its answers).
//!
//! A window shows columns beside each other, a column has panes one above the other, and a pane has
//! tabs of which one is shown. The model also knows several workspaces, which nothing offers: there
//! is always the one in use, and behind it the empty spare.
//!
//! Every change goes by ids and does nothing for one that is not there. New ids come from [`Ids`].

mod change;
mod drop;
mod href;
mod kept;
mod one_row;
mod picked;
mod place;
mod saved;
mod sides;
mod size;

pub use drop::{Dragged, Drop, Edge, Frame, PaneFrame, under};
pub use kept::{Closed, ClosedTabs, Group, Opened, PutAway, Side, server_of};
pub use one_row::Joins;
pub use picked::Picked;
pub use place::{Destination, NewTabAt, Open, Placement, Position};
pub use sides::Where;
pub use size::{Companion, NoRoom, READABLE, Rect, Room, Slot, Slots, companion_share};

/// The surface of a thread's terminal.
pub const TERMINAL: &str = "thread-terminal";
/// A side pane that was saved before surfaces were tabs.
pub const OLD_PANEL: &str = "legacy-panel";

/// Makes the id of a new `tab`, `pane`, `column`, `workspace` or `launcher`.
pub type Ids<'a> = &'a mut dyn FnMut(&str) -> String;

/// A thread of one of the servers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadRef {
    pub environment: String,
    pub thread: String,
}

impl ThreadRef {
    /// `scopedThreadKey`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.environment, self.thread)
    }
}

/// What a chat shows: a thread, or one that is still being written.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Thread(ThreadRef),
    Draft(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageKind {
    Settings,
    Usage,
    PullRequests,
    Issues,
    Workflows,
}

impl PageKind {
    pub const ALL: [Self; 5] = [
        Self::Settings,
        Self::Usage,
        Self::PullRequests,
        Self::Issues,
        Self::Workflows,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Usage => "usage",
            Self::PullRequests => "pull-requests",
            Self::Issues => "issues",
            Self::Workflows => "workflows",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Chat(Target),
    Page {
        kind: PageKind,
        href: Option<String>,
        /// The thread among whose tabs it is, and whose project it began with.
        thread: Option<ThreadRef>,
    },
    /// An empty tab that offers what can be opened, for the thread it was opened from. One that
    /// stands beside a conversation says so by its id ([`Content::is_panel_launcher`]).
    Launcher {
        id: String,
        context: Option<Target>,
    },
    /// The diff, a file, a terminal … of a thread. It stays when the thread's own tab is closed.
    Surface {
        thread: ThreadRef,
        surface: String,
    },
}

impl Content {
    /// Two tabs with the same key show the same thing (`layoutTabContentKey`).
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Chat(target) => chat_key(target),
            Self::Page { kind, thread, .. } => match thread {
                Some(thread) => format!("{}:{}", kind.name(), thread.key()),
                None => kind.name().to_owned(),
            },
            Self::Launcher { id, .. } => format!("launcher:{id}"),
            Self::Surface { thread, surface } => format!("surface:{}:{surface}", thread.key()),
        }
    }

    #[must_use]
    pub fn is_launcher(&self) -> bool {
        matches!(self, Self::Launcher { .. })
    }

    /// The server of the thread it is of. A new tab, and a page without a thread, are of none.
    #[must_use]
    pub fn environment(&self) -> Option<&str> {
        match self {
            Self::Chat(Target::Thread(thread))
            | Self::Surface { thread, .. }
            | Self::Page {
                thread: Some(thread),
                ..
            } => Some(&thread.environment),
            _ => None,
        }
    }

    pub fn launcher(context: Option<Target>, ids: Ids) -> Self {
        Self::Launcher {
            id: ids("launcher"),
            context,
        }
    }

    /// The empty side pane of a thread, which offers what can be opened there.
    pub fn panel_launcher(thread: &ThreadRef, ids: Ids) -> Self {
        Self::Launcher {
            id: ids(PANEL_LAUNCHER),
            context: Some(Target::Thread(thread.clone())),
        }
    }

    #[must_use]
    pub fn is_panel_launcher(&self) -> bool {
        self.empty_panel_of().is_some()
    }

    /// The thread whose empty side pane it is.
    #[must_use]
    pub fn empty_panel_of(&self) -> Option<&ThreadRef> {
        match self {
            Self::Launcher {
                id,
                context: Some(Target::Thread(thread)),
            } if id.starts_with(PANEL_LAUNCHER) => Some(thread),
            _ => None,
        }
    }
}

/// What the id of an empty side pane begins with.
const PANEL_LAUNCHER: &str = "panel-launcher";

fn chat_key(target: &Target) -> String {
    match target {
        Target::Draft(draft) => format!("chat:draft:{draft}"),
        Target::Thread(thread) => format!("chat:{}", thread.key()),
    }
}

/// A tab is kept or a ghost: the one tab of a pane that the next thread opened there replaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Hold {
    #[default]
    Kept,
    Ghost,
    /// A ghost opened from this thread, to which it gives its place back.
    GhostOf(ThreadRef),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub content: Content,
    pub hold: Hold,
}

impl Tab {
    pub fn new(content: Content, ids: Ids) -> Self {
        Self {
            id: ids("tab"),
            content,
            hold: Hold::Kept,
        }
    }

    #[must_use]
    pub fn is_ghost(&self) -> bool {
        self.hold != Hold::Kept
    }

    fn is_chat_of(&self, thread: &ThreadRef, draft: Option<&str>) -> bool {
        match &self.content {
            Content::Chat(Target::Thread(one)) => one == thread,
            Content::Chat(Target::Draft(one)) => Some(one.as_str()) == draft,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub id: String,
    pub tabs: Vec<Tab>,
    /// The tab that is shown.
    pub active: Option<String>,
    /// Its share of the column's height; those of a column add up to 1.
    pub size: f64,
}

impl Pane {
    fn of(tab: Tab, size: f64, ids: Ids) -> Self {
        Self {
            id: ids("pane"),
            active: Some(tab.id.clone()),
            tabs: vec![tab],
            size,
        }
    }

    #[must_use]
    pub fn shown(&self) -> Option<&Tab> {
        self.tabs
            .iter()
            .find(|tab| Some(&tab.id) == self.active.as_ref())
    }

    fn index_of(&self, tab: &str) -> Option<usize> {
        self.tabs.iter().position(|one| one.id == tab)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub id: String,
    pub panes: Vec<Pane>,
    /// Its share of the window's width; a neighbour never changes it.
    pub width: f64,
}

impl Column {
    fn of(pane: Pane, width: f64, ids: Ids) -> Self {
        Self {
            id: ids("column"),
            panes: vec![pane],
            width,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub id: String,
    pub name: Option<String>,
    pub columns: Vec<Column>,
    /// The pane that has the keyboard while this workspace is shown.
    pub focused: Option<String>,
    /// How wide the window was, in points, when the columns were last arranged.
    pub camera: Option<f64>,
    /// The pane that is the side panel, alone in the last column (`tabs/sides.rs`).
    pub panel: Option<String>,
}

impl Workspace {
    fn empty(ids: Ids) -> Self {
        Self {
            id: ids("workspace"),
            name: None,
            columns: Vec::new(),
            focused: None,
            camera: None,
            panel: None,
        }
    }

    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.columns.iter().flat_map(|column| &column.panes)
    }

    fn panes_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        self.columns.iter_mut().flat_map(|column| &mut column.panes)
    }

    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.panes().flat_map(|pane| &pane.tabs)
    }

    /// Holds nothing but one launcher; whatever is opened takes its place.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        let mut tabs = self.tabs();
        match (tabs.next(), tabs.next()) {
            (None, _) => true,
            (Some(only), None) => only.content.is_launcher(),
            _ => false,
        }
    }

    fn fill_blank(&mut self, ids: Ids) {
        let content = Content::launcher(None, ids);
        let pane = Pane::of(Tab::new(content, ids), 1.0, ids);
        self.focused = Some(pane.id.clone());
        self.columns = vec![Column::of(pane, 1.0, ids)];
    }

    fn gives_way_to(&self, tab: &Tab) -> bool {
        !tab.content.is_launcher() && self.is_blank()
    }
}

/// All that is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub workspaces: Vec<Workspace>,
    /// The workspace that is shown.
    pub focused: String,
}

/// Where something is: indices from the outside in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    pub workspace: usize,
    pub column: usize,
    pub pane: usize,
    pub tab: usize,
}

impl At {
    #[must_use]
    pub fn is_same_pane(self, other: Self) -> bool {
        self.is_same_column(other) && self.pane == other.pane
    }

    #[must_use]
    pub fn is_same_column(self, other: Self) -> bool {
        self.workspace == other.workspace && self.column == other.column
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Reading.
impl Layout {
    /// One launcher, which the first tab that is opened fills.
    pub fn new(ids: Ids) -> Self {
        let mut workspace = Workspace::empty(ids);
        workspace.fill_blank(ids);
        Self {
            focused: workspace.id.clone(),
            workspaces: vec![workspace],
        }
    }

    fn shown_index(&self) -> usize {
        let shown = |one: &Workspace| one.id == self.focused;
        self.workspaces.iter().position(shown).unwrap_or(0)
    }

    /// The workspace that is shown.
    #[must_use]
    pub fn workspace(&self) -> &Workspace {
        &self.workspaces[self.shown_index()]
    }

    /// The pane that has the keyboard.
    #[must_use]
    pub fn pane(&self) -> Option<&Pane> {
        let workspace = self.workspace();
        let focused = workspace.focused.as_ref()?;
        workspace.panes().find(|pane| pane.id == *focused)
    }

    /// The tab that has the keyboard.
    #[must_use]
    pub fn tab(&self) -> Option<&Tab> {
        self.pane()?.shown()
    }

    /// What is on the screen: the shown tab of each pane.
    pub fn visible(&self) -> impl Iterator<Item = &Tab> {
        self.workspace().panes().filter_map(Pane::shown)
    }

    /// Those of the shown workspace, from the left.
    pub fn panes_shown(&self) -> impl Iterator<Item = &Pane> {
        self.workspace().panes()
    }

    fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.workspaces.iter().flat_map(Workspace::panes)
    }

    fn panes_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        let columns = self.workspaces.iter_mut().flat_map(|one| &mut one.columns);
        columns.flat_map(|column| &mut column.panes)
    }

    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.panes().flat_map(|pane| &pane.tabs)
    }

    /// The first tab of which this is true.
    #[must_use]
    pub fn find(&self, mut wanted: impl FnMut(&Tab) -> bool) -> Option<At> {
        self.locations()
            .find(|(_, tab)| wanted(tab))
            .map(|(at, _)| at)
    }

    /// Every tab and where it is.
    pub fn locations(&self) -> impl Iterator<Item = (At, &Tab)> {
        { self.workspaces.iter().enumerate() }.flat_map(|(workspace, one)| {
            { one.columns.iter().enumerate() }.flat_map(move |(column, one)| {
                { one.panes.iter().enumerate() }.flat_map(move |(pane, one)| {
                    { one.tabs.iter().enumerate() }.map(move |(tab, one)| {
                        let at = At {
                            workspace,
                            column,
                            pane,
                            tab,
                        };
                        (at, one)
                    })
                })
            })
        })
    }

    #[must_use]
    pub fn find_tab(&self, id: &str) -> Option<At> {
        self.find(|tab| tab.id == id)
    }

    /// The tab that shows this already.
    #[must_use]
    pub fn find_content(&self, content: &Content) -> Option<At> {
        let key = content.key();
        self.find(|tab| tab.content.key() == key)
    }

    /// Where a pane is; its `tab` says nothing.
    #[must_use]
    pub fn find_pane(&self, id: &str) -> Option<At> {
        for (workspace, one) in self.workspaces.iter().enumerate() {
            for (column, one) in one.columns.iter().enumerate() {
                if let Some(pane) = one.panes.iter().position(|pane| pane.id == id) {
                    return Some(At {
                        workspace,
                        column,
                        pane,
                        tab: 0,
                    });
                }
            }
        }
        None
    }

    #[must_use]
    pub fn workspace_at(&self, at: At) -> &Workspace {
        &self.workspaces[at.workspace]
    }

    #[must_use]
    pub fn column_at(&self, at: At) -> &Column {
        &self.workspace_at(at).columns[at.column]
    }

    #[must_use]
    pub fn pane_at(&self, at: At) -> &Pane {
        &self.column_at(at).panes[at.pane]
    }

    fn pane_at_mut(&mut self, at: At) -> &mut Pane {
        &mut self.workspaces[at.workspace].columns[at.column].panes[at.pane]
    }

    #[must_use]
    pub fn tab_at(&self, at: At) -> &Tab {
        &self.pane_at(at).tabs[at.tab]
    }

    /// Where the tab that has the keyboard is.
    #[must_use]
    pub fn focused_at(&self) -> Option<At> {
        self.find_tab(&self.tab()?.id)
    }

    /// The tab of a thread, or of the draft it was made from.
    #[must_use]
    pub fn chat_of(&self, thread: &ThreadRef, draft: Option<&str>) -> Option<At> {
        self.find(|tab| tab.is_chat_of(thread, draft))
    }

    /// The launcher that was opened from this chat.
    #[must_use]
    pub fn launcher_of(&self, target: &Target) -> Option<At> {
        self.find(|tab| matches!(&tab.content, Content::Launcher { context: Some(context), .. } if context == target))
    }

    /// The empty side pane of a thread.
    #[must_use]
    pub fn empty_panel(&self, thread: &ThreadRef) -> Option<At> {
        self.find(|tab| tab.content.empty_panel_of() == Some(thread))
    }

    /// The tabs with surfaces of a thread, in order.
    #[must_use]
    pub fn surfaces_of(&self, thread: &ThreadRef) -> Vec<At> {
        let is_its =
            |tab: &Tab| matches!(&tab.content, Content::Surface { thread: of, .. } if of == thread);
        let found = self.locations().filter(|(_, tab)| is_its(tab));
        found.map(|(at, _)| at).collect()
    }

    /// The tab a plain open lands on or after: the one with the keyboard, or for a surface and an
    /// empty side pane their thread's own, if that is open.
    #[must_use]
    pub fn anchor(&self) -> Option<At> {
        let focused = self.focused_at()?;
        let content = &self.tab_at(focused).content;
        let thread = match content {
            Content::Surface { thread, .. } => Some(thread),
            _ => content.empty_panel_of(),
        };
        thread
            .and_then(|thread| self.chat_of(thread, None))
            .or(Some(focused))
    }

    /// Whether a ghost looks like one: not while it is the only tab.
    #[must_use]
    pub fn shows_ghost(&self, tab: &str) -> bool {
        self.find_tab(tab).is_some_and(|at| {
            self.tab_at(at).is_ghost() && self.workspace_at(at).tabs().count() > 1
        })
    }

    #[must_use]
    pub fn can_close(&self, tab: &str) -> bool {
        let Some(at) = self.find_tab(tab) else {
            return false;
        };
        let workspace = self.workspace_at(at);
        if !self.tab_at(at).content.is_launcher() || workspace.tabs().count() > 1 {
            return true;
        }
        at.workspace + 1 < self.workspaces.len()
            || (at.workspace > 0 && self.focused == workspace.id)
    }

    /// The tabs that are not in `after` any more.
    #[must_use]
    pub fn closed_in(&self, after: &Self) -> Vec<String> {
        let gone = self.tabs().filter(|tab| after.find_tab(&tab.id).is_none());
        gone.map(|tab| tab.id.clone()).collect()
    }

    /// The chats that made way for another one in their pane, and which.
    #[must_use]
    pub fn swaps(&self, after: &Self) -> Vec<Swap> {
        if self.focused != after.focused {
            return Vec::new();
        }
        fn shown(layout: &Layout) -> Vec<(&Pane, &Target)> {
            let panes = layout.workspace().panes();
            panes
                .filter_map(|pane| match &pane.shown()?.content {
                    Content::Chat(target) => Some((pane, target)),
                    _ => None,
                })
                .collect()
        }
        let (was, now) = (shown(self), shown(after));
        let holds = |layout: &Self, pane: &str, target: &Target| {
            layout.find_pane(pane).is_some_and(|at| {
                let is_it = |tab: &Tab| matches!(&tab.content, Content::Chat(one) if one == target);
                layout.pane_at(at).tabs.iter().any(is_it)
            })
        };
        let mut swaps = Vec::new();
        for (pane, to) in &now {
            let Some((_, from)) = was.iter().find(|(one, _)| one.id == pane.id) else {
                continue;
            };
            if now.iter().any(|(_, one)| one == from) || was.iter().any(|(_, one)| one == to) {
                continue;
            }
            swaps.push(Swap {
                from: (*from).clone(),
                to: (*to).clone(),
                focus_only: holds(self, &pane.id, to) && holds(after, &pane.id, from),
            });
        }
        swaps
    }

    /// The chats that came to the front of a pane which showed a page, a new tab or a surface:
    /// the web app leaves what stood beside the chat behind that where it is, so it has no answer
    /// like this one.
    #[must_use]
    pub fn arrivals(&self, after: &Self) -> Vec<Arrival> {
        if self.focused != after.focused {
            return Vec::new();
        }
        fn chat(tab: &Tab) -> Option<&Target> {
            match &tab.content {
                Content::Chat(target) => Some(target),
                _ => None,
            }
        }
        let shown = |layout: &Self, target: &Target| {
            let mut panes = layout.workspace().panes();
            panes.any(|pane| pane.shown().and_then(chat) == Some(target))
        };
        let mut arrivals = Vec::new();
        for pane in after.workspace().panes() {
            let Some(to) = pane.shown().and_then(chat) else {
                continue;
            };
            let mut before = self.workspace().panes();
            let Some(was) = before.find(|one| one.id == pane.id) else {
                continue;
            };
            if was.shown().and_then(chat).is_some() || shown(self, to) {
                continue;
            }
            let behind = was.tabs.iter().filter_map(chat);
            let behind = behind.filter(|one| *one != to && !shown(after, one));
            arrivals.push(Arrival {
                behind: behind.cloned().collect(),
                to: to.clone(),
            });
        }
        arrivals
    }
}

/// A chat in the place of something that is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    /// The other chats of the pane, which stood behind that.
    pub behind: Vec<Target>,
    pub to: Target,
}

/// One chat in the place of another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swap {
    pub from: Target,
    pub to: Target,
    /// Both were open in the pane already.
    pub focus_only: bool,
}

#[cfg(test)]
mod tests;
