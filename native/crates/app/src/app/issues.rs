//! The issues page and one issue: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use talia_native_client::issues::{
    self, Candidates, Comment, CommentsPage, Cursors, Detail, Entry, Filter, IssueState, Link,
    LinkedThread, Listing, Order, Part, Picks, Reference, Scope, Status, Who,
};
use talia_native_client::reactions::{self, Reaction};
use talia_native_client::time::{Millis, millis};
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Call, NOT_REACHED, Refusal, Store};

use super::Main;
use super::pages::Page;
use super::right::Surface;
use super::saved_views::{SavedViews, ViewsPage, Words};
use crate::late::Lost;

/// The wait after the last letter of a search (the web app's).
const SEARCH_AFTER: Millis = 300;
/// And after the last letter of a person looked for.
const PEOPLE_AFTER: Millis = 250;

/// A list that drops from a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropdown {
    Sort,
    Filters,
    Tracker,
    /// The states the shown issue can go to.
    State,
    /// What else can be done with it.
    Actions,
    /// The threads it is linked to.
    Linked,
    /// The picker of the shown issue's labels or assignees.
    Picker(Part),
    /// The saved views.
    Views,
    /// The reactions that can be added, under the button [`State::react_to`].
    React,
}

/// A list that stands beside one line of the menu "Filters".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sub {
    State,
    Involvement,
    Projects,
    Labels,
    Assignee,
}

/// The labels and people of one scope, or those a search for a person found.
#[derive(Debug, Default)]
struct Offered {
    data: Option<Candidates>,
    query: String,
    loading: bool,
    error: Option<String>,
}

/// What a list of labels or people can show now.
#[derive(Debug, Default)]
pub struct Choices {
    pub all: Candidates,
    /// Those the tracker's own search found for what the field reads.
    pub searched: Vec<issues::Person>,
    pub loading: bool,
    pub searching: bool,
    pub error: Option<String>,
}

type Depth = HashMap<String, u32>;

/// A list that is being read again, page after page: as far as it is, and what the next page
/// carries on.
struct Again {
    listing: Listing,
    depth: Depth,
    asked: Cursors,
}

#[derive(Default)]
pub struct State {
    filter: Filter,
    pub search: TextEdit,
    search_due: Option<Millis>,
    listing: Option<Listing>,
    /// Which request for the first page is the newest.
    asked: u64,
    loading: bool,
    /// The list is being read again though nobody asked for it.
    quiet: bool,
    error: Option<String>,
    /// How many pages "Load more" laid over the first one, by cursor.
    depth: Depth,
    /// The host whose next page is being read.
    continuing: Option<String>,
    /// Why "Load more" failed, by host.
    more_failed: HashMap<String, String>,
    menu: Option<Dropdown>,
    /// The issue that stands beside the list.
    selected: Option<String>,
    /// Issues that were opened, by [`id`].
    opened: HashMap<String, Opened>,
    /// The issue a comment is being written on.
    writing: Option<String>,
    /// The issue whose labels or assignees are being picked.
    picking: Option<String>,
    /// The field of that comment.
    pub comment: TextEdit,
    /// Comments not sent yet, by issue.
    drafts: HashMap<String, String>,
    /// Comments that go to the customer, by issue.
    public: HashSet<String>,
    /// Links of threads whose issue was asked for.
    read_links: HashSet<String>,
    sub: Option<Sub>,
    react_to: String,
    pub views: SavedViews<Filter>,
    /// Where the last filter is kept.
    store: Option<Store>,
    /// The search field of a list of labels or people.
    pub pick_search: TextEdit,
    pick_due: Option<Millis>,
    /// Labels and people by scope.
    offered: HashMap<String, Offered>,
    /// People a tracker found by search, by scope.
    found: HashMap<String, Offered>,
}

/// One issue as far as it has been read.
#[derive(Debug, Default)]
pub struct Opened {
    pub reference: Reference,
    /// The row it was opened from, shown until it is here.
    pub seed: Option<Entry>,
    /// Where it is on the tracker.
    pub url: String,
    pub detail: Option<Detail>,
    pub loading: bool,
    /// Why it could not be read, or not read again.
    pub error: Option<String>,
    /// Comments before those of `detail`.
    older: Vec<Comment>,
    /// Where they carry on, once a page of them was read.
    older_cursor: Option<Option<String>>,
    pub loading_older: bool,
    /// Why those before did not come, also while they are asked for again.
    older_lost: Option<Lost>,
    pub posting: bool,
    pub moving: bool,
    /// The threads it is linked to.
    pub threads: Option<Vec<LinkedThread>>,
    /// How often they were asked for: an answer to an earlier asking is dropped.
    threads_asked: u64,
    /// The server said since the last asking that links have changed.
    links_told: bool,
    pub linking: bool,
    /// What could not be done, in the web app's words.
    pub problem: Option<String>,
    pub title: Option<Rewriting>,
    pub body: Option<Rewriting>,
    /// Reactions pressed and not yet read back, by what they are on ("" for the text itself).
    pressed: HashMap<(String, &'static str), Pressed>,
    presses: u64,
    asked: u64,
    labels: Picks,
    assignees: Picks,
}

/// What of an issue's own words is being rewritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wording {
    Title,
    Body,
}

/// An open editor of one of them. It stays with the issue while another one is read.
#[derive(Debug, Default)]
pub struct Rewriting {
    pub field: TextEdit,
    pub saving: bool,
    /// The text is shown as it will read, not as it is written.
    pub preview: bool,
}

#[derive(Clone, Copy, Debug)]
struct Pressed {
    reacted: bool,
    saved: bool,
    number: u64,
}

impl Opened {
    /// The editors of the same issue on a screen that is replaced, with what they are compared to.
    /// This one may be being read already, and goes on with that.
    fn take_over(&mut self, old: Self) {
        self.reference = old.reference;
        self.seed = self.seed.take().or(old.seed);
        self.detail = self.detail.take().or(old.detail);
        if self.url.is_empty() {
            self.url = old.url;
        }
        self.title = old.title;
        self.body = old.body;
        for editor in [&mut self.title, &mut self.body].into_iter().flatten() {
            // Its answer does not come any more.
            if std::mem::take(&mut editor.saving) {
                let words = "No answer came; the change may have been saved. Look before saving it \
                             again.";
                self.problem = Some(words.to_owned());
            }
        }
    }

    fn editor(&mut self, what: Wording) -> &mut Option<Rewriting> {
        match what {
            Wording::Title => &mut self.title,
            Wording::Body => &mut self.body,
        }
    }

    /// The reactions on `subject` with what was pressed counted in.
    #[must_use]
    pub fn reactions(&self, subject: &str, read: &[Reaction]) -> Vec<Reaction> {
        let pressed: Vec<(&str, bool)> = { self.pressed.iter() }
            .filter(|((on, _), _)| on == subject)
            .map(|((_, content), pressed)| (*content, pressed.reacted))
            .collect();
        reactions::with_pressed(read, &pressed)
    }

    /// Forgets the saved presses that `detail` now tells itself.
    fn read_back(&mut self, detail: &Detail) {
        self.pressed.retain(|(on, content), pressed| {
            let read = if on.is_empty() {
                detail.reactions.as_ref()
            } else {
                { detail.comments.iter() }
                    .find(|comment| comment.id == *on)
                    .and_then(|comment| comment.reactions.as_ref())
            };
            let Some(read) = read else {
                return true;
            };
            let mine = { read.iter() }.any(|one| one.content == *content && one.viewer_has_reacted);
            !pressed.saved || mine != pressed.reacted
        });
    }

    #[must_use]
    pub fn picks(&self, part: Part) -> &Picks {
        match part {
            Part::Labels => &self.labels,
            Part::Assignees => &self.assignees,
        }
    }

    fn picks_mut(&mut self, part: Part) -> &mut Picks {
        match part {
            Part::Labels => &mut self.labels,
            Part::Assignees => &mut self.assignees,
        }
    }

    /// The labels' names or the assignees' logins it has.
    #[must_use]
    pub fn held(&self, part: Part) -> Vec<String> {
        let Some(detail) = &self.detail else {
            return Vec::new();
        };
        match part {
            Part::Labels => { detail.entry.labels.iter() }
                .map(|label| label.name.clone())
                .collect(),
            Part::Assignees => { detail.entry.assignees.iter() }
                .map(|actor| actor.login.clone())
                .collect(),
        }
    }

    /// Older comments first.
    pub fn comments(&self) -> impl Iterator<Item = &Comment> {
        let shown = self.detail.as_ref().map_or(&[][..], |d| &d.comments);
        { self.older.iter() }
            .filter(move |old| !shown.iter().any(|new| new.id == old.id))
            .chain(shown)
    }

    pub(crate) fn older_lost(&self) -> Option<&Lost> {
        self.older_lost.as_ref()
    }

    #[must_use]
    pub fn older_cursor(&self) -> Option<&str> {
        match &self.older_cursor {
            Some(cursor) => cursor.as_deref(),
            None => self.detail.as_ref()?.comments_cursor.as_deref(),
        }
    }
}

/// What an issue is known by here.
#[must_use]
pub fn id(issue: &Reference) -> String {
    format!(
        "{} {} {} {}",
        issue.tracker, issue.host, issue.scope, issue.key
    )
    .to_lowercase()
}

impl State {
    /// The unsent comments of a screen this one takes the place of, and the titles and texts that
    /// were being rewritten there.
    pub(super) fn take_over(&mut self, old: Self) {
        self.drafts = old.drafts;
        self.public = old.public;
        for (id, old) in old.opened {
            if old.title.is_some() || old.body.is_some() {
                self.opened.entry(id).or_default().take_over(old);
            }
        }
    }

    #[must_use]
    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    #[must_use]
    pub fn listing(&self) -> Option<&Listing> {
        self.listing.as_ref()
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Whether an answer is on its way that the list waits for, for somebody or not.
    pub(super) fn on_its_way(&self) -> bool {
        self.loading || self.quiet || self.continuing.is_some()
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub fn continuing(&self) -> Option<&str> {
        self.continuing.as_deref()
    }

    #[must_use]
    pub fn more_failed(&self, host: &str) -> Option<&str> {
        self.more_failed.get(host).map(String::as_str)
    }

    #[must_use]
    pub fn menu(&self) -> Option<Dropdown> {
        self.menu
    }

    #[must_use]
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Whatever shows this issue says the same.
    pub(super) fn stands(&mut self, id: &str, state: &IssueState) {
        if let Some(opened) = self.opened.get_mut(id) {
            let detail = opened.detail.as_mut().map(|detail| &mut detail.entry);
            for entry in detail.into_iter().chain(&mut opened.seed) {
                entry.state.clone_from(state);
            }
        }
    }

    pub(super) fn links_changed(&self, id: &str) -> bool {
        self.opened(id).is_some_and(|opened| opened.links_told)
    }

    #[must_use]
    pub fn opened(&self, id: &str) -> Option<&Opened> {
        self.opened.get(id)
    }

    #[must_use]
    pub fn writing(&self, id: &str) -> bool {
        self.writing.as_deref() == Some(id)
    }

    /// The comment on this issue that was begun and put away.
    #[must_use]
    pub fn draft(&self, id: &str) -> &str {
        self.drafts.get(id).map_or("", String::as_str)
    }

    #[must_use]
    pub fn goes_public(&self, id: &str) -> bool {
        self.public.contains(id)
    }

    #[must_use]
    pub fn sub(&self) -> Option<Sub> {
        self.sub
    }

    /// The labels and people of these scopes, as far as they are read, and what the trackers'
    /// search found for the field.
    #[must_use]
    pub fn choices(&self, scopes: &[Scope]) -> Choices {
        let offered = || { scopes.iter() }.filter_map(|scope| self.offered.get(&scope.id()));
        let query = self.pick_search.text.trim().to_owned();
        let searchable: Vec<&Scope> = { scopes.iter() }
            .filter(|scope| {
                let data = self
                    .offered
                    .get(&scope.id())
                    .and_then(|one| one.data.as_ref());
                data.is_some_and(|data| data.assignee_search)
            })
            .collect();
        let found: Vec<&Offered> = { searchable.iter() }
            .filter_map(|scope| self.found.get(&scope.id()))
            .filter(|one| one.query == query && !query.is_empty())
            .collect();
        let current = found.len() == searchable.len() && !found.iter().any(|one| one.loading);
        let searched = Candidates::merged(found.iter().filter_map(|one| one.data.as_ref()));
        Choices {
            all: Candidates::merged(offered().filter_map(|one| one.data.as_ref())),
            searched: searched.assignees,
            loading: offered().any(|one| one.loading && one.data.is_none()),
            searching: !query.is_empty() && !searchable.is_empty() && !current,
            error: offered()
                .filter(|one| one.data.is_none())
                .chain(found.iter().copied())
                .find_map(|one| one.error.clone()),
        }
    }

    /// When the search is to be sent.
    #[must_use]
    pub fn search_due(&self) -> Option<Millis> {
        self.search_due
    }
}

impl Main {
    /// Takes up the saved views and the filter of the last time.
    pub fn load_issue_views(&mut self, store: Store) {
        self.issues.filter = store.issue_filter();
        self.issues.search = TextEdit::new(&self.issues.filter.query);
        self.issues.store = Some(store.clone());
        let filter = &self.issues.filter;
        self.issues.views.load(store, IssueViews::FILE, filter);
    }

    /// The page was opened: what it shows is read again.
    pub(super) fn issues_opened(&mut self) {
        self.close_issue_menu();
        // One under way answers by itself, also over a new connection.
        if !self.issues.loading {
            self.load_issues(false);
        }
        if let Some(id) = self.issues.selected.clone() {
            self.load_issue(&id, false);
        }
    }

    /// Reads the first page of the list. `refresh`: from the tracker, not from what was read a
    /// moment ago.
    pub fn load_issues(&mut self, refresh: bool) {
        self.issues.asked += 1;
        let asked = self.issues.asked;
        self.issues.loading = true;
        self.issues.quiet = false;
        self.lists_watch.issues.asked();
        let call = issues::list(&self.issues.filter, refresh);
        self.call(call, move |main, answer| {
            let state = &mut main.issues;
            if state.asked != asked {
                return;
            }
            state.loading = false;
            state.continuing = None;
            match answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(Listing::read)
            {
                Ok(listing) => {
                    state.listing = Some(listing);
                    state.error = None;
                    state.more_failed.clear();
                    state.depth.clear();
                }
                Err(error) => state.error = Some(error),
            }
        });
    }

    /// Reads the list again though nobody asked for it, as far down as it was read. What is on the
    /// screen stays until all of that is there (`rereadIssuePage`).
    pub(super) fn read_issues_again(&mut self) {
        self.issues.asked += 1;
        self.issues.quiet = true;
        self.lists_watch.issues.asked();
        let call = issues::list(&self.issues.filter, false);
        self.read_issue_page_again(call, None);
    }

    fn read_issue_page_again(&mut self, call: Call, held: Option<Again>) {
        let asked = self.issues.asked;
        self.call(call, move |main, answer| {
            let state = &mut main.issues;
            if state.asked != asked {
                return;
            }
            let Some(page) = answer.ok().and_then(|page| Listing::read(page).ok()) else {
                state.quiet = false;
                return;
            };
            let (listing, depth) = match held {
                None => (page, Depth::new()),
                Some(mut again) => {
                    again.listing.add_page(page, &again.asked);
                    deeper(&mut again.depth, &again.asked);
                    (again.listing, again.depth)
                }
            };
            let more: Cursors = { listing.next_cursors.iter() }
                .filter(|(key, _)| depth.get(*key) < state.depth.get(*key))
                .map(|(key, cursor)| (key.clone(), cursor.clone()))
                .collect();
            if more.is_empty() {
                state.quiet = false;
                state.listing = Some(listing);
                state.depth = depth;
                state.error = None;
                state.more_failed.clear();
                return;
            }
            let call = issues::more(&state.filter, &more);
            let again = Again {
                listing,
                depth,
                asked: more,
            };
            main.read_issue_page_again(call, Some(again));
        });
    }

    /// The list is narrowed otherwise: what was there is another list.
    fn filter_issues(&mut self, change: impl FnOnce(&mut Filter)) {
        let mut filter = self.issues.filter.clone();
        change(&mut filter);
        if filter == self.issues.filter {
            return;
        }
        if let Some(store) = &self.issues.store {
            // As the web app: a filter that cannot be remembered is only not there next time.
            let _ = store.keep_issue_filter(&filter);
        }
        self.narrow_issues(filter, true);
        self.note_projects(Page::Issues);
    }

    /// The list is another one from here on; `read`: the page is there to show it.
    pub(super) fn narrow_issues(&mut self, filter: Filter, read: bool) {
        self.issues.filter = filter;
        self.readings.begin(crate::issues_view::NAMES.rows);
        self.issues.views.follow(&self.issues.filter);
        // Nor is it read again as the other one was.
        self.issues.asked += 1;
        self.issues.loading = false;
        self.issues.quiet = false;
        self.issues.continuing = None;
        self.issues.depth.clear();
        // What the filters offer comes from the listing, so it stays up until the next one.
        if self.issues.sub.is_none() {
            self.issues.listing = None;
        }
        self.issues.error = None;
        if read {
            self.load_issues(false);
        }
    }

    pub fn set_issue_status(&mut self, status: Status) {
        self.filter_issues(|filter| filter.status = status);
    }

    pub fn set_issue_involvement(&mut self, who: Who) {
        self.filter_issues(|filter| filter.who = who);
    }

    pub fn set_issue_order(&mut self, order: Order) {
        self.close_issue_menu();
        self.filter_issues(|filter| filter.order = order);
    }

    pub fn set_issue_tracker(&mut self, host: Option<String>) {
        self.close_issue_menu();
        self.filter_issues(|filter| filter.host = host);
    }

    /// Hides the project's issues, or shows them again.
    pub fn toggle_issue_project(&mut self, project: &str) {
        let project = project.to_owned();
        self.filter_issues(|filter| {
            if !filter.hidden.remove(&project) {
                filter.hidden.insert(project);
            }
        });
    }

    /// The line "Show all" of the projects: all of them again, or, where they are, none.
    pub fn show_issue_projects(&mut self, all_shown: bool) {
        let ids: Vec<String> = { self.view.shell.projects.iter() }
            .map(|project| project.id.clone())
            .collect();
        self.filter_issues(|filter| {
            filter.hidden.clear();
            if all_shown {
                filter.hidden.extend(ids);
            }
        });
    }

    /// Everything the menu "Filters" and the search narrow by.
    pub fn clear_issue_filters(&mut self) {
        self.issues.search = TextEdit::default();
        self.issues.search_due = None;
        self.filter_issues(|filter| {
            *filter = Filter {
                order: filter.order,
                ..Filter::default()
            };
        });
    }

    /// Narrows to the issues that carry this label too, or no longer.
    pub fn toggle_issue_label(&mut self, label: &str) {
        let label = label.to_owned();
        self.filter_issues(|filter| {
            let before = filter.labels.len();
            filter.labels.retain(|one| *one != label);
            if filter.labels.len() == before && before < issues::MOST_LABELS {
                filter.labels.push(label);
            }
        });
    }

    pub fn set_issue_assignee(&mut self, login: Option<String>) {
        self.filter_issues(|filter| filter.assignee = login);
    }

    /// Shows the list of this line of the menu "Filters", or puts it away again.
    pub fn open_issue_sub(&mut self, sub: Sub) {
        let opens = self.issues.sub != Some(sub);
        self.issues.sub = opens.then_some(sub);
        self.clear_pick_search();
        if opens && matches!(sub, Sub::Labels | Sub::Assignee) {
            self.load_filter_candidates();
        }
    }

    fn load_filter_candidates(&mut self) {
        let listing = self.issues.listing.as_ref();
        for scope in listing.map(issues::filter_scopes).unwrap_or_default() {
            self.load_candidates(&scope);
        }
    }

    /// Reads the labels and people of a scope; what was read before shows meanwhile.
    fn load_candidates(&mut self, scope: &Scope) {
        let id = scope.id();
        let offered = self.issues.offered.entry(id.clone()).or_default();
        if offered.loading {
            return;
        }
        offered.loading = true;
        self.call(issues::candidates(scope, None), move |main, answer| {
            let offered = main.issues.offered.entry(id).or_default();
            offered.loading = false;
            match read_candidates(answer) {
                Ok(data) => {
                    offered.data = Some(data);
                    offered.error = None;
                }
                Err(error) => offered.error = Some(error),
            }
        });
    }

    fn clear_pick_search(&mut self) {
        self.issues.pick_search = TextEdit::default();
        self.issues.pick_due = None;
    }

    /// The field of a list of labels or people changed. Returns when the trackers are to be
    /// asked for people.
    pub fn issue_pick_typed(&mut self, now: Millis) -> Option<Millis> {
        let people = matches!(self.issues.menu, Some(Dropdown::Picker(Part::Assignees)))
            || self.issues.sub == Some(Sub::Assignee);
        let typed = !self.issues.pick_search.text.trim().is_empty();
        self.issues.pick_due = (people && typed).then_some(now + PEOPLE_AFTER);
        self.issues.pick_due
    }

    /// The scopes whose lists are on the screen.
    #[must_use]
    pub fn issue_pick_scopes(&self) -> Vec<Scope> {
        match self.issues.menu {
            Some(Dropdown::Picker(_)) => { self.issues.picking.as_ref() }
                .and_then(|id| self.issues.opened.get(id))
                .map(|opened| vec![Scope::of(&opened.reference)])
                .unwrap_or_default(),
            _ => { self.issues.listing.as_ref() }
                .map(issues::filter_scopes)
                .unwrap_or_default(),
        }
    }

    fn search_people(&mut self) {
        let query = self.issues.pick_search.text.trim().to_owned();
        for scope in self.issue_pick_scopes() {
            let id = scope.id();
            let searches = { self.issues.offered.get(&id) }
                .and_then(|one| one.data.as_ref())
                .is_some_and(|data| data.assignee_search);
            if !searches || query.is_empty() {
                continue;
            }
            let found = self.issues.found.entry(id.clone()).or_default();
            if found.query == query && (found.loading || found.data.is_some()) {
                continue;
            }
            *found = Offered {
                query: query.clone(),
                loading: true,
                ..Offered::default()
            };
            let asked = query.clone();
            let call = issues::candidates(&scope, Some(&query));
            self.call(call, move |main, answer| {
                let Some(found) = main.issues.found.get_mut(&id) else {
                    return;
                };
                if found.query != asked {
                    return;
                }
                found.loading = false;
                match read_candidates(answer) {
                    Ok(data) => found.data = Some(data),
                    Err(error) => found.error = Some(error),
                }
            });
        }
    }

    /// The search field changed, or only its caret moved. Returns when the text is to be sent.
    pub fn issue_search_typed(&mut self, now: Millis) -> Option<Millis> {
        let same = self.issues.search.text.trim() == self.issues.filter.query;
        self.issues.search_due = (!same).then_some(now + SEARCH_AFTER);
        self.issues.search_due
    }

    /// Return in the search field sends it at once.
    pub fn send_issue_search(&mut self) {
        self.issues.search_due = None;
        let query = self.issues.search.text.to_string().trim().to_owned();
        self.filter_issues(|filter| filter.query = query);
    }

    pub fn clear_issue_search(&mut self) {
        self.issues.search = TextEdit::default();
        self.send_issue_search();
    }

    /// True when the search was sent because its wait is over.
    pub(super) fn issues_tick(&mut self, now: Millis) -> bool {
        let due = self.issues.search_due.is_some_and(|due| due <= now);
        if due {
            self.send_issue_search();
        }
        let people = self.issues.pick_due.is_some_and(|due| due <= now);
        if people {
            self.issues.pick_due = None;
            self.search_people();
        }
        due || people
    }

    /// The next page of one host's repositories.
    pub fn more_issues(&mut self, host: &str) {
        let Some(listing) = &self.issues.listing else {
            return;
        };
        let cursors = listing.cursors_of(host);
        if cursors.is_empty() || self.issues.continuing.is_some() || self.issues.loading {
            return;
        }
        if std::mem::take(&mut self.issues.quiet) {
            // What is being read again does not know of this page.
            self.issues.asked += 1;
        }
        let asked = self.issues.asked;
        let host = host.to_owned();
        self.issues.continuing = Some(host.clone());
        let call = issues::more(&self.issues.filter, &cursors);
        self.call(call, move |main, answer| {
            let state = &mut main.issues;
            // Another list has been asked for meanwhile.
            if state.asked != asked {
                return;
            }
            state.continuing = None;
            let page = answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(Listing::read);
            match (page, &mut state.listing) {
                (Ok(page), Some(listing)) => {
                    listing.add_page(page, &cursors);
                    deeper(&mut state.depth, &cursors);
                    state.more_failed.remove(&host);
                }
                (Err(error), _) => {
                    state.more_failed.insert(host, error);
                }
                (Ok(_), None) => {}
            }
        });
    }

    pub fn toggle_issue_menu(&mut self, menu: Dropdown) {
        let open = self.issues.menu != Some(menu);
        self.close_issue_menu();
        self.issues.menu = open.then_some(menu);
    }

    /// Closes what is open. A picker of labels or assignees then writes its picks, whatever
    /// closed it: a press beside it, Escape, another issue, a thread or another page.
    pub fn close_issue_menu(&mut self) {
        if let Some(Dropdown::Picker(part)) = self.issues.menu {
            self.write_issue_picks(part);
        }
        self.issues.menu = None;
        self.issues.sub = None;
        self.issues.picking = None;
    }

    /// Opens or closes the picker of an issue's labels or assignees.
    pub fn toggle_issue_picker(&mut self, id: &str, part: Part) {
        let open = self.issues.menu != Some(Dropdown::Picker(part));
        self.close_issue_menu();
        if !open {
            return;
        }
        let Some(opened) = self.issues.opened.get(id) else {
            return;
        };
        let scope = Scope::of(&opened.reference);
        self.issues.menu = Some(Dropdown::Picker(part));
        self.issues.picking = Some(id.to_owned());
        self.clear_pick_search();
        self.load_candidates(&scope);
    }

    /// Picks a label (its name twice) or a person (id and login), or takes it back.
    pub fn pick_issue_choice(&mut self, write: &str, held: &str) {
        let Some(Dropdown::Picker(part)) = self.issues.menu else {
            return;
        };
        let id = self.issues.picking.as_ref();
        let Some(opened) = id.and_then(|id| self.issues.opened.get_mut(id)) else {
            return;
        };
        let has = opened.held(part);
        opened.picks_mut(part).toggle(write, held, &has);
    }

    /// The issue whose picker is open.
    #[must_use]
    pub fn picking_issue(&self) -> Option<&str> {
        self.issues.picking.as_deref()
    }

    fn write_issue_picks(&mut self, part: Part) {
        let Some(of) = self.issues.picking.clone() else {
            return;
        };
        let Some(opened) = self.issues.opened.get_mut(&of) else {
            return;
        };
        let has = opened.held(part);
        let Some(names) = opened.picks(part).write(&has) else {
            return;
        };
        let call = issues::update(&opened.reference, part, &names);
        opened.problem = None;
        opened.picks_mut(part).written = Some(names.clone());
        let sent = opened.picks(part).draft.clone();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            match answer {
                Ok(_) => main.issue_changed(&of),
                Err(refusal) => {
                    let what = match part {
                        Part::Labels => "labels",
                        Part::Assignees => "assignees",
                    };
                    let why = issues::why(&refusal);
                    // A later write carries these picks with its own; else they are dropped,
                    // unless the picker was picked in again since.
                    let picks = opened.picks_mut(part);
                    if picks.written.as_ref() == Some(&names) {
                        picks.written = None;
                        if picks.draft == sent {
                            picks.draft.clear();
                        }
                    }
                    main.issue_refused(&of, format!("Could not change {what}: {why}"));
                }
            }
        });
    }

    /// The issue a row of the list stands for, beside the list.
    pub fn select_issue(&mut self, entry: &Entry) {
        let reference = Reference::of(entry);
        let id = id(&reference);
        let opened = self.issues.opened.entry(id.clone()).or_default();
        opened.reference = reference;
        opened.seed = Some(entry.clone());
        opened.url.clone_from(&entry.url);
        self.issues.selected = Some(id.clone());
        self.close_issue_menu();
        self.issue_read(&id, entry.state.clone(), millis(&entry.updated_at));
        self.load_issue(&id, false);
        self.note_page(Page::Issues);
    }

    /// Takes the issue beside the list away.
    pub fn close_issue(&mut self) {
        self.stop_writing();
        self.issues.selected = None;
        self.close_issue_menu();
        self.note_page(Page::Issues);
    }

    /// The page's tab names this one, or none. Nothing is read yet.
    pub(super) fn hold_chosen_issue(&mut self, issue: Option<Reference>) {
        self.stop_writing();
        self.issues.selected = issue.map(|issue| self.hold_issue(issue, String::new()));
    }

    /// Opens the issue a link of a message names, in the panel beside the thread.
    pub(super) fn open_issue_address(&mut self, reference: Reference, url: &str) {
        let id = id(&reference);
        let key = reference.key.clone();
        let opened = self.issues.opened.entry(id.clone()).or_default();
        opened.reference = reference;
        url.clone_into(&mut opened.url);
        self.open_surface(Surface::Issue {
            id: id.clone(),
            key,
        });
        self.load_issue(&id, false);
    }

    /// Opens the issue a thread is linked to in the panel beside the thread.
    pub fn open_linked_issue(&mut self, link: &Link) {
        let id = self.hold_issue(link.reference(), link.url.clone());
        self.open_surface(Surface::Issue {
            id: id.clone(),
            key: link.display_key.clone(),
        });
        self.load_issue(&id, false);
    }

    /// Reads an issue that something outside the list names. What it is known by here.
    pub(super) fn read_named_issue(&mut self, reference: Reference, url: String) -> String {
        let id = self.hold_issue(reference, url);
        self.load_issue(&id, false);
        id
    }

    /// The issues page, with this one beside the list.
    pub(super) fn show_issue_page(&mut self, reference: Reference, url: String) {
        self.open_page(Page::Issues);
        self.in_page(Page::Issues, |main| {
            main.stop_writing();
            main.issues.selected = Some(main.read_named_issue(reference, url));
            main.note_page(Page::Issues);
        });
    }

    fn hold_issue(&mut self, reference: Reference, url: String) -> String {
        let id = id(&reference);
        let opened = self.issues.opened.entry(id.clone()).or_default();
        opened.reference = reference;
        if !url.is_empty() {
            opened.url = url;
        }
        id
    }

    /// What was read of issues before the session said what it may do.
    pub(super) fn lock_issues(&mut self, refused: bool) {
        for opened in self.issues.opened.values_mut() {
            if let Some(detail) = &mut opened.detail {
                detail.session_refused = refused;
            }
        }
    }

    /// Reads an issue, and the threads it is linked to.
    pub fn load_issue(&mut self, id: &str, refresh: bool) {
        self.read_issue(id, refresh, false);
    }

    /// `quiet`: nobody asked for it, so what is here stays as it is when it fails.
    pub(super) fn read_issue(&mut self, id: &str, refresh: bool, quiet: bool) {
        self.check_pull_session();
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        if opened.loading && !refresh {
            return;
        }
        opened.asked += 1;
        let asked = opened.asked;
        opened.loading = true;
        let reference = opened.reference.clone();
        let of = id.to_owned();
        self.issue_asked(id);
        self.call(issues::detail(&reference, refresh), move |main, answer| {
            let refused = !main.pull_may_write();
            let picking = main.issues.picking.as_deref() == Some(of.as_str());
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            if opened.asked != asked {
                return;
            }
            opened.loading = false;
            let read = answer.and_then(|answer| {
                let tag = String::new();
                Detail::read(answer).map_err(|text| Refusal { tag, text })
            });
            match read {
                Ok(mut detail) => {
                    detail.session_refused = refused;
                    // Picks made against an older read are not a later picker's.
                    for part in [Part::Labels, Part::Assignees] {
                        let picks = opened.picks_mut(part);
                        picks.written = None;
                        if !picking {
                            picks.draft.clear();
                        }
                    }
                    opened.url.clone_from(&detail.entry.url);
                    opened.read_back(&detail);
                    opened.error = None;
                    let entry = detail.entry.clone();
                    opened.detail = Some(detail);
                    let updated = millis(&entry.updated_at);
                    main.issue_read(&of, entry.state, updated);
                }
                Err(refusal) => {
                    if !quiet || opened.detail.is_none() {
                        opened.error = Some(issues::said(&refusal));
                    }
                    main.issue_unread(&reference, &refusal);
                }
            }
        });
        self.load_linked_threads(id);
    }

    pub(super) fn load_linked_threads(&mut self, id: &str) {
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        opened.links_told = false;
        opened.threads_asked += 1;
        let number = opened.threads_asked;
        let of = id.to_owned();
        let call = issues::linked_threads(&opened.reference);
        self.call(call, move |main, answer| {
            if let (Some(opened), Ok(answer)) = (main.issues.opened.get_mut(&of), answer)
                && opened.threads_asked == number
            {
                opened.threads = Some(issues::read_linked_threads(&answer));
            }
        });
    }

    /// Links have changed: each list is asked for again when its issue is on the screen.
    pub(super) fn issue_links_told(&mut self) {
        for opened in self.issues.opened.values_mut() {
            opened.links_told = true;
        }
    }

    /// The server is there again: comments of the issue that is shown that did not come are asked
    /// for.
    pub(super) fn issue_comments_reconnected(&mut self) {
        let id = match self.surface() {
            Some(Surface::Issue { id, .. }) => Some(id.clone()),
            _ if self.page() == Some(Page::Issues) => self.issues.selected().map(str::to_owned),
            _ => None,
        };
        let Some(id) = id else {
            return;
        };
        let Some(opened) = self.issues.opened(&id) else {
            return;
        };
        let older = opened.older_lost().is_some_and(|lost| self.asks_anew(lost));
        let all = { opened.detail.as_ref() }.is_some_and(|detail| detail.comments_unavailable);
        if older {
            self.older_issue_comments(&id);
        }
        if all && !self.issues.opened(&id).is_some_and(|one| one.loading) {
            self.read_issue(&id, true, true);
        }
    }

    pub fn older_issue_comments(&mut self, id: &str) {
        let over = self.connection_number();
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        let Some(cursor) = opened.older_cursor().map(str::to_owned) else {
            return;
        };
        if opened.loading_older {
            return;
        }
        opened.loading_older = true;
        if let Some(lost) = &mut opened.older_lost {
            lost.asked = true;
        }
        let host = issues::provider_name(&opened.reference.tracker).to_owned();
        let call = issues::comments(&opened.reference, &cursor);
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.loading_older = false;
            opened.older_lost = None;
            let page = answer
                .map_err(|refusal| Lost::of_host(&refusal, &host, over))
                .and_then(|answer| {
                    serde_json::from_value::<CommentsPage>(answer).map_err(|_| {
                        let why = Unloaded::again("The server's answer could not be read.");
                        Lost::new(why, false, over)
                    })
                });
            match page {
                Ok(mut page) => {
                    page.comments.append(&mut opened.older);
                    opened.older = page.comments;
                    opened.older_cursor = Some(page.next_cursor);
                }
                Err(lost) => {
                    opened.older_lost = Some(lost.clone());
                    if main.asks_anew(&lost) {
                        main.older_issue_comments(&of);
                    }
                }
            }
        });
    }

    /// Opens the field for a comment on an issue, with what was written there before.
    pub fn write_comment(&mut self, id: &str) {
        self.stop_writing();
        let draft = self.issues.drafts.get(id).map_or("", String::as_str);
        self.issues.comment = TextEdit::new(draft);
        self.issues.writing = Some(id.to_owned());
        self.close_issue_menu();
    }

    /// Puts the field away. What was written stays.
    pub fn stop_writing(&mut self) {
        if let Some(id) = self.issues.writing.take() {
            let text = self.issues.comment.text.to_string();
            self.issues.drafts.insert(id, text);
        }
    }

    /// On how many issues words stand that have not gone out: a comment, or a title or a text
    /// being rewritten.
    pub(super) fn issues_written_on(&self) -> usize {
        let written = |words: &str| !words.trim().is_empty();
        let writing = self.issues.writing.as_deref();
        let mut on: HashSet<&str> = { self.issues.drafts.iter() }
            .filter(|(id, words)| Some(id.as_str()) != writing && written(words))
            .map(|(id, _)| id.as_str())
            .collect();
        if written(&self.issues.comment.text.to_string()) {
            on.extend(writing);
        }
        for (id, opened) in &self.issues.opened {
            let detail = opened.detail.as_ref();
            let changed = |editor: &Option<Rewriting>, was: Option<&str>| {
                { editor.iter() }.any(|one| Some(one.field.text.to_string().as_str()) != was)
            };
            let title = detail.map(|detail| detail.entry.title.as_str());
            let body = detail.map(|detail| detail.body.as_str());
            if changed(&opened.title, title) || changed(&opened.body, body) {
                on.insert(id);
            }
        }
        on.len()
    }

    /// Whether the comment goes to the customer, where the tracker keeps notes apart.
    /// Not while it is on its way: refused, it would be there to go to somebody else.
    pub fn set_comment_public(&mut self, id: &str, public: bool) {
        if self.issues.opened(id).is_some_and(|one| one.posting) {
            return;
        }
        if public {
            self.issues.public.insert(id.to_owned());
        } else {
            self.issues.public.remove(id);
        }
    }

    pub fn post_comment(&mut self) {
        let Some(of) = self.issues.writing.clone() else {
            return;
        };
        let body = self.issues.comment.text.to_string().trim().to_owned();
        let public = self.issues.public.contains(&of);
        let Some(opened) = self.issues.opened.get_mut(&of) else {
            return;
        };
        let Some(detail) = &opened.detail else {
            return;
        };
        if body.is_empty() || opened.posting || detail.comment_blocked().is_some() {
            return;
        }
        let audience = detail.comment_audiences.then_some(public);
        opened.posting = true;
        opened.problem = None;
        let call = issues::comment(&opened.reference, &body, audience);
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.posting = false;
            match answer {
                Ok(_) => {
                    main.issues.drafts.remove(&of);
                    // The next one is an internal note again until the user says otherwise.
                    main.issues.public.remove(&of);
                    // The field may hold another issue's comment by now.
                    if main.issues.writing(&of) {
                        main.issues.writing = None;
                        main.issues.comment = TextEdit::default();
                    }
                    main.issue_changed(&of);
                }
                Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                    main.issue_changed(&of);
                    let words = "No answer came; the comment may have been posted. Look before \
                                 posting it again.";
                    main.issue_refused(&of, words.to_owned());
                }
                Err(refusal) => {
                    let why = issues::why(&refusal);
                    main.issue_refused(&of, format!("The comment could not be posted: {why}"));
                }
            }
        });
    }

    /// Opens the editor of the title or the text, with what stands there.
    pub fn edit_issue_text(&mut self, id: &str, what: Wording) {
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        let Some(detail) = opened.detail.as_ref().filter(|detail| detail.may_edit()) else {
            return;
        };
        let words = match what {
            Wording::Title => detail.entry.title.clone(),
            Wording::Body => detail.body.clone(),
        };
        let editor = Rewriting {
            field: TextEdit::new(&words),
            ..Rewriting::default()
        };
        *opened.editor(what) = Some(editor);
    }

    /// Cancel; nothing while it is being saved.
    pub fn cancel_issue_text(&mut self, id: &str, what: Wording) {
        if let Some(opened) = self.issues.opened.get_mut(id) {
            let editor = opened.editor(what);
            if !editor.as_ref().is_some_and(|editor| editor.saving) {
                *editor = None;
            }
        }
    }

    pub fn issue_editor(&mut self, id: &str, what: Wording) -> Option<&mut Rewriting> {
        self.issues.opened.get_mut(id)?.editor(what).as_mut()
    }

    /// Saves what the editor holds. A title is trimmed and an empty one not sent.
    pub fn save_issue_text(&mut self, id: &str, what: Wording) {
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        let held = opened
            .detail
            .as_ref()
            .map(|detail| detail.entry.title.clone());
        let slot = opened.editor(what);
        let Some(editor) = slot.as_mut().filter(|editor| !editor.saving) else {
            return;
        };
        let mut words = editor.field.text.to_string();
        if what == Wording::Title {
            words = words.trim().to_owned();
            if words.is_empty() {
                return;
            }
            if held.as_ref() == Some(&words) {
                *slot = None;
                return;
            }
        }
        editor.saving = true;
        opened.problem = None;
        let call = match what {
            Wording::Title => issues::rewrite(&opened.reference, Some(&words), None),
            Wording::Body => issues::rewrite(&opened.reference, None, Some(&words)),
        };
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            match answer {
                Ok(_) => {
                    *opened.editor(what) = None;
                    // Shown at once, not the old words until it is read again.
                    if let Some(detail) = &mut opened.detail {
                        match what {
                            Wording::Title => detail.entry.title = words,
                            Wording::Body => detail.body = words,
                        }
                    }
                    main.issue_changed(&of);
                }
                Err(refusal) => {
                    if let Some(editor) = opened.editor(what) {
                        editor.saving = false;
                    }
                    let why = issues::why(&refusal);
                    main.issue_refused(&of, format!("The issue could not be updated: {why}"));
                }
            }
        });
    }

    /// Opens or closes the eight reactions under the button of this key.
    pub fn toggle_issue_reactions(&mut self, anchor: &str) {
        if self.issues.menu == Some(Dropdown::React) && self.issues.react_to == anchor {
            self.close_issue_menu();
        } else {
            self.close_issue_menu();
            anchor.clone_into(&mut self.issues.react_to);
            self.issues.menu = Some(Dropdown::React);
        }
    }

    /// The button under which the reactions are open.
    #[must_use]
    pub fn issue_reacting(&self) -> Option<&str> {
        (self.issues.menu == Some(Dropdown::React)).then_some(&*self.issues.react_to)
    }

    /// `subject` is a comment's id, or empty for the issue's text.
    pub fn react_to_issue(
        &mut self,
        id: &str,
        subject: &str,
        content: &'static str,
        reacted: bool,
    ) {
        self.close_issue_menu();
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        opened.problem = None;
        opened.presses += 1;
        let number = opened.presses;
        let key = (subject.to_owned(), content);
        let pressed = Pressed {
            reacted,
            saved: false,
            number,
        };
        opened.pressed.insert(key.clone(), pressed);
        let comment = (!subject.is_empty()).then_some(subject);
        let call = issues::react(&opened.reference, comment, content, reacted);
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            // A later press of the same reaction answers for itself.
            let newest = { opened.pressed.get_mut(&key) }.filter(|one| one.number == number);
            match answer {
                Ok(_) => {
                    if let Some(pressed) = newest {
                        pressed.saved = true;
                    }
                    main.load_issue(&of, true);
                }
                Err(_) => {
                    if newest.is_some() {
                        opened.pressed.remove(&key);
                        main.issue_refused(&of, "The reaction could not be saved".to_owned());
                    }
                }
            }
        });
    }

    /// Closes, reopens or otherwise moves an issue to the state of this name.
    pub fn move_issue(&mut self, id: &str, state: &str) {
        self.close_issue_menu();
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        if opened.moving {
            return;
        }
        opened.moving = true;
        opened.problem = None;
        let call = issues::set_state(&opened.reference, state);
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.moving = false;
            match answer {
                Ok(_) => main.issue_changed(&of),
                Err(refusal) => {
                    let why = issues::why(&refusal);
                    main.issue_refused(&of, format!("The state could not be changed: {why}"));
                }
            }
        });
    }

    /// Says why a write to an issue was refused: with its text, and where the person is when
    /// that is not open.
    fn issue_refused(&mut self, id: &str, words: String) {
        let beside = |main: &Self| matches!(main.surface(), Some(Surface::Issue { id: beside, .. }) if beside == id);
        let on_page = self.shows_page(Page::Issues) && self.issues.selected() == Some(id);
        let shown = !self.covers_panes() && (on_page || self.of_all_panes(beside).contains(&true));
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        opened.problem = Some(words.clone());
        if !shown {
            let detail = opened.detail.as_ref().map(|detail| &detail.entry);
            let key = detail
                .or(opened.seed.as_ref())
                .map_or(opened.reference.key.as_str(), |entry| &entry.display_key);
            // A number alone could be another repository's as well.
            let number = key.strip_prefix('#').unwrap_or(key);
            let words = if number.bytes().all(|digit| digit.is_ascii_digit()) {
                format!("{}#{number}: {words}", opened.reference.scope)
            } else {
                format!("{key}: {words}")
            };
            self.say(None, words);
        }
    }

    /// Something was written to an issue: it and the list are read again.
    fn issue_changed(&mut self, id: &str) {
        self.load_issue(id, true);
        if self.issues.listing.is_some() {
            self.load_issues(false);
        }
    }

    /// Links the shown issue to a thread, or takes the link away.
    pub fn link_issue(&mut self, id: &str, thread: &str, remove: bool) {
        self.close_issue_menu();
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        let call = match (&opened.detail, remove) {
            (_, true) => issues::unlink(thread, &opened.reference),
            (Some(detail), false) => issues::link(thread, detail),
            (None, false) => return,
        };
        if opened.linking {
            return;
        }
        opened.linking = true;
        opened.problem = None;
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.linking = false;
            match answer {
                Ok(_) => main.load_linked_threads(&of),
                Err(refusal) => {
                    let what = if remove { "unlink" } else { "link" };
                    let why = issues::why(&refusal);
                    main.issue_refused(&of, format!("Could not {what} the issue: {why}"));
                }
            }
        });
    }

    /// The issues the open thread is linked to.
    #[must_use]
    pub fn linked_issues(&self) -> &[Link] {
        self.thread_row().map_or(&[], |row| &row.issues)
    }

    /// The linked issues are read again: what failed without a connection, and what changed
    /// meanwhile.
    pub(super) fn forget_linked_issues(&mut self) {
        self.issues.read_links.clear();
    }

    /// The details card shows where each linked issue stands: what is not here yet is read.
    pub(super) fn load_linked_issues(&mut self) {
        let links: Vec<Link> = { self.linked_issues().iter() }
            .filter(|link| !self.issues.read_links.contains(&id(&link.reference())))
            .cloned()
            .collect();
        for link in links {
            let reference = link.reference();
            let id = id(&reference);
            self.issues.read_links.insert(id.clone());
            let opened = self.issues.opened.entry(id.clone()).or_default();
            opened.reference = reference;
            opened.url = link.url;
            self.load_issue(&id, false);
        }
    }
}

/// One more page was laid over what these cursors carry on.
fn deeper(depth: &mut Depth, asked: &Cursors) {
    for key in asked.keys() {
        *depth.entry(key.clone()).or_default() += 1;
    }
}

fn read_candidates(answer: Result<serde_json::Value, Refusal>) -> Result<Candidates, String> {
    let answer = answer.map_err(|refusal| Unloaded::of_host(&refusal, "the tracker").why)?;
    serde_json::from_value(answer).map_err(|_| "The server's answer could not be read.".to_owned())
}

/// The saved views of the issues page.
pub struct IssueViews;

impl ViewsPage for IssueViews {
    type Filter = Filter;
    const WORDS: Words = Words {
        saved: "Saved issue views",
        save: "Save issue view",
        rename: "Rename issue view",
        failed: "Could not save issue views",
        placeholder: "Issues Assigned to Me",
    };
    const FILE: &'static str = "issue-views.json";
    const PAGE: Page = Page::Issues;

    fn saved(main: &Main) -> &SavedViews<Filter> {
        &main.issues.views
    }

    fn saved_mut(main: &mut Main) -> &mut SavedViews<Filter> {
        &mut main.issues.views
    }

    fn current(main: &Main) -> &Filter {
        &main.issues.filter
    }

    fn apply(main: &mut Main, filter: Filter) {
        main.issues.search = TextEdit::new(&filter.query);
        main.issues.search_due = None;
        main.filter_issues(|current| *current = filter);
    }

    fn suggested_name(main: &Main) -> &'static str {
        match main.issues.filter.who {
            Who::Assigned => Self::WORDS.placeholder,
            _ => "",
        }
    }

    fn menu_open(main: &Main) -> bool {
        main.issues.menu == Some(Dropdown::Views)
    }

    fn toggle_menu(main: &mut Main) {
        main.toggle_issue_menu(Dropdown::Views);
    }

    fn close_menu(main: &mut Main) {
        main.close_issue_menu();
    }
}
