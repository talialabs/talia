//! The page of all pull requests: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use rune::{TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::commits::pulls;
use talia_native_client::connection::State as Connection;
use talia_native_client::issues;
use talia_native_client::pull_list::{
    self as list, Answers, Cursors, Entry, Filter, Group, Involvement, ListState, Listing,
    MAX_PAGE, PAGE, Sort, Stats,
};
use talia_native_client::pull_list_rest::asks_for_settings;
use talia_native_client::pull_need::Need;
use talia_native_client::pull_query::{Filters, apply_change, parse, shown_in_menu};
use talia_native_client::pull_refresh::Told;
use talia_native_client::store::Store;
use talia_native_client::time::Millis;
use talia_native_client::workflows::Pull;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Main;
use super::pages::Page;
use super::pull_stacks;
use super::saved_views::{SavedViews, ViewsPage, Words};

mod rest;

pub use rest::RowMenu;

/// The wake of the search's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(36);
/// The wait after the last letter of a search (the web app's).
const SEARCH_AFTER: Millis = 250;

/// A list that drops from a button of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropdown {
    Sort,
    Filters,
    Views,
    Host,
    /// The layers of the stack a row is in.
    Stack,
    /// What checks a row's pull request.
    Checks,
}

/// A list beside one line of the menu "Filters".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sub {
    State,
    Involvement,
    Author,
    Labels,
    Draft,
    Review,
    Checks,
    Project,
}

/// Which of the lists that are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    /// Narrowed by the menu alone.
    Baseline,
    /// With the search, or grown longer.
    Searched,
    Authored,
    Reviewing,
    /// Of every state, for what the filters offer.
    Facets,
}

const EVERY: [Which; 5] = [
    Which::Baseline,
    Which::Searched,
    Which::Authored,
    Which::Reviewing,
    Which::Facets,
];

/// The pull request whose page stands beside the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub project: String,
    pub host: String,
    pub repository: String,
    pub number: u64,
}

impl Chosen {
    /// As [`Entry::key`].
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}#{}", self.host, self.repository, self.number)
    }

    /// Whether this is its row.
    #[must_use]
    pub fn is(&self, entry: &Entry) -> bool {
        self.project == entry.project_id
            && self.host == entry.host
            && self.repository == entry.repository
            && self.number == entry.number
    }
}

/// One list as far as it has been read.
#[derive(Debug, Default)]
struct Read {
    /// What was asked for last; null while nothing is wanted.
    request: Value,
    /// Which asking is the newest.
    number: u64,
    /// What `data` answered.
    answered: Value,
    data: Option<Listing>,
    loading: bool,
    /// Nobody asked for the read that is on its way: nothing says so.
    quiet: bool,
    error: Option<String>,
    /// The error asks for a sign-in in the settings.
    signs_in: bool,
    /// When it was answered, as `pull_checks` counts.
    stamp: u64,
}

impl Read {
    /// Somebody waits for it.
    fn awaited(&self) -> bool {
        self.loading && !self.quiet
    }
}

#[derive(Default)]
pub struct State {
    filter: Filter,
    pub search: TextEdit,
    search_due: Option<Millis>,
    /// The server is told to forget what it read, before the lists are asked for again.
    forgetting: bool,
    /// The search that went to the server.
    sent: String,
    reads: [Read; 5],
    asked: u64,
    /// How many rows of a repository are asked for.
    grown: u64,
    /// Where the next page goes on, once one was asked for, and the rows before it.
    cursors: Option<Cursors>,
    before: Vec<Entry>,
    /// The sizes of rows that came without them, by [`Entry::key`].
    sizes: HashMap<String, (u64, u64)>,
    sizing: HashSet<String>,
    pub(super) menu: Option<Dropdown>,
    pub stacks: pull_stacks::State,
    sub: Option<Sub>,
    /// The search field of the authors or the labels.
    pub pick_search: TextEdit,
    pub views: SavedViews<Filter>,
    chosen: Option<Chosen>,
    row_menu: Option<RowMenu>,
    /// Where the filter of the last time is kept.
    store: Option<Store>,
}

impl State {
    #[must_use]
    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    #[must_use]
    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    #[must_use]
    pub fn row_menu(&self) -> Option<&RowMenu> {
        self.row_menu.as_ref()
    }

    #[must_use]
    pub fn menu(&self) -> Option<Dropdown> {
        self.menu
    }

    #[must_use]
    pub fn sub(&self) -> Option<Sub> {
        self.sub
    }

    #[must_use]
    pub fn search_due(&self) -> Option<Millis> {
        self.search_due
    }

    /// The menu's filters as it shows them: what is typed stands over them.
    #[must_use]
    pub fn shown_filters(&self) -> Filters {
        shown_in_menu(&parse(&self.search.text), &self.filter.menu())
    }

    fn read(&self, which: Which) -> &Read {
        &self.reads[which as usize]
    }

    /// The list the rows come from, and the one without the search.
    fn active(&self) -> &Read {
        let searched = self.read(Which::Searched);
        if searched.request.is_null() || searched.data.is_none() {
            self.read(Which::Baseline)
        } else {
            searched
        }
    }

    /// Every row of every list that was read, with when it was.
    pub(crate) fn listed(&self) -> impl Iterator<Item = (u64, &Entry)> {
        { self.reads.iter() }.flat_map(|read| {
            let rows = read.data.iter().flat_map(|data| &data.entries);
            rows.map(move |entry| (read.stamp, entry))
        })
    }

    /// The rows of a list with their sizes. Rows of an earlier filter that the present one would
    /// not list are left out until the answer is here.
    fn rows(&self, read: &Read) -> Vec<Entry> {
        let Some(data) = &read.data else {
            return Vec::new();
        };
        let stale = read.answered != read.request;
        let filter = &self.filter;
        let fits = |entry: &&Entry| {
            !stale
                || ((filter.state == ListState::All || entry.state == state_word(filter.state))
                    && { filter.host.as_ref() }.is_none_or(|host| *host == entry.host)
                    && { filter.project_id.as_ref() }
                        .is_none_or(|project| *project == entry.project_id))
        };
        let rows = data.entries.iter().filter(fits).cloned();
        rows.map(|mut entry| {
            if let Some(&(additions, deletions)) = self.sizes.get(&entry.key()) {
                (entry.additions, entry.deletions) = (additions, deletions);
            }
            entry
        })
        .collect()
    }

    /// The rows under their headings.
    #[must_use]
    pub fn groups(&self) -> Vec<Group> {
        let typed = parse(&self.search.text);
        let active = self.active();
        let known = self.rows(active);
        let baseline = if typed.filters.checks.is_none() {
            self.rows(self.read(Which::Baseline))
        } else {
            Vec::new()
        };
        let empty = Listing::default();
        let data = active.data.as_ref().unwrap_or(&empty);
        let wanted = self.filter.involvement == Involvement::All && self.search.text.trim() == "";
        let authored = self.read(Which::Authored);
        let reviewing = self.read(Which::Reviewing);
        let both = (wanted && authored.data.is_some() && reviewing.data.is_some())
            .then(|| (self.rows(authored), self.rows(reviewing)));
        let answers = Answers {
            known: &known,
            baseline: &baseline,
            providers: &data.providers,
            viewers: &data.viewers,
            partitions: both.as_ref().map(|(own, asked)| (&own[..], &asked[..])),
            searched: self.search.text.trim() == self.sent
                && active.answered == active.request
                && !active.awaited(),
        };
        list::groups(&self.filter, &typed, &answers)
    }

    /// The answer the page speaks from, where there is one.
    #[must_use]
    pub fn listing(&self) -> Option<&Listing> {
        self.active().data.as_ref()
    }

    /// Why this row needs the viewer.
    #[must_use]
    pub fn need_of(&self, entry: &Entry) -> Option<Need> {
        entry.standing(&self.listing()?.viewers).need()
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        self.read(Which::Baseline).awaited() || self.read(Which::Searched).awaited()
    }

    /// Whether the list is read again because somebody wants it.
    #[must_use]
    pub fn checks_again(&self) -> bool {
        self.forgetting || self.loading()
    }

    /// Whether the next rows of the same question are on their way.
    #[must_use]
    pub fn loads_more(&self) -> bool {
        let read = self.read(Which::Searched);
        self.goes_on() && read.awaited() && read.answered != read.request
    }

    /// Whether more than the first page is wanted.
    fn goes_on(&self) -> bool {
        self.cursors.is_some() || self.grown > PAGE
    }

    /// Whether what is held answers another question than the one that was asked, or that is being
    /// typed: that it has no rows says nothing then. The same question asked again is not another.
    #[must_use]
    pub fn asks_anew(&self) -> bool {
        let read = if self.sent.is_empty() {
            self.read(Which::Baseline)
        } else if self.goes_on() {
            return self.search_due.is_some();
        } else {
            self.read(Which::Searched)
        };
        self.search_due.is_some() || (read.loading && read.answered != read.request)
    }

    /// Whether an answer is on its way, for somebody or not.
    pub(super) fn on_its_way(&self) -> bool {
        self.reads.iter().any(|read| read.loading)
    }

    /// Whether the server's word is about a list that was read. The sizes of the rows it is about
    /// are asked for again with the next answer.
    pub(super) fn is_told(&mut self, told: &Told) -> bool {
        let mut asked = { self.reads.iter() }.filter(|read| !read.request.is_null());
        if !asked.any(|read| told.covers_list(&read.request)) {
            return false;
        }
        let about = |entry: &Entry| {
            let host = Some(entry.host.as_str());
            let of = pulls::reference(&entry.project_id, &entry.repository, entry.number, host);
            told.covers(&of).then(|| entry.key())
        };
        let resized: Vec<String> = self.listed().filter_map(|(_, row)| about(row)).collect();
        for key in resized {
            self.sizing.remove(&key);
        }
        true
    }

    /// Why the list could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        let searched = self.read(Which::Searched);
        let error = searched.error.as_deref();
        error.or(self.read(Which::Baseline).error.as_deref())
    }

    /// Whether there are more rows than were read: from where an answer says to go on, or by
    /// asking for a longer page.
    #[must_use]
    pub fn has_more(&self) -> bool {
        let active = self.active();
        let Some(data) = &active.data else {
            return false;
        };
        // A place to go on from belongs to the question its answer was for.
        active.answered == active.request
            && (!data.next_cursors.is_empty()
                || (data.truncated && self.grown.max(PAGE) < MAX_PAGE))
    }

    /// The pages read are no longer of this list.
    fn first_page(&mut self) {
        self.grown = PAGE;
        self.cursors = None;
        self.before.clear();
    }

    /// The one longer page that has all the rows of the pages gone on to, where there are some:
    /// they are read again as that, so none is left as it was.
    fn longer_page(&self) -> Option<u64> {
        self.cursors.as_ref()?;
        let read = self.active().data.as_ref();
        let rows = read.map_or(0, |data| data.entries.len() as u64);
        Some((rows.div_ceil(PAGE).max(1) * PAGE).min(MAX_PAGE))
    }

    fn take_longer_page(&mut self, grown: u64) {
        self.first_page();
        self.grown = grown;
    }

    /// The list with the search that was sent.
    fn searched(&self, limit: u64, cursors: Option<&Cursors>) -> Value {
        let sent = (!self.sent.is_empty()).then(|| parse(&self.sent));
        self.filter.request(sent.as_ref(), limit, cursors)
    }

    /// Authors and labels of the rows that were read, for the menu to offer.
    #[must_use]
    pub fn offered(&self) -> (Vec<String>, Vec<String>) {
        let mut authors: Vec<String> = Vec::new();
        let mut labels: Vec<String> = Vec::new();
        let held = EVERY
            .iter()
            .filter_map(|&which| self.read(which).data.as_ref());
        for entry in held.flat_map(|data| &data.entries) {
            let listed =
                self.filter.state == ListState::All || entry.state == state_word(self.filter.state);
            if !listed {
                continue;
            }
            if let Some(author) = &entry.author
                && !authors
                    .iter()
                    .any(|held| held.eq_ignore_ascii_case(&author.login))
            {
                authors.push(author.login.clone());
            }
            for label in &entry.labels {
                if !labels
                    .iter()
                    .any(|held| held.eq_ignore_ascii_case(&label.name))
                {
                    labels.push(label.name.clone());
                }
            }
        }
        authors.sort_by_key(|login| login.to_lowercase());
        labels.sort_by_key(|label| label.to_lowercase());
        (authors, labels)
    }

    /// What a list should be asked for now; null when it is not wanted.
    fn wanted(&self, which: Which) -> Value {
        let filter = &self.filter;
        match which {
            Which::Baseline => filter.request(None, PAGE, None),
            Which::Searched => {
                let limit = self.grown.max(PAGE);
                if self.sent.is_empty() && limit == PAGE && self.cursors.is_none() {
                    Value::Null
                } else {
                    self.searched(limit, self.cursors.as_ref())
                }
            }
            Which::Authored | Which::Reviewing => {
                let listed = self.read(Which::Baseline).data.as_ref();
                let wanted = filter.involvement == Involvement::All
                    && self.search.text.trim().is_empty()
                    && listed.is_some_and(|data| !data.entries.is_empty());
                if !wanted {
                    return Value::Null;
                }
                let involvement = if which == Which::Authored {
                    Involvement::Authored
                } else {
                    Involvement::Reviewing
                };
                filter.involved(involvement).request(None, PAGE, None)
            }
            Which::Facets => {
                if self.menu != Some(Dropdown::Filters) {
                    return Value::Null;
                }
                let every = Filter {
                    state: ListState::All,
                    involvement: filter.involvement,
                    project_id: filter.project_id.clone(),
                    host: filter.host.clone(),
                    ..Filter::default()
                };
                every.request(None, PAGE, None)
            }
        }
    }
}

/// The rows held and, after them, those of the next page that are new.
fn continued(before: &[Entry], arrived: Vec<Entry>) -> Vec<Entry> {
    let held: HashSet<String> = before.iter().map(Entry::key).collect();
    let mut new: Vec<Entry> = { arrived.into_iter() }
        .filter(|entry| !held.contains(&entry.key()))
        .collect();
    list::by_recency(&mut new);
    before.iter().cloned().chain(new).collect()
}

fn state_word(state: ListState) -> &'static str {
    match state {
        ListState::All => "all",
        ListState::Open => "open",
        ListState::Closed => "closed",
        ListState::Merged => "merged",
    }
}

/// The saved views of the pull requests page.
pub struct PullViews;

impl ViewsPage for PullViews {
    type Filter = Filter;
    const WORDS: Words = Words {
        saved: "Saved pull request views",
        save: "Save pull request view",
        rename: "Rename pull request view",
        failed: "Could not save pull request views",
        placeholder: "PRs Requesting My Review",
    };
    const FILE: &'static str = "pull-views.json";
    const PAGE: Page = Page::Pulls;

    fn saved(main: &Main) -> &SavedViews<Filter> {
        &main.pulls.views
    }

    fn saved_mut(main: &mut Main) -> &mut SavedViews<Filter> {
        &mut main.pulls.views
    }

    fn current(main: &Main) -> &Filter {
        &main.pulls.filter
    }

    fn apply(main: &mut Main, filter: Filter) {
        let words = filter.q.clone().unwrap_or_default();
        main.pulls.sent = words.trim().to_owned();
        main.pulls.search.replace_text(words);
        main.pulls.search_due = None;
        main.filter_pulls(|current| *current = filter);
        main.sync_pulls();
    }

    fn suggested_name(main: &Main) -> &'static str {
        if main.pulls.filter.involvement == Involvement::Reviewing {
            Self::WORDS.placeholder
        } else {
            ""
        }
    }

    fn menu_open(main: &Main) -> bool {
        main.pulls.menu == Some(Dropdown::Views)
    }

    fn toggle_menu(main: &mut Main) {
        main.toggle_pull_menu(Dropdown::Views);
    }

    fn close_menu(main: &mut Main) {
        main.close_pull_menu();
    }
}

impl Main {
    /// Shows one pull request beside the list.
    pub fn select_pull(&mut self, entry: &Entry) {
        // A merge that waits to be confirmed was asked about another one.
        self.disarm_pulls();
        self.pulls.chosen = Some(Chosen {
            project: entry.project_id.clone(),
            host: entry.host.clone(),
            repository: entry.repository.clone(),
            number: entry.number,
        });
        self.follow_pull_rows();
        self.load_shown_pull();
        self.note_page(Page::Pulls);
        // One read before is drawn and marked again, though no answer comes.
        self.follow_pull_code();
    }

    /// The page of all pull requests, with this one beside the list.
    pub fn show_pull_page(&mut self, one: Pull) {
        self.open_page(Page::Pulls);
        self.in_page(Page::Pulls, |main| {
            main.choose_pull(Some(one));
            main.load_shown_pull();
            main.note_page(Page::Pulls);
        });
    }

    pub fn close_chosen_pull(&mut self) {
        self.choose_pull(None);
        self.note_page(Page::Pulls);
    }

    /// This one stands beside the list, or none does. Nothing is read yet.
    pub(super) fn choose_pull(&mut self, one: Option<Pull>) {
        self.disarm_pulls();
        self.pulls.chosen = one.map(|one| Chosen {
            project: one.project,
            host: one.host.unwrap_or_default(),
            repository: one.repository,
            number: one.number,
        });
        self.follow_pull_rows();
    }

    /// Takes up the saved views and the filter of the last time.
    pub fn load_pull_views(&mut self, store: Store) {
        self.pulls.filter = store.pull_filter();
        let words = self.pulls.filter.q.clone().unwrap_or_default();
        self.pulls.sent = words.trim().to_owned();
        self.pulls.search = TextEdit::new(&words);
        self.pulls.store = Some(store.clone());
        let filter = &self.pulls.filter;
        self.pulls.views.load(store, PullViews::FILE, filter);
    }

    /// The filter or the search changed: it is kept, and a view that says it is chosen.
    fn keep_pulls(&mut self) {
        self.pulls.views.follow(&self.pulls.filter);
        if let Some(store) = &self.pulls.store {
            // Losing it costs the last filter at the next start.
            let _ = store.keep_pull_filter(&self.pulls.filter);
        }
    }

    pub(super) fn pulls_opened(&mut self) {
        self.forget_failed_pull_session();
        self.check_pull_session();
        self.pulls.menu = None;
        self.pulls.sub = None;
        self.pulls.row_menu = None;
        // A drag over "Close" whose release never came closes nothing.
        self.drop_pull_sweep();
        // What was read is read again when the page is come back to. One under way answers by
        // itself, also over a new connection.
        for read in &mut self.pulls.reads {
            if !read.loading {
                read.request = Value::Null;
            }
        }
        self.lists_watch.pulls.all_asked();
        self.sync_pulls();
        self.load_shown_pull();
    }

    /// Reads every list again, past what was read a moment ago: the server forgets first.
    pub fn refresh_pulls(&mut self) {
        let call = Call::change(pulls::INVALIDATE, json!({}));
        self.pulls.forgetting = true;
        self.call(call, |main, _| {
            main.pulls.forgetting = false;
            if let Some(grown) = main.pulls.longer_page() {
                main.pulls.take_longer_page(grown);
            }
            main.pulls.sizes.clear();
            main.pulls.sizing.clear();
            main.pull_review.forget_hosts();
            for read in &mut main.pulls.reads {
                read.request = Value::Null;
            }
            main.lists_watch.pulls.all_asked();
            main.sync_pulls();
        });
    }

    /// Reads every list again though nobody asked for it: the server says what it holds, and what
    /// is on the screen stays there until there is something else.
    pub(super) fn read_pulls_again(&mut self) {
        let longer = self.pulls.cursors.is_some();
        for which in EVERY {
            // The pages gone on to are what was asked for until the longer one is there.
            if !(longer && which == Which::Searched) {
                self.pulls.reads[which as usize].request = Value::Null;
            }
        }
        self.lists_watch.pulls.all_asked();
        self.ask_pulls(true);
    }

    /// What a read that got no connection keeps: the number of the connection it was lost on.
    pub(crate) fn lost_on(&self, refusal: &Refusal) -> Option<u64> {
        (refusal.tag == NOT_REACHED).then_some(self.handoff.connections)
    }

    /// The number of the connection there is now, or was last.
    pub(crate) fn connection_number(&self) -> u64 {
        self.handoff.connections
    }

    /// Whether the server has been reached anew since a read was lost.
    pub(crate) fn reached_since(&self, lost: Option<u64>) -> bool {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        connected && lost.is_some_and(|on| on < self.handoff.connections)
    }

    /// Asks for each list whose request changed.
    fn sync_pulls(&mut self) {
        self.ask_pulls(false);
        self.follow_pull_rows();
    }

    /// `quiet`: nobody asked for it.
    fn ask_pulls(&mut self, quiet: bool) {
        for which in EVERY {
            let longer = { self.pulls.longer_page() }
                .filter(|_| quiet && which == Which::Searched)
                // A single page would be the list without a search, which is read by itself.
                .map(|grown| grown.max(2 * PAGE));
            let wanted = match longer {
                Some(grown) => self.pulls.searched(grown, None),
                None => self.pulls.wanted(which),
            };
            let read = &mut self.pulls.reads[which as usize];
            if longer.is_none() {
                if read.request == wanted {
                    continue;
                }
                read.request = wanted.clone();
            }
            if !quiet {
                read.error = None;
            }
            self.pulls.asked += 1;
            let number = self.pulls.asked;
            let read = &mut self.pulls.reads[which as usize];
            read.number = number;
            if wanted.is_null() {
                read.loading = false;
                if which == Which::Searched {
                    read.data = None;
                }
                continue;
            }
            read.loading = true;
            read.quiet = quiet;
            if matches!(which, Which::Baseline | Which::Searched) {
                self.lists_watch.pulls.asked();
            }
            let call = list::list(wanted.clone());
            self.call(call, move |main, answer| {
                let read = &mut main.pulls.reads[which as usize];
                if read.number != number {
                    return;
                }
                read.loading = false;
                let same = quiet && (longer.is_some() || read.answered == wanted);
                if same && answer.is_err() {
                    // It could not be read again: it is what it was.
                    return;
                }
                let signs_in = answer.as_ref().is_err_and(asks_for_settings);
                read.signs_in = signs_in;
                let listing = answer
                    .map_err(|refusal| issues::said(&refusal))
                    .and_then(|value| {
                        serde_json::from_value::<Listing>(value).map_err(|error| error.to_string())
                    });
                // The pages may belong to another list by now.
                let longer = longer.filter(|_| main.pulls.cursors.is_some());
                let read = &mut main.pulls.reads[which as usize];
                match listing {
                    // What a row asks may still be answered.
                    Ok(listing) if same && read.data.as_ref() == Some(&listing) => {
                        read.error = None;
                        read.stamp = main.pull_checks.stamp();
                        if let Some(grown) = longer {
                            // A page after these may have failed: they go on from here again.
                            read.request = wanted.clone();
                            read.answered = wanted;
                            main.pulls.take_longer_page(grown);
                        }
                        main.size_pulls();
                        return;
                    }
                    Ok(mut listing) => {
                        // The row that asked may say something else now.
                        main.disarm_row_merge();
                        main.pull_review.remember(&listing.providers);
                        if !wanted["cursors"].is_null() {
                            listing.entries = continued(&main.pulls.before, listing.entries);
                        }
                        if let Some(grown) = longer {
                            main.pulls.take_longer_page(grown);
                        }
                        let stamp = main.pull_checks.stamp();
                        let read = &mut main.pulls.reads[which as usize];
                        read.stamp = stamp;
                        read.data = Some(listing);
                        read.request = wanted.clone();
                        read.answered = wanted;
                        read.error = None;
                    }
                    Err(error) => read.error = Some(error),
                }
                main.sync_pulls();
                main.size_pulls();
            });
        }
    }

    /// Asks for the sizes of the rows that came without them.
    fn size_pulls(&mut self) {
        let held = self
            .pulls
            .reads
            .iter()
            .filter_map(|read| read.data.as_ref());
        let mut asked = HashSet::new();
        let rows: Vec<&Entry> = held
            .flat_map(|data| &data.entries)
            .filter(|entry| entry.additions + entry.deletions == 0)
            .filter(|entry| {
                let key = entry.key();
                !self.pulls.sizing.contains(&key) && asked.insert(key)
            })
            .collect();
        let calls = list::stats(&rows);
        let rows: Vec<Entry> = rows.into_iter().cloned().collect();
        self.pulls.sizing.extend(asked);
        for call in calls {
            let rows = rows.clone();
            self.call(call, move |main, answer| {
                let stats = answer
                    .ok()
                    .and_then(|value| serde_json::from_value::<Stats>(value).ok());
                for stat in stats.unwrap_or_default().stats {
                    if let Some(row) = rows.iter().find(|row| stat.of(row)) {
                        let size = (stat.additions, stat.deletions);
                        main.pulls.sizes.insert(row.key(), size);
                    }
                }
            });
        }
    }

    /// The list is narrowed or ordered otherwise.
    pub(super) fn filter_pulls(&mut self, change: impl FnOnce(&mut Filter)) {
        let mut filter = self.pulls.filter.clone();
        change(&mut filter);
        if filter == self.pulls.filter {
            return;
        }
        let ordered_only = Filter {
            sort: self.pulls.filter.sort,
            ..filter.clone()
        } == self.pulls.filter;
        if !ordered_only {
            self.pulls.first_page();
        }
        self.pulls.filter = filter;
        self.readings.begin(crate::pulls_view::NAMES.rows);
        self.keep_pulls();
        self.note_projects(Page::Pulls);
        self.sync_pulls();
    }

    /// Takes the filter of another screen or app; `read`: the page is there to show it.
    pub(super) fn narrow_pulls(&mut self, filter: Filter, read: bool) {
        // Words that are typed and not sent yet stay in the field.
        if filter.q != self.pulls.filter.q {
            let words = filter.q.clone().unwrap_or_default();
            words.trim().clone_into(&mut self.pulls.sent);
            self.pulls.search = TextEdit::new(&words);
            self.pulls.search_due = None;
        }
        self.pulls.first_page();
        self.pulls.filter = filter;
        self.readings.begin(crate::pulls_view::NAMES.rows);
        self.pulls.views.follow(&self.pulls.filter);
        if read {
            self.sync_pulls();
        }
    }

    /// "Clear filters" under an empty list: everything but the words of the search.
    pub fn clear_pull_filters(&mut self) {
        self.filter_pulls(|filter| {
            *filter = Filter {
                q: filter.q.take(),
                sort: filter.sort,
                ..Filter::default()
            };
        });
    }

    pub fn set_pull_state(&mut self, state: ListState) {
        self.filter_pulls(|filter| filter.state = state);
    }

    pub fn set_pull_involvement(&mut self, involvement: Involvement) {
        self.filter_pulls(|filter| filter.involvement = involvement);
    }

    pub fn set_pull_sort(&mut self, sort: Sort) {
        self.pulls.menu = None;
        self.filter_pulls(|filter| filter.sort = sort);
    }

    /// Picks a label of the menu, or takes it out.
    pub fn toggle_pull_label(&mut self, label: &str) {
        self.filter_pulls(|filter| {
            let before = filter.labels.len();
            filter
                .labels
                .retain(|held| !held.eq_ignore_ascii_case(label));
            if filter.labels.len() == before {
                filter.labels.push(label.to_owned());
                *filter = filter.normalized();
            }
        });
    }

    pub fn set_pull_project(&mut self, project: Option<String>) {
        self.filter_pulls(|filter| filter.project_id = project);
    }

    /// Takes another value of the menu: a typed qualifier of the same kind leaves the search.
    pub fn change_pull_filters(&mut self, change: impl FnOnce(&mut Filters)) {
        let typed = self.pulls.search.text.clone();
        let menu = self.pulls.filter.menu();
        let mut next = shown_in_menu(&parse(&typed), &menu);
        change(&mut next);
        let (query, filters) = apply_change(&typed, &menu, &next, false);
        if query != typed {
            self.pulls.search.replace_text(query.clone());
            self.pulls.sent = query.trim().to_owned();
            self.pulls.search_due = None;
        }
        self.filter_pulls(|filter| {
            filter.q = (!query.is_empty()).then_some(query);
            filter.draft = filters.draft;
            filter.review = filters.review;
            filter.checks = filters.checks;
            filter.author = filters.author;
            let labels = filters.labels.into_iter();
            filter.labels = labels
                .filter_map(|group| group.into_iter().next())
                .collect();
        });
        self.sync_pulls();
    }

    /// The search field was edited. Returns when to send it.
    pub fn pull_search_typed(&mut self, now: Millis) -> Option<Millis> {
        let text = self.pulls.search.text.clone();
        self.pulls.filter.q = (!text.is_empty()).then(|| text.clone());
        if text.trim() == self.pulls.sent {
            self.pulls.search_due = None;
        } else {
            self.pulls.search_due = Some(now + SEARCH_AFTER);
        }
        self.keep_pulls();
        // With words in the field the rows of one's own are not read apart.
        self.sync_pulls();
        self.pulls.search_due
    }

    pub fn send_pull_search(&mut self) {
        self.pulls.search_due = None;
        let text = self.pulls.search.text.trim().to_owned();
        if text != self.pulls.sent {
            self.pulls.sent = text;
            self.readings.begin(crate::pulls_view::NAMES.rows);
            self.pulls.first_page();
            self.sync_pulls();
        }
    }

    pub fn clear_pull_search(&mut self) {
        self.pulls.search.replace_text(String::new());
        self.pulls.filter.q = None;
        self.keep_pulls();
        self.send_pull_search();
        self.sync_pulls();
    }

    pub(super) fn pulls_tick(&mut self, now: Millis) -> bool {
        let due = self.pulls.search_due.is_some_and(|due| due <= now);
        if due {
            self.send_pull_search();
        }
        due
    }

    pub fn more_pulls(&mut self) {
        let active = self.pulls.active();
        let next = active.data.as_ref().map(|data| data.next_cursors.clone());
        let next = next.filter(|next| !next.is_empty());
        if let Some(next) = next {
            self.pulls.before = active
                .data
                .as_ref()
                .map_or_else(Vec::new, |d| d.entries.clone());
            self.pulls.cursors = Some(next);
            // Asked again even when it goes on from the same place.
            self.pulls.reads[Which::Searched as usize].request = Value::Null;
        } else {
            let grown = (self.pulls.grown.max(PAGE) + PAGE).min(MAX_PAGE);
            self.pulls.first_page();
            self.pulls.grown = grown;
        }
        self.sync_pulls();
    }

    pub fn toggle_pull_menu(&mut self, menu: Dropdown) {
        self.pulls.menu = (self.pulls.menu != Some(menu)).then_some(menu);
        self.pulls.sub = None;
        self.sync_pulls();
    }

    pub fn close_pull_menu(&mut self) {
        self.pulls.menu = None;
        self.pulls.sub = None;
        self.sync_pulls();
    }

    pub fn open_pull_sub(&mut self, sub: Sub) {
        self.pulls.sub = (self.pulls.sub != Some(sub)).then_some(sub);
        self.pulls.pick_search.replace_text(String::new());
    }
}
