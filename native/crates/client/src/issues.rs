//! The issues page and one issue: the requests, and what their answers mean. The calls are
//! `issues.*` and the commands `thread.issue.link` and `thread.issue.unlink`; the words are the
//! web app's (`issuePresentation.ts`, `issueList.ts`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::find::fold;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::Call;
use crate::lenient;
use crate::reactions::Reaction;
use crate::refusals;
use crate::rpc::Refusal;
use crate::saved_views::ViewFilter;
use crate::store::Store;
use crate::time::{Millis, age, millis};

/// Rows of one repository in a page of the list.
const PAGE: u32 = 50;
/// The longest search the server takes.
const QUERY: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Open,
    Closed,
    All,
}

impl Status {
    pub const EVERY: [Self; 3] = [Self::Open, Self::Closed, Self::All];

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
            Self::All => "All",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

/// Whose issues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    #[default]
    #[serde(rename = "all")]
    Everyone,
    Assigned,
    Authored,
    Mentioned,
}

impl Who {
    pub const EVERY: [Self; 4] = [
        Self::Everyone,
        Self::Assigned,
        Self::Authored,
        Self::Mentioned,
    ];

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Everyone => "Everyone",
            Self::Assigned => "Assigned to me",
            Self::Authored => "Opened by me",
            Self::Mentioned => "Mentioning me",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Everyone => "all",
            Self::Assigned => "assigned",
            Self::Authored => "authored",
            Self::Mentioned => "mentioned",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Updated,
    Created,
}

impl Order {
    pub const EVERY: [Self; 2] = [Self::Updated, Self::Created];

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Updated => "Recently updated",
            Self::Created => "Newest",
        }
    }
}

/// What the list is narrowed to. It is also what the page remembers between visits and what a
/// saved view holds, under the web app's names (`IssueListPreferences`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub status: Status,
    pub who: Who,
    pub order: Order,
    #[serde(rename = "q")]
    pub query: String,
    /// One tracker's host; none reads them all.
    pub host: Option<String>,
    /// Ids of the projects left out.
    #[serde(rename = "hideProjects")]
    pub hidden: BTreeSet<String>,
    /// Label names an issue must carry, every one of them.
    #[serde(rename = "label")]
    pub labels: Vec<String>,
    /// The login of one assignee.
    pub assignee: Option<String>,
}

/// Where each repository's list goes on, by `"<host> <scope>"`.
pub type Cursors = BTreeMap<String, String>;

fn payload(filter: &Filter) -> Value {
    let mut payload = json!({
        "state": filter.status.wire(), "involvement": filter.who.wire(), "limit": PAGE,
    });
    let query: String = filter.query.trim().chars().take(QUERY).collect();
    if !query.trim().is_empty() {
        payload["query"] = json!(query.trim());
    }
    if let Some(host) = &filter.host {
        payload["host"] = json!(host);
    }
    if filter.order == Order::Created {
        payload["sort"] = json!("created");
    }
    if !filter.hidden.is_empty() {
        payload["excludeProjectIds"] = json!(filter.hidden);
    }
    if !filter.labels.is_empty() {
        payload["labels"] = json!(filter.labels);
    }
    if let Some(assignee) = &filter.assignee {
        payload["assignee"] = json!(assignee);
    }
    payload
}

/// The first page. `refresh` reads the tracker anew.
#[must_use]
pub fn list(filter: &Filter, refresh: bool) -> Call {
    let mut payload = payload(filter);
    if refresh {
        payload["refresh"] = json!(true);
    }
    Call::read("issues.list", payload)
}

/// The next page of the repositories in `cursors`.
#[must_use]
pub fn more(filter: &Filter, cursors: &Cursors) -> Call {
    let mut payload = payload(filter);
    payload["cursors"] = json!(cursors);
    Call::read("issues.list", payload)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Actor {
    pub login: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Label {
    pub name: String,
    pub color: Option<String>,
}

/// Where an issue stands: the tracker's own word, and whether that counts as open.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct IssueState {
    pub category: String,
    pub name: String,
    pub close_reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Open,
    Done,
    /// Closed without being done.
    Dropped,
}

impl IssueState {
    #[must_use]
    pub fn tone(&self) -> Tone {
        if self.category == "open" {
            Tone::Open
        } else if self
            .close_reason
            .as_deref()
            .is_some_and(|reason| reason != "completed")
        {
            Tone::Dropped
        } else {
            Tone::Done
        }
    }
}

/// One row of the list, and the head of an issue.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    pub project_id: String,
    pub project_title: String,
    pub tracker: String,
    pub host: String,
    pub scope: String,
    pub key: String,
    /// `#123` on a git host, `ENG-123` on Linear.
    pub display_key: String,
    pub title: String,
    pub url: String,
    pub author: Option<Actor>,
    pub state: IssueState,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    #[serde(deserialize_with = "lenient::rows")]
    pub assignees: Vec<Actor>,
    #[serde(deserialize_with = "lenient::rows")]
    pub labels: Vec<Label>,
    pub comment_count: u64,
}

/// Addresses one issue (`IssueRef`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reference {
    pub project_id: String,
    pub tracker: String,
    pub host: String,
    pub scope: String,
    pub key: String,
}

impl Reference {
    #[must_use]
    pub fn of(entry: &Entry) -> Self {
        Self {
            project_id: entry.project_id.clone(),
            tracker: entry.tracker.clone(),
            host: entry.host.clone(),
            scope: entry.scope.clone(),
            key: entry.key.clone(),
        }
    }

    /// The same issue, whichever project reads it and however the host is written.
    #[must_use]
    pub fn same_issue(&self, other: &Self) -> bool {
        self.tracker == other.tracker
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.scope.eq_ignore_ascii_case(&other.scope)
            && self.key.eq_ignore_ascii_case(&other.key)
    }

    fn payload(&self) -> Value {
        let mut payload = json!({
            "projectId": self.project_id, "tracker": self.tracker,
            "scope": self.scope, "key": self.key,
        });
        if !self.host.is_empty() {
            payload["host"] = json!(self.host);
        }
        payload
    }

    /// What a thread's link to the issue is known by (`ThreadIssueKey`).
    fn link_key(&self) -> Map<String, Value> {
        let mut key = Map::new();
        for (name, value) in [
            ("tracker", &self.tracker),
            ("host", &self.host),
            ("scope", &self.scope),
            ("key", &self.key),
        ] {
            key.insert(name.to_owned(), json!(value));
        }
        key
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub comment: bool,
    pub search: bool,
    pub labels: bool,
    pub assignees: bool,
    pub reactions: bool,
    pub edit: bool,
}

/// One tracker account that projects are on, and whether it can be read now.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Tracker {
    pub tracker: String,
    pub host: String,
    pub project_count: u32,
    pub capabilities: Option<Capabilities>,
    pub configured: bool,
    pub detail: Option<String>,
}

impl Tracker {
    fn group_key(&self) -> String {
        format!("{} {}", self.tracker, self.host.to_lowercase())
    }

    /// What is said where the rows would be of a tracker that cannot be read.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        (!self.configured).then(|| {
            self.detail
                .as_deref()
                .unwrap_or("This tracker cannot be read right now.")
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectError {
    pub project_id: String,
    pub project_title: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Scope {
    pub project_id: String,
    pub tracker: String,
    pub host: Option<String>,
    pub scope: String,
}

/// A listing as it stands on the screen: the first page, with the later ones laid over it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Listing {
    #[serde(deserialize_with = "lenient::rows")]
    pub trackers: Vec<Tracker>,
    #[serde(deserialize_with = "lenient::rows")]
    pub entries: Vec<Entry>,
    #[serde(deserialize_with = "lenient::rows")]
    pub errors: Vec<ProjectError>,
    pub next_cursors: Cursors,
    #[serde(deserialize_with = "lenient::rows")]
    pub scopes: Vec<Scope>,
}

impl Listing {
    /// # Errors
    /// When the answer is not a listing.
    pub fn read(answer: Value) -> Result<Self, String> {
        serde_json::from_value(answer)
            .map_err(|error| format!("The list of issues was not understood: {error}"))
    }

    /// The cursors of one host, so that its "Load more" leaves the others where they are.
    #[must_use]
    pub fn cursors_of(&self, host: &str) -> Cursors {
        let start = format!("{host} ");
        { self.next_cursors.iter() }
            .filter(|(key, _)| key.starts_with(&start))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    /// Lays the page that carries on `asked` over what is here (`mergeIssueListPage`).
    pub fn add_page(&mut self, page: Self, asked: &Cursors) {
        for entry in page.entries {
            let held = self.entries.iter_mut().find(|held| {
                held.project_id == entry.project_id
                    && Reference::of(held).same_issue(&Reference::of(&entry))
            });
            match held {
                Some(held) => *held = entry,
                None => self.entries.push(entry),
            }
        }
        for error in page.errors {
            if !self.errors.contains(&error) {
                self.errors.push(error);
            }
        }
        self.next_cursors.retain(|key, _| !asked.contains_key(key));
        self.next_cursors.extend(page.next_cursors);
    }
}

/// The rows of one tracker, and what stands in their place.
#[derive(Debug)]
pub struct Group<'a> {
    pub tracker: &'a Tracker,
    pub rows: Vec<&'a Entry>,
    pub errors: Vec<&'a ProjectError>,
    /// There is another page.
    pub more: bool,
}

fn when(entry: &Entry, order: Order) -> Millis {
    let text = match order {
        Order::Updated => &entry.updated_at,
        Order::Created => &entry.created_at,
    };
    millis(text).unwrap_or(0)
}

/// By tracker and host, newest first in each (`groupIssues`).
#[must_use]
pub fn groups<'a>(listing: &'a Listing, filter: &Filter) -> Vec<Group<'a>> {
    let mut groups: Vec<(String, Group<'a>)> = Vec::new();
    for tracker in &listing.trackers {
        let key = tracker.group_key();
        if groups.iter().any(|(held, _)| *held == key) {
            continue;
        }
        let start = format!("{} ", tracker.host);
        let more = { listing.next_cursors.keys() }.any(|cursor| cursor.starts_with(&start));
        groups.push((
            key,
            Group {
                tracker,
                rows: Vec::new(),
                errors: Vec::new(),
                more,
            },
        ));
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let needle = filter.query.trim().to_lowercase();
    let mut listed = HashSet::new();
    for entry in &listing.entries {
        let key = format!("{} {}", entry.tracker, entry.host.to_lowercase());
        let Some((_, group)) = groups.iter_mut().find(|(held, _)| *held == key) else {
            continue;
        };
        // A tracker that cannot search is narrowed here instead.
        let searches = { group.tracker.capabilities.as_ref() }.is_some_and(|can| can.search);
        if !needle.is_empty()
            && !searches
            && !entry.title.to_lowercase().contains(&needle)
            && !entry.display_key.to_lowercase().contains(&needle)
        {
            continue;
        }
        if listed.insert(entry.url.as_str()) {
            group.rows.push(entry);
        }
    }
    for error in &listing.errors {
        let host = { listing.scopes.iter() }
            .find(|scope| scope.project_id == error.project_id)
            .and_then(|scope| scope.host.as_deref());
        let at = groups.iter().position(|(_, group)| {
            host.is_some_and(|host| group.tracker.host.eq_ignore_ascii_case(host))
        });
        if let Some((_, group)) = groups.get_mut(at.unwrap_or(0)) {
            group.errors.push(error);
        }
    }
    let mut groups: Vec<Group<'a>> = groups.into_iter().map(|(_, group)| group).collect();
    for group in &mut groups {
        group
            .rows
            .sort_by_key(|entry| std::cmp::Reverse(when(entry, filter.order)));
    }
    groups
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Permissions {
    pub set_state: bool,
    pub comment: bool,
    pub labels: bool,
    pub assignees: bool,
    pub edit: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Comment {
    pub id: String,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: String,
    #[serde(deserialize_with = "lenient::or_default")]
    pub internal: bool,
    /// Absent from a tracker with no reactions.
    pub reactions: Option<Vec<Reaction>>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Happening {
    pub id: String,
    pub kind: String,
    pub actor: Option<Actor>,
    pub created_at: String,
    pub detail: Option<String>,
}

impl Happening {
    /// `issueEventSentence`.
    #[must_use]
    pub fn sentence(&self) -> String {
        let detail = self.detail.as_deref();
        match self.kind.as_str() {
            "closed" => match detail {
                Some(reason) => {
                    let words = reason.replace(['-', '_'], " ");
                    format!("closed this as {}", words.trim().to_lowercase())
                }
                None => "closed this".to_owned(),
            },
            "reopened" => "reopened this".to_owned(),
            "labeled" => detail.map_or_else(
                || "added a label".to_owned(),
                |label| format!("added the {label} label"),
            ),
            "unlabeled" => detail.map_or_else(
                || "removed a label".to_owned(),
                |label| format!("removed the {label} label"),
            ),
            "assigned" => detail.map_or_else(
                || "assigned someone".to_owned(),
                |person| format!("assigned {person}"),
            ),
            "unassigned" => detail.map_or_else(
                || "unassigned someone".to_owned(),
                |person| format!("unassigned {person}"),
            ),
            "renamed" => detail.map_or_else(
                || "renamed this".to_owned(),
                |title| format!("renamed this to “{title}”"),
            ),
            "referenced" => detail.map_or_else(
                || "referenced this".to_owned(),
                |source| format!("referenced this from {source}"),
            ),
            _ => detail.map_or_else(
                || "changed the state".to_owned(),
                |state| format!("moved this to {state}"),
            ),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct LinkedPullRequest {
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub is_draft: bool,
    pub closes_issue: bool,
}

/// One issue with its text and its conversation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Detail {
    #[serde(flatten)]
    pub entry: Entry,
    /// False outside every project's scope, where nothing can be changed.
    pub writable: bool,
    /// Not of the answer: the session may not write to a forge, so the server would refuse every
    /// change.
    #[serde(skip)]
    pub session_refused: bool,
    pub capabilities: Capabilities,
    pub viewer_permissions: Permissions,
    /// Every state it can be in, the current one included.
    #[serde(deserialize_with = "lenient::rows")]
    pub states: Vec<IssueState>,
    pub body: String,
    /// Those on the text itself.
    pub reactions: Option<Vec<Reaction>>,
    #[serde(deserialize_with = "lenient::rows")]
    pub comments: Vec<Comment>,
    /// A new comment is an internal note unless its audience is public.
    #[serde(deserialize_with = "lenient::or_default")]
    pub comment_audiences: bool,
    /// Where older comments carry on.
    pub comments_cursor: Option<String>,
    pub comments_unavailable: bool,
    #[serde(deserialize_with = "lenient::rows")]
    pub events: Vec<Happening>,
    #[serde(deserialize_with = "lenient::rows")]
    pub linked_pull_requests: Vec<LinkedPullRequest>,
}

const READ_ONLY: &str = "This issue is outside every project's own scope, so it is read-only here.";
const NO_WRITE: &str = "Writing to this tracker needs the source-control write scope.";

impl Detail {
    /// # Errors
    /// When the answer is not an issue.
    pub fn read(answer: Value) -> Result<Self, String> {
        serde_json::from_value(answer)
            .map_err(|error| format!("The issue was not understood: {error}"))
    }

    /// Why nothing about it can be written here.
    #[must_use]
    pub fn blocked(&self) -> Option<&'static str> {
        if self.session_refused {
            return Some(NO_WRITE);
        }
        (!self.writable).then_some(READ_ONLY)
    }

    /// Why no comment can be written, though the tracker takes comments.
    #[must_use]
    pub fn comment_blocked(&self) -> Option<&'static str> {
        match self.blocked() {
            Some(reason) => Some(reason),
            None => (!self.viewer_permissions.comment).then_some("You cannot comment here."),
        }
    }

    /// Whether its title and text can be rewritten here.
    #[must_use]
    pub fn may_edit(&self) -> bool {
        self.blocked().is_none() && self.capabilities.edit && self.viewer_permissions.edit
    }

    /// The states it can be moved to.
    #[must_use]
    pub fn moves(&self) -> Vec<&IssueState> {
        if self.blocked().is_some() || !self.viewer_permissions.set_state {
            return Vec::new();
        }
        { self.states.iter() }
            .filter(|state| state.name != self.entry.state.name)
            .collect()
    }
}

/// `refresh` reads the tracker instead of what was read a moment ago.
#[must_use]
pub fn detail(issue: &Reference, refresh: bool) -> Call {
    let mut payload = issue.payload();
    if refresh {
        payload["refresh"] = json!(true);
    }
    Call::read("issues.detail", payload)
}

/// The issues one summary read may ask about (`ISSUE_SUMMARY_BATCH_LIMIT`).
pub const SUMMARY_BATCH: usize = 64;

/// Where several issues of one tracker project stand, in one read (`IssueSummariesInput`): the
/// first says which project.
#[must_use]
pub fn summaries(scope: &Reference, keys: &[String]) -> Call {
    let mut payload = scope.payload();
    if let Some(payload) = payload.as_object_mut() {
        payload.remove("key");
    }
    payload["keys"] = json!(keys);
    Call::read("issues.summaries", payload)
}

/// Each key that was found, with where it stands and when it was changed last.
#[must_use]
pub fn read_summaries(value: &Value) -> Vec<(String, IssueState, Option<Millis>)> {
    let items = value.as_array().into_iter().flatten();
    items
        .filter_map(|item| {
            let key = item["key"].as_str()?.to_owned();
            let updated = item["updatedAt"].as_str().and_then(millis);
            Some((key, IssueState::deserialize(&item["state"]).ok()?, updated))
        })
        .collect()
}

/// The comments before the ones that are here.
#[must_use]
pub fn comments(issue: &Reference, cursor: &str) -> Call {
    let mut payload = issue.payload();
    payload["cursor"] = json!(cursor);
    Call::read("issues.comments", payload)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CommentsPage {
    #[serde(deserialize_with = "lenient::rows")]
    pub comments: Vec<Comment>,
    pub next_cursor: Option<String>,
}

/// `audience`: whether it goes to the customer, where the tracker keeps the two apart.
#[must_use]
pub fn comment(issue: &Reference, body: &str, audience: Option<bool>) -> Call {
    let mut payload = issue.payload();
    payload["body"] = json!(body);
    if let Some(public) = audience {
        payload["audience"] = json!(if public { "public" } else { "internal" });
    }
    Call::change("issues.comment", payload)
}

/// Writes a new title or text; what is not given stays.
#[must_use]
pub fn rewrite(issue: &Reference, title: Option<&str>, body: Option<&str>) -> Call {
    let mut payload = issue.payload();
    if let Some(title) = title {
        payload["title"] = json!(title);
    }
    if let Some(body) = body {
        payload["body"] = json!(body);
    }
    Call::change("issues.update", payload)
}

/// Puts the viewer's reaction on the issue's text, or on the comment `subject`; or takes it off.
#[must_use]
pub fn react(issue: &Reference, subject: Option<&str>, content: &str, reacted: bool) -> Call {
    let mut payload = issue.payload();
    if let Some(subject) = subject {
        payload["subjectId"] = json!(subject);
    }
    payload["content"] = json!(content);
    payload["reacted"] = json!(reacted);
    Call::change("issues.react", payload)
}

/// Moves it to the state of this name.
#[must_use]
pub fn set_state(issue: &Reference, state: &str) -> Call {
    let mut payload = issue.payload();
    payload["state"] = json!(state);
    Call::change("issues.setState", payload)
}

/// A thread's link to an issue (`ThreadIssueLink`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    pub tracker: String,
    pub host: String,
    pub scope: String,
    pub key: String,
    pub project_id: String,
    pub url: String,
    pub display_key: String,
    pub title: String,
    pub linked_at: String,
}

impl Link {
    #[must_use]
    pub fn reference(&self) -> Reference {
        Reference {
            project_id: self.project_id.clone(),
            tracker: self.tracker.clone(),
            host: self.host.clone(),
            scope: self.scope.clone(),
            key: self.key.clone(),
        }
    }
}

#[must_use]
pub fn link(thread: &str, issue: &Detail) -> Call {
    let reference = Reference::of(&issue.entry);
    let mut command = reference.link_key();
    command.insert("type".to_owned(), json!("thread.issue.link"));
    command.insert("threadId".to_owned(), json!(thread));
    command.insert("projectId".to_owned(), json!(reference.project_id));
    command.insert("url".to_owned(), json!(issue.entry.url));
    command.insert("displayKey".to_owned(), json!(issue.entry.display_key));
    command.insert("title".to_owned(), json!(issue.entry.title));
    command.insert("source".to_owned(), json!("manual"));
    Call::command(Value::Object(command))
}

#[must_use]
pub fn unlink(thread: &str, issue: &Reference) -> Call {
    let mut command = issue.link_key();
    command.insert("type".to_owned(), json!("thread.issue.unlink"));
    command.insert("threadId".to_owned(), json!(thread));
    Call::command(Value::Object(command))
}

/// The threads the issue is linked to.
#[must_use]
pub fn linked_threads(issue: &Reference) -> Call {
    Call::read("issues.linkedThreads", Value::Object(issue.link_key()))
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct LinkedThread {
    pub id: String,
    pub title: String,
    pub archived_at: Option<String>,
}

#[must_use]
pub fn read_linked_threads(answer: &Value) -> Vec<LinkedThread> {
    let threads = lenient::rows::<_, LinkedThread>(&answer["threads"]).unwrap_or_default();
    { threads.into_iter() }
        .filter(|thread| thread.archived_at.is_none())
        .collect()
}

/// The tracker's name as people write it (`issueTrackerPresentation`).
#[must_use]
pub fn provider_name(tracker: &str) -> &str {
    match tracker {
        "github" => "GitHub",
        "gitlab" => "GitLab",
        "forgejo" => "Forgejo",
        "gitea" => "Gitea",
        "gitcafe" => "GitCafe",
        "azure-devops" => "Azure DevOps",
        "bitbucket" => "Bitbucket",
        "linear" => "Linear",
        "jira" => "Jira",
        other => other,
    }
}

/// A refused call as the web app words it (the errors' `message`).
#[must_use]
pub fn said(refusal: &Refusal) -> String {
    let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
    let field = |name: &str| error[name].as_str();
    match (field("operation"), field("detail")) {
        (Some(operation), Some(detail)) if refusal.tag == "IssueOperationError" => {
            format!("Issue operation {operation} failed: {detail}")
        }
        _ => refusals::said(refusal),
    }
}

/// A tracker that takes no more requests for now: until when, or 0 where it did not say.
#[must_use]
pub fn rate_limited(refusal: &Refusal) -> Option<Millis> {
    let error: Value = serde_json::from_str(&refusal.text).ok()?;
    let limited = refusal.tag == "IssueOperationError" && error["reason"] == "rate-limited";
    limited.then(|| error["retryAt"].as_i64().unwrap_or_default())
}

/// Why something was not written, without the call's name (`readableFailure`).
#[must_use]
pub fn why(refusal: &Refusal) -> String {
    let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
    let text = match error["detail"].as_str() {
        Some(detail) if refusal.tag == "IssueOperationError" => detail.to_owned(),
        _ => said(refusal),
    };
    if text.trim().is_empty() {
        "The tracker refused it.".to_owned()
    } else {
        text
    }
}

/// `just now`, `5m ago`, `3d ago`.
#[must_use]
pub fn ago(then: &str, now: Millis) -> String {
    millis(then).map_or_else(String::new, |then| ago_millis(then, now))
}

/// [`ago`], of a time that is a number already.
#[must_use]
pub fn ago_millis(then: Millis, now: Millis) -> String {
    match age(then, now).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

/// The most labels the list can be narrowed to.
pub const MOST_LABELS: usize = 20;
/// The longest name or address a tracker is asked to search people for.
const PERSON_QUERY: usize = 320;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct LabelChoice {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    /// How the tracker addresses this person in a write; not always the login.
    pub id: String,
    pub login: String,
    pub name: Option<String>,
}

/// The labels and people a repository or team offers (`IssueCandidates`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Candidates {
    #[serde(deserialize_with = "lenient::rows")]
    pub labels: Vec<LabelChoice>,
    #[serde(deserialize_with = "lenient::rows")]
    pub assignees: Vec<Person>,
    /// `assignees` is not all of them: the tracker searches the rest.
    #[serde(deserialize_with = "lenient::or_default")]
    pub assignee_search: bool,
    pub truncated: bool,
}

impl Scope {
    /// What it is known by: the same scope through two projects is one.
    #[must_use]
    pub fn id(&self) -> String {
        let host = self.host.as_deref().unwrap_or_default();
        format!("{} {host} {}", self.tracker, self.scope).to_lowercase()
    }

    #[must_use]
    pub fn of(issue: &Reference) -> Self {
        Self {
            project_id: issue.project_id.clone(),
            tracker: issue.tracker.clone(),
            host: Some(issue.host.clone()),
            scope: issue.scope.clone(),
        }
    }
}

/// The scopes whose labels and people the list's filters offer, each once.
#[must_use]
pub fn filter_scopes(listing: &Listing) -> Vec<Scope> {
    let mut scopes: Vec<Scope> = Vec::new();
    for scope in &listing.scopes {
        let offers = listing.trackers.iter().any(|tracker| {
            let can = &tracker.capabilities;
            tracker.configured
                && tracker.tracker == scope.tracker
                && scope
                    .host
                    .as_deref()
                    .is_some_and(|host| host.eq_ignore_ascii_case(&tracker.host))
                && can.as_ref().is_some_and(|can| can.labels || can.assignees)
        });
        if offers && !scope.scope.is_empty() && !scopes.iter().any(|one| one.id() == scope.id()) {
            scopes.push(scope.clone());
        }
    }
    scopes
}

#[must_use]
pub fn candidates(scope: &Scope, query: Option<&str>) -> Call {
    let mut payload = json!({
        "projectId": scope.project_id, "tracker": scope.tracker, "scope": scope.scope,
    });
    if let Some(host) = &scope.host {
        payload["host"] = json!(host);
    }
    if let Some(query) = query {
        let query: String = query.trim().chars().take(PERSON_QUERY).collect();
        payload["query"] = json!(query);
    }
    Call::read("issues.candidates", payload)
}

impl Candidates {
    /// Several scopes' answers as one: each label and person once, in alphabetical order.
    #[must_use]
    pub fn merged<'a>(all: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut merged = Self::default();
        for one in all {
            merged.truncated |= one.truncated;
            merged.assignee_search |= one.assignee_search;
            for label in &one.labels {
                if !merged.labels.iter().any(|held| held.name == label.name) {
                    merged.labels.push(label.clone());
                }
            }
            for person in &one.assignees {
                if !merged
                    .assignees
                    .iter()
                    .any(|held| held.login == person.login)
                {
                    merged.assignees.push(person.clone());
                }
            }
        }
        merged.labels.sort_by_key(|label| label.name.to_lowercase());
        merged
            .assignees
            .sort_by_key(|person| person.login.to_lowercase());
        merged
    }
}

fn matches(needle: &str, fields: &[Option<&str>]) -> bool {
    needle.is_empty() || { fields.iter().flatten() }.any(|field| fold(field).contains(needle))
}

/// The labels the list's filter offers: what is picked but not offered leads, so that it can
/// still be seen and taken off.
#[must_use]
pub fn label_choices(known: &[LabelChoice], picked: &[String], query: &str) -> Vec<LabelChoice> {
    let needle = fold(query);
    let unoffered = { picked.iter() }
        .filter(|name| !known.iter().any(|label| label.name == **name))
        .map(|name| LabelChoice {
            name: name.clone(),
            ..LabelChoice::default()
        });
    unoffered
        .chain(known.iter().cloned())
        .filter(|label| matches(&needle, &[Some(&label.name), label.description.as_deref()]))
        .collect()
}

/// The people the list's filter offers. Those the tracker's own search found (`searched`) match
/// whatever the query reads, such as an address.
#[must_use]
pub fn person_choices(
    known: &[Person],
    picked: Option<&str>,
    query: &str,
    searched: &[Person],
) -> Vec<Person> {
    let needle = fold(query);
    let listed = |login: &str| known.iter().any(|one| one.login == login);
    let found = |login: &str| searched.iter().any(|one| one.login == login);
    let unoffered = picked
        .filter(|login| !listed(login) && !found(login))
        .map(|login| Person {
            id: login.to_owned(),
            login: login.to_owned(),
            name: None,
        });
    { unoffered.into_iter() }
        .chain(known.iter().cloned())
        .chain(searched.iter().filter(|one| !listed(&one.login)).cloned())
        .filter(|one| {
            found(&one.login) || matches(&needle, &[Some(&one.login), one.name.as_deref()])
        })
        .collect()
}

/// The people one issue's picker offers: the loaded ones the query or the tracker's search
/// matches, then those only the search found.
#[must_use]
pub fn assignable(known: &[Person], query: &str, searched: &[Person]) -> Vec<Person> {
    let needle = fold(query);
    let listed = |id: &str| known.iter().any(|one| one.id == id);
    let found = |id: &str| searched.iter().any(|one| one.id == id);
    known
        .iter()
        .filter(|one| {
            let words = format!("{} {}", one.login, one.name.as_deref().unwrap_or_default());
            found(&one.id) || fold(&words).contains(&needle)
        })
        .chain(searched.iter().filter(|one| !listed(&one.id)))
        .cloned()
        .collect()
}

/// The labels one issue's picker offers, in the tracker's order.
#[must_use]
pub fn matching_labels(known: &[LabelChoice], query: &str) -> Vec<LabelChoice> {
    let needle = fold(query);
    { known.iter() }
        .filter(|label| {
            let description = label.description.as_deref().unwrap_or_default();
            needle.is_empty() || fold(&format!("{} {description}", label.name)).contains(&needle)
        })
        .cloned()
        .collect()
}

/// One choice of an open picker that differs from what the issue has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    /// What a write names it by when it is new: a label's name, a person's id.
    pub write: String,
    /// What the issue names it by: a label's name, a person's login.
    pub held: String,
    pub selected: bool,
}

/// The picks of one issue's labels or assignees. Nothing is sent until the picker closes, and a
/// write replaces the whole set (`issueSelection.ts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picks {
    pub draft: Vec<Pick>,
    /// What was last sent, until the issue is read again.
    pub written: Option<Vec<String>>,
}

/// Logins and label names, whose case a tracker does not tell apart.
fn has(held: &[String], name: &str) -> bool {
    held.iter().any(|one| one.eq_ignore_ascii_case(name))
}

impl Picks {
    /// Whether it shows as picked, where `held` is what the issue has.
    #[must_use]
    pub fn selected(&self, write: &str, name: &str, held: &[String]) -> bool {
        let drafted = self.draft.iter().find(|pick| pick.write == write);
        drafted.map_or_else(|| has(held, name), |pick| pick.selected)
    }

    pub fn toggle(&mut self, write: &str, name: &str, held: &[String]) {
        let selected = !self.selected(write, name, held);
        self.draft.retain(|pick| pick.write != write);
        if selected != has(held, name) {
            self.draft.push(Pick {
                write: write.to_owned(),
                held: name.to_owned(),
                selected,
            });
        }
    }

    /// The set a closing picker writes: none when the tracker has it or was already sent it.
    #[must_use]
    pub fn write(&self, held: &[String]) -> Option<Vec<String>> {
        let removed: Vec<String> = { self.draft.iter() }
            .filter(|pick| !pick.selected)
            .map(|pick| pick.held.clone())
            .collect();
        let added = { self.draft.iter() }
            .filter(|pick| pick.selected && !has(held, &pick.held))
            .map(|pick| pick.write.clone());
        let target: Vec<String> = { held.iter() }
            .filter(|name| !has(&removed, name))
            .cloned()
            .chain(added)
            .collect();
        let sent = self.written.as_deref().unwrap_or(held);
        let same = target.len() == sent.len() && target.iter().all(|one| sent.contains(one));
        (!same).then_some(target)
    }
}

/// Replaces the labels or the assignees of an issue.
#[must_use]
pub fn update(issue: &Reference, part: Part, names: &[String]) -> Call {
    let mut payload = issue.payload();
    payload[part.field()] = json!(names);
    Call::change("issues.update", payload)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Labels,
    Assignees,
}

impl Part {
    fn field(self) -> &'static str {
        match self {
            Self::Labels => "labels",
            Self::Assignees => "assignees",
        }
    }
}

/// The longest text a remembered filter keeps.
const KEPT_TEXT: usize = 200;
const FILTER_FILE: &str = "issue-filter.json";

impl Filter {
    /// Within the web app's bounds on what is remembered.
    #[must_use]
    pub fn bounded(mut self) -> Self {
        let cut = |text: &mut String| {
            if let Some((end, _)) = text.char_indices().nth(KEPT_TEXT) {
                text.truncate(end);
            }
        };
        cut(&mut self.query);
        self.host.iter_mut().for_each(cut);
        self.assignee.iter_mut().for_each(cut);
        self.labels.truncate(MOST_LABELS);
        self.labels.iter_mut().for_each(cut);
        self
    }
}

impl ViewFilter for Filter {
    fn same_view(&self, other: &Self) -> bool {
        let level = |filter: &Self| {
            let mut filter = filter.clone();
            filter.query = filter.query.trim().to_owned();
            filter.labels.sort();
            filter
        };
        level(self) == level(other)
    }
}

impl Store {
    /// The filter of the last visit.
    #[must_use]
    pub fn issue_filter(&self) -> Filter {
        let kept = std::fs::read_to_string(self.folder().join(FILTER_FILE));
        let read = kept
            .ok()
            .and_then(|kept| serde_json::from_str::<Filter>(&kept).ok());
        read.unwrap_or_default().bounded()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_issue_filter(&self, filter: &Filter) -> std::io::Result<()> {
        self.keep_json(FILTER_FILE, &filter.clone().bounded())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, updated: &str) -> Value {
        json!({"projectId": "p", "tracker": "github", "host": "github.com", "scope": "Acme/App",
            "key": key, "displayKey": format!("#{key}"), "title": format!("Issue {key}"),
            "url": format!("https://github.com/Acme/App/issues/{key}"),
            "state": {"category": "open", "name": "Open"}, "updatedAt": updated,
            "createdAt": updated, "commentCount": 1})
    }

    fn tracker() -> Value {
        json!({"tracker": "github", "host": "github.com", "projectCount": 1, "configured": true,
            "capabilities": {"search": true}})
    }

    #[test]
    fn the_filter_goes_out_as_the_web_apps_list_input() {
        assert_eq!(
            list(&Filter::default(), false).payload,
            json!({"state": "open", "involvement": "all", "limit": 50})
        );
        let filter = Filter {
            status: Status::All,
            who: Who::Assigned,
            order: Order::Created,
            query: "  crash  ".to_owned(),
            host: Some("github.com".to_owned()),
            hidden: BTreeSet::from(["b".to_owned(), "a".to_owned()]),
            labels: vec!["bug".to_owned()],
            assignee: Some("mira".to_owned()),
        };
        assert_eq!(
            list(&filter, true).payload,
            json!({"state": "all", "involvement": "assigned", "limit": 50, "query": "crash",
                "host": "github.com", "sort": "created", "excludeProjectIds": ["a", "b"],
                "labels": ["bug"], "assignee": "mira", "refresh": true})
        );
    }

    #[test]
    fn a_later_page_moves_only_the_cursors_it_was_asked_for() {
        let mut listing = Listing::read(json!({
            "trackers": [tracker()],
            "entries": [entry("1", "2026-12-20T00:00:00Z"), entry("2", "2026-12-19T00:00:00Z")],
            "nextCursors": {"github.com Acme/App": "a", "github.example Other/App": "b"},
        }))
        .unwrap();
        let asked = listing.cursors_of("github.com");
        assert_eq!(
            asked,
            Cursors::from([("github.com Acme/App".into(), "a".into())])
        );
        assert_eq!(
            more(&Filter::default(), &asked).payload["cursors"],
            json!(asked)
        );
        let page = Listing::read(json!({
            "entries": [entry("2", "2026-12-21T00:00:00Z"), entry("3", "2026-12-18T00:00:00Z")],
        }))
        .unwrap();
        listing.add_page(page, &asked);
        assert_eq!(listing.next_cursors.len(), 1);
        let groups = groups(&listing, &Filter::default());
        let keys: Vec<_> = { groups[0].rows.iter() }
            .map(|row| row.key.as_str())
            .collect();
        // The row that was read again is where its newer date puts it.
        assert_eq!(keys, ["2", "1", "3"]);
        assert!(!groups[0].more);
    }

    #[test]
    fn a_tracker_that_cannot_be_read_says_why_and_a_failed_project_stands_with_its_host() {
        let listing = Listing::read(json!({
            "trackers": [tracker(), {"tracker": "gitlab", "host": "gitlab.com",
                "projectCount": 1, "configured": false, "detail": null}],
            "errors": [{"projectId": "q", "projectTitle": "Other", "message": "No."}],
            "scopes": [{"projectId": "q", "tracker": "gitlab", "host": "gitlab.com",
                "scope": "a/b"}],
        }))
        .unwrap();
        let groups = groups(&listing, &Filter::default());
        assert_eq!(groups[1].tracker.host, "gitlab.com");
        assert_eq!(groups[1].errors[0].project_title, "Other");
        assert_eq!(
            groups[1].tracker.problem(),
            Some("This tracker cannot be read right now.")
        );
        assert_eq!(groups[0].tracker.problem(), None);
    }

    #[test]
    fn an_issue_says_what_may_be_done_to_it() {
        let mut value = entry("7", "2026-12-20T00:00:00Z");
        value["writable"] = json!(true);
        value["viewerPermissions"] = json!({"setState": true, "comment": true});
        value["states"] = json!([{"category": "open", "name": "Open"},
            {"category": "closed", "name": "Closed", "closeReason": "completed"}]);
        let detail = Detail::read(value.clone()).unwrap();
        assert_eq!(detail.entry.key, "7");
        assert_eq!(detail.moves()[0].name, "Closed");
        assert_eq!(detail.comment_blocked(), None);
        value["writable"] = json!(false);
        let detail = Detail::read(value.clone()).unwrap();
        assert!(detail.moves().is_empty());
        assert_eq!(detail.comment_blocked(), Some(READ_ONLY));
        // A session that may not write to a forge says so before the project does.
        for writable in [false, true] {
            value["writable"] = json!(writable);
            let mut detail = Detail::read(value.clone()).unwrap();
            detail.session_refused = true;
            assert!(detail.moves().is_empty());
            assert_eq!(detail.comment_blocked(), Some(NO_WRITE));
        }
    }

    #[test]
    fn the_writes_have_the_bytes_of_the_contract() {
        let mut value = entry("7", "2026-12-20T00:00:00Z");
        value["writable"] = json!(true);
        let detail_read = Detail::read(value).unwrap();
        let issue = Reference::of(&detail_read.entry);
        assert_eq!(
            comment(&issue, "Hello", None).payload,
            json!({"projectId": "p", "tracker": "github", "host": "github.com",
                "scope": "Acme/App", "key": "7", "body": "Hello"})
        );
        assert_eq!(set_state(&issue, "Closed").payload["state"], "Closed");
        let command = link("t", &detail_read).payload;
        assert_eq!(command["type"], "thread.issue.link");
        assert_eq!(command["threadId"], "t");
        assert_eq!(command["displayKey"], "#7");
        assert_eq!(
            linked_threads(&issue).payload,
            json!({"tracker": "github", "host": "github.com", "scope": "Acme/App", "key": "7"})
        );
        assert_eq!(unlink("t", &issue).payload["type"], "thread.issue.unlink");
    }

    #[test]
    fn a_refusal_is_worded_as_the_web_app_words_it() {
        let refusal = |tag: &str, text: &str| Refusal {
            tag: tag.to_owned(),
            text: text.to_owned(),
        };
        let missing = refusal(
            "IssueUnavailableError",
            r#"{"_tag":"IssueUnavailableError","reason":"tool-missing"}"#,
        );
        assert_eq!(
            said(&missing),
            "The tool this tracker is read through is not installed or set up."
        );
        let failed = refusal(
            "IssueOperationError",
            r#"{"_tag":"IssueOperationError","operation":"comment","detail":"Locked."}"#,
        );
        assert_eq!(said(&failed), "Issue operation comment failed: Locked.");
        assert_eq!(why(&failed), "Locked.");
        assert_eq!(
            said(&refusal("NotReached", "Not connected.")),
            "Not connected."
        );
    }
    #[test]
    fn picks_become_one_write_of_the_whole_set_as_the_web_app_makes_it() {
        let held = vec!["bug".to_owned(), "lamp".to_owned()];
        let mut picks = Picks::default();
        assert_eq!(picks.write(&held), None);
        picks.toggle("bug", "bug", &held);
        picks.toggle("harbour", "harbour", &held);
        assert!(!picks.selected("bug", "bug", &held));
        assert!(picks.selected("harbour", "harbour", &held));
        assert_eq!(
            picks.write(&held),
            Some(vec!["lamp".to_owned(), "harbour".to_owned()])
        );
        // What was sent is not sent again, and taking the picks back before the read writes
        // the old set.
        picks.written = picks.write(&held);
        assert_eq!(picks.write(&held), None);
        picks.toggle("bug", "bug", &held);
        picks.toggle("harbour", "harbour", &held);
        assert!(picks.draft.is_empty());
        assert_eq!(picks.write(&held), Some(held.clone()));
    }

    #[test]
    fn a_person_is_newly_written_by_id_and_kept_by_login() {
        let held = vec!["Juno".to_owned()];
        let mut picks = Picks::default();
        picks.toggle("U_7", "mira", &held);
        assert_eq!(
            picks.write(&held),
            Some(vec!["Juno".to_owned(), "U_7".to_owned()])
        );
        picks.toggle("U_1", "juno", &held);
        assert_eq!(picks.write(&held), Some(vec!["U_7".to_owned()]));
    }

    #[test]
    fn what_is_picked_and_not_offered_can_still_be_taken_off() {
        let known = vec![LabelChoice {
            name: "bug".to_owned(),
            ..LabelChoice::default()
        }];
        let picked = vec!["old".to_owned()];
        let names: Vec<String> = { label_choices(&known, &picked, "") }
            .into_iter()
            .map(|label| label.name)
            .collect();
        assert_eq!(names, ["old", "bug"]);
        assert_eq!(label_choices(&known, &picked, "BU").len(), 1);
        assert_eq!(person_choices(&[], Some("mira"), "", &[]).len(), 1);
    }
    #[test]
    fn a_view_is_kept_under_the_web_apps_names_and_matched_whatever_the_order_of_labels() {
        let filter = Filter {
            who: Who::Everyone,
            status: Status::Closed,
            order: Order::Created,
            query: "lamp".to_owned(),
            labels: vec!["b".to_owned(), "a".to_owned()],
            ..Filter::default()
        };
        let kept = serde_json::to_value(&filter).unwrap();
        assert_eq!(kept["who"], "all");
        assert_eq!(kept["status"], "closed");
        assert_eq!(kept["order"], "created");
        assert_eq!(kept["q"], "lamp");
        assert_eq!(serde_json::from_value::<Filter>(kept).unwrap(), filter);
        let mut other = filter.clone();
        other.labels.reverse();
        assert!(filter.same_view(&other));
        other.assignee = Some("mira".to_owned());
        assert!(!filter.same_view(&other));
    }
}
