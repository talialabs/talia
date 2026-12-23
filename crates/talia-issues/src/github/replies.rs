//! GitHub's answers to the queries of `queries/`, as far as they are read.
//! A field that upstream's schema requires is required here: an answer without
//! it is unreadable.

use serde::Deserialize;
use serde_json::Value;

/// A connection's nodes; GitHub leaves holes.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub(crate) struct Nodes<T> {
    pub nodes: Option<Vec<Option<T>>>,
}

impl<T> Nodes<T> {
    pub fn into_vec(self) -> Vec<T> {
        self.nodes.into_iter().flatten().flatten().collect()
    }
}

/// The nodes of a connection that may be absent altogether.
pub(crate) fn all<T>(connection: Option<Nodes<T>>) -> Vec<T> {
    connection.map(Nodes::into_vec).unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"), rename_all = "camelCase")]
pub(crate) struct Paged<T> {
    pub page_info: PageInfo,
    pub nodes: Option<Vec<Option<T>>>,
}

impl<T> Paged<T> {
    pub fn next(&self) -> Option<&str> {
        self.page_info
            .end_cursor
            .as_deref()
            .filter(|_| self.page_info.has_next_page)
    }

    pub fn has_more(&self) -> bool {
        self.page_info.has_next_page
    }

    pub fn into_vec(self) -> Vec<T> {
        self.nodes.into_iter().flatten().flatten().collect()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageInfo {
    pub has_next_page: bool,
    pub end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Actor {
    pub login: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Label {
    pub name: String,
    pub color: String,
}

#[derive(Deserialize)]
pub(crate) struct Status {
    pub id: String,
    pub name: String,
    pub category: Category,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Category {
    pub key: String,
    pub state: String,
    pub state_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub state_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub author: Option<Actor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Count {
    pub total_count: i64,
}

#[derive(Deserialize)]
pub(crate) struct Found {
    #[serde(flatten)]
    pub row: Row,
    #[serde(default)]
    pub status: Option<Status>,
    pub assignees: Nodes<Actor>,
    pub labels: Option<Nodes<Label>>,
    pub comments: Count,
}

#[derive(Deserialize)]
pub(crate) struct Searched {
    pub search: Search,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Search {
    pub page_info: PageInfo,
    /// Pull requests answer a search for issues too; they are left out by
    /// their `__typename`.
    pub nodes: Option<Vec<Option<Value>>>,
}

#[derive(Deserialize)]
pub(crate) struct Viewed {
    pub viewer: Login,
}

#[derive(Deserialize)]
pub(crate) struct Login {
    pub login: String,
}

#[derive(Deserialize)]
pub(crate) struct LinkData {
    pub repository: Option<LinkRepository>,
}

#[derive(Deserialize)]
pub(crate) struct LinkRepository {
    pub issue: Option<LinkedIssue>,
}

#[derive(Deserialize)]
pub(crate) struct LinkedIssue {
    pub number: i64,
    pub title: String,
    pub url: String,
}

#[derive(Deserialize)]
pub(crate) struct DetailData {
    pub viewer: Login,
    pub repository: Option<DetailRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailRepository {
    pub viewer_permission: Option<String>,
    #[serde(default)]
    pub planning_statuses: Option<Nodes<Status>>,
    pub issue: Option<DetailIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailIssue {
    #[serde(flatten)]
    pub row: Row,
    pub assignees: Paged<Actor>,
    pub labels: Option<Paged<Label>>,
    pub body: String,
    pub viewer_can_update: bool,
    pub viewer_can_close: bool,
    pub viewer_can_reopen: bool,
    #[serde(default)]
    pub viewer_can_set_status: Option<bool>,
    #[serde(default)]
    pub status: Option<Status>,
    pub reaction_groups: Option<Value>,
    pub comments: Comments,
    pub closed_by_pull_requests_references: Option<Paged<PullRequest>>,
    pub timeline_items: Nodes<Event>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comments {
    #[serde(default)]
    pub total_count: i64,
    pub page_info: EarlierPage,
    pub nodes: Option<Vec<Option<Comment>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EarlierPage {
    pub has_previous_page: bool,
    pub start_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comment {
    pub id: String,
    pub author: Option<Actor>,
    pub body: String,
    pub created_at: String,
    pub url: String,
    pub reaction_groups: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PullRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub is_draft: bool,
    pub repository: Repository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Repository {
    pub name_with_owner: String,
}

/// An entry of the timeline; only the fields its type has are there.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Event {
    #[serde(rename = "__typename")]
    pub kind: String,
    pub id: Option<String>,
    pub created_at: Option<String>,
    pub actor: Option<Actor>,
    pub label: Option<LabelName>,
    pub assignee: Option<Assignee>,
    pub current_title: Option<String>,
    pub source: Option<Source>,
}

#[derive(Deserialize)]
pub(crate) struct LabelName {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Assignee {
    #[serde(default)]
    pub login: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Source {
    #[serde(rename = "__typename")]
    pub kind: String,
    #[serde(default)]
    pub number: Option<i64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default, rename = "isDraft")]
    pub is_draft: Option<bool>,
    #[serde(default)]
    pub repository: Option<Repository>,
}

#[derive(Deserialize)]
pub(crate) struct CommentsData {
    pub viewer: Login,
    pub repository: Option<CommentsRepository>,
}

#[derive(Deserialize)]
pub(crate) struct CommentsRepository {
    pub issue: Option<CommentsIssue>,
}

#[derive(Deserialize)]
pub(crate) struct CommentsIssue {
    pub comments: Comments,
}

#[derive(Deserialize)]
pub(crate) struct CollectionsData {
    pub repository: Option<CollectionsRepository>,
}

#[derive(Deserialize)]
pub(crate) struct CollectionsRepository {
    pub issue: Option<Collections>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Collections {
    #[serde(default)]
    pub labels: Option<Paged<Label>>,
    #[serde(default)]
    pub assignees: Option<Paged<Actor>>,
    #[serde(default)]
    pub closed_by_pull_requests_references: Option<Paged<PullRequest>>,
}

#[derive(Deserialize)]
pub(crate) struct Writable<T> {
    pub repository: Option<WritableRepository<T>>,
}

#[derive(Deserialize)]
pub(crate) struct WritableRepository<T> {
    pub issue: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Node {
    pub id: String,
    pub state: String,
    pub state_reason: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Id {
    pub id: String,
}

#[derive(Deserialize)]
pub(crate) struct CommentScope {
    pub repository: Option<WritableRepository<Id>>,
    pub node: Option<ScopedNode>,
}

#[derive(Deserialize)]
pub(crate) struct ScopedNode {
    #[serde(rename = "__typename")]
    pub kind: String,
    #[serde(default)]
    pub issue: Option<Id>,
}

#[derive(Deserialize)]
pub(crate) struct StatusesData {
    pub repository: Option<StatusesRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusesRepository {
    pub planning_statuses: Option<Nodes<Status>>,
}

#[derive(Deserialize)]
pub(crate) struct CandidatesData {
    pub repository: Option<CandidatesRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CandidatesRepository {
    pub labels: Option<FirstPage<LabelCandidate>>,
    pub assignable_users: FirstPage<Actor>,
}

/// A first page, which says whether there is more.
#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"), rename_all = "camelCase")]
pub(crate) struct FirstPage<T> {
    pub page_info: HasNext,
    pub nodes: Option<Vec<Option<T>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HasNext {
    pub has_next_page: bool,
}

#[derive(Deserialize)]
pub(crate) struct LabelCandidate {
    pub name: String,
    pub color: String,
    pub description: Option<String>,
}
