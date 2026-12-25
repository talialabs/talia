//! The list of all pull requests (`pullRequests.list`): what narrows and orders it, what is asked
//! of the server, and how the answers become the shown groups. The web app's
//! `pullRequestListPreferences.ts`, `pullRequestList.logic.ts` and `pullRequestListGroups.logic.ts`.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Call;
use crate::find::fold;
use crate::lenient;
use crate::pull_need::shaped;
use crate::pull_query::{Filters, Parsed, bounded, combine, holds_words};
use crate::saved_views::ViewFilter;
use crate::store::Store;
use crate::time::{Millis, millis};

pub const LIST: &str = "pullRequests.list";
pub const STATS: &str = "pullRequests.listStats";
/// The rows of a repository a request asks for, and how far it can be grown.
pub const PAGE: u64 = 99;
pub const MAX_PAGE: u64 = 500;
const MAX_STATS: usize = 500;
const TEXT: usize = 200;
const LABELS: usize = 10;

/// Where the list was continued to, by repository.
pub type Cursors = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Involvement {
    #[default]
    All,
    Reviewing,
    Authored,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListState {
    All,
    #[default]
    Open,
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Ready,
    Blocked,
    Updated,
    Newest,
    Oldest,
    Largest,
    Smallest,
}

impl Sort {
    fn is_ready(&self) -> bool {
        *self == Self::Ready
    }
}

/// What the page is narrowed and ordered by, as the web app keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Filter {
    pub involvement: Involvement,
    pub state: ListState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// What the search field holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Sort::is_ready")]
    pub sort: Sort,
}

impl Filter {
    /// Without empty values, and no longer than is kept.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let text = |value: &Option<String>| {
            let value = value.as_deref().filter(|value| !value.is_empty());
            value.map(|value| bounded(value, TEXT).to_owned())
        };
        let mut labels: Vec<String> = { self.labels.iter() }
            .map(|label| bounded(label, TEXT).to_owned())
            .collect();
        labels.truncate(LABELS);
        Self {
            host: text(&self.host),
            q: text(&self.q),
            author: text(&self.author),
            labels,
            ..self.clone()
        }
    }

    /// Whether both narrow and order the list alike.
    #[must_use]
    pub fn alike(&self, other: &Self) -> bool {
        let sorted = |filter: &Self| {
            let mut filter = filter.normalized();
            filter.labels.sort();
            filter
        };
        sorted(self) == sorted(other)
    }

    /// The menu's filters.
    #[must_use]
    pub fn menu(&self) -> Filters {
        Filters {
            draft: self.draft.clone(),
            review: self.review.clone(),
            checks: self.checks.clone(),
            author: self.author.clone(),
            labels: self
                .labels
                .iter()
                .map(|label| vec![label.clone()])
                .collect(),
            excluded_labels: Vec::new(),
        }
    }

    /// The same list, asked for one who is involved otherwise.
    #[must_use]
    pub fn involved(&self, involvement: Involvement) -> Self {
        Self {
            involvement,
            ..self.clone()
        }
    }

    /// The request for it. `sent` is the parsed search that goes to the host; without one, the
    /// list as the menu alone narrows it.
    #[must_use]
    pub fn request(&self, sent: Option<&Parsed>, limit: u64, cursors: Option<&Cursors>) -> Value {
        let mut payload = json!({
            "state": self.state,
            "involvement": self.involvement,
            "limit": limit,
        });
        if let Some(project) = &self.project_id {
            payload["projectIds"] = json!([project]);
        }
        if let Some(host) = &self.host {
            payload["host"] = json!(host);
        }
        let filters = match sent {
            Some(sent) => combine(&self.menu(), sent).bounded(),
            None => self.menu(),
        };
        if !filters.is_empty() {
            payload["filters"] = json!(filters);
        }
        if let Some(text) = sent.map(|sent| &sent.text).filter(|text| !text.is_empty()) {
            payload["query"] = json!(text);
        }
        if let Some(cursors) = cursors {
            payload["cursors"] = json!(cursors);
        }
        payload
    }
}

impl ViewFilter for Filter {
    fn same_view(&self, other: &Self) -> bool {
        self.alike(other)
    }
}

/// Where the page's filter of the last time is.
const FILTER_FILE: &str = "pull-filter.json";

impl Store {
    #[must_use]
    pub fn pull_filter(&self) -> Filter {
        let kept = std::fs::read_to_string(self.folder().join(FILTER_FILE));
        let read = kept
            .ok()
            .and_then(|kept| serde_json::from_str::<Filter>(&kept).ok());
        read.unwrap_or_default().normalized()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_pull_filter(&self, filter: &Filter) -> std::io::Result<()> {
        self.keep_json(FILTER_FILE, &filter.normalized())
    }
}

#[must_use]
pub fn list(payload: Value) -> Call {
    Call::read(LIST, payload)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Actor {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Label {
    pub name: String,
    pub color: Option<String>,
}

/// Where a pull request stands in a stack its host keeps (`PullRequestStackMembership`).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StackPlace {
    /// The host's number of the stack.
    pub number: u64,
    /// One is the bottom.
    pub position: u32,
    pub size: u32,
}

/// One row (`PullRequestListEntry`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Entry {
    pub viewer: Option<String>,
    pub provider: String,
    pub host: String,
    pub project_id: String,
    pub project_title: String,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: Option<Actor>,
    pub head_branch: String,
    pub base_branch: String,
    pub state: String,
    pub is_draft: bool,
    pub mergeability: String,
    /// Zero until the sizes are read; GitHub's lists omit them.
    pub additions: u64,
    pub deletions: u64,
    pub created_at: String,
    pub updated_at: String,
    pub viewer_review_requested: bool,
    #[serde(deserialize_with = "lenient::rows")]
    pub labels: Vec<Label>,
    pub review_decision: Option<String>,
    pub checks_state: Option<String>,
    pub stack: Option<StackPlace>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Provider {
    pub host: String,
    pub kind: String,
    pub searches_on_host: bool,
    pub configured: bool,
    pub detail: Option<String>,
    /// What can be done with one of its pull requests; none where the server does not say.
    pub actions: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Failure {
    pub project_id: String,
    pub project_title: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Listing {
    /// The signed-in account of a host.
    pub viewers: BTreeMap<String, String>,
    #[serde(deserialize_with = "lenient::rows")]
    pub providers: Vec<Provider>,
    #[serde(deserialize_with = "lenient::rows")]
    pub entries: Vec<Entry>,
    #[serde(deserialize_with = "lenient::rows")]
    pub errors: Vec<Failure>,
    pub truncated: bool,
    pub next_cursors: Cursors,
}

impl Entry {
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}#{}", self.host, self.repository, self.number)
    }

    /// Who the row was read as, in small letters.
    #[must_use]
    pub fn viewer_of<'a>(&'a self, viewers: &'a BTreeMap<String, String>) -> Option<String> {
        let viewer = self.viewer.as_ref().or_else(|| viewers.get(&self.host));
        viewer
            .map(|viewer| viewer.trim().to_lowercase())
            .filter(|viewer| !viewer.is_empty())
    }

    pub(crate) fn authored_by(&self, viewers: &BTreeMap<String, String>) -> bool {
        let login = self.author.as_ref().map(|author| author.login.trim());
        self.viewer_of(viewers)
            .is_some_and(|viewer| login.is_some_and(|login| login.to_lowercase() == viewer))
    }

    /// Whether the words are in its number, title, repository, branch or author.
    #[must_use]
    pub fn holds(&self, query: &str) -> bool {
        let author = self.author.as_ref().map_or("", |author| &author.login);
        let fields = format!(
            "#{} {} {} {} {author}",
            self.number, self.title, self.repository, self.head_branch
        );
        holds_words(&fields, query.trim())
    }

    /// Whether the filters let it through.
    #[must_use]
    pub fn passes(&self, filters: &Filters, viewers: &BTreeMap<String, String>) -> bool {
        let labels: Vec<String> = { self.labels.iter() }
            .map(|label| label.name.trim().to_lowercase())
            .collect();
        let holds = |label: &String| labels.contains(&label.trim().to_lowercase());
        let draft = filters.draft.as_deref();
        let review = filters.review.as_deref();
        let checks = filters.checks.as_deref();
        draft.is_none_or(|draft| self.is_draft == (draft == "only"))
            && review.is_none_or(|review| match &self.review_decision {
                Some(decision) => decision == review,
                None => review == "none",
            })
            && checks.is_none_or(|checks| {
                let state = self.checks_state.as_deref();
                state.is_none_or(|state| state == checks)
            })
            && filters.labels.iter().all(|group| group.iter().any(holds))
            && !filters.excluded_labels.iter().any(holds)
            && filters.author.as_ref().is_none_or(|author| {
                let viewer = self.viewer_of(viewers);
                let author = author_filter(author, viewer.as_deref());
                { self.author.as_ref() }
                    .is_some_and(|one| one.login.to_lowercase() == author.to_lowercase())
            })
    }

    fn updated(&self) -> Option<Millis> {
        millis(&self.updated_at)
    }

    /// How near it is to being merged; the nearest first.
    fn readiness(&self) -> u8 {
        let passing = self.checks_state.as_deref() == Some("passing");
        if self.mergeability == "conflicting" {
            4
        } else if self.state != "open" {
            3
        } else if self.is_draft {
            2
        } else if passing && self.review_decision.as_deref() == Some("approved") {
            0
        } else if passing {
            1
        } else {
            2
        }
    }

    /// How much it waits for its author; the most first.
    fn waits_for_author(&self) -> u8 {
        let checks = self.checks_state.as_deref();
        let review = self.review_decision.as_deref();
        if self.state != "open" {
            6
        } else if self.mergeability == "conflicting" {
            0
        } else if review == Some("changes-requested") {
            1
        } else if checks == Some("failing") {
            2
        } else if self.is_draft {
            3
        } else if checks == Some("passing") && review == Some("approved") {
            5
        } else {
            4
        }
    }

    fn score(&self, needle: &str) -> u8 {
        let number = needle.strip_prefix('#').unwrap_or(needle);
        if self.number.to_string() == number {
            return 100;
        }
        let title = fold(&self.title);
        let terms: Vec<&str> = needle.split_whitespace().collect();
        let author = self.author.as_ref().map_or("", |author| &author.login);
        if title == needle {
            90
        } else if title.contains(needle) {
            80
        } else if terms.len() > 1 && terms.iter().all(|term| title.contains(term)) {
            70
        } else if fold(&self.head_branch).contains(needle) {
            60
        } else if fold(author).contains(needle) {
            50
        } else if fold(&self.repository).contains(needle) {
            40
        } else if terms.iter().any(|term| title.contains(term)) {
            30
        } else {
            10
        }
    }
}

/// `me` in the author filter names the viewer, where one is known.
fn author_filter<'a>(author: &'a str, viewer: Option<&'a str>) -> &'a str {
    let author = author.trim();
    let me = author.eq_ignore_ascii_case("me") || author.eq_ignore_ascii_case("@me");
    viewer
        .filter(|viewer| me && !viewer.trim().is_empty())
        .unwrap_or(author)
}

/// Newest change first; rows without a time last.
fn newer(left: Option<Millis>, right: Option<Millis>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => right.cmp(&left),
        (left, right) => left.is_none().cmp(&right.is_none()),
    }
}

pub fn by_recency(entries: &mut [Entry]) {
    entries.sort_by(|a, b| newer(a.updated(), b.updated()));
}

/// The order of an answer to a search: the best matches first.
pub fn rank(entries: &mut [Entry], query: &str) {
    let needle = fold(query);
    if !needle.is_empty() {
        entries.sort_by(|a, b| {
            let score = b.score(&needle).cmp(&a.score(&needle));
            score.then_with(|| newer(a.updated(), b.updated()))
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKey {
    /// What needs the viewer.
    Needs,
    Authored,
    ReviewRequested,
    Others,
}

impl GroupKey {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Needs => "Needs you",
            Self::Authored => "Authored",
            Self::ReviewRequested => "Review requested",
            Self::Others => "Others",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub key: GroupKey,
    /// Empty where the list has one group.
    pub label: &'static str,
    pub entries: Vec<Entry>,
}

fn named(key: GroupKey, entries: Vec<Entry>) -> Group {
    Group {
        key,
        label: key.label(),
        entries,
    }
}

/// Everything the shown groups are made of.
pub struct Answers<'a> {
    /// The rows in the order they came, of the list or of the search.
    pub known: &'a [Entry],
    /// The rows of the list without the search, which a search of the host may miss.
    pub baseline: &'a [Entry],
    pub providers: &'a [Provider],
    pub viewers: &'a BTreeMap<String, String>,
    /// The rows the viewer wrote and was asked to review, once both are read.
    pub partitions: Option<(&'a [Entry], &'a [Entry])>,
    /// The host has answered the search that is typed.
    pub searched: bool,
}

/// The rows the filter lets through, under their headings, in the chosen order.
#[must_use]
pub fn groups(filter: &Filter, typed: &Parsed, answers: &Answers<'_>) -> Vec<Group> {
    let local = combine(&filter.menu(), typed);
    let viewers = answers.viewers;
    let passes = |entry: &&Entry| local.is_empty() || entry.passes(&local, viewers);
    let involved = |entry: &&Entry| match filter.involvement {
        Involvement::All => true,
        Involvement::Reviewing => entry.viewer_review_requested,
        Involvement::Authored => entry.authored_by(viewers),
    };
    let narrow = |rows: &[Entry]| -> Vec<Entry> {
        let rows = rows.iter().filter(involved).filter(passes);
        rows.cloned().collect()
    };
    let mut entries = narrow(answers.known);
    if typed.text.is_empty() {
        by_recency(&mut entries);
    } else {
        let searches = |host: &str| {
            let mut providers = answers.providers.iter();
            providers.any(|one| one.host == host && one.searches_on_host)
        };
        entries.retain(|entry| {
            (answers.searched && searches(&entry.host)) || entry.holds(&typed.text)
        });
        let listed: Vec<String> = entries.iter().map(Entry::key).collect();
        let mut missed: Vec<Entry> = narrow(answers.baseline);
        missed.retain(|entry| !listed.contains(&entry.key()) && entry.holds(&typed.text));
        rank(&mut missed, &typed.text);
        entries.extend(missed);
    }
    let groups = if filter.involvement != Involvement::All {
        vec![Group {
            key: GroupKey::Others,
            label: "",
            entries,
        }]
    } else if let Some((authored, reviewing)) = answers.partitions {
        let kept = |rows: &[Entry]| -> Vec<Entry> { rows.iter().filter(passes).cloned().collect() };
        partitioned(entries, kept(authored), kept(reviewing))
    } else {
        by_involvement(entries, viewers)
    };
    shaped(groups, filter, &typed.text, viewers)
}

fn by_involvement(entries: Vec<Entry>, viewers: &BTreeMap<String, String>) -> Vec<Group> {
    let (authored, rest): (Vec<Entry>, Vec<Entry>) =
        { entries.into_iter() }.partition(|entry| entry.authored_by(viewers));
    let (reviewing, others): (Vec<Entry>, Vec<Entry>) =
        { rest.into_iter() }.partition(|entry| entry.viewer_review_requested);
    filled([
        (GroupKey::Authored, authored),
        (GroupKey::ReviewRequested, reviewing),
        (GroupKey::Others, others),
    ])
}

/// The viewer's own and those they are asked for are read on their own, so that a page of the list
/// does not cut them off. Rows are matched by URL.
fn partitioned(entries: Vec<Entry>, authored: Vec<Entry>, reviewing: Vec<Entry>) -> Vec<Group> {
    let mut authored = one_each(authored);
    let mut reviewing = one_each(reviewing);
    reviewing.retain(|entry| !authored.iter().any(|own| own.url == entry.url));
    let mut others = Vec::new();
    for entry in entries {
        let held = { authored.iter_mut() }
            .chain(reviewing.iter_mut())
            .find(|held| held.url == entry.url);
        match held {
            Some(held) => *held = entry,
            None => others.push(entry),
        }
    }
    by_recency(&mut authored);
    by_recency(&mut reviewing);
    filled([
        (GroupKey::Authored, authored),
        (GroupKey::ReviewRequested, reviewing),
        (GroupKey::Others, others),
    ])
}

/// The last row of each URL, where the first stood.
fn one_each(rows: Vec<Entry>) -> Vec<Entry> {
    let mut kept: Vec<Entry> = Vec::new();
    for row in rows {
        match kept.iter_mut().find(|held| held.url == row.url) {
            Some(held) => *held = row,
            None => kept.push(row),
        }
    }
    kept
}

fn filled(groups: [(GroupKey, Vec<Entry>); 3]) -> Vec<Group> {
    let filled = groups
        .into_iter()
        .filter(|(_, entries)| !entries.is_empty());
    filled.map(|(key, entries)| named(key, entries)).collect()
}

fn size(entry: &Entry) -> u64 {
    entry.additions + entry.deletions
}

pub(crate) fn sorted(mut groups: Vec<Group>, filter: &Filter, text: &str) -> Vec<Group> {
    let searching = !text.trim().is_empty();
    for group in &mut groups {
        let entries = &mut group.entries;
        match filter.sort {
            Sort::Ready if !searching => entries.sort_by(|a, b| {
                let tier = a.readiness().cmp(&b.readiness());
                tier.then_with(|| (size(b) > 0).cmp(&(size(a) > 0)))
                    .then_with(|| size(a).cmp(&size(b)))
                    .then_with(|| newer(a.updated(), b.updated()))
            }),
            Sort::Blocked if !searching => {
                let authored = match group.key {
                    GroupKey::Authored => Some(true),
                    GroupKey::ReviewRequested => Some(false),
                    GroupKey::Needs | GroupKey::Others => match filter.involvement {
                        Involvement::All => None,
                        involvement => Some(involvement == Involvement::Authored),
                    },
                };
                if let Some(authored) = authored {
                    let tier = |entry: &Entry| {
                        if authored {
                            entry.waits_for_author()
                        } else {
                            u8::from(entry.state != "open")
                        }
                    };
                    entries.sort_by(|a, b| {
                        let tier = tier(a).cmp(&tier(b));
                        tier.then_with(|| newer(a.updated(), b.updated()))
                    });
                }
            }
            Sort::Ready | Sort::Blocked | Sort::Updated => {}
            Sort::Newest | Sort::Oldest | Sort::Largest | Sort::Smallest => {
                by_value(entries, filter.sort);
            }
        }
    }
    groups
}

/// By date made or by size; rows without the value last.
fn by_value(entries: &mut [Entry], sort: Sort) {
    let dated = matches!(sort, Sort::Newest | Sort::Oldest);
    let down = matches!(sort, Sort::Newest | Sort::Largest);
    let value = |entry: &Entry| -> (Option<i64>, i64) {
        let created = millis(&entry.created_at);
        if dated {
            (created, entry.updated().or(created).unwrap_or(0))
        } else {
            let size = size(entry);
            let size = (size > 0).then(|| i64::try_from(size).unwrap_or(i64::MAX));
            (size, entry.updated().or(created).unwrap_or(0))
        }
    };
    entries.sort_by(|a, b| {
        let ((left, left_at), (right, right_at)) = (value(a), value(b));
        let order = left.cmp(&right);
        let order = if down { order.reverse() } else { order };
        (right.is_some().cmp(&left.is_some()))
            .then(order)
            .then_with(|| right_at.cmp(&left_at))
    });
}

/// The sizes of rows that came without them (`pullRequests.listStats`), a batch at a time.
#[must_use]
pub fn stats(entries: &[&Entry]) -> Vec<Call> {
    let refs: Vec<Value> = { entries.iter() }
        .map(|entry| {
            json!({"projectId": entry.project_id, "host": entry.host,
                "repository": entry.repository, "number": entry.number})
        })
        .collect();
    let batches = refs.chunks(MAX_STATS);
    batches
        .map(|batch| Call::read(STATS, json!({"refs": batch})))
        .collect()
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Stat {
    pub project_id: String,
    pub host: Option<String>,
    pub repository: String,
    pub number: u64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stats {
    #[serde(deserialize_with = "lenient::rows")]
    pub stats: Vec<Stat>,
}

impl Stat {
    /// Whether it is this row's size.
    #[must_use]
    pub fn of(&self, entry: &Entry) -> bool {
        self.number == entry.number
            && self.repository == entry.repository
            && self.project_id == entry.project_id
            && { self.host.as_ref() }.is_none_or(|host| *host == entry.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull_query::{apply_change, parse};

    /// What the web app's own code says (`tests/upstream/pull_list.mjs`).
    #[derive(Deserialize)]
    struct Expected {
        rows: Vec<Entry>,
        providers: Vec<Provider>,
        viewers: BTreeMap<String, String>,
        parses: Vec<Value>,
        changes: Vec<Value>,
        lists: Vec<Value>,
    }

    fn expected() -> Expected {
        let text = include_str!("../tests/upstream/expected/pull_list.json");
        serde_json::from_str(text).unwrap()
    }

    fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).unwrap()
    }

    #[test]
    fn the_search_field_is_read_as_the_web_app_reads_it() {
        for one in expected().parses {
            let raw = one["raw"].as_str().unwrap();
            let parsed = parse(raw);
            assert_eq!(parsed.text, one["text"].as_str().unwrap(), "{raw}");
            assert_eq!(parsed.filters, read::<Filters>(&one["filters"]), "{raw}");
            assert_eq!(parsed.names_author, one["namesAuthor"] == true, "{raw}");
        }
    }

    #[test]
    fn the_menu_changes_the_search_as_the_web_app_does() {
        for one in expected().changes {
            let typed = one["typed"].as_str().unwrap();
            let menu: Filters = read(&one["menu"]);
            let next: Filters = read(&one["next"]);
            let (query, filters) = apply_change(typed, &menu, &next, one["reset"] == true);
            assert_eq!(query, one["query"].as_str().unwrap(), "{one}");
            assert_eq!(filters, read::<Filters>(&one["filters"]), "{one}");
        }
    }

    #[test]
    fn a_filter_shows_the_web_apps_list() {
        let web = expected();
        let numbered = |numbers: &Value| -> Vec<Entry> {
            let numbers: Vec<u64> = read(numbers);
            let of = |number: &u64| web.rows.iter().find(|row| row.number == *number);
            numbers.iter().filter_map(of).cloned().collect()
        };
        for one in &web.lists {
            let filter: Filter = read(&one["filter"]);
            let typed = parse(one["typed"].as_str().unwrap());
            let known = numbered(&one["known"]);
            let partitions: Option<(Vec<Entry>, Vec<Entry>)> = one["partitions"]
                .as_object()
                .map(|both| (read(&both["authored"]), read(&both["reviewing"])));
            let baseline: &[Entry] = if typed.filters.checks.is_none() {
                &web.rows
            } else {
                &[]
            };
            let answers = Answers {
                known: &known,
                baseline,
                providers: &web.providers,
                viewers: &web.viewers,
                partitions: { partitions.as_ref() }
                    .map(|(own, asked)| (own.as_slice(), asked.as_slice())),
                searched: one["searched"] == true,
            };
            let shown: Vec<(String, String, Vec<u64>)> = groups(&filter, &typed, &answers)
                .into_iter()
                .map(|group| {
                    let key = match group.key {
                        GroupKey::Needs => "needs",
                        GroupKey::Authored => "authored",
                        GroupKey::ReviewRequested => "reviewRequested",
                        GroupKey::Others => "others",
                    };
                    let numbers = group.entries.iter().map(|entry| entry.number).collect();
                    (key.to_owned(), group.label.to_owned(), numbers)
                })
                .collect();
            let said: Vec<(String, String, Vec<u64>)> = read(&one["groups"]);
            assert_eq!(shown, said, "{} {}", one["filter"], one["typed"]);
        }
    }
}
