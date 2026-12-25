//! Focus, closing, and what holds after every change.

use super::*;

/// Shares that add up to 1 again (`scaleToOne`).
fn scale_to_one(panes: &mut [Pane]) {
    let total = panes.iter().fold(0.0, |sum, pane| sum + pane.size);
    if panes.is_empty() || (total - 1.0).abs() < 1e-6 {
        return;
    }
    let count = panes.len() as f64;
    for pane in panes {
        pane.size = if total <= 0.0 {
            1.0 / count
        } else {
            pane.size / total
        };
    }
}

impl Layout {
    /// No empty panes or columns, a shown tab in each pane, a pane with the keyboard, and exactly
    /// one empty workspace at the end (`normalizeLayout`).
    pub(super) fn normalize(&mut self, ids: Ids) {
        for workspace in &mut self.workspaces {
            for column in &mut workspace.columns {
                column.panes.retain(|pane| !pane.tabs.is_empty());
                for pane in &mut column.panes {
                    if pane.shown().is_none() {
                        pane.active = Some(pane.tabs[0].id.clone());
                    }
                }
                scale_to_one(&mut column.panes);
            }
            workspace.columns.retain(|column| !column.panes.is_empty());
            let is_there =
                { workspace.panes() }.any(|pane| Some(&pane.id) == workspace.focused.as_ref());
            if !is_there {
                let first = workspace.panes().next().map(|pane| pane.id.clone());
                workspace.focused = first;
            }
            let there = |id: &String| {
                workspace
                    .columns
                    .iter()
                    .any(|column| column.panes.iter().any(|pane| pane.id == *id))
            };
            workspace.panel = workspace.panel.take().filter(there);
        }
        let last = self.workspaces.len().saturating_sub(1);
        let focused = self.focused.clone();
        let mut index = 0;
        self.workspaces.retain(|workspace| {
            let is_last = index == last;
            index += 1;
            !workspace.is_blank() || workspace.id == focused || is_last
        });
        // An empty one right before the spare: it goes, or, if it is shown, stands in for it.
        while let [.., before, spare] = &*self.workspaces
            && before.is_blank()
            && spare.is_blank()
        {
            let is_shown = before.id == focused;
            let at = self.workspaces.len() - if is_shown { 1 } else { 2 };
            self.workspaces.remove(at);
            if is_shown {
                break;
            }
        }
        if !self.workspaces.last().is_some_and(Workspace::is_blank) {
            self.workspaces.push(Workspace::empty(ids));
        }
        for workspace in &mut self.workspaces {
            if workspace.columns.is_empty() {
                workspace.fill_blank(ids);
            } else {
                forget_threads_out_of_view(workspace);
            }
        }
        if !self.workspaces.iter().any(|one| one.id == self.focused) {
            self.focused = self.workspaces[0].id.clone();
        }
    }

    pub fn focus_pane(&mut self, pane: &str, ids: Ids) {
        let Some(at) = self.find_pane(pane) else {
            return;
        };
        let workspace = &mut self.workspaces[at.workspace];
        if workspace.id == self.focused && workspace.focused.as_deref() == Some(pane) {
            return;
        }
        workspace.focused = Some(pane.to_owned());
        self.focused = workspace.id.clone();
        self.normalize(ids);
    }

    pub fn focus_tab(&mut self, tab: &str, ids: Ids) {
        let Some(at) = self.find_tab(tab) else { return };
        let pane = self.pane_at_mut(at);
        pane.active = Some(tab.to_owned());
        let pane = pane.id.clone();
        self.focus_pane(&pane, ids);
    }

    fn focus_workspace(&mut self, workspace: &str, ids: Ids) {
        if self.focused != workspace && self.workspaces.iter().any(|one| one.id == workspace) {
            self.focused = workspace.to_owned();
            self.normalize(ids);
        }
    }

    /// Where the pane with the keyboard is.
    fn focused_pane(&self) -> Option<At> {
        self.find_pane(&self.pane()?.id)
    }

    /// The pane beside it, above it or below it gets the keyboard. Past the top and the bottom
    /// there are only the web app's other workspaces.
    pub fn focus_direction(&mut self, direction: Direction, ids: Ids) {
        let Some(at) = self.focused_pane() else {
            return;
        };
        let columns = &self.workspace_at(at).columns;
        let to = match direction {
            Direction::Left => beside(at.column, true).and_then(|to| columns.get(to)),
            Direction::Right => columns.get(at.column + 1),
            Direction::Up | Direction::Down => None,
        };
        let pane = match (direction, to) {
            (Direction::Left | Direction::Right, to) => {
                to.map(|column| &column.panes[at.pane.min(column.panes.len() - 1)])
            }
            (Direction::Up, _) => {
                beside(at.pane, true).and_then(|to| self.column_at(at).panes.get(to))
            }
            (Direction::Down, _) => self.column_at(at).panes.get(at.pane + 1),
        };
        if let Some(pane) = pane.map(|pane| pane.id.clone()) {
            self.focus_pane(&pane, ids);
        }
    }

    /// The first or the last column gets the keyboard.
    pub fn focus_edge(&mut self, last: bool, ids: Ids) {
        let Some(at) = self.focused_pane() else {
            return;
        };
        let columns = &self.workspace_at(at).columns;
        let to = if last { columns.len() - 1 } else { 0 };
        if to != at.column {
            let panes = &columns[to].panes;
            let pane = panes[at.pane.min(panes.len() - 1)].id.clone();
            self.focus_pane(&pane, ids);
        }
    }

    /// The next tab of the pane with the keyboard, or the one before, going round.
    pub fn focus_adjacent(&mut self, back: bool, ids: Ids) {
        let Some(pane) = self.pane().filter(|pane| pane.tabs.len() > 1) else {
            return;
        };
        let count = pane.tabs.len();
        let at = pane.active.as_deref().and_then(|id| pane.index_of(id));
        let next = match (at, back) {
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
            (None, _) => 0,
        };
        let next = pane.tabs[next].id.clone();
        self.focus_tab(&next, ids);
    }

    /// Makes a ghost an ordinary tab.
    pub fn keep(&mut self, tab: &str) {
        if let Some(at) = self.find_tab(tab) {
            self.pane_at_mut(at).tabs[at.tab].hold = Hold::Kept;
        }
    }

    /// Takes a tab away; the one beside it is shown, and a pane without tabs goes. The last one
    /// leaves a launcher, which does not close.
    pub fn close(&mut self, tab: &str, ids: Ids) {
        let Some(at) = self.find_tab(tab) else { return };
        if self.workspace_at(at).tabs().count() == 1 {
            if self.tab_at(at).content.is_launcher() {
                self.close_blank(at.workspace, ids);
            } else {
                self.blank_pane(at, ids);
            }
            return;
        }
        // A ghost hands its place back to the chat it was opened from.
        let opener = match &self.tab_at(at).hold {
            Hold::GhostOf(thread) => self.chat_of(thread, None),
            _ => None,
        };
        let opener = opener.filter(|opener| opener.is_same_pane(at));
        let opener = opener.map(|opener| self.tab_at(opener).id.clone());
        let neighbour = self.neighbour(at);
        let pane = self.pane_at_mut(at);
        pane.tabs.remove(at.tab);
        if pane.active.as_deref() == Some(tab) {
            let next = pane.tabs.get(at.tab).or(pane.tabs.last());
            pane.active = opener.or_else(|| next.map(|tab| tab.id.clone()));
        }
        if pane.tabs.is_empty() {
            self.leave_pane(at, neighbour);
        }
        self.normalize(ids);
    }

    /// The pane that gets the keyboard when this one goes: above, below, left, right.
    fn neighbour(&self, at: At) -> Option<String> {
        let (columns, panes) = (&self.workspace_at(at).columns, &self.column_at(at).panes);
        let above = beside(at.pane, true).and_then(|to| panes.get(to));
        let left = beside(at.column, true).and_then(|to| columns[to].panes.first());
        let right = columns.get(at.column + 1).and_then(|one| one.panes.first());
        let next = above.or(panes.get(at.pane + 1)).or(left).or(right);
        next.map(|pane| pane.id.clone())
    }

    fn leave_pane(&mut self, at: At, neighbour: Option<String>) {
        let left = self.pane_at(at).id.clone();
        let workspace = &mut self.workspaces[at.workspace];
        if workspace.focused.as_ref() == Some(&left) {
            workspace.focused = neighbour;
        }
    }

    fn blank_pane(&mut self, at: At, ids: Ids) {
        let content = Content::launcher(None, ids);
        let blank = Tab::new(content, ids);
        let pane = self.pane_at_mut(at);
        pane.active = Some(blank.id.clone());
        pane.tabs = vec![blank];
        self.normalize(ids);
    }

    fn close_blank(&mut self, at: usize, ids: Ids) {
        let id = self.workspaces[at].id.clone();
        let is_shown = self.focused == id;
        let above = beside(at, true).map(|to| self.workspaces[to].id.clone());
        if at + 1 == self.workspaces.len() {
            if let Some(above) = above.filter(|_| is_shown) {
                self.focus_workspace(&above, ids);
            }
            return;
        }
        let beside = above.unwrap_or_else(|| self.workspaces[at + 1].id.clone());
        self.workspaces.remove(at);
        if is_shown {
            self.focused = beside;
        }
        self.normalize(ids);
    }

    /// Closes every tab of which this is true.
    pub fn close_where(&mut self, mut wanted: impl FnMut(&Tab) -> bool, ids: Ids) {
        while let Some(at) = self.find(&mut wanted) {
            let before = self.clone();
            let tab = self.tab_at(at).id.clone();
            self.close(&tab, ids);
            // The window's only launcher stays.
            if *self == before {
                break;
            }
        }
    }

    /// Closes several tabs of one pane at once.
    pub fn close_all(&mut self, tabs: &[String], ids: Ids) {
        let Some(at) = self.find(|tab| tabs.contains(&tab.id)) else {
            return;
        };
        let pane = self.pane_at(at);
        let closing: Vec<String> = { pane.tabs.iter() }
            .filter(|tab| tabs.contains(&tab.id))
            .map(|tab| tab.id.clone())
            .collect();
        if let [only] = &*closing {
            self.close(only, ids);
            return;
        }
        if closing.len() < pane.tabs.len() {
            let active = next_active(pane, &closing);
            let pane = self.pane_at_mut(at);
            pane.tabs.retain(|tab| !closing.contains(&tab.id));
            pane.active = active;
            self.normalize(ids);
            return;
        }
        if self.workspace_at(at).tabs().count() == closing.len() {
            if pane.tabs.iter().all(|tab| tab.content.is_launcher()) {
                let before = self.clone();
                self.close_blank(at.workspace, ids);
                if *self != before {
                    return;
                }
            }
            self.blank_pane(at, ids);
            return;
        }
        let neighbour = self.neighbour(at);
        let pane = self.pane_at_mut(at);
        pane.tabs.clear();
        pane.active = None;
        self.leave_pane(at, neighbour);
        self.normalize(ids);
    }
}

/// The index before or after, unless it is before the first.
fn beside(at: usize, before: bool) -> Option<usize> {
    if before {
        at.checked_sub(1)
    } else {
        Some(at + 1)
    }
}

/// The tab that is shown after some have gone: the one in the shown one's place, or the last
/// (`nextActiveIdAfterBulkClose`).
pub(super) fn next_active(pane: &Pane, closing: &[String]) -> Option<String> {
    let active = pane.active.as_ref()?;
    if !closing.contains(active) {
        return Some(active.clone());
    }
    let stays = |tab: &&Tab| !closing.contains(&tab.id);
    let before = { pane.tabs.iter() }
        .take_while(|tab| tab.id != *active)
        .filter(stays)
        .count();
    let rest: Vec<&Tab> = pane.tabs.iter().filter(stays).collect();
    let next = rest.get(before).or(rest.last());
    next.map(|tab| tab.id.clone())
}

/// A launcher offers the surfaces of a thread only while the thread is there to be seen.
fn forget_threads_out_of_view(workspace: &mut Workspace) {
    let in_view: Vec<Target> = { workspace.tabs() }
        .filter_map(|tab| match &tab.content {
            Content::Chat(target) => Some(target.clone()),
            Content::Surface { thread, .. } => Some(Target::Thread(thread.clone())),
            _ => None,
        })
        .collect();
    let panes = { workspace.columns.iter_mut() }.flat_map(|column| &mut column.panes);
    for tab in panes.flat_map(|pane| &mut pane.tabs) {
        if let Content::Launcher { context, .. } = &mut tab.content {
            context.take_if(|target| !in_view.contains(target));
        }
    }
}
