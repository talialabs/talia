//! The page of all pull requests: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use rune::{TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::commits::pulls;
use talia_native_client::issues;
use talia_native_client::pull_list::{
    self as list, Answers, Cursors, Entry, Filter, Group, Involvement, ListState, Listing,
    MAX_PAGE, PAGE, Sort, Stats,
};
use talia_native_client::pull_query::{Filters, apply_change, parse, shown_in_menu};
use talia_native_client::time::Millis;

use super::Main;

/// The wake of the search's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(36);
/// The wait after the last letter of a search (the web app's).
const SEARCH_AFTER: Millis = 250;

/// A list that drops from a button of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropdown {
    Sort,
    Filters,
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
    error: Option<String>,
}

#[derive(Default)]
pub struct State {
    filter: Filter,
    pub search: TextEdit,
    search_due: Option<Millis>,
    /// The search that went to the server.
    sent: String,
    reads: [Read; 5],
    asked: u64,
    /// How many rows of a repository are asked for.
    grown: u64,
    /// The sizes of rows that came without them, by [`Entry::key`].
    sizes: HashMap<String, (u64, u64)>,
    sizing: HashSet<String>,
    menu: Option<Dropdown>,
    sub: Option<Sub>,
    /// The search field of the authors or the labels.
    pub pick_search: TextEdit,
}

impl State {
    #[must_use]
    pub fn filter(&self) -> &Filter {
        &self.filter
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
            partitions: both
                .as_ref()
                .map(|(own, asked)| (&own[..], &asked[..])),
            searched: self.search.text.trim() == self.sent
                && active.answered == active.request
                && !active.loading,
        };
        list::groups(&self.filter, &typed, &answers)
    }

    /// The answer the page speaks from, where there is one.
    #[must_use]
    pub fn listing(&self) -> Option<&Listing> {
        self.active().data.as_ref()
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        self.read(Which::Baseline).loading || self.read(Which::Searched).loading
    }

    /// Why the list could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        let searched = self.read(Which::Searched);
        let error = searched.error.as_deref();
        error.or(self.read(Which::Baseline).error.as_deref())
    }

    /// Whether the server has more rows than were asked for.
    #[must_use]
    pub fn has_more(&self) -> bool {
        let data = self.active().data.as_ref();
        data.is_some_and(|data| data.truncated) && self.grown.max(PAGE) < MAX_PAGE
    }

    /// Authors and labels of the rows that were read, for the menu to offer.
    #[must_use]
    pub fn offered(&self) -> (Vec<String>, Vec<String>) {
        let mut authors: Vec<String> = Vec::new();
        let mut labels: Vec<String> = Vec::new();
        let held = EVERY.iter().filter_map(|&which| self.read(which).data.as_ref());
        for entry in held.flat_map(|data| &data.entries) {
            let listed = self.filter.state == ListState::All
                || entry.state == state_word(self.filter.state);
            if !listed {
                continue;
            }
            if let Some(author) = &entry.author
                && !authors.iter().any(|held| held.eq_ignore_ascii_case(&author.login))
            {
                authors.push(author.login.clone());
            }
            for label in &entry.labels {
                if !labels.iter().any(|held| held.eq_ignore_ascii_case(&label.name)) {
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
                if self.sent.is_empty() && limit == PAGE {
                    Value::Null
                } else {
                    let sent = (!self.sent.is_empty()).then(|| parse(&self.sent));
                    filter.request(sent.as_ref(), limit, None)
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

fn state_word(state: ListState) -> &'static str {
    match state {
        ListState::All => "all",
        ListState::Open => "open",
        ListState::Closed => "closed",
        ListState::Merged => "merged",
    }
}

impl Main {
    pub(super) fn pulls_opened(&mut self) {
        self.pulls.menu = None;
        self.pulls.sub = None;
        // What was read is read again when the page is come back to.
        for read in &mut self.pulls.reads {
            read.request = Value::Null;
        }
        self.sync_pulls();
    }

    /// Reads every list again, past what was read a moment ago: the server forgets first.
    pub fn refresh_pulls(&mut self) {
        let call = Call::change(pulls::INVALIDATE, json!({}));
        self.call(call, |main, _| {
            main.pulls.sizes.clear();
            main.pulls.sizing.clear();
            for read in &mut main.pulls.reads {
                read.request = Value::Null;
            }
            main.sync_pulls();
        });
    }

    /// Asks for each list whose request changed.
    fn sync_pulls(&mut self) {
        for which in EVERY {
            let wanted = self.pulls.wanted(which);
            let read = &mut self.pulls.reads[which as usize];
            if read.request == wanted {
                continue;
            }
            read.request = wanted.clone();
            read.error = None;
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
            let call = list::list(wanted.clone());
            self.call(call, move |main, answer| {
                let read = &mut main.pulls.reads[which as usize];
                if read.number != number {
                    return;
                }
                read.loading = false;
                let listing = answer
                    .map_err(|refusal| issues::said(&refusal))
                    .and_then(|value| {
                        serde_json::from_value::<Listing>(value).map_err(|error| error.to_string())
                    });
                match listing {
                    Ok(listing) => {
                        read.data = Some(listing);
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
        let held = self.pulls.reads.iter().filter_map(|read| read.data.as_ref());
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
                let stats = answer.ok().and_then(|value| {
                    serde_json::from_value::<Stats>(value).ok()
                });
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
    fn filter_pulls(&mut self, change: impl FnOnce(&mut Filter)) {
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
            self.pulls.grown = PAGE;
        }
        self.pulls.filter = filter;
        self.sync_pulls();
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
            filter.labels = labels.filter_map(|group| group.into_iter().next()).collect();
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
        // With words in the field the rows of one's own are not read apart.
        self.sync_pulls();
        self.pulls.search_due
    }

    pub fn send_pull_search(&mut self) {
        self.pulls.search_due = None;
        let text = self.pulls.search.text.trim().to_owned();
        if text != self.pulls.sent {
            self.pulls.sent = text;
            self.pulls.grown = PAGE;
            self.sync_pulls();
        }
    }

    pub fn clear_pull_search(&mut self) {
        self.pulls.search.replace_text(String::new());
        self.pulls.filter.q = None;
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
        self.pulls.grown = (self.pulls.grown.max(PAGE) + PAGE).min(MAX_PAGE);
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
