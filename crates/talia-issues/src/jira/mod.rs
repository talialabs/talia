//! Jira Cloud as an issue tracker (`JiraIssueTracker.ts`). A scope is a
//! project key (`ENG`) and an issue key its own (`ENG-123`). A status is closed
//! when its category is Done. An issue moves only along the transitions its
//! workflow offers from where it stands, so those are the states a detail
//! lists.

mod adf;
mod api;
mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueListState, IssueReactionContent,
};
use talia_prims::js::{to_lower_case, to_upper_case, trim};
use talia_prims::{Clock, DateTimeUtc};

use crate::http::Http;
use crate::secrets::{Credential, Credentials};
use crate::standalone::{
    CredentialForm, Descriptor, Field, Probe, Refused, ScopeOption, StandaloneTracker,
};
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

use api::{Jira, KIND, Signed, User};

const DESCRIPTOR: Descriptor = Descriptor {
    tracker: KIND,
    display_name: "Jira",
    // Every Jira Cloud site; the one this server reads is part of the saved
    // credential.
    host: "atlassian.net",
    scope_noun: "project",
    credential: CredentialForm {
        label: "API token",
        help_url: Some("https://id.atlassian.com/manage-profile/security/api-tokens"),
        fields: &[
            Field {
                key: "site",
                label: "Site",
                placeholder: Some("yourteam.atlassian.net"),
            },
            Field {
                key: "email",
                label: "Account email",
                placeholder: Some("you@example.com"),
            },
        ],
    },
};

/// No reactions or development panel: Jira Cloud's public API serves neither.
const CAPABILITIES: Capabilities = Capabilities {
    create: true,
    edit: true,
    comment: true,
    labels: true,
    assignees: true,
    reactions: false,
    templates: false,
    linked_pull_requests: false,
    events: true,
    search: true,
    internal_comments: true,
};

const COMMENTS_PAGE: usize = 50;

/// Jira writes `+0000` where ISO 8601 has `+00:00`.
fn iso(value: &str) -> String {
    let bytes = value.as_bytes();
    let zoned = bytes.len() >= 5 && {
        let zone = &bytes[bytes.len() - 5..];
        matches!(zone[0], b'+' | b'-') && zone[1..].iter().all(u8::is_ascii_digit)
    };
    let spelled = if zoned {
        let (head, minutes) = value.split_at(value.len() - 2);
        format!("{head}:{minutes}")
    } else {
        value.to_owned()
    };
    DateTimeUtc::parse(&spelled).map_or_else(|| value.to_owned(), DateTimeUtc::format_iso)
}

fn is_closed(status: &api::Status) -> bool {
    status
        .status_category
        .as_ref()
        .is_some_and(|category| category.key == "done")
}

fn to_state(status: &api::Status) -> Value {
    let category = if is_closed(status) { "closed" } else { "open" };
    json!({ "category": category, "name": status.name })
}

/// The login is the display name, which is all Jira Cloud shows of a person;
/// the account id that filters and writes need is looked up from it here.
fn to_actor(user: &User) -> Map<String, Value> {
    let mut actor = Map::new();
    if user.account_type.as_deref() == Some("app") {
        actor.insert("isBot".into(), json!(true));
    }
    let shown = user.display_name.as_deref().map(trim);
    let login = shown
        .filter(|name| !name.is_empty())
        .unwrap_or(&user.account_id);
    actor.insert("login".into(), json!(login));
    actor.insert("name".into(), json!(user.display_name));
    let avatar = user.avatar_urls.as_ref().and_then(|urls| urls.get("48x48"));
    actor.insert("avatarUrl".into(), json!(avatar));
    actor
}

fn actor_of(user: Option<&User>) -> Value {
    user.map_or(Value::Null, |user| Value::Object(to_actor(user)))
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn to_summary(issue: &api::Issue, origin: &str, comments: usize) -> Map<String, Value> {
    let fields = &issue.fields;
    let closed = fields.resolutiondate.as_deref();
    let labels: Vec<Value> = fields
        .labels
        .iter()
        .flatten()
        .map(|name| json!({ "name": name, "color": null }))
        .collect();
    object(json!({
        "key": issue.key,
        "displayKey": issue.key,
        "title": fields.summary,
        "url": format!("{origin}/browse/{}", issue.key),
        "author": actor_of(fields.reporter.as_ref()),
        "state": to_state(&fields.status),
        "createdAt": iso(&fields.created),
        "updatedAt": iso(&fields.updated),
        "closedAt": closed.filter(|_| is_closed(&fields.status)).map(iso),
        "assignees": fields.assignee.iter().map(|user| actor_of(Some(user))).collect::<Vec<_>>(),
        "labels": labels,
        "commentCount": comments,
    }))
}

/// Where the issue stands and everywhere its workflow lets this account move
/// it, in board order.
fn to_states(issue: &api::Issue) -> Vec<Value> {
    let transitions = issue.transitions.as_deref().unwrap_or_default();
    if transitions.is_empty() {
        return Vec::new();
    }
    let mut by_name: IndexMap<&str, &api::Status> = IndexMap::new();
    let statuses = transitions.iter().map(|transition| &transition.to);
    for status in std::iter::once(&issue.fields.status).chain(statuses) {
        by_name.insert(&status.name, status);
    }
    let rank = |status: &api::Status| {
        let key = status.status_category.as_ref().map(|c| c.key.as_str());
        match key {
            Some("new") => 0,
            Some("done") => 2,
            _ => 1,
        }
    };
    let mut ordered: Vec<&api::Status> = by_name.into_values().collect();
    ordered.sort_by_key(|status| rank(status));
    ordered.into_iter().map(to_state).collect()
}

fn to_comment(comment: &api::Comment, issue_url: &str) -> Value {
    let mut entry = object(json!({
        "id": comment.id,
        "author": actor_of(comment.author.as_ref()),
        "body": adf::to_markdown(&comment.body),
        "createdAt": iso(&comment.created),
        "url": format!("{issue_url}?focusedCommentId={}", comment.id),
    }));
    if comment.jsd_public == Some(false) {
        entry.insert("internal".into(), json!(true));
    }
    Value::Object(entry)
}

/// Jira records a resolution beside the status change that closes or reopens
/// an issue.
fn to_events(histories: &[api::History]) -> Vec<Value> {
    let mut events = Vec::new();
    for entry in histories {
        let actor = actor_of(entry.author.as_ref());
        let created = iso(&entry.created);
        let mut add = |kind: &str, detail: Option<&str>, suffix: String| {
            let detail = detail.map(trim).filter(|detail| !detail.is_empty());
            events.push(json!({
                "id": format!("{}:{suffix}", entry.id),
                "kind": kind,
                "actor": actor,
                "createdAt": created,
                "detail": detail,
            }));
        };
        let resolution = entry.items.iter().find(|item| item.field == "resolution");
        for (index, item) in entry.items.iter().enumerate() {
            let (from, to) = (item.from_string.as_deref(), item.to.as_deref());
            match item.field.as_str() {
                "status" => {
                    let kind = match resolution {
                        None => "state-changed",
                        Some(resolution) if resolution.to.is_some() => "closed",
                        Some(_) => "reopened",
                    };
                    add(kind, to, format!("status{index}"));
                }
                "labels" => {
                    let words = |text: Option<&str>| {
                        let text = text.unwrap_or_default();
                        text.split(talia_prims::js::is_js_whitespace)
                            .filter(|word| !word.is_empty())
                            .map(ToOwned::to_owned)
                            .collect::<indexmap::IndexSet<_>>()
                    };
                    let (before, after) = (words(from), words(to));
                    for label in after.difference(&before) {
                        add("labeled", Some(label), format!("label+{label}"));
                    }
                    for label in before.difference(&after) {
                        add("unlabeled", Some(label), format!("label-{label}"));
                    }
                }
                "assignee" => {
                    if let Some(from) = from {
                        add("unassigned", Some(from), format!("unassigned{index}"));
                    }
                    if let Some(to) = to {
                        add("assigned", Some(to), format!("assigned{index}"));
                    }
                }
                "summary" => {
                    if let Some(to) = to {
                        add("renamed", Some(to), format!("summary{index}"));
                    }
                }
                _ => {}
            }
        }
    }
    events
}

/// A JQL string literal.
fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn same_text(a: Option<&str>, b: &str) -> bool {
    a.is_some_and(|a| to_lower_case(trim(a)) == to_lower_case(trim(b)))
}

fn matches_user(user: &User, named: &str) -> bool {
    user.account_id == named
        || same_text(user.display_name.as_deref(), named)
        || same_text(user.email_address.as_deref(), named)
}

fn not_found() -> TrackerError {
    TrackerError {
        reason: Reason::NotFound,
        detail: "Jira has no issue by that key, or this account cannot see it.".to_owned(),
        retry_at: None,
    }
}

fn project_key(scope: &str) -> String {
    to_upper_case(trim(scope))
}

fn issue_key(key: &str) -> Result<String, TrackerError> {
    let key = to_upper_case(trim(key));
    let shaped = key.split_once('-').is_some_and(|(project, number)| {
        project.starts_with(|c: char| c.is_ascii_uppercase())
            && project
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && number.starts_with(|c: char| ('1'..='9').contains(&c))
            && number.chars().all(|c| c.is_ascii_digit())
    });
    if shaped { Ok(key) } else { Err(not_found()) }
}

/// The key a write names, refused unless it is one of the bound project's.
fn project_issue_key(at: At<'_>) -> Result<String, TrackerError> {
    let key = issue_key(at.key)?;
    let project = project_key(at.scope);
    if !key.starts_with(&format!("{project}-")) {
        return Err(TrackerError::failed(format!(
            "{key} does not belong to Jira project {project}."
        )));
    }
    Ok(key)
}

fn label_names(labels: &[String]) -> Result<Vec<String>, TrackerError> {
    let names = labels.iter().map(|label| {
        let name = trim(label);
        if name.chars().any(talia_prims::js::is_js_whitespace) {
            return Err(TrackerError::failed(format!(
                "A Jira label has no spaces: \"{label}\"."
            )));
        }
        Ok(name.to_owned())
    });
    names.collect()
}

/// The account a client named by display name, email or id, among those the
/// project assigns.
async fn account_id(
    jira: &Signed<'_>,
    project: &str,
    assignees: &[String],
) -> Result<Option<String>, TrackerError> {
    let [first, rest @ ..] = assignees else {
        return Ok(None);
    };
    if !rest.is_empty() {
        return Err(TrackerError::failed(
            "A Jira issue has one assignee at most.",
        ));
    }
    let (users, _) = jira.assignable(project, None).await?;
    // Jira hides users after paging, so the pages read never prove someone is
    // missing.
    let mut found = users.into_iter().find(|user| matches_user(user, first));
    if found.is_none() {
        let mut named = jira.find_users(first).await?.into_iter();
        found = named.find(|user| matches_user(user, first));
        // A picker search past the pages read sends an account id, which user
        // search does not match.
        let id = !first
            .chars()
            .any(|c| c == '@' || talia_prims::js::is_js_whitespace(c));
        if found.is_none() && id {
            let (users, _) = jira.assignable(project, Some(("accountId", first))).await?;
            found = users.into_iter().find(|user| user.account_id == *first);
        }
    }
    match found {
        Some(user) => Ok(Some(user.account_id)),
        None => Err(TrackerError::failed(format!(
            "\"{first}\" cannot be assigned issues in this Jira project."
        ))),
    }
}

/// The calls of one account.
struct Account {
    jira: Arc<Jira>,
    account: Option<String>,
}

impl Account {
    async fn signed(&self) -> Result<Signed<'_>, TrackerError> {
        self.jira.stored(self.account.as_deref()).await
    }
}

#[async_trait]
impl IssueTracker for Account {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }

    async fn viewer(&self, _cwd: &str, _host: &str) -> Result<String, TrackerError> {
        let me = self.signed().await?.myself().await?;
        Ok(to_actor(&me)["login"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    async fn list(&self, query: ListQuery<'_>) -> Result<Page, TrackerError> {
        let jira = self.signed().await?;
        let project = project_key(query.at.scope);
        // The filter names a person as issues do; JQL is only exact about an
        // account id.
        let assignee = match query.assignee {
            None => None,
            Some(named) => {
                let found = jira.find_users(named).await?.into_iter();
                let mut found = found.filter(|u| same_text(u.display_name.as_deref(), named));
                Some(
                    found
                        .next()
                        .map_or_else(|| named.to_owned(), |user| user.account_id),
                )
            }
        };
        // `ENG-12`, `#12` or `12` also asks for that one issue of this project.
        let pattern = format!("(?i)^(?:{}-|#)?([1-9][0-9]*)$", regex::escape(&project));
        let pattern = Regex::new(&pattern).ok();
        let reference = query.query.and_then(|text| {
            let found = pattern.as_ref()?.captures(trim(text))?;
            Some(found.get(1)?.as_str().to_owned())
        });
        let jql = |with_reference: bool| {
            let mut clauses = vec![format!("project = {}", quoted(&project))];
            match query.state {
                IssueListState::All => {}
                IssueListState::Closed => clauses.push("statusCategory = Done".to_owned()),
                IssueListState::Open => clauses.push("statusCategory != Done".to_owned()),
            }
            let involved = match query.involvement {
                IssueInvolvement::Assigned => Some("assignee = currentUser()"),
                IssueInvolvement::Authored => Some("reporter = currentUser()"),
                // Jira cannot search for mentions of a person; watching is the
                // nearest it keeps.
                IssueInvolvement::Mentioned => Some("watcher = currentUser()"),
                IssueInvolvement::All => None,
            };
            clauses.extend(involved.map(ToOwned::to_owned));
            clauses.extend(
                assignee
                    .iter()
                    .map(|id| format!("assignee = {}", quoted(id))),
            );
            clauses.extend(
                query
                    .labels
                    .iter()
                    .map(|label| format!("labels = {}", quoted(label))),
            );
            if let Some(text) = query.query {
                clauses.push(match reference.as_ref().filter(|_| with_reference) {
                    Some(number) => format!(
                        "(text ~ {} OR key = {})",
                        quoted(text),
                        quoted(&format!("{project}-{number}"))
                    ),
                    None => format!("text ~ {}", quoted(text)),
                });
            }
            let order = match query.sort {
                IssueListSort::Created => "created",
                IssueListSort::Updated => "updated",
            };
            format!("{} ORDER BY {order} DESC", clauses.join(" AND "))
        };
        let page = match jira.search(&jql(true), query.limit, query.cursor).await {
            // Jira refuses the whole query over a key that names no issue.
            Err(error) if reference.is_some() && error.reason == Reason::Failed => {
                jira.search(&jql(false), query.limit, query.cursor).await?
            }
            page => page?,
        };
        let items = page.issues.iter();
        Ok(Page {
            items: items
                .map(|issue| to_summary(issue, &jira.origin, 0))
                .collect(),
            next_cursor: page.next_page_token,
        })
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let key = issue_key(at.key)?;
        let jira = self.signed().await?;
        const ASKED: [&str; 4] = [
            "TRANSITION_ISSUES",
            "ADD_COMMENTS",
            "EDIT_ISSUES",
            "ASSIGN_ISSUES",
        ];
        let (issue, page, allowed, me) = tokio::join!(
            jira.issue(&key),
            jira.comments(&key, 0, COMMENTS_PAGE),
            jira.permissions(&key, &ASKED),
            jira.myself(),
        );
        let (issue, page) = (issue?, page?);
        let allowed = allowed.unwrap_or_else(|_| vec![true; ASKED.len()]);
        let allowed = |at: usize| allowed.get(at).copied().unwrap_or(false);
        let summary = to_summary(&issue, &jira.origin, page.total);
        let url = format!("{}/browse/{}", jira.origin, issue.key);
        let mut rest = object(json!({
            "viewerPermissions": {
                "setState": allowed(0),
                "comment": allowed(1),
                "edit": allowed(2),
                "labels": allowed(2),
                "assignees": allowed(3),
            },
            "states": to_states(&issue),
            "viewer": me.ok().map(|me| to_actor(&me)["login"].clone()),
            "body": adf::to_markdown(&issue.fields.description),
            "comments": page.comments.iter().map(|c| to_comment(c, &url)).collect::<Vec<_>>(),
        }));
        let project = issue.fields.project.as_ref();
        let kind = project.and_then(|project| project.project_type_key.as_deref());
        if kind == Some("service_desk") {
            rest.insert("commentAudiences".into(), json!(true));
        }
        let read = page.comments.len();
        let cursor = (page.total > read).then(|| read.to_string());
        rest.insert("commentsCursor".into(), json!(cursor));
        let histories = issue.changelog.as_ref().map(|c| c.histories.as_slice());
        rest.insert(
            "events".into(),
            json!(to_events(histories.unwrap_or_default())),
        );
        rest.insert("linkedPullRequests".into(), json!([]));
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let key = issue_key(at.key)?;
        let digits = !cursor.is_empty() && cursor.bytes().all(|b| b.is_ascii_digit());
        let start = if digits {
            cursor.parse().unwrap_or(0)
        } else {
            0
        };
        let jira = self.signed().await?;
        let page = jira.comments(&key, start, COMMENTS_PAGE).await?;
        let read = start.saturating_add(page.comments.len());
        let url = format!("{}/browse/{key}", jira.origin);
        let comments: Vec<Value> = page.comments.iter().map(|c| to_comment(c, &url)).collect();
        let more = !comments.is_empty() && read < page.total;
        Ok(json!({ "comments": comments, "nextCursor": more.then(|| read.to_string()) }))
    }

    async fn templates(&self, _at: Scope<'_>) -> Result<Value, TrackerError> {
        Err(TrackerError::failed("Jira has no issue templates."))
    }

    async fn candidates(&self, at: Scope<'_>, query: Option<&str>) -> Result<Value, TrackerError> {
        let jira = self.signed().await?;
        let project = project_key(at.scope);
        // A person search does not need the label catalogue.
        let labels = async {
            match query {
                None => jira.labels().await,
                Some(_) => Ok((Vec::new(), false)),
            }
        };
        let filter = query.map(|query| ("query", query));
        let ((labels, more_labels), (people, more_people)) =
            tokio::try_join!(labels, jira.assignable(&project, filter))?;
        let labels: Vec<Value> = labels
            .iter()
            .filter(|name| !trim(name).is_empty())
            .map(|name| json!({ "name": name, "color": null, "description": null }))
            .collect();
        let assignees: Vec<Value> = people
            .iter()
            .map(|user| {
                let mut actor = to_actor(user);
                actor.insert("id".into(), json!(user.account_id));
                Value::Object(actor)
            })
            .collect();
        // Jira filters each assignable page after reading it, so no page shows
        // the list ended.
        Ok(json!({
            "labels": labels,
            "assignees": assignees,
            "assigneeSearch": true,
            "truncated": more_labels || more_people,
        }))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let jira = self.signed().await?;
        let project = project_key(issue.at.scope);
        let types = jira.issue_types(&project).await?;
        let labels = label_names(issue.labels)?;
        let assignee = account_id(&jira, &project, issue.assignees).await?;
        // Jira files nothing without a type; a Task is the one nearly every
        // project has.
        let mut named = types.iter().filter(|kind| kind.name == "Task");
        let kind = named
            .next()
            .or_else(|| types.iter().find(|kind| kind.subtask != Some(true)));
        let Some(kind) = kind else {
            return Err(TrackerError::failed(format!(
                "Jira project {project} has no issue type this account can create."
            )));
        };
        let mut fields = json!({
            "project": { "key": project },
            "issuetype": { "id": kind.id },
            "summary": issue.title,
        });
        if !trim(issue.body).is_empty() {
            fields["description"] = adf::from_markdown(issue.body);
        }
        if !labels.is_empty() {
            fields["labels"] = json!(labels);
        }
        if let Some(assignee) = assignee {
            fields["assignee"] = json!({ "accountId": assignee });
        }
        let key = jira.create(fields).await?;
        let url = format!("{}/browse/{key}", jira.origin);
        Ok(json!({ "key": key, "displayKey": key, "url": url }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let key = project_issue_key(at)?;
        let jira = self.signed().await?;
        jira.comment(&key, adf::from_markdown(body), audience).await
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        let key = project_issue_key(at)?;
        let jira = self.signed().await?;
        if changes.body.is_some() {
            let current = jira.issue(&key).await?;
            if adf::has_unwritable(&current.fields.description) {
                return Err(TrackerError::failed(
                    "This description holds formatting Markdown cannot keep, such as \
                     attachments, mentions, panels or colored text. Edit it in Jira.",
                ));
            }
        }
        let mut fields = Map::new();
        if let Some(title) = changes.title {
            fields.insert("summary".into(), json!(title));
        }
        if let Some(body) = changes.body {
            fields.insert("description".into(), adf::from_markdown(body));
        }
        if let Some(labels) = changes.labels {
            fields.insert("labels".into(), json!(label_names(labels)?));
        }
        if let Some(assignees) = changes.assignees {
            let id = account_id(&jira, &project_key(at.scope), assignees).await?;
            let assignee = id.map(|id| json!({ "accountId": id }));
            fields.insert("assignee".into(), json!(assignee));
        }
        jira.update(&key, Value::Object(fields)).await
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let key = project_issue_key(at)?;
        let jira = self.signed().await?;
        let issue = jira.issue(&key).await?;
        if issue.fields.status.name == state {
            return Ok(());
        }
        let transitions = issue.transitions.unwrap_or_default();
        // A move's own name picks one of several that reach the same status
        // (Resolve, Cancel).
        let named = transitions.iter().find(|t| t.name == state);
        let reaching: Vec<_> = transitions.iter().filter(|t| t.to.name == state).collect();
        if named.is_none() && reaching.len() > 1 {
            let moves: Vec<String> = reaching.iter().map(|t| format!("\"{}\"", t.name)).collect();
            return Err(TrackerError::failed(format!(
                "Several moves reach \"{state}\": {}. Name the move to make.",
                moves.join(", ")
            )));
        }
        let Some(wanted) = named.or_else(|| reaching.first().copied()) else {
            return Err(TrackerError::failed(format!(
                "This issue's workflow has no move to \"{state}\" from \"{}\".",
                issue.fields.status.name
            )));
        };
        jira.transition(&key, &wanted.id).await
    }

    async fn react(
        &self,
        _at: At<'_>,
        _subject: Option<&str>,
        _content: IssueReactionContent,
        _reacted: bool,
    ) -> Result<(), TrackerError> {
        Err(TrackerError::failed("Jira serves no reactions."))
    }
}

/// Jira as Settings connects it.
pub(crate) struct JiraTracker(Arc<Jira>);

impl JiraTracker {
    pub(crate) fn new(
        http: Arc<dyn Http>,
        credentials: Credentials,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self(Arc::new(Jira {
            http,
            credentials,
            clock,
        }))
    }
}

#[async_trait]
impl StandaloneTracker for JiraTracker {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    async fn probe(&self, credential: &Credential) -> Result<Probe, Refused> {
        let refused = |operation| move |error| Refused { operation, error };
        let jira = self
            .0
            .signed(credential.clone())
            .map_err(refused("myself"))?;
        let (me, projects) = tokio::try_join!(
            async { jira.myself().await.map_err(refused("myself")) },
            async { jira.projects().await.map_err(refused("projects")) },
        )?;
        let shown = [&me.display_name, &me.email_address];
        let mut shown = shown.into_iter().flatten().map(|name| trim(name));
        let account = shown.find(|name| !name.is_empty());
        let site = credential.fields.get("site").map_or("", String::as_str);
        let workspace = api::site_url(site).and_then(|url| url.host_str().map(ToOwned::to_owned));
        let scopes = projects
            .into_iter()
            .filter(|project| !trim(&project.key).is_empty() && !trim(&project.name).is_empty())
            .map(|project| ScopeOption {
                key: project.key,
                name: project.name,
            });
        Ok(Probe {
            account: account.unwrap_or(&me.account_id).to_owned(),
            workspace,
            scopes: scopes.collect(),
        })
    }

    fn for_account(&self, account: Option<&str>) -> Arc<dyn IssueTracker> {
        Arc::new(Account {
            jira: Arc::clone(&self.0),
            account: account.map(ToOwned::to_owned),
        })
    }
}
