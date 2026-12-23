//! TanStack Source's issues over its REST API
//! (`TanStackSourceIssueTracker.ts`). Source keeps no update or close time,
//! lists no collaborators, and takes labels and assignees on routes of their
//! own.

use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value, json};
use talia_contracts_rpc::{IssueCommentAudience, IssueInvolvement, IssueReactionContent};
use talia_prims::DateTimeUtc;
use talia_prims::js::{encode_uri_component, trim};
use talia_pull_requests::Api;
use url::form_urlencoded;

use super::Forge;
use talia_pull_requests::tanstack_listing::{Listing, Place, Read, Row};
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

const MAX_PAGES: usize = 5;
const STATES: [(&str, &str); 2] = [("open", "Open"), ("closed", "Closed")];

pub(super) struct TanStack(pub Arc<Api>);

/// A field that must be there and may be `null`.
fn nullable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(deserializer)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Assignee {
    Login(String),
    Named { username: String },
}

impl Assignee {
    fn login(&self) -> &str {
        match self {
            Self::Login(login) | Self::Named { username: login } => login,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issue {
    number: i64,
    title: String,
    state: String,
    #[serde(deserialize_with = "nullable")]
    author: Option<String>,
    labels: Option<Vec<String>>,
    assignees: Option<Vec<Assignee>>,
    comments: Option<i64>,
    created_at: f64,
    moderation: Option<String>,
}

fn visible(moderation: Option<&String>) -> bool {
    moderation.is_none_or(|moderation| moderation == "visible")
}

impl Row for Issue {
    fn place(&self) -> Place {
        (self.created_at as i64, self.number)
    }
}

#[derive(Deserialize)]
struct Rows {
    items: Vec<Issue>,
    #[serde(deserialize_with = "nullable")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    id: Option<i64>,
    comment: Option<String>,
    event: Option<String>,
    author: Option<String>,
    actor: Option<String>,
    at: Number,
    moderation: Option<String>,
}

impl Entry {
    fn at(&self) -> i64 {
        self.at.as_f64().unwrap_or_default() as i64
    }
}

#[derive(Deserialize)]
struct Fix {
    number: i64,
    title: String,
    state: String,
}

#[derive(Deserialize)]
struct Detail {
    #[serde(flatten)]
    issue: Issue,
    kind: Option<String>,
    #[serde(deserialize_with = "nullable")]
    body: Option<String>,
    locked: Option<bool>,
    timeline: Vec<Entry>,
    #[serde(deserialize_with = "nullable")]
    next: Option<String>,
    #[serde(rename = "fixedBy")]
    fixed_by: Option<Vec<Fix>>,
}

#[derive(Deserialize)]
struct Created {
    number: i64,
}

#[derive(Deserialize)]
struct Label {
    name: String,
    #[serde(deserialize_with = "nullable")]
    color: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct User {
    username: String,
}

/// `owner/name` from the API's spelling or either web spelling of the owner,
/// `.git` dropped.
fn repository(path: &str) -> Option<String> {
    let path = trim(path).trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = without_owner_mark(path).split_once('/')?;
    let segment = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    (segment(owner) && segment(name)).then(|| format!("{owner}/{name}"))
}

fn without_owner_mark(repository: &str) -> &str {
    if let Some(rest) = repository.strip_prefix('@') {
        return rest;
    }
    match repository.get(..3) {
        Some(mark) if mark.eq_ignore_ascii_case("%40") => &repository[3..],
        _ => repository,
    }
}

fn iso(millis: i64) -> String {
    let time = DateTimeUtc::from_millis(millis);
    time.map(DateTimeUtc::format_iso).unwrap_or_default()
}

fn actor(login: Option<&str>, host: &str) -> Option<Value> {
    let login = login.filter(|login| !trim(login).is_empty())?;
    let avatar = format!(
        "https://{host}/avatars/{}",
        encode_uri_component(login).unwrap_or_default()
    );
    Some(match login.ends_with("[bot]") {
        true => json!({ "isBot": true, "login": login, "name": null, "avatarUrl": avatar }),
        false => json!({ "login": login, "name": null, "avatarUrl": avatar }),
    })
}

fn issue_url(at: Scope<'_>, number: impl std::fmt::Display) -> String {
    format!("https://{}/@{}/issues/{number}", at.host, at.scope)
}

fn state(closed: bool) -> Value {
    let (category, name) = STATES[usize::from(closed)];
    json!({ "category": category, "name": name })
}

/// `key` is the number it is listed or was asked for by.
fn summary(issue: &Issue, key: &str, at: Scope<'_>, updated: i64) -> Map<String, Value> {
    let title = trim(&issue.title);
    let title = match title.is_empty() {
        true => format!("#{key}"),
        false => title.to_owned(),
    };
    let created = issue.created_at as i64;
    let assignees: Vec<Value> = issue
        .assignees
        .iter()
        .flatten()
        .filter_map(|assignee| actor(Some(assignee.login()), at.host))
        .collect();
    let labels: Vec<Value> = issue
        .labels
        .iter()
        .flatten()
        .map(|name| json!({ "name": name, "color": null }))
        .collect();
    super::entries([
        ("key", json!(key)),
        ("displayKey", json!(format!("#{key}"))),
        ("title", json!(title)),
        ("url", json!(issue_url(at, key))),
        ("author", json!(actor(issue.author.as_deref(), at.host))),
        ("state", state(issue.state == "closed")),
        ("createdAt", json!(iso(created))),
        ("updatedAt", json!(iso(updated.max(created)))),
        // Source reports no close time.
        ("closedAt", Value::Null),
        ("assignees", json!(assignees)),
        ("labels", json!(labels)),
        ("commentCount", json!(issue.comments.unwrap_or(0))),
    ])
}

/// The issue is there and something after it failed: who reads the error must
/// not file it again.
fn filed(key: &str, what: &str, error: TrackerError) -> TrackerError {
    // These two would be shown without the text.
    let reason = match error.reason {
        Reason::MissingTool | Reason::Unauthenticated => Reason::Failed,
        reason => reason,
    };
    TrackerError {
        reason,
        detail: format!(
            "#{key} was filed, but its {what} were not set: {}",
            error.shown()
        ),
        retry_at: error.retry_at,
    }
}

/// The comments and events of one page of a timeline.
fn conversation(detail: &Detail, at: At<'_>) -> (Vec<Value>, Vec<Value>) {
    let (mut comments, mut events) = (Vec::new(), Vec::new());
    let scope = Scope {
        cwd: at.cwd,
        host: at.host,
        scope: at.scope,
    };
    for (index, entry) in detail.timeline.iter().enumerate() {
        if !visible(entry.moderation.as_ref()) {
            continue;
        }
        if let Some(event) = &entry.event {
            let kind = match event.as_str() {
                "closed" | "reopened" | "labeled" | "unlabeled" | "assigned" | "unassigned"
                | "renamed" => event.as_str(),
                "linked_from" | "referenced" => "referenced",
                _ => continue,
            };
            events.push(json!({
                "id": format!("{}:{}:{index}", at.key, entry.at),
                "kind": kind,
                "actor": actor(entry.actor.as_deref(), at.host),
                "createdAt": iso(entry.at()),
                "detail": null,
            }));
            continue;
        }
        let Some(id) = entry.id else { continue };
        comments.push(json!({
            "id": id.to_string(),
            "author": actor(entry.author.as_deref(), at.host),
            "body": entry.comment.as_deref().unwrap_or_default(),
            "createdAt": iso(entry.at()),
            "url": format!("{}#comment-{id}", issue_url(scope, at.key)),
        }));
    }
    (comments, events)
}

impl TanStack {
    /// `/repos/owner/name`.
    fn base(at: Scope<'_>) -> Result<String, TrackerError> {
        let repository =
            repository(at.scope).filter(|_| Forge::TanStackSource.host(at.host).is_some());
        let repository = repository.ok_or_else(|| {
            TrackerError::failed("TanStack Source issues live in owner/name repositories.")
        })?;
        Ok(format!("/repos/{repository}"))
    }

    /// The key becomes a part of the request's path, so it is checked here.
    fn issue_path(at: At<'_>) -> Result<String, TrackerError> {
        let key = at.key;
        if key.starts_with('0') || key.is_empty() || !key.bytes().all(|b| b.is_ascii_digit()) {
            return Err(TrackerError::failed(
                "TanStack Source issue keys are numbers.",
            ));
        }
        let base = Self::base(Scope {
            cwd: at.cwd,
            host: at.host,
            scope: at.scope,
        })?;
        Ok(format!("{base}/issues/{key}"))
    }

    async fn send(
        &self,
        host: &str,
        method: &'static str,
        path: &str,
        body: Option<Value>,
    ) -> Result<String, TrackerError> {
        let forge = Forge::TanStackSource;
        let body = body.as_ref();
        Ok(self.0.request(forge, host, method, path, body).await?)
    }

    async fn read<T: DeserializeOwned>(
        &self,
        host: &str,
        method: &'static str,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, TrackerError> {
        let text = self.send(host, method, path, body).await?;
        serde_json::from_str(&text)
            .map_err(|_| TrackerError::failed("TanStack Source returned an unreadable response."))
    }

    async fn get<T: DeserializeOwned>(&self, host: &str, path: &str) -> Result<T, TrackerError> {
        self.read(host, "GET", path, None).await
    }
}

#[async_trait]
impl IssueTracker for TanStack {
    fn kind(&self) -> &'static str {
        "tanstack-source"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            create: true,
            edit: true,
            comment: true,
            labels: true,
            assignees: true,
            // Source documents no route for reactions.
            reactions: false,
            templates: false,
            linked_pull_requests: true,
            events: true,
            search: true,
            internal_comments: false,
        }
    }

    async fn viewer(&self, _cwd: &str, host: &str) -> Result<String, TrackerError> {
        Ok(self.get::<User>(host, "/user").await?.username)
    }

    async fn list(&self, asked: ListQuery<'_>) -> Result<Page, TrackerError> {
        let path = Self::base(asked.at)?;
        let mut params: Vec<(&str, &str)> = Vec::new();
        let text = asked.query.map(trim).unwrap_or_default();
        if !text.is_empty() {
            params.push(("query", text));
        }
        // Source narrows by one label; the rest are matched below.
        let labels = asked.labels;
        if let Some(label) = labels.first() {
            params.push(("label", label));
        }
        match asked.assignee {
            Some(assignee) => params.push(("assignee", assignee)),
            None if asked.involvement == IssueInvolvement::Assigned => {
                params.push(("assignee", "@me"));
            }
            None => {}
        }
        match asked.involvement {
            IssueInvolvement::Authored => params.push(("author", "@me")),
            IssueInvolvement::Mentioned => params.push(("mention", "@me")),
            _ => {}
        }
        let viewer = asked.viewer.unwrap_or_default().to_lowercase();
        let states: &[&'static str] = match asked.state.as_str() {
            "open" => &["open"],
            "closed" => &["closed"],
            _ => &["open", "closed"],
        };
        // Being assigned is checked on the rows when another assignee narrows.
        let also_mine = asked.involvement == IssueInvolvement::Assigned && asked.assignee.is_some();
        let host = asked.at.host;
        let listing = Listing {
            states,
            cursor: asked.cursor,
            limit: usize::try_from(asked.limit.max(1)).unwrap_or(usize::MAX),
            max_pages: MAX_PAGES,
        };
        let (path, params) = (&path, &params);
        let merged = listing
            .read(
                |state, page| async move {
                    // The serializer cannot be held across the read.
                    let path = {
                        let mut query = form_urlencoded::Serializer::new(String::new());
                        query.extend_pairs(params).append_pair("state", state);
                        if let Some(page) = &page {
                            query.append_pair("cursor", page);
                        }
                        format!("{path}/issues?{}", query.finish())
                    };
                    let rows: Rows = self.get(host, &path).await?;
                    Ok::<_, TrackerError>(Read {
                        items: rows.items,
                        next: rows.next,
                    })
                },
                |issue: &Issue| {
                    let carried = issue.labels.as_deref().unwrap_or_default();
                    visible(issue.moderation.as_ref())
                        && labels.iter().skip(1).all(|name| carried.contains(name))
                        && (!also_mine
                            || issue
                                .assignees
                                .iter()
                                .flatten()
                                .any(|assignee| assignee.login().to_lowercase() == viewer))
                },
            )
            .await?;
        Ok(Page {
            items: merged
                .items
                .iter()
                .map(|issue| {
                    let key = issue.number.to_string();
                    summary(issue, &key, asked.at, issue.created_at as i64)
                })
                .collect(),
            next_cursor: merged.next,
        })
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let path = Self::issue_path(at)?;
        let (detail, viewer) = tokio::join!(
            self.get::<Detail>(at.host, &path),
            self.viewer(at.cwd, at.host),
        );
        let detail = detail?;
        let viewer = viewer.ok();
        if detail.kind.as_deref() == Some("pull") {
            return Err(TrackerError::failed(format!(
                "#{} is a pull request, not an issue.",
                at.key
            )));
        }
        let (comments, events) = conversation(&detail, at);
        let latest = detail.timeline.iter().map(Entry::at).max().unwrap_or(0);
        let scope = Scope {
            cwd: at.cwd,
            host: at.host,
            scope: at.scope,
        };
        // A moved issue is answered under the address that was asked: its new
        // number would name another issue of this repository.
        let mut summary = summary(&detail.issue, at.key, scope, latest);
        let count = detail.issue.comments.unwrap_or(comments.len() as i64);
        summary.insert("commentCount".into(), json!(count));
        let repository = without_owner_mark(at.scope);
        let repository = match repository.len().checked_sub(".private".len()) {
            Some(cut)
                if repository
                    .get(cut..)
                    .is_some_and(|end| end.eq_ignore_ascii_case(".private")) =>
            {
                &repository[..cut]
            }
            _ => repository,
        };
        let linked: Vec<Value> = detail
            .fixed_by
            .iter()
            .flatten()
            .map(|pull| {
                let number = pull.number;
                let title = trim(&pull.title);
                json!({
                    "repository": at.scope,
                    "number": number,
                    "title": match title.is_empty() {
                        true => format!("#{number}"),
                        false => title.to_owned(),
                    },
                    "url": format!("https://{}/@{repository}/pull/{number}", at.host),
                    "state": match pull.state.as_str() {
                        "merged" => "merged",
                        "closed" => "closed",
                        _ => "open",
                    },
                    "isDraft": false,
                    "closesIssue": true,
                })
            })
            .collect();
        let signed_in = viewer.is_some();
        // In the order upstream's schema writes them.
        let rest = super::entries([
            (
                "viewerPermissions",
                json!({
                    "setState": signed_in,
                    "comment": signed_in && detail.locked != Some(true),
                    "edit": signed_in,
                    "labels": signed_in,
                    "assignees": signed_in,
                }),
            ),
            ("states", json!([state(false), state(true)])),
            ("viewer", json!(viewer)),
            ("body", json!(detail.body.as_deref().unwrap_or_default())),
            ("comments", json!(comments)),
            ("commentsCursor", json!(detail.next)),
            ("events", json!(events)),
            ("linkedPullRequests", json!(linked)),
        ]);
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let path = Self::issue_path(at)?;
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("cursor", cursor)
            .finish();
        let detail: Detail = self.get(at.host, &format!("{path}?{query}")).await?;
        let (comments, _) = conversation(&detail, at);
        Ok(json!({ "comments": comments, "nextCursor": detail.next }))
    }

    async fn templates(&self, _at: Scope<'_>) -> Result<Value, TrackerError> {
        Err(TrackerError::failed(
            "TanStack Source has no issue templates.",
        ))
    }

    async fn candidates(&self, at: Scope<'_>, _query: Option<&str>) -> Result<Value, TrackerError> {
        let path = format!("{}/labels", Self::base(at)?);
        let (labels, viewer) = tokio::join!(
            self.get::<Vec<Label>>(at.host, &path),
            self.viewer(at.cwd, at.host),
        );
        let labels: Vec<Value> = labels?
            .iter()
            .map(|label| {
                json!({
                    "name": label.name,
                    "color": label.color,
                    "description": label.description,
                })
            })
            .collect();
        // Source lists no collaborators, so only the viewer is offered.
        let own = viewer.ok().and_then(|viewer| actor(Some(&viewer), at.host));
        let assignees: Vec<Value> = own
            .into_iter()
            .map(|mut actor| {
                actor["id"] = actor["login"].clone();
                actor
            })
            .collect();
        Ok(json!({ "labels": labels, "assignees": assignees, "truncated": true }))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let path = Self::base(issue.at)?;
        let host = issue.at.host;
        let mut body = json!({ "title": issue.title });
        if !trim(issue.body).is_empty() {
            body["body"] = json!(issue.body);
        }
        let made: Created = self
            .read(host, "POST", &format!("{path}/issues"), Some(body))
            .await?;
        let key = made.number.to_string();
        // Labels and assignees have routes of their own.
        if !issue.labels.is_empty() {
            let path = format!("{path}/issues/{key}/labels");
            let body = json!({ "labels": issue.labels });
            let what = match issue.assignees.is_empty() {
                true => "labels",
                false => "labels and assignees",
            };
            let sent = self.send(host, "PUT", &path, Some(body)).await;
            sent.map_err(|error| filed(&key, what, error))?;
        }
        if !issue.assignees.is_empty() {
            let path = format!("{path}/issues/{key}/assignees");
            let body = json!({ "assignees": issue.assignees });
            let sent = self.send(host, "PUT", &path, Some(body)).await;
            sent.map_err(|error| filed(&key, "assignees", error))?;
        }
        Ok(json!({
            "key": key,
            "displayKey": format!("#{key}"),
            "url": issue_url(issue.at, &key),
        }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let path = format!("{}/comments", Self::issue_path(at)?);
        let body = json!({ "body": body });
        self.send(at.host, "POST", &path, Some(body)).await?;
        Ok(())
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        let path = Self::issue_path(at)?;
        if changes.title.is_some() || changes.body.is_some() {
            let mut body = Map::new();
            if let Some(title) = changes.title {
                body.insert("title".into(), json!(title));
            }
            if let Some(text) = changes.body {
                body.insert("body".into(), json!(text));
            }
            self.send(at.host, "PATCH", &path, Some(Value::Object(body)))
                .await?;
        }
        if let Some(labels) = changes.labels {
            let body = json!({ "labels": labels });
            self.send(at.host, "PUT", &format!("{path}/labels"), Some(body))
                .await?;
        }
        if let Some(assignees) = changes.assignees {
            let body = json!({ "assignees": assignees });
            self.send(at.host, "PUT", &format!("{path}/assignees"), Some(body))
                .await?;
        }
        Ok(())
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let mut states = STATES.iter();
        let Some((category, _)) = states.find(|(_, name)| *name == state) else {
            let detail = format!("TanStack Source issues have no \"{state}\" state.");
            return Err(TrackerError::failed(detail));
        };
        let path = Self::issue_path(at)?;
        let body = json!({ "state": category });
        self.send(at.host, "PATCH", &path, Some(body)).await?;
        Ok(())
    }

    async fn react(
        &self,
        _at: At<'_>,
        _subject: Option<&str>,
        _content: IssueReactionContent,
        _reacted: bool,
    ) -> Result<(), TrackerError> {
        Err(TrackerError::failed("TanStack Source has no reactions."))
    }
}
