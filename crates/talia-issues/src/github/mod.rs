//! GitHub's issues (`GitHubIssueTracker.ts`), through the client that the pull
//! requests use: one login, one quota and one set of pauses.

mod replies;
mod shape;
mod summaries;
mod templates;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListState, IssueReactionContent,
};
use talia_prims::js::trim;
use talia_pull_requests::GitHubClient;
use talia_pull_requests::github::{
    Context, CredentialError, GitHubError, GraphQlRequest, Method, RestRequest,
};

use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};
use replies::{
    Actor, CandidatesData, Collections, CollectionsData, CommentScope, CommentsData, DetailData,
    DetailIssue, Found, Id, Label, LinkData, Node, Searched, Status, StatusesData,
    StatusesRepository, Viewed, Writable, all,
};
use shape::Linked;
use templates::TemplatesData;

/// One query of `queries/`, sent as upstream sends it.
macro_rules! query {
    ($name:literal, $file:literal) => {
        (
            $name,
            include_str!(concat!("../queries/", $file, ".graphql")),
        )
    };
}

static REPOSITORY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("^[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+$").ok());
static STATUSES_REFUSED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)planningStatus|viewerCanSetStatus|(?-u:\b)status(?-u:\b)").ok()
});

/// The largest issue number GitHub's GraphQL takes.
const LAST_NUMBER: i64 = 2_147_483_647;

/// The issues of one repository on one host.
struct Repository<'a> {
    owner: &'a str,
    name: &'a str,
}

/// One issue, and the REST path to it.
struct Target<'a> {
    repository: Repository<'a>,
    number: i64,
}

impl Target<'_> {
    fn path(&self) -> String {
        let Repository { owner, name } = &self.repository;
        format!("repos/{owner}/{name}/issues/{}", self.number)
    }

    fn variables(&self) -> Value {
        let Repository { owner, name } = &self.repository;
        json!({ "owner": owner, "name": name, "number": self.number })
    }
}

fn not_found() -> TrackerError {
    TrackerError {
        reason: Reason::NotFound,
        detail: "GitHub could not find the requested issue.".to_owned(),
        retry_at: None,
    }
}

fn repository(scope: &str) -> Result<Repository<'_>, TrackerError> {
    let named = trim(scope);
    let fits = REPOSITORY.as_ref().is_some_and(|r| r.is_match(named))
        && !named.ends_with("/.")
        && !named.ends_with("/..");
    let parts = fits.then(|| named.split_once('/')).flatten();
    let Some((owner, name)) = parts else {
        return Err(TrackerError::failed(
            "A repository was named that GitHub cannot address.",
        ));
    };
    Ok(Repository { owner, name })
}

fn target<'a>(at: At<'a>) -> Result<Target<'a>, TrackerError> {
    let repository = repository(at.scope)?;
    let key = at.key;
    let digits = !key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit());
    let number = digits.then(|| key.parse::<i64>().ok()).flatten();
    let number = number.filter(|n| (1..=LAST_NUMBER).contains(n));
    let number = number.ok_or_else(not_found)?;
    Ok(Target { repository, number })
}

/// What a failed request is to the reader of issues.
fn failure(error: GitHubError) -> TrackerError {
    let (reason, detail, retry_at) = match error {
        GitHubError::Credential(CredentialError::CliMissing { .. }) => {
            (Reason::MissingTool, "GitHub CLI is not installed.", None)
        }
        GitHubError::Credential(
            CredentialError::NotSignedIn { .. } | CredentialError::HostDisabled { .. },
        )
        | GitHubError::Authentication { .. } => (
            Reason::Unauthenticated,
            "GitHub authentication is unavailable. Sign in and retry.",
            None,
        ),
        GitHubError::RateLimit { retry_at, .. } => (
            Reason::RateLimited,
            "GitHub API rate limit exceeded.",
            retry_at,
        ),
        GitHubError::Paused { retry_at, .. } => (
            Reason::RateLimited,
            "GitHub API rate limit exceeded.",
            Some(retry_at),
        ),
        GitHubError::NotFound { .. } => return not_found(),
        _ => (Reason::Failed, "The GitHub issue request failed.", None),
    };
    TrackerError {
        reason,
        detail: detail.to_owned(),
        retry_at,
    }
}

/// Whether GitHub refused the query for its issue statuses alone.
fn statuses_refused(error: &GitHubError) -> bool {
    let GitHubError::Response { errors, .. } = error else {
        return false;
    };
    let refused = STATUSES_REFUSED.as_ref();
    errors
        .iter()
        .any(|message| refused.is_some_and(|r| r.is_match(message)))
}

fn asks_statuses(host: &str) -> bool {
    host.eq_ignore_ascii_case("github.com")
}

fn unreadable(operation: &str) -> TrackerError {
    TrackerError::failed(format!(
        "GitHub returned an unreadable {operation} response."
    ))
}

fn read<T: DeserializeOwned>(data: Value, operation: &str) -> Result<T, TrackerError> {
    serde_json::from_value(data).map_err(|_| unreadable(operation))
}

/// Quoted, so no character in it can start a qualifier of its own.
fn quoted(term: &str) -> String {
    format!("\"{}\"", term.replace('\\', "\\\\").replace('"', "\\\""))
}

fn search_query(query: &ListQuery<'_>) -> String {
    let mut words = vec![
        "is:issue".to_owned(),
        format!("repo:{}", trim(query.at.scope)),
    ];
    match query.state {
        IssueListState::Open => words.push("is:open".to_owned()),
        IssueListState::Closed => words.push("is:closed".to_owned()),
        IssueListState::All => {}
    }
    let role = match query.involvement {
        IssueInvolvement::All => None,
        IssueInvolvement::Assigned => Some("assignee"),
        IssueInvolvement::Authored => Some("author"),
        IssueInvolvement::Mentioned => Some("mentions"),
    };
    if let (Some(role), Some(viewer)) = (role, query.viewer) {
        words.push(format!("{role}:{viewer}"));
    }
    words.extend(
        query
            .labels
            .iter()
            .map(|label| format!("label:{}", quoted(label))),
    );
    if let Some(assignee) = query.assignee {
        words.push(format!("assignee:{}", quoted(assignee)));
    }
    words.push(format!("sort:{}-desc", query.sort.as_str()));
    let text = query.query.unwrap_or_default();
    // JavaScript's `\s` is what `trim` strips.
    let terms = text.split(|c: char| trim(c.encode_utf8(&mut [0; 4])).is_empty());
    words.extend(terms.filter(|term| !term.is_empty()).map(quoted));
    words.join(" ")
}

/// GitHub's issues, asked through the server's client for GitHub.
pub(crate) struct GitHubIssues {
    client: Arc<dyn GitHubClient>,
}

/// GitHub's issues, asked through `client`.
pub fn github_issues(client: Arc<dyn GitHubClient>) -> Arc<dyn IssueTracker> {
    Arc::new(GitHubIssues { client })
}

impl GitHubIssues {
    async fn graphql(
        &self,
        context: &Context<'_>,
        (name, document): (&str, &str),
        variables: Value,
    ) -> Result<Value, GitHubError> {
        let request = GraphQlRequest {
            query: document.to_owned(),
            operation_name: name.to_owned(),
            variables,
            max_bytes: None,
            timeout: None,
        };
        let answer = self.client.github().graphql(context, request).await?;
        answer.strict()
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        context: &Context<'_>,
        query: (&str, &str),
        variables: Value,
    ) -> Result<T, TrackerError> {
        let data = self.graphql(context, query, variables).await;
        read(data.map_err(failure)?, context.operation)
    }

    async fn rest(
        &self,
        context: &Context<'_>,
        method: Method,
        path: String,
        body: Value,
    ) -> Result<String, TrackerError> {
        let request = RestRequest::new(method, path).body(body);
        let response = self.client.github().rest(context, request).await;
        Ok(response.map_err(failure)?.body)
    }

    /// The issue a write is about. REST's issue paths take pull requests too,
    /// so the number is proven to be an issue's first.
    async fn verified<'a>(
        &self,
        context: &Context<'_>,
        at: At<'a>,
    ) -> Result<(Target<'a>, Node), TrackerError> {
        let target = target(at)?;
        let data: Writable<Node> = self
            .ask(
                context,
                query!("IssueNodeId", "issue_node_id"),
                target.variables(),
            )
            .await?;
        let node = data.repository.and_then(|r| r.issue);
        Ok((target, node.ok_or_else(not_found)?))
    }

    /// The title of an issue with its address and number.
    async fn title(&self, at: At<'_>) -> Result<Value, TrackerError> {
        let target = target(at)?;
        let context = Context::new(at.host, "getIssue");
        let asked = query!("IssueLinkMetadata", "issue_link_metadata");
        let data: LinkData = self.ask(&context, asked, target.variables()).await?;
        let found = data.repository.and_then(|repository| repository.issue);
        let found = found.ok_or_else(not_found)?;
        Ok(json!({
            "title": found.title,
            "url": found.url,
            "displayKey": format!("#{}", found.number),
        }))
    }

    /// The issue with its statuses on github.com, and without them where
    /// GitHub has none or will not say.
    async fn detail_data(
        &self,
        context: &Context<'_>,
        target: &Target<'_>,
    ) -> Result<(DetailData, bool), TrackerError> {
        if asks_statuses(context.host) {
            let asked = query!("IssueDetailWithStatus", "issue_detail_with_status");
            match self.graphql(context, asked, target.variables()).await {
                Ok(data) => return Ok((read(data, context.operation)?, true)),
                Err(error) if statuses_refused(&error) => {}
                Err(error) => return Err(failure(error)),
            }
        }
        let asked = query!("IssueDetail", "issue_detail");
        let data = self.ask(context, asked, target.variables()).await?;
        Ok((data, false))
    }

    /// Reads the labels, assignees and closing pull requests past their first
    /// pages: editing replaces the first two whole.
    async fn collections(
        &self,
        context: &Context<'_>,
        target: &Target<'_>,
        issue: &mut DetailIssue,
    ) -> Result<(Vec<Label>, Vec<Actor>, Linked), TrackerError> {
        const INCOMPLETE: &str =
            "GitHub did not return complete issue labels, assignees or linked pull requests.";
        let mut links = Linked::default();
        let mut closing = issue.closed_by_pull_requests_references.take();
        let mut labels = issue.labels.as_ref().map(cursor);
        let mut assignees = cursor(&issue.assignees);
        let mut closing_at = closing.as_ref().map(cursor);
        for each in closing
            .take()
            .map(replies::Paged::into_vec)
            .unwrap_or_default()
        {
            links.closing(&each);
        }
        let mut more_labels = Vec::new();
        let mut more_assignees = Vec::new();
        let mut seen = HashSet::new();
        let more = |page: &Option<(bool, Option<String>)>| page.as_ref().is_some_and(|p| p.0);
        while more(&labels) || assignees.0 || more(&closing_at) {
            let at = |page: &Option<(bool, Option<String>)>| {
                page.as_ref().filter(|p| p.0).and_then(|p| p.1.clone())
            };
            let labels_at = at(&labels);
            let assignees_at = assignees.1.clone().filter(|_| assignees.0);
            let closing_from = at(&closing_at);
            let stuck = (more(&labels) && labels_at.is_none())
                || (assignees.0 && assignees_at.is_none())
                || (more(&closing_at) && closing_from.is_none());
            let key = (
                labels_at.clone(),
                assignees_at.clone(),
                closing_from.clone(),
            );
            if stuck || !seen.insert(key) {
                return Err(TrackerError::failed(INCOMPLETE));
            }
            let mut variables = target.variables();
            variables["labelsCursor"] = json!(labels_at);
            variables["assigneesCursor"] = json!(assignees_at);
            variables["closingPullRequestsCursor"] = json!(closing_from);
            variables["withLabels"] = json!(labels_at.is_some());
            variables["withAssignees"] = json!(assignees_at.is_some());
            variables["withClosingPullRequests"] = json!(closing_from.is_some());
            let asked = query!("IssueCollections", "issue_collections");
            let data: CollectionsData = self.ask(context, asked, variables).await?;
            let next: Collections = data
                .repository
                .and_then(|r| r.issue)
                .ok_or_else(not_found)?;
            let missing = |what: &str| {
                TrackerError::failed(format!("GitHub did not return complete {what}."))
            };
            if labels_at.is_some() {
                let page = next.labels.ok_or_else(|| missing("issue labels"))?;
                labels = Some(cursor(&page));
                more_labels.extend(page.into_vec());
            }
            if assignees_at.is_some() {
                let page = next.assignees.ok_or_else(|| missing("issue assignees"))?;
                assignees = cursor(&page);
                more_assignees.extend(page.into_vec());
            }
            if closing_from.is_some() {
                let page = next.closed_by_pull_requests_references;
                let page = page.ok_or_else(|| missing("linked pull requests"))?;
                closing_at = Some(cursor(&page));
                for each in page.into_vec() {
                    links.closing(&each);
                }
            }
        }
        Ok((more_labels, more_assignees, links))
    }
}

/// Whether a connection goes on, and from where.
fn cursor<T>(page: &replies::Paged<T>) -> (bool, Option<String>) {
    match page.next() {
        Some(next) => (true, Some(next.to_owned())),
        None => (page.has_more(), None),
    }
}

fn viewer_permissions(permission: Option<&str>, issue: &DetailIssue, statuses: bool) -> Value {
    let permission = permission
        .map(|p| trim(p).to_uppercase())
        .unwrap_or_default();
    let triage = ["ADMIN", "MAINTAIN", "WRITE", "TRIAGE"].contains(&permission.as_str());
    // Triage may close and reopen an issue it may not edit.
    let set_state = match issue.viewer_can_set_status.filter(|_| statuses) {
        Some(may) => may,
        None if issue.row.state == "CLOSED" => issue.viewer_can_reopen,
        None => issue.viewer_can_close,
    };
    json!({
        "setState": set_state,
        "comment": true,
        "edit": issue.viewer_can_update,
        "labels": triage,
        "assignees": triage,
    })
}

#[async_trait]
impl IssueTracker for GitHubIssues {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            create: true,
            edit: true,
            comment: true,
            labels: true,
            assignees: true,
            reactions: true,
            templates: true,
            linked_pull_requests: true,
            events: true,
            search: true,
            internal_comments: false,
        }
    }

    async fn viewer(&self, _cwd: &str, host: &str) -> Result<String, TrackerError> {
        let context = Context::new(host, "getViewer");
        let asked = query!("IssueViewer", "issue_viewer");
        let data: Viewed = self.ask(&context, asked, json!({})).await?;
        Ok(data.viewer.login)
    }

    async fn list(&self, query: ListQuery<'_>) -> Result<Page, TrackerError> {
        repository(query.at.scope)?;
        let context = Context::new(query.at.host, "listIssues");
        let mut variables = Map::new();
        variables.insert("q".into(), json!(search_query(&query)));
        if let Some(cursor) = query.cursor {
            variables.insert("cursor".into(), json!(cursor));
        }
        variables.insert("rows".into(), json!(query.limit.clamp(1, 100)));
        let variables = Value::Object(variables);
        let mut data = None;
        if asks_statuses(query.at.host) {
            let asked = query!("IssueSearchWithStatus", "issue_search_with_status");
            match self.graphql(&context, asked, variables.clone()).await {
                Ok(found) => data = Some(found),
                Err(error) if statuses_refused(&error) => {}
                Err(error) => return Err(failure(error)),
            }
        }
        let data = match data {
            Some(data) => data,
            None => {
                let asked = query!("IssueSearch", "issue_search");
                let found = self.graphql(&context, asked, variables).await;
                found.map_err(failure)?
            }
        };
        let searched: Searched = read(data, context.operation)?;
        let search = searched.search;
        let mut items = Vec::new();
        for node in search.nodes.into_iter().flatten().flatten() {
            if node["__typename"] == "Issue" {
                let found: Found = read(node, context.operation)?;
                items.push(shape::found(found));
            }
        }
        let next = search.page_info.end_cursor;
        Ok(Page {
            items,
            next_cursor: next.filter(|_| search.page_info.has_next_page),
        })
    }

    async fn link(&self, at: At<'_>) -> Option<Result<Value, TrackerError>> {
        Some(self.title(at).await)
    }

    fn reads_summaries(&self) -> bool {
        true
    }

    async fn summaries(
        &self,
        at: Scope<'_>,
        keys: &[&str],
    ) -> Result<Vec<Map<String, Value>>, TrackerError> {
        self.read_summaries(at, keys).await
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let target = target(at)?;
        let context = Context::new(at.host, "getIssue");
        let (data, with_statuses) = self.detail_data(&context, &target).await?;
        let viewer = data.viewer.login;
        let viewer = shape::trimmed(&viewer);
        let repository = data.repository.ok_or_else(not_found)?;
        let permission = repository.viewer_permission;
        let statuses: Vec<Status> = match with_statuses {
            true => all(repository.planning_statuses),
            false => Vec::new(),
        };
        let mut issue = repository.issue.ok_or_else(not_found)?;
        if !with_statuses {
            issue.status = None;
            issue.viewer_can_set_status = None;
        }
        let permissions = viewer_permissions(permission.as_deref(), &issue, !statuses.is_empty());
        let (more_labels, more_assignees, mut links) =
            self.collections(&context, &target, &mut issue).await?;

        let comment_count = issue.comments.total_count;
        let first_assignees = std::mem::take(&mut issue.assignees.nodes);
        let first_assignees: Vec<Actor> = first_assignees.into_iter().flatten().flatten().collect();
        let first_labels = issue.labels.take().map(replies::Paged::into_vec);
        let mut summary = shape::summary(
            &issue.row,
            issue.status.as_ref(),
            &first_assignees,
            &first_labels.unwrap_or_default(),
            comment_count,
        );
        // Later pages are handed on as GitHub answered them.
        if let Some(Value::Array(labels)) = summary.get_mut("labels") {
            let more = more_labels.into_iter();
            labels.extend(more.map(|l| json!({ "name": l.name, "color": l.color })));
        }
        if let Some(Value::Array(assignees)) = summary.get_mut("assignees") {
            let more = more_assignees
                .into_iter()
                .map(|a| json!({ "login": a.login, "name": a.name, "avatarUrl": a.avatar_url }));
            assignees.extend(more);
        }

        let states = if statuses.is_empty() {
            shape::states()
        } else {
            statuses.iter().map(shape::planning_state).collect()
        };
        let reaction_groups = issue.reaction_groups.unwrap_or_default();
        let events = shape::events(issue.timeline_items.into_vec(), &mut links);
        let (comments, cursor) = shape::comments(issue.comments, viewer);
        let rest = [
            ("viewerPermissions", permissions),
            ("states", json!(states)),
            ("viewer", json!(viewer)),
            ("body", json!(issue.body)),
            (
                "reactions",
                json!(talia_pull_requests::reactions(&reaction_groups, viewer)),
            ),
            ("comments", json!(comments)),
            ("commentsCursor", json!(cursor)),
            ("events", json!(events)),
            ("linkedPullRequests", json!(links.into_vec())),
        ];
        let rest = rest
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let target = target(at)?;
        let context = Context::new(at.host, "getComments");
        let mut variables = target.variables();
        variables["cursor"] = json!(cursor);
        let asked = query!("IssueComments", "issue_comments");
        let data: CommentsData = self.ask(&context, asked, variables).await?;
        let issue = data.repository.and_then(|r| r.issue);
        let issue = issue.ok_or_else(not_found)?;
        let viewer = data.viewer.login;
        let (comments, next) = shape::comments(issue.comments, Some(&viewer));
        Ok(json!({ "comments": comments, "nextCursor": next }))
    }

    async fn templates(&self, at: Scope<'_>) -> Result<Value, TrackerError> {
        let Repository { owner, name } = repository(at.scope)?;
        let context = Context::new(at.host, "listTemplates");
        let variables = json!({ "owner": owner, "name": name });
        let asked = query!("IssueTemplates", "issue_templates");
        let data: TemplatesData = self.ask(&context, asked, variables).await?;
        templates::read(data.repository.ok_or_else(not_found)?)
    }

    async fn candidates(&self, at: Scope<'_>, _: Option<&str>) -> Result<Value, TrackerError> {
        let Repository { owner, name } = repository(at.scope)?;
        let context = Context::new(at.host, "listCandidates").interactive(true);
        let variables = json!({ "owner": owner, "name": name });
        let asked = query!("IssueCandidates", "issue_candidates");
        let data: CandidatesData = self.ask(&context, asked, variables).await?;
        let repository = data.repository.ok_or_else(not_found)?;
        Ok(shape::candidates(
            repository.labels,
            repository.assignable_users,
        ))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let Repository { owner, name } = repository(issue.at.scope)?;
        let context = Context::new(issue.at.host, "create").interactive(true);
        let body = json!({
            "title": issue.title,
            "body": issue.body,
            "labels": issue.labels,
            "assignees": issue.assignees,
        });
        let path = format!("repos/{owner}/{name}/issues");
        let answer = self.rest(&context, Method::POST, path, body).await?;
        let answer: Option<Value> = serde_json::from_str(&answer).ok();
        let number = answer.as_ref().and_then(|a| a["number"].as_i64());
        let url = answer.as_ref().and_then(|a| a["html_url"].as_str());
        let url = url.and_then(shape::trimmed);
        let (Some(number), Some(url)) = (number, url) else {
            return Err(TrackerError::failed(
                "GitHub returned an unreadable create response.",
            ));
        };
        Ok(json!({
            "key": number.to_string(),
            "displayKey": format!("#{number}"),
            "url": url,
        }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let context = Context::new(at.host, "comment").interactive(true);
        let (target, _) = self.verified(&context, at).await?;
        let path = format!("{}/comments", target.path());
        let body = json!({ "body": body });
        self.rest(&context, Method::POST, path, body).await?;
        Ok(())
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        let context = Context::new(at.host, "update").interactive(true);
        let (target, _) = self.verified(&context, at).await?;
        let mut body = Map::new();
        if let Some(title) = changes.title {
            body.insert("title".into(), json!(title));
        }
        if let Some(text) = changes.body {
            body.insert("body".into(), json!(text));
        }
        if let Some(labels) = changes.labels {
            body.insert("labels".into(), json!(labels));
        }
        if let Some(assignees) = changes.assignees {
            body.insert("assignees".into(), json!(assignees));
        }
        let answer = self
            .rest(&context, Method::PATCH, target.path(), Value::Object(body))
            .await?;
        // Without triage access GitHub drops labels and assignees and still
        // answers with success.
        let Some(applied) = applied(&answer) else {
            return Ok(());
        };
        let differs = |wanted: Option<&[String]>, applied: &[String]| {
            wanted.is_some_and(|wanted| !same_names(wanted, applied))
        };
        if differs(changes.labels, &applied.0) || differs(changes.assignees, &applied.1) {
            return Err(TrackerError::failed(
                "GitHub did not apply the labels or assignees. Changing them needs triage access to the repository.",
            ));
        }
        Ok(())
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let context = Context::new(at.host, "setState").interactive(true);
        let (target, node) = self.verified(&context, at).await?;
        let statuses = self.statuses(&context, &target).await?;
        let status = statuses.iter().find(|status| status.name == state);
        // Closing as a duplicate through a status needs the original issue,
        // which nothing here names; over REST GitHub picks the status itself.
        if let Some(status) = status.filter(|s| s.category.key != "duplicate") {
            let variables = json!({ "issueId": node.id, "statusId": status.id });
            let asked = query!("SetIssueStatus", "set_issue_status");
            self.graphql(&context, asked, variables)
                .await
                .map_err(failure)?;
            return Ok(());
        }
        if status.is_none() && !statuses.is_empty() {
            return Err(TrackerError::failed(format!(
                "This repository has no \"{state}\" issue status."
            )));
        }
        let wanted = match status {
            Some(status) => {
                let (category, reason) = shape::planned(status);
                Some((category, reason))
            }
            None => shape::STATES
                .iter()
                .find(|(_, name, _)| *name == state)
                .map(|&(category, _, reason)| (category, reason.map(str::to_owned))),
        };
        let Some((category, reason)) = wanted else {
            return Err(TrackerError::failed(format!(
                "A GitHub issue has no \"{state}\" state."
            )));
        };
        let reason = reason.map(|reason| reason.replacen('-', "_", 1));
        // GitHub ignores `state_reason` unless the state changes, and would
        // answer with success.
        if let Some(reason) = &reason {
            let now = node.state_reason.as_deref().map(str::to_lowercase);
            if node.state == "CLOSED" && now.as_ref() != Some(reason) {
                return Err(TrackerError::failed(
                    "GitHub cannot change why a closed issue was closed. Reopen it, then close it again.",
                ));
            }
        }
        let mut body = Map::new();
        body.insert("state".into(), json!(category));
        if let Some(reason) = reason {
            body.insert("state_reason".into(), json!(reason));
        }
        self.rest(&context, Method::PATCH, target.path(), Value::Object(body))
            .await?;
        Ok(())
    }

    async fn react(
        &self,
        at: At<'_>,
        subject: Option<&str>,
        content: IssueReactionContent,
        reacted: bool,
    ) -> Result<(), TrackerError> {
        let context = Context::new(at.host, "setReaction").interactive(true);
        let subject = match subject {
            None => self.verified(&context, at).await?.1.id,
            // Node ids are global: the comment is proven to be this issue's
            // before anything is written.
            Some(comment) => {
                let target = target(at)?;
                let mut variables = target.variables();
                variables["commentId"] = json!(comment);
                let asked = query!("IssueCommentScope", "issue_comment_scope");
                let data: CommentScope = self.ask(&context, asked, variables).await?;
                let expected: Option<Id> = data.repository.and_then(|r| r.issue);
                let found = data.node.filter(|node| node.kind == "IssueComment");
                let found = found.and_then(|node| node.issue);
                match (expected, found) {
                    (Some(expected), Some(found)) if expected.id == found.id => comment.to_owned(),
                    _ => {
                        return Err(TrackerError::failed(
                            "The comment does not belong to the selected issue.",
                        ));
                    }
                }
            }
        };
        let content = content.as_str().replace('-', "_").to_uppercase();
        let variables = json!({ "subjectId": subject, "content": content });
        let asked = if reacted {
            query!("AddReaction", "add_reaction")
        } else {
            query!("RemoveReaction", "remove_reaction")
        };
        self.graphql(&context, asked, variables)
            .await
            .map_err(failure)?;
        Ok(())
    }
}

impl GitHubIssues {
    /// The repository's issue statuses; none on a host without them.
    async fn statuses(
        &self,
        context: &Context<'_>,
        target: &Target<'_>,
    ) -> Result<Vec<Status>, TrackerError> {
        if !asks_statuses(context.host) {
            return Ok(Vec::new());
        }
        let asked = query!("IssueStatuses", "issue_statuses");
        let data = match self.graphql(context, asked, target.variables()).await {
            Ok(data) => data,
            Err(error) if statuses_refused(&error) => return Ok(Vec::new()),
            Err(error) => return Err(failure(error)),
        };
        let data: StatusesData = read(data, context.operation)?;
        let repository: Option<StatusesRepository> = data.repository;
        Ok(all(repository.and_then(|r| r.planning_statuses)))
    }
}

/// The labels and assignees a REST answer reports, lower case.
fn applied(answer: &str) -> Option<(Vec<String>, Vec<String>)> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let name = |value: &Value| Some(trim(value.as_str()?).to_lowercase());
    let labels = answer["labels"]
        .as_array()?
        .iter()
        .map(|label| name(label).or_else(|| name(&label["name"])))
        .collect::<Option<_>>()?;
    let assignees = answer["assignees"]
        .as_array()?
        .iter()
        .map(|assignee| name(&assignee["login"]))
        .collect::<Option<_>>()?;
    Some((labels, assignees))
}

/// Compared as sets: GitHub applies a name asked for twice once.
fn same_names(wanted: &[String], applied: &[String]) -> bool {
    let wanted: HashSet<String> = wanted.iter().map(|n| trim(n).to_lowercase()).collect();
    let held: HashSet<&String> = applied.iter().collect();
    wanted.len() == held.len() && wanted.iter().all(|name| applied.contains(name))
}
