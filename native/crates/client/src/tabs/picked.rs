//! Several tabs of a pane, chosen with ⌘ and ⇧, which are moved and closed together
//! (`paneTabSelection.ts`; the tests replay its answers). They are not kept over a restart.

use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// The pane they are in.
    pane: Option<String>,
    /// Where a ⇧ click goes on from.
    anchor: Option<String>,
    /// Those that were there before the last ⇧ click.
    base: Vec<String>,
    /// Never only one.
    all: Vec<String>,
}

impl Picked {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pane.is_none()
    }

    #[must_use]
    pub fn has(&self, tab: &str) -> bool {
        self.all.iter().any(|one| one == tab)
    }

    /// In the order of the pane (`readSelectedLayoutTabIds`).
    #[must_use]
    pub fn tabs(&self, layout: &Layout) -> Vec<String> {
        let at = { self.pane.as_ref() }.and_then(|pane| layout.find_pane(pane));
        let tabs = at.map_or(&[][..], |at| &layout.pane_at(at).tabs);
        { tabs.iter().map(|tab| &tab.id) }
            .filter(|id| self.has(id))
            .cloned()
            .collect()
    }

    /// A ⇧ click: from the last one to this one (`selectPaneTabRange`). The tab's pane has the
    /// keyboard already.
    pub fn range(&mut self, layout: &Layout, tab: &str) {
        let Some(at) = layout.find_tab(tab) else {
            return;
        };
        let pane = layout.pane_at(at);
        let same = self.pane.as_ref() == Some(&pane.id);
        let last = self.anchor.clone().filter(|_| same);
        let Some(anchor) = last.or_else(|| pane.active.clone()) else {
            return;
        };
        let Some(from) = pane.index_of(&anchor) else {
            return;
        };
        let base = if same { self.base.clone() } else { Vec::new() };
        let mut all = base.clone();
        for one in &pane.tabs[from.min(at.tab)..=from.max(at.tab)] {
            if !all.contains(&one.id) {
                all.push(one.id.clone());
            }
        }
        self.set(&pane.id, Some(anchor), base, all);
    }

    /// A ⌘ click: this one too, or no longer (`togglePaneTabSelection`).
    pub fn toggle(&mut self, layout: &Layout, tab: &str) {
        let Some(at) = layout.find_tab(tab) else {
            return;
        };
        let pane = layout.pane_at(at);
        let same = self.pane.as_ref() == Some(&pane.id);
        let (mut all, mut anchor) = if same {
            (self.all.clone(), self.anchor.clone())
        } else {
            (pane.active.iter().cloned().collect(), pane.active.clone())
        };
        if let Some(index) = all.iter().position(|one| one == tab) {
            all.remove(index);
            if anchor.as_deref() == Some(tab) {
                let shown = pane.active.clone().filter(|active| all.contains(active));
                let first = || pane.tabs.iter().find(|one| all.contains(&one.id));
                anchor = shown.or_else(|| first().map(|one| one.id.clone()));
            }
        } else {
            all.push(tab.to_owned());
            anchor = Some(tab.to_owned());
        }
        self.set(&pane.id, anchor, all.clone(), all);
    }

    fn set(&mut self, pane: &str, anchor: Option<String>, base: Vec<String>, all: Vec<String>) {
        *self = if all.len() < 2 {
            Self::default()
        } else {
            Self {
                pane: Some(pane.to_owned()),
                anchor,
                base,
                all,
            }
        };
    }

    /// After a change of what is open: nothing stays chosen when the keyboard leaves the pane,
    /// another of its tabs is shown, or one of the chosen is gone from it.
    pub fn follow(&mut self, before: &Layout, after: &Layout) {
        let Some(pane) = &self.pane else { return };
        let stays = after.focused == before.focused
            && after.pane().is_some_and(|now| {
                let was = before.find_pane(pane).map(|at| before.pane_at(at));
                now.id == *pane
                    && was.is_none_or(|was| was.active == now.active)
                    && self.all.iter().all(|id| now.index_of(id).is_some())
            });
        if !stays {
            self.clear();
        }
    }
}
