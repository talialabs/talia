//! The tabs of the panel beside a page (the web app's right panel on the pages): every issue and
//! pull request that is opened beside a list stands there until it is closed. The panel of the
//! issues page holds both, that of the pull requests page only pull requests. They are kept for
//! this run only, as in the web app: after a restart only what was chosen is there again.

use rune::PointerPress;
use talia_native_client::issues::Reference;
use talia_native_client::workflows::Pull;

use super::Page;
use crate::app::Main;
use crate::app::issues::id;
use crate::app::pulls::Chosen;

/// One tab of the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Pull(Chosen),
    Issue(Reference),
}

impl Item {
    /// Which one it is: two that say the same are one tab.
    #[must_use]
    pub fn id(&self) -> String {
        match self {
            Self::Pull(one) => one.key(),
            Self::Issue(one) => id(one),
        }
    }
}

#[derive(Default)]
pub struct Panels {
    issues: Vec<Item>,
    pulls: Vec<Item>,
    /// The pull request that stands beside the list of issues.
    pull: Option<Chosen>,
    menu: Option<TabMenu>,
}

/// The menu of a tab, at the point that was pressed.
#[derive(Clone, Debug)]
pub struct TabMenu {
    pub page: Page,
    pub id: String,
    pub at: PointerPress,
}

impl Panels {
    fn of(&mut self, page: Page) -> Option<&mut Vec<Item>> {
        match page {
            Page::Issues => Some(&mut self.issues),
            Page::Pulls => Some(&mut self.pulls),
            Page::Usage | Page::NewTab | Page::Workflows => None,
        }
    }

    /// Nothing but what the page's tab says stands beside the list of issues.
    pub(super) fn forget_pull(&mut self) {
        self.pull = None;
    }
}

impl Main {
    /// The tabs of the page's panel, from the left.
    #[must_use]
    pub fn panel_tabs(&self, page: Page) -> &[Item] {
        match page {
            Page::Issues => &self.pages.panels.issues,
            Page::Pulls => &self.pages.panels.pulls,
            Page::Usage | Page::NewTab | Page::Workflows => &[],
        }
    }

    /// The one that stands beside the page's list, if any does.
    #[must_use]
    pub fn panel_shown(&self, page: Page) -> Option<Item> {
        match page {
            Page::Issues => match &self.pages.panels.pull {
                Some(one) => Some(Item::Pull(one.clone())),
                None => {
                    let one = self.issues.opened(self.issues.selected()?)?;
                    Some(Item::Issue(one.reference.clone()))
                }
            },
            Page::Pulls => self.pulls.chosen().cloned().map(Item::Pull),
            Page::Usage | Page::NewTab | Page::Workflows => None,
        }
    }

    /// The pull request that stands beside the list of issues.
    #[must_use]
    pub fn panel_pull(&self) -> Option<&Chosen> {
        self.pages.panels.pull.as_ref()
    }

    /// Something was chosen on the page: it has a tab, the last one if it is new.
    pub(super) fn take_into_panel(&mut self, page: Page) {
        // An issue that is chosen has taken the place of a pull request.
        if page == Page::Issues && self.issues.selected().is_some() {
            self.pages.panels.forget_pull();
        }
        let Some(shown) = self.panel_shown(page) else {
            return;
        };
        if let Some(tabs) = self.pages.panels.of(page)
            && !tabs.iter().any(|one| one.id() == shown.id())
        {
            tabs.push(shown);
        }
    }

    /// A pull request that something on a page names: it opens beside the list of issues from the
    /// issues page, as the web app gives that page's links its own panel, else on the page of pull
    /// requests.
    pub fn show_pull_of_page(&mut self, one: Pull) {
        if self.page() != Some(Page::Issues) {
            return self.show_pull_page(one);
        }
        self.open_pull_in_panel(Chosen {
            project: one.project,
            host: one.host.unwrap_or_default(),
            repository: one.repository,
            number: one.number,
        });
    }

    /// Puts a pull request beside the list of issues.
    pub fn open_pull_in_panel(&mut self, one: Chosen) {
        self.show_in_panel(Page::Issues, Item::Pull(one));
    }

    /// Puts this one beside the list of the page.
    pub fn show_in_panel(&mut self, page: Page, item: Item) {
        match (page, item) {
            (Page::Pulls, Item::Pull(one)) => {
                self.choose_pull(Some(Pull {
                    project: one.project,
                    host: Some(one.host),
                    repository: one.repository,
                    number: one.number,
                }));
                self.load_shown_pull();
                self.note_page(page);
                self.follow_pull_code();
            }
            (Page::Issues, Item::Pull(one)) => {
                self.disarm_pulls();
                self.pages.panels.pull = Some(one);
                // What was chosen goes, and the pull request gets its tab.
                self.close_issue();
                self.load_shown_pull();
                self.follow_pull_code();
            }
            (Page::Issues, Item::Issue(one)) => {
                let id = id(&one);
                self.pages.panels.forget_pull();
                self.hold_chosen_issue(Some(one));
                self.close_issue_menu();
                self.load_issue(&id, false);
                self.note_page(page);
            }
            _ => {}
        }
    }

    /// Takes what stands beside the list away; its tab and the others stay.
    pub fn hide_panel(&mut self, page: Page) {
        match page {
            Page::Issues => {
                self.pages.panels.forget_pull();
                self.close_issue();
            }
            Page::Pulls => self.close_chosen_pull(),
            Page::Usage | Page::NewTab | Page::Workflows => {}
        }
    }

    /// Closes the tabs that `closes` says, by their id. Where the shown one is among them, the one
    /// that now stands in its place is shown, else the last; with none left the panel goes.
    pub fn close_panel_tabs(&mut self, page: Page, closes: impl Fn(usize, &str) -> bool) {
        let shown = self.panel_shown(page).map(|one| one.id());
        let Some(tabs) = self.pages.panels.of(page) else {
            return;
        };
        let at = tabs.iter().position(|one| Some(one.id()) == shown);
        let mut index = 0;
        tabs.retain(|one| {
            let kept = !closes(index, &one.id());
            index += 1;
            kept
        });
        let Some(at) = at else {
            return;
        };
        if tabs.iter().any(|one| Some(one.id()) == shown) {
            return;
        }
        match tabs.get(at.min(tabs.len().saturating_sub(1))).cloned() {
            Some(next) => self.show_in_panel(page, next),
            None => self.hide_panel(page),
        }
    }

    pub fn close_panel_tab_of(&mut self, page: Page, id: &str) {
        self.close_panel_tabs(page, |_, one| one == id);
    }

    /// Closes the other tabs, and shows this one.
    pub fn close_other_panel_tabs(&mut self, page: Page, id: &str) {
        let one = self.panel_tabs(page).iter().find(|one| one.id() == id);
        let Some(one) = one.cloned() else {
            return;
        };
        self.show_in_panel(page, one);
        self.close_panel_tabs(page, |_, other| other != id);
    }

    /// Closes the tab of what the page with the keyboard has beside its list. False where it has
    /// nothing there.
    pub(crate) fn close_shown_panel_tab(&mut self) -> bool {
        let Some(page) = self.page() else {
            return false;
        };
        let Some(one) = self.panel_shown(page) else {
            return false;
        };
        self.close_panel_tab_of(page, &one.id());
        true
    }

    /// Puts a tab where it was dragged to, the others moving up.
    pub fn move_panel_tab(&mut self, page: Page, id: &str, to: usize) {
        let Some(tabs) = self.pages.panels.of(page) else {
            return;
        };
        let Some(from) = tabs.iter().position(|one| one.id() == id) else {
            return;
        };
        let to = to.min(tabs.len() - 1);
        if to != from {
            let one = tabs.remove(from);
            tabs.insert(to, one);
        }
    }

    #[must_use]
    pub fn panel_menu(&self) -> Option<&TabMenu> {
        self.pages.panels.menu.as_ref()
    }

    pub fn open_panel_menu(&mut self, page: Page, id: &str, at: PointerPress) {
        self.pages.panels.menu = Some(TabMenu {
            page,
            id: id.to_owned(),
            at,
        });
    }

    pub fn close_panel_menu(&mut self) {
        self.pages.panels.menu = None;
    }

    /// The pull request that the page with the keyboard has beside the list of issues.
    pub(crate) fn issues_page_pull(&self) -> Option<&Chosen> {
        (self.page() == Some(Page::Issues))
            .then(|| self.panel_pull())
            .flatten()
    }
}
