//! The pages, and which of them are open: the state, and what changes it.
//!
//! A page is a tab ([`talia_native_client::tabs::Content::Page`]): each has one at most, in any of
//! the panes, and it is told in the tab what is chosen on it, so that it is there again after a
//! restart. Only the usage lies over the whole window. A page in a pane without the keyboard stays
//! live ([`Main::shows_page`]); one that no pane shows asks for nothing ([`Main::sync_pages`]).
//!
//! A new page: a variant of [`Page`], an arm in each `match` here and in `pages_view.rs`, and its
//! entry in `pages_view::ENTRIES` once the page works.

use serde_json::json;
use talia_native_client::issues::Reference;
use talia_native_client::tabs::{Content, Layout, NewTabAt, Open, PageKind, Tab};
use talia_native_client::workflows::Pull;

use super::workflows::Scope;
use super::*;

pub mod panel;

/// A page that exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Usage,
    Issues,
    Pulls,
    /// What a new tab shows. It is not opened: it is there while that tab is.
    NewTab,
    Workflows,
}

impl Page {
    /// Those that are tabs, in the order in which a new tab offers them.
    pub const TABS: [Self; 3] = [Self::Pulls, Self::Issues, Self::Workflows];

    #[must_use]
    pub fn kind(self) -> Option<PageKind> {
        match self {
            Self::Issues => Some(PageKind::Issues),
            Self::Pulls => Some(PageKind::PullRequests),
            Self::Workflows => Some(PageKind::Workflows),
            Self::Usage | Self::NewTab => None,
        }
    }

    /// None for a kind that is no tab here.
    #[must_use]
    pub fn of(kind: PageKind) -> Option<Self> {
        Self::TABS
            .into_iter()
            .find(|page| page.kind() == Some(kind))
    }

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Issues => "Issues",
            Self::Pulls => "Pull requests",
            Self::Workflows => "Workflows",
            Self::Usage => "Usage",
            Self::NewTab => "New tab",
        }
    }
}

fn shows(tab: &Tab, page: PageKind) -> bool {
    matches!(&tab.content, Content::Page { kind, .. } if *kind == page)
}

#[derive(Default)]
pub struct State {
    /// The one that lies over the window.
    pub(super) open: Option<Page>,
    /// Those that a pane shows, and those that have a tab at all, as of the last change.
    shown: Vec<Page>,
    there: Vec<Page>,
    /// The way from one place to another is being noted already.
    pub(super) moving: bool,
    panels: panel::Panels,
}

impl Main {
    /// The page in the pane, or over the window.
    #[must_use]
    pub fn page(&self) -> Option<Page> {
        { self.pages.open.or_else(|| self.tab_page()) }
            // An empty side pane is its thread's, as what is opened in it will be.
            .or_else(|| {
                let whole = self.on_new_tab() && self.empty_panel_of().is_none();
                whole.then_some(Page::NewTab)
            })
    }

    /// The page that the pane's tab shows.
    #[must_use]
    pub fn tab_page(&self) -> Option<Page> {
        match self.tab_pane()?.shown()?.content {
            Content::Page { kind, .. } => Page::of(kind),
            _ => None,
        }
    }

    /// The pane that shows it.
    #[must_use]
    pub fn page_pane(&self, page: Page) -> Option<PaneId> {
        let shows = |main: &Self| (main.tab_page() == Some(page)).then(|| main.pane());
        self.of_all_panes(shows).into_iter().flatten().next()
    }

    /// Some pane shows it, with the keyboard or without.
    #[must_use]
    pub fn shows_page(&self, page: Page) -> bool {
        self.page_pane(page).is_some()
    }

    /// Goes to a page: to its tab, or to a new one.
    pub fn open_page(&mut self, page: Page) {
        self.actions_open = false;
        self.threads.menu = None;
        self.close_issue_menu();
        // What is in front of the user changes: no merge waits to be confirmed any more.
        self.disarm_pulls();
        match page {
            // `open_usage` asks for its numbers itself: it is told what time it is.
            Page::Usage => self.pages.open = Some(page),
            Page::NewTab => self.new_tab(),
            Page::Issues | Page::Pulls | Page::Workflows => self.show_page_tab(page, None),
        }
    }

    /// `chosen` is the page with what is to be chosen on it; without it that stays as it is.
    pub(super) fn show_page_tab(&mut self, page: Page, chosen: Option<Content>) {
        let Some(kind) = page.kind() else { return };
        self.claim_page(page);
        let Some((tab, now)) = self.page_tab(page) else {
            let content = chosen.unwrap_or_else(|| Content::page(kind, &[]));
            self.rearrange(|layout, ids| {
                layout.open(content, Open::InPane, NewTabAt::AfterCurrent, ids);
            });
            return;
        };
        self.show_tab(&tab);
        if let Some(content) = chosen.filter(|content| *content != now) {
            self.in_page(page, |main| {
                main.take_chosen(page, &content);
                main.read_chosen(page);
                main.note_page(page);
            });
        }
    }

    /// The window has one tab of each page. One that shows it of another server shows it of this one
    /// from now on: where that is told, with what was chosen here last.
    fn claim_page(&mut self, page: Page) {
        self.take_row();
        let Some(kind) = page.kind() else { return };
        let layout = self.layout().into_iter();
        let tab = { layout.flat_map(Layout::tabs) }.find(|tab| shows(tab, kind));
        let Some(tab) = tab
            .filter(|tab| !self.is_mine(tab))
            .map(|tab| tab.id.clone())
        else {
            return;
        };
        let content = self.page_content(page);
        let content = content.unwrap_or_else(|| Content::page(kind, &[]));
        let own = self.tabs.environment.clone();
        self.tabs.owners.insert(tab.clone(), own);
        self.arrange_with(|_, layout, ids| layout.replace(&tab, content, false, ids));
    }

    /// From a new tab, whose place the page takes. A page that has a tab is gone to instead.
    pub fn open_page_from_launcher(&mut self, page: Page) {
        let launcher = self.shown_launcher().map(str::to_owned);
        let (Some(launcher), Some(kind)) = (launcher, page.kind()) else {
            self.open_page(page);
            return;
        };
        self.claim_page(page);
        let there = self.page_tab(page).map(|(tab, _)| tab);
        self.rearrange(|layout, ids| match there {
            Some(there) => {
                layout.close(&launcher, ids);
                layout.focus_tab(&there, ids);
            }
            None => layout.replace(&launcher, Content::page(kind, &[]), false, ids),
        });
    }

    /// Takes the page's tab away, not to be opened again from here.
    pub(super) fn drop_page(&mut self, page: Page) {
        if let Some((tab, _)) = self.page_tab(page) {
            self.rearrange(|layout, ids| layout.close(&tab, ids));
        }
    }

    /// Closes what lies over the window.
    pub fn close_page(&mut self) {
        self.close_issue_menu();
        if self.pages.open.take().is_some() {
            self.disarm_pulls();
        }
    }

    /// Puts back the page that something else has closed on its way.
    pub(super) fn show_page_again(&mut self, page: Option<Page>) {
        self.pages.open = page;
    }

    /// "Back" at the foot of the list: to the thread that was open last. The page's tab stays.
    pub fn back_from_page(&mut self) {
        let last = self
            .trail
            .last_thread(&self.machine, |id| self.has_thread(id));
        let any = || {
            let mut tabs = self.layout()?.tabs();
            tabs.find_map(|tab| match &tab.content {
                Content::Chat(target) if self.is_mine(tab) => {
                    Some(super::tabs::id_of(target).to_owned())
                }
                _ => None,
            })
        };
        match last.or_else(any) {
            Some(thread) => self.open_thread(&thread),
            None => self.new_tab(),
        }
    }

    /// Its tab and what that holds, wherever it is. None where that shows it of another server.
    pub(super) fn page_tab(&self, page: Page) -> Option<(String, Content)> {
        let kind = page.kind()?;
        let mut tabs = self.layout()?.tabs();
        let tab = tabs.find(|tab| shows(tab, kind) && self.is_mine(tab))?;
        Some((tab.id.clone(), tab.content.clone()))
    }

    /// Runs in the pane that shows the page, or here.
    pub(super) fn in_page(&mut self, page: Page, run: impl FnOnce(&mut Self)) {
        let pane = self.page_pane(page).unwrap_or(self.pane());
        self.in_pane(pane, run);
    }

    /// After the tabs have changed: a page that has got a tab takes up what is chosen in it, one
    /// that has come on the screen reads its lists, and one that has left it stops.
    pub(super) fn sync_pages(&mut self) {
        let has = |page: &Page| self.page_tab(*page).is_some();
        let there: Vec<Page> = Page::TABS.into_iter().filter(has).collect();
        let is_shown = |page: &Page| self.shows_page(*page);
        let shown: Vec<Page> = Page::TABS.into_iter().filter(is_shown).collect();
        let had = std::mem::replace(&mut self.pages.there, there.clone());
        let before = std::mem::replace(&mut self.pages.shown, shown.clone());
        for page in there.into_iter().filter(|page| !had.contains(page)) {
            if let Some((_, content)) = self.page_tab(page) {
                self.take_chosen(page, &content);
            }
        }
        for page in before.iter().filter(|page| !shown.contains(page)) {
            match page {
                Page::Issues => self.close_issue_menu(),
                Page::Pulls => {
                    self.close_pull_menu();
                    self.disarm_pulls();
                }
                Page::Workflows | Page::Usage | Page::NewTab => {}
            }
        }
        for page in shown.into_iter().filter(|page| !before.contains(page)) {
            self.ask_for_page(page);
        }
        if self.page_pane(Page::Workflows).is_some() {
            self.in_page(Page::Workflows, Self::sync_workflows);
        } else {
            self.sync_workflows();
        }
    }

    /// Reads what the page shows, again too.
    fn ask_for_page(&mut self, page: Page) {
        self.in_page(page, |main| match page {
            Page::Issues => main.issues_opened(),
            Page::Pulls => main.pulls_opened(),
            // `sync_workflows` follows the runs.
            Page::Workflows | Page::Usage | Page::NewTab => {}
        });
    }

    /// The connection is back: a page that opened without one has read nothing.
    pub(super) fn pages_reconnected(&mut self) {
        for page in self.pages.shown.clone() {
            self.ask_for_page(page);
        }
    }

    /// The page and what is chosen on it.
    fn page_content(&self, page: Page) -> Option<Content> {
        let kind = page.kind()?;
        let server = { self.kept_at() }.map_or("", |(_, server)| server);
        let chosen = match page {
            Page::Issues => {
                let one = self.issues.selected();
                let one = one.and_then(|id| Some(&self.issues.opened(id)?.reference));
                one.map(|one| {
                    vec![
                        ("selectedEnvironmentId", json!(server)),
                        ("selectedProjectId", json!(one.project_id)),
                        ("selectedHost", json!(one.host)),
                        ("tracker", json!(one.tracker)),
                        ("scope", json!(one.scope)),
                        ("key", json!(one.key)),
                    ]
                })
            }
            Page::Pulls => self.pulls.chosen().map(|one| {
                vec![
                    ("repository", json!(one.repository)),
                    ("number", json!(one.number)),
                    ("selectedHost", json!(one.host)),
                    ("selectedProjectId", json!(one.project)),
                    ("selectedEnvironmentId", json!(server)),
                ]
            }),
            Page::Workflows => {
                let queue = self.workflows_scope() == Scope::NeedsYou;
                let files = self.definitions_shown();
                let file = self.definition_file().filter(|_| files);
                Some(vec![
                    ("env", json!(server)),
                    ("run", json!(self.shown_workflow_run())),
                    ("definitions", files.then_some(true).into()),
                    ("file", json!(file.map(|file| &file.name))),
                    ("view", queue.then_some("queue").into()),
                ])
            }
            Page::Usage | Page::NewTab => return None,
        };
        Some(Content::page(kind, &chosen.unwrap_or_default()))
    }

    /// Something else is chosen on the page: its tab is told.
    pub(super) fn note_page(&mut self, page: Page) {
        self.take_into_panel(page);
        let Some(content) = self.page_content(page) else {
            return;
        };
        let Some((tab, _)) = self.page_tab(page).filter(|(_, now)| *now != content) else {
            return;
        };
        self.arrange_with(|_, layout, ids| layout.replace(&tab, content, false, ids));
    }

    /// Chooses what the tab says. It is read when the page is shown.
    fn take_chosen(&mut self, page: Page, content: &Content) {
        let chosen = content.chosen();
        let value = |name: &str| {
            let mut all = chosen.iter();
            { all.find(|(one, _)| one == name) }.map(|(_, value)| value.clone())
        };
        let word = |name: &str| value(name).unwrap_or_default();
        match page {
            Page::Issues => {
                let issue = value("key").map(|key| Reference {
                    project_id: word("selectedProjectId"),
                    tracker: word("tracker"),
                    host: word("selectedHost"),
                    scope: word("scope"),
                    key,
                });
                self.pages.panels.forget_pull();
                self.hold_chosen_issue(issue);
                self.take_into_panel(page);
            }
            Page::Pulls => {
                let number = value("number").and_then(|number| number.parse().ok());
                let pull = number.zip(value("repository"));
                self.choose_pull(pull.map(|(number, repository)| Pull {
                    project: word("selectedProjectId"),
                    host: value("selectedHost"),
                    repository,
                    number,
                }));
                self.take_into_panel(page);
            }
            // Opened anew it is as it was left: a file may be half written.
            Page::Workflows if chosen.is_empty() => {}
            Page::Workflows => self.take_chosen_run(
                value("run"),
                word("view") == "queue",
                value("definitions").map(|_| value("file")),
            ),
            Page::Usage | Page::NewTab => {}
        }
    }

    fn read_chosen(&mut self, page: Page) {
        match page {
            Page::Issues => {
                if let Some(id) = self.issues.selected().map(str::to_owned) {
                    self.load_issue(&id, false);
                }
                if self.panel_pull().is_some() {
                    self.load_shown_pull();
                }
            }
            Page::Pulls => self.load_shown_pull(),
            Page::Workflows | Page::Usage | Page::NewTab => {}
        }
    }
}
