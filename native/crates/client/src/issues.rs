//! The issues page and one issue: the requests, and what their answers mean. The calls are
//! `issues.*` and the commands `thread.issue.link` and `thread.issue.unlink`; the words are the
//! web app's (`issuePresentation.ts`, `issueList.ts`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::Call;
use crate::rpc::Refusal;
use crate::time::{Millis, age, millis};

/// Rows of one repository in a page of the list.
const PAGE: u32 = 50;
/// The longest search the server takes.
const QUERY: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Who {
    #[default]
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// What the list is narrowed to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub status: Status,
    pub who: Who,
    pub order: Order,
    pub query: String,
    /// One tracker's host; none reads them all.
    pub host: Option<String>,
    /// Ids of the projects left out.
    pub hidden: BTreeSet<String>,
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
    pub assignees: Vec<Actor>,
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
    pub host: Option<String>,
}

/// A listing as it stands on the screen: the first page, with the later ones laid over it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Listing {
    pub trackers: Vec<Tracker>,
    pub entries: Vec<Entry>,
    pub errors: Vec<ProjectError>,
    pub next_cursors: Cursors,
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
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Comment {
    pub id: String,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: String,
    pub internal: bool,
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
    pub capabilities: Capabilities,
    pub viewer_permissions: Permissions,
    /// Every state it can be in, the current one included.
    pub states: Vec<IssueState>,
    pub body: String,
    pub comments: Vec<Comment>,
    /// A new comment is an internal note unless its audience is public.
    pub comment_audiences: bool,
    /// Where older comments carry on.
    pub comments_cursor: Option<String>,
    pub comments_unavailable: bool,
    pub events: Vec<Happening>,
    pub linked_pull_requests: Vec<LinkedPullRequest>,
}

const READ_ONLY: &str = "This issue is outside every project's own scope, so it is read-only here.";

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
    let threads = Vec::<LinkedThread>::deserialize(&answer["threads"]).unwrap_or_default();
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
    match refusal.tag.as_str() {
        "IssueUnavailableError" => match error["reason"].as_str() {
            Some("tool-missing") => {
                "The tool this tracker is read through is not installed or set up."
            }
            Some("unauthenticated") => "This tracker has no working credentials.",
            _ => "Issues cannot be browsed for this project yet.",
        }
        .to_owned(),
        "IssueOperationError" => format!(
            "Issue operation {} failed: {}",
            error["operation"].as_str().unwrap_or_default(),
            error["detail"].as_str().unwrap_or_default()
        ),
        _ => refusal.text.clone(),
    }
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
    let Some(then) = millis(then) else {
        return String::new();
    };
    match age(then, now).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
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
        };
        assert_eq!(
            list(&filter, true).payload,
            json!({"state": "all", "involvement": "assigned", "limit": 50, "query": "crash",
                "host": "github.com", "sort": "created", "excludeProjectIds": ["a", "b"],
                "refresh": true})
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
        let detail = Detail::read(value).unwrap();
        assert!(detail.moves().is_empty());
        assert_eq!(detail.comment_blocked(), Some(READ_ONLY));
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
}
