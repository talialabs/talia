//! The pages, and which of them are open: the state, and what changes it.
//!
//! A page is a tab of a thread ([`talia_native_client::tabs::Content::Page`]), with that thread's
//! project chosen in the beginning: each thread has one of each at most, and it is told in the tab
//! what is chosen on it, so that it is there again after a restart. A server shows one of a kind at
//! a time, whose state is here. Only the usage takes the place of all panes, as the settings do. A page in a pane
//! without the keyboard stays live ([`Main::shows_page`]); one that no pane shows asks for nothing ([`Main::sync_pages`]).
//!
//! A new page: a variant of [`Page`], an arm in each `match` here and in `pages_view.rs`, and its
//! entry in `pages_view::ENTRIES` once the page works.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use talia_native_client::issues::Reference;
use talia_native_client::tabs::{Content, PageKind, Tab, ThreadRef};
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

/// What a page's tab says of the projects it shows. Without any of these it is the project of the
/// thread it is a tab of.
const ALL: &str = "allProjects";
const ONLY: &str = "onlyProject";
const HIDDEN: &str = "hiddenProjects";

/// The page with all projects on it.
pub(super) fn every_project(kind: PageKind) -> Content {
    let projects = matches!(kind, PageKind::Issues | PageKind::PullRequests);
    Content::page(kind, &[(ALL, projects.then_some(true).into())])
}

/// The two pages have the same chosen, whichever thread they are of.
fn same_choice(one: &Content, other: &Content) -> bool {
    one.chosen() == other.chosen()
}

fn shows(tab: &Tab, page: PageKind) -> bool {
    matches!(&tab.content, Content::Page { kind, .. } if *kind == page)
}

#[derive(Default)]
pub struct State {
    /// The one that stands in the place of the panes.
    pub(super) open: Option<Page>,
    /// Those that a pane shows, and those whose choice is taken up, each with the id of its tab, as
    /// of the last change.
    shown: Vec<(Page, String)>,
    held: Vec<(Page, String)>,
    /// The way from one place to another is being noted already.
    pub(super) moving: bool,
    panels: panel::Panels,
}

impl Main {
    /// The page in the pane, or in the place of all of them.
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
            Page::Issues | Page::Pulls | Page::Workflows => {
                self.show_page_tab(page, None);
                self.show_every_project(page);
            }
        }
    }

    /// `chosen` is the page with what is to be chosen on it; without it that stays as it is, and a
    /// new one shows every project. It is a tab of the thread that `chosen` names, or of the one in
    /// front.
    pub(super) fn show_page_tab(&mut self, page: Page, chosen: Option<Content>) {
        let Some(kind) = page.kind() else { return };
        self.take_row();
        let in_sight = self.page_tab(page).map(|(tab, _)| tab);
        let in_sight = in_sight.filter(|_| chosen.is_none() && self.shows_page(page));
        if let Some(tab) = in_sight {
            self.show_tab(&tab);
            return;
        }
        let of = { chosen.as_ref() }.and_then(|one| one.thread().cloned());
        let of = of.filter(|of| self.has_thread(&of.thread));
        let content = chosen.clone().unwrap_or_else(|| every_project(kind));
        self.open_page_in(of, content, None);
        let now = self.page_tab(page).map(|(_, now)| now);
        if let Some(content) = chosen.filter(|one| now.is_some_and(|now| !same_choice(&now, one))) {
            self.in_page(page, |main| {
                if main.take_chosen(page, &content) {
                    main.ask_for_page(page);
                } else {
                    main.read_chosen(page);
                }
                main.note_page(page);
            });
        }
    }

    /// Goes to the page's tab of this thread, or opens it with `content`, in the place of
    /// `launcher` if there is one.
    fn open_page_in(&mut self, of: Option<ThreadRef>, content: Content, launcher: Option<&str>) {
        self.take_row();
        // A page is of this server, and so is the thread it is a tab of.
        let mine = |main: &Self| {
            let side = main.own_side();
            side.is_some_and(|side| side.shown().is_some_and(|tab| main.is_mine(tab)))
        };
        if of.is_none() && self.has_tabs() && !mine(self) {
            self.show_own_tab();
        }
        let of = of.or_else(|| self.own_side()?.talk().cloned());
        let content = content.of_thread(of);
        let at = self.layout_prefs().new_tab_at();
        self.rearrange_with(|companions, layout, ids| {
            companions.open_page(layout, content, launcher, at, ids);
        });
        // It was there: the one that another thread had in sight is not this one's.
        self.sync_pages();
    }

    /// From a new tab, whose place the page takes, with the thread's project chosen. One that the
    /// thread has already is gone to instead.
    pub fn open_page_from_launcher(&mut self, page: Page) {
        let launcher = self.shown_launcher().map(str::to_owned);
        let (Some(launcher), Some(kind)) = (launcher, page.kind()) else {
            self.open_page(page);
            return;
        };
        let of = self.panel_thread();
        self.open_page_in(of, Content::page(kind, &[]), Some(&launcher));
    }

    /// Whichever project was chosen, all of them are shown.
    fn show_every_project(&mut self, page: Page) {
        self.in_page(page, |main| match page {
            Page::Issues => main.show_issue_projects(false),
            Page::Pulls => main.set_pull_project(None),
            Page::Workflows | Page::Usage | Page::NewTab => {}
        });
    }

    /// The project a page of this thread begins with.
    fn project_of_page(&self, content: &Content) -> Option<String> {
        let id = &content.thread()?.thread;
        let row = self.view.shell.thread(id).map(|row| &**row);
        Some(row.or_else(|| self.threads.row(id))?.project_id.clone())
    }

    /// What the tab says of the projects that are shown: nothing while it is the thread's own.
    fn projects_chosen(&self, page: Page, content: &Content) -> Vec<(&'static str, Value)> {
        let own = self.project_of_page(content);
        match page {
            Page::Pulls => match &self.pulls.filter().project_id {
                None => vec![(ALL, own.is_some().then_some(true).into())],
                Some(one) if Some(one) == own.as_ref() => Vec::new(),
                Some(one) => vec![(ONLY, json!(one))],
            },
            Page::Issues => {
                let hidden = &self.issues.filter().hidden;
                if hidden.is_empty() {
                    return vec![(ALL, own.is_some().then_some(true).into())];
                }
                match &own {
                    Some(own) if *hidden == self.others_than(own) => Vec::new(),
                    _ => vec![(HIDDEN, json!(json!(hidden).to_string()))],
                }
            }
            _ => Vec::new(),
        }
    }

    fn others_than(&self, project: &str) -> BTreeSet<String> {
        let all = self.view.shell.projects.iter().map(|one| one.id.clone());
        all.filter(|id| id != project).collect()
    }

    /// Shows the projects that the tab says. True when it showed others.
    fn take_projects(&mut self, page: Page, content: &Content) -> bool {
        let chosen = content.chosen();
        let value = |name: &str| {
            let mut all = chosen.iter();
            { all.find(|(one, _)| one == name) }.map(|(_, value)| value.clone())
        };
        let own = self
            .project_of_page(content)
            .filter(|_| value(ALL).is_none());
        match page {
            Page::Pulls => {
                let mut filter = self.pulls.filter().clone();
                filter.project_id = value(ONLY).or(own);
                let other = filter != *self.pulls.filter();
                if other {
                    self.narrow_pulls(filter, false);
                }
                other
            }
            Page::Issues => {
                let mut filter = self.issues.filter().clone();
                let hidden = value(HIDDEN).and_then(|all| serde_json::from_str(&all).ok());
                let own = || own.map(|own| self.others_than(&own)).unwrap_or_default();
                filter.hidden = hidden.unwrap_or_else(own);
                let other = filter != *self.issues.filter();
                if other {
                    self.narrow_issues(filter, false);
                }
                other
            }
            _ => false,
        }
    }

    /// Takes the page's tab away, not to be opened again from here.
    pub(super) fn drop_page(&mut self, page: Page) {
        if let Some((tab, _)) = self.page_tab(page) {
            self.rearrange(|layout, ids| layout.close(&tab, ids));
        }
    }

    /// Closes what stands in the place of the panes.
    pub fn close_page(&mut self) {
        self.close_issue_menu();
        if self.pages.open.take().is_some() {
            self.disarm_pulls();
        }
    }

    /// The usage goes, and what it covered is there as it was. False when it is not open.
    pub(crate) fn leave_usage(&mut self) -> bool {
        let open = self.pages.open == Some(Page::Usage);
        if open {
            self.close_page();
        }
        open
    }

    /// Puts back the page that something else has closed on its way.
    pub(super) fn show_page_again(&mut self, page: Option<Page>) {
        self.pages.open = page;
    }

    /// "Back" at the foot of the list: to the thread that was open last. The page's tab stays.
    pub fn back_from_page(&mut self) {
        let own = self.panel_thread().map(|of| of.thread);
        if let Some(thread) = own.filter(|id| self.tab_page().is_some() && self.has_thread(id)) {
            self.open_thread(&thread);
            return;
        }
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

    /// Its tab and what that holds: the one in sight, or the one that was last. None where only
    /// another server shows it.
    pub(super) fn page_tab(&self, page: Page) -> Option<(String, Content)> {
        let kind = page.kind()?;
        let layout = self.layout()?;
        let own = |tab: &&Tab| shows(tab, kind) && self.is_mine(tab);
        let held = |tab: &Tab| {
            let mut all = self.pages.held.iter();
            all.any(|(one, id)| *one == page && *id == tab.id)
        };
        let mut all = layout.tabs().filter(own);
        let tab = { layout.visible().find(own) }
            .or_else(|| layout.tabs().filter(own).find(|tab| held(tab)))
            .or_else(|| all.next())?;
        Some((tab.id.clone(), tab.content.clone()))
    }

    /// Runs in the pane that shows the page, or here.
    pub(super) fn in_page(&mut self, page: Page, run: impl FnOnce(&mut Self)) {
        let pane = self.page_pane(page).unwrap_or(self.pane());
        self.in_pane(pane, run);
    }

    /// After the tabs have changed: a page takes up what is chosen in its tab when that is another
    /// one than before, one that has come on the screen reads its lists, and one that has left it
    /// stops.
    pub(super) fn sync_pages(&mut self) {
        let tab = |page: Page| Some((page, self.page_tab(page)?.0));
        let held: Vec<_> = Page::TABS.into_iter().filter_map(tab).collect();
        let is_shown = |(page, _): &&(Page, String)| self.shows_page(*page);
        let shown: Vec<_> = held.iter().filter(is_shown).cloned().collect();
        let had = std::mem::replace(&mut self.pages.held, held.clone());
        let before = std::mem::replace(&mut self.pages.shown, shown.clone());
        for (page, _) in held.into_iter().filter(|one| !had.contains(one)) {
            if let Some((_, content)) = self.page_tab(page) {
                self.take_chosen(page, &content);
            }
        }
        for (page, _) in before.iter().filter(|one| !shown.contains(one)) {
            match page {
                Page::Issues => self.close_issue_menu(),
                Page::Pulls => {
                    self.close_pull_menu();
                    self.disarm_pulls();
                }
                Page::Workflows | Page::Usage | Page::NewTab => {}
            }
        }
        for (page, _) in shown.into_iter().filter(|one| !before.contains(one)) {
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
        for (page, _) in self.pages.shown.clone() {
            self.ask_for_page(page);
        }
    }

    /// The page and what is chosen on it, in the tab that holds this now.
    fn page_content(&self, page: Page, now: &Content) -> Option<Content> {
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
        let mut chosen = chosen.unwrap_or_default();
        chosen.extend(self.projects_chosen(page, now));
        Some(Content::page(kind, &chosen).of_thread(now.thread().cloned()))
    }

    /// Something else is chosen on the page: its tab is told.
    pub(super) fn note_page(&mut self, page: Page) {
        self.take_into_panel(page);
        self.note_projects(page);
    }

    /// [`Main::note_page`], where only the projects it shows may be others.
    pub(super) fn note_projects(&mut self, page: Page) {
        let Some((tab, now)) = self.page_tab(page) else {
            return;
        };
        let content = self.page_content(page, &now);
        if let Some(content) = content.filter(|content| *content != now) {
            self.arrange_with(|_, layout, ids| layout.replace(&tab, content, false, ids));
        }
    }

    /// Chooses what the tab says. It is read when the page is shown. True when the list is another
    /// one now.
    fn take_chosen(&mut self, page: Page, content: &Content) -> bool {
        let other = self.take_projects(page, content);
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
        other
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
