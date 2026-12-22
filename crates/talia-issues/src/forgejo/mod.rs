//! Forgejo's and Gitea's issues (`ForgejoIssueTracker.ts`), asked with the
//! accounts their pull requests are asked with (`talia_pull_requests`).
//! Forgejo pages by number and announces a further page in a header, so a
//! listing's cursor is a page number. Comments are not paged by the server;
//! their cursor names the oldest one shown.

mod shape;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use indexmap::{IndexMap, IndexSet};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueReactionContent,
};
use talia_prims::js::{encode_uri_component, trim};
use talia_prims::{Clock, DateTimeUtc};
use talia_pull_requests::{ForgejoCli, ForgejoError, ForgejoReply, ForgejoTarget};
use tokio::sync::Semaphore;
use url::form_urlencoded;

use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

/// Forgejo's own ceiling on a page, which a server may lower.
const PAGE_SIZE: usize = 50;
/// How many pages of a listing with no cursor of its own are read.
const MAX_PAGES: u64 = 10;
/// The largest number that is one in JavaScript.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
/// How many comments' reactions are read at once.
const CONCURRENCY: usize = 4;

/// The tracker of the projects whose repository is on a Forgejo or Gitea.
#[must_use]
pub fn forgejo_issues(
    env: HashMap<String, String>,
    clock: Arc<dyn Clock>,
) -> Arc<dyn IssueTracker> {
    Arc::new(Forgejo(ForgejoCli::new(env, clock)))
}

struct Forgejo(ForgejoCli);

fn refused(error: &ForgejoError) -> TrackerError {
    let reason = match error {
        ForgejoError::Missing | ForgejoError::WrongCli(_) => Reason::MissingTool,
        ForgejoError::SignedOut | ForgejoError::Unauthenticated(_) | ForgejoError::NoLogin => {
            Reason::Unauthenticated
        }
        ForgejoError::RateLimited => Reason::RateLimited,
        ForgejoError::NotFound => Reason::NotFound,
        _ => Reason::Failed,
    };
    TrackerError {
        reason,
        detail: error.to_string(),
        retry_at: None,
    }
}

fn unreadable() -> TrackerError {
    TrackerError::failed("Forgejo returned an invalid response.")
}

fn not_found() -> TrackerError {
    TrackerError {
        reason: Reason::NotFound,
        detail: "Forgejo could not find the requested issue.".into(),
        retry_at: None,
    }
}

fn foreign_cursor() -> TrackerError {
    TrackerError::failed("The cursor was not one Forgejo handed out.")
}

fn encoded(text: &str) -> String {
    encode_uri_component(text).unwrap_or_default()
}

/// Decimal digits without a sign or leading zero.
fn positive(text: &str) -> Option<i64> {
    let digits = text.bytes().all(|b| b.is_ascii_digit()) && !text.starts_with('0');
    digits
        .then(|| text.parse().ok())
        .flatten()
        .filter(|&number| number > 0 && number <= MAX_SAFE_INTEGER)
}

/// Where a listing goes on: a page, the rows before it, and the issues of that
/// page already handed out.
#[derive(Debug, PartialEq, Eq)]
struct Cursor {
    page: u64,
    seen: usize,
    emitted: IndexSet<String>,
}

fn issues_cursor(cursor: Option<&str>) -> Option<Cursor> {
    let Some(cursor) = cursor else {
        return Some(Cursor {
            page: 1,
            seen: 0,
            emitted: IndexSet::new(),
        });
    };
    let mut parts = cursor.split(':');
    let page = parts.next()?;
    let seen = parts.next();
    let keys = parts.next();
    let digits = |text: &str, most: usize| {
        (1..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
    };
    if parts.next().is_some() || !digits(page, 7) || page.starts_with('0') {
        return None;
    }
    let page: u64 = page.parse().ok()?;
    let seen = match seen {
        Some(seen) => digits(seen, 9).then(|| seen.parse().ok()).flatten()?,
        None => (page as usize - 1) * PAGE_SIZE,
    };
    let mut emitted = IndexSet::new();
    for key in keys.into_iter().flat_map(|keys| keys.split(',')) {
        let fits = digits(key, 15) && !key.starts_with('0');
        if !fits || !emitted.insert(key.to_owned()) || emitted.len() >= PAGE_SIZE {
            return None;
        }
    }
    Some(Cursor {
        page,
        seen,
        emitted,
    })
}

/// A comment's place in the server's order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CommentKey {
    at: i64,
    id: i64,
}

/// `<epoch ms>.<id>` of the oldest comment a page showed.
fn comments_cursor(cursor: &str) -> Option<CommentKey> {
    let (at, id) = cursor.split_once('.')?;
    let digits = at.strip_prefix('-').unwrap_or(at);
    let at = match digits {
        "0" if digits == at => 0,
        _ => positive(digits).filter(|_| digits.len() <= 16)? * if digits == at { 1 } else { -1 },
    };
    let id = positive(id).filter(|_| id.len() <= 16)?;
    Some(CommentKey { at, id })
}

fn comment_key(comment: &shape::Comment) -> CommentKey {
    CommentKey {
        at: DateTimeUtc::parse(&comment.created_at).map_or(0, DateTimeUtc::millis),
        id: comment.id,
    }
}

/// One project's repository as an account reaches it.
struct Session<'a> {
    cli: &'a ForgejoCli,
    cwd: &'a str,
    target: ForgejoTarget,
    scope: &'a str,
}

impl Session<'_> {
    /// `repos/owner/name`, and what follows.
    fn repo(&self, rest: &str) -> String {
        format!("{}{rest}", self.target.repository)
    }

    async fn ask(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<ForgejoReply, ForgejoError> {
        self.cli
            .api(self.cwd, &self.target, method, path, body)
            .await
    }

    async fn write(&self, method: &str, path: &str, body: Value) -> Result<(), TrackerError> {
        let sent = self.ask(method, path, Some(&body)).await;
        sent.map(|_| ()).map_err(|error| refused(&error))
    }

    async fn read<T: DeserializeOwned>(&self, path: &str) -> Result<T, TrackerError> {
        let reply = self.ask("GET", path, None).await;
        let reply = reply.map_err(|error| refused(&error))?;
        serde_json::from_str(&reply.body).map_err(|_| unreadable())
    }

    /// A listing the server answers whole; `null` is an empty one.
    async fn array<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, TrackerError> {
        let rows: Option<Vec<T>> = self.read(path).await?;
        Ok(rows.unwrap_or_default())
    }

    /// One page of a listing, and the number of the one that follows it.
    /// `assume_more` is for an endpoint that says nothing of further pages.
    async fn page_of<T: DeserializeOwned>(
        &self,
        path: &str,
        page: u64,
        seen: usize,
        assume_more: bool,
    ) -> Result<(Vec<T>, Option<u64>), ForgejoError> {
        let join = if path.contains('?') { '&' } else { '?' };
        let path = format!("{path}{join}limit={PAGE_SIZE}&page={page}");
        let reply = self.ask("GET", &path, None).await?;
        let rows: Option<Vec<T>> = serde_json::from_str(&reply.body).map_err(|_| {
            ForgejoError::Failed("Forgejo returned an invalid response.".to_owned())
        })?;
        let rows = rows.unwrap_or_default();
        let more = !rows.is_empty()
            && reply.next.unwrap_or_else(|| {
                assume_more
                    || match reply.total {
                        Some(total) => ((seen + rows.len()) as u64) < total,
                        None => rows.len() >= PAGE_SIZE,
                    }
            });
        Ok((rows, more.then_some(page + 1)))
    }

    async fn page<T: DeserializeOwned>(
        &self,
        path: &str,
        page: u64,
        seen: usize,
    ) -> Result<(Vec<T>, Option<u64>), TrackerError> {
        let read = self.page_of(path, page, seen, false).await;
        read.map_err(|error| refused(&error))
    }

    /// The labels of the organization that owns the repository. A person
    /// answers 404 and a token without the scope 403: it has none then.
    async fn org_labels(
        &self,
        page: u64,
        seen: usize,
    ) -> Result<(Vec<shape::Label>, Option<u64>), TrackerError> {
        let owner = self.scope.split('/').rev().nth(1).unwrap_or_default();
        let path = format!("orgs/{}/labels", encoded(owner));
        match self.page_of(&path, page, seen, false).await {
            Err(ForgejoError::NotFound | ForgejoError::Forbidden(_)) => Ok((Vec::new(), None)),
            read => read.map_err(|error| refused(&error)),
        }
    }

    async fn viewer(&self) -> Result<String, TrackerError> {
        let user: shape::User = self.read("user").await?;
        Ok(user.login)
    }

    async fn repository(&self) -> Result<shape::Repository, TrackerError> {
        self.read(&self.repo("")).await
    }

    async fn issue(&self, path: &str) -> Result<shape::Issue, TrackerError> {
        let issue: shape::Issue = self.read(path).await?;
        // The issues API answers for a pull request's number too.
        match issue.is_pull_request() {
            true => Err(not_found()),
            false => Ok(issue),
        }
    }

    /// Every entry of an issue's timeline, up to `MAX_PAGES`. A null stands
    /// for an event the server cannot render.
    async fn timeline(&self, path: &str) -> Result<Vec<shape::Entry>, TrackerError> {
        let path = format!("{path}/timeline");
        let mut entries = Vec::new();
        let mut page = 1;
        while page <= MAX_PAGES {
            // The timeline sends no `link`, and counts the page alone.
            let read = self.page_of::<Option<shape::Entry>>(&path, page, 0, true);
            let (rows, next) = read.await.map_err(|error| refused(&error))?;
            entries.extend(rows.into_iter().flatten());
            match next {
                Some(next) => page = next,
                None => break,
            }
        }
        Ok(entries)
    }

    /// The newest comments, or the ones before a comment already shown.
    async fn comments(
        &self,
        path: &str,
        before: Option<CommentKey>,
        viewer: &str,
    ) -> Result<(Vec<Map<String, Value>>, Option<String>), TrackerError> {
        let mut rows: Vec<shape::Comment> = self.array(&format!("{path}/comments")).await?;
        if let Some(before) = before {
            match rows.iter().position(|row| row.id == before.id) {
                // The server's order; times are compared only once the comment
                // the cursor names is gone.
                Some(at) => rows.truncate(at),
                None => rows.retain(|row| comment_key(row) < before),
            }
        }
        let older = rows.len().saturating_sub(PAGE_SIZE);
        let selected = &rows[older..];
        let next = selected.first().filter(|_| older > 0).map(|oldest| {
            let key = comment_key(oldest);
            format!("{}.{}", key.at, key.id)
        });
        let reads = selected.iter().map(|comment| {
            let path = self.repo(&format!("/issues/comments/{}/reactions", comment.id));
            async move {
                let given: Vec<shape::Reaction> = self.array(&path).await?;
                let mut shown = shape::comment(comment);
                shown.insert("reactions".into(), json!(shape::reactions(&given, viewer)));
                Ok::<_, TrackerError>(shown)
            }
        });
        let reads: Vec<_> = reads.collect();
        let comments = stream::iter(reads)
            .buffered(CONCURRENCY)
            .try_collect()
            .await?;
        Ok((comments, next))
    }

    /// The pull requests the timeline shows citing the issue, each read once.
    async fn linked(&self, timeline: &[shape::Entry]) -> Result<Vec<Value>, TrackerError> {
        let mut cited = IndexSet::new();
        for (named, number) in timeline.iter().filter_map(shape::Entry::cited) {
            // The scope may have the server's mount path before the same name.
            let repository = match named {
                Some(named) if !self.scope.ends_with(&format!("/{named}")) => named,
                _ => self.scope,
            };
            cited.insert((repository.to_owned(), number));
        }
        let reads = cited.iter().map(|(repository, number)| async move {
            let base = match repository == self.scope {
                true => self.repo(""),
                false => {
                    let parts = repository.split('/');
                    // A name the server gave must not walk out of `repos/`.
                    if parts.clone().any(|part| matches!(part, "" | "." | "..")) {
                        return Ok(None);
                    }
                    let parts: Vec<String> = parts.map(encoded).collect();
                    format!("repos/{}", parts.join("/"))
                }
            };
            match self.read(&format!("{base}/pulls/{number}")).await {
                Ok(pull) => Ok(Some(shape::linked(repository, &pull))),
                Err(error) if error.reason == Reason::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        });
        let reads: Vec<_> = reads.collect();
        let linked: Vec<Option<Value>> = stream::iter(reads).buffered(2).try_collect().await?;
        Ok(linked.into_iter().flatten().collect())
    }

    /// The ids of these labels, the repository's own before the
    /// organization's. A name that is neither refuses the write.
    async fn label_ids(&self, names: &[String]) -> Result<Vec<i64>, TrackerError> {
        let wanted: IndexSet<&str> = names.iter().map(String::as_str).collect();
        let mut ids: IndexMap<String, i64> = IndexMap::new();
        let labels = self.repo("/labels");
        for organization in [false, true] {
            let (mut page, mut seen) = (1, 0);
            while ids.len() < wanted.len() && page <= MAX_PAGES {
                let (rows, next): (Vec<shape::Label>, _) = match organization {
                    true => self.org_labels(page, seen).await?,
                    false => self.page(&labels, page, seen).await?,
                };
                seen += rows.len();
                for label in rows {
                    if !wanted.contains(label.name.as_str()) {
                        continue;
                    }
                    match organization {
                        true => drop(ids.entry(label.name).or_insert(label.id)),
                        false => drop(ids.insert(label.name, label.id)),
                    }
                }
                match next {
                    Some(next) => page = next,
                    None => break,
                }
            }
        }
        if wanted.iter().any(|name| !ids.contains_key(*name)) {
            return Err(TrackerError::failed(
                "Forgejo found no label by one of the names given.",
            ));
        }
        Ok(ids.into_values().collect())
    }
}

impl Forgejo {
    async fn session<'a>(
        &'a self,
        cwd: &'a str,
        host: &str,
        scope: &'a str,
    ) -> Result<Session<'a>, TrackerError> {
        let target = self.0.target(cwd, host, scope).await;
        Ok(Session {
            cli: &self.0,
            cwd,
            target: target.map_err(|error| refused(&error))?,
            scope,
        })
    }

    async fn at<'a>(&'a self, at: Scope<'a>) -> Result<Session<'a>, TrackerError> {
        self.session(at.cwd, at.host, at.scope).await
    }

    /// The session of an issue, its number and its address in the API.
    async fn issue_at<'a>(
        &'a self,
        at: At<'a>,
    ) -> Result<(Session<'a>, i64, String), TrackerError> {
        let number = positive(at.key).ok_or_else(not_found)?;
        let session = self.session(at.cwd, at.host, at.scope).await?;
        let path = session.repo(&format!("/issues/{number}"));
        Ok((session, number, path))
    }
}

/// What the signed-in account may do with an issue.
fn permissions(repository: &shape::Repository, issue: &shape::Issue, viewer: &str) -> Value {
    let active = !repository.archived();
    let writes = repository.pushes();
    let edits = writes || issue.written_by(viewer);
    json!({
        "setState": active && edits,
        "comment": active && (!issue.is_locked() || writes),
        "edit": active && edits,
        "labels": active && writes,
        "assignees": active && writes,
    })
}

#[async_trait]
impl IssueTracker for Forgejo {
    fn kind(&self) -> &'static str {
        "forgejo"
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

    async fn viewer(&self, cwd: &str, host: &str) -> Result<String, TrackerError> {
        self.session(cwd, host, "").await?.viewer().await
    }

    async fn list(&self, asked: ListQuery<'_>) -> Result<Page, TrackerError> {
        let cursor = issues_cursor(asked.cursor).ok_or_else(foreign_cursor)?;
        let session = self.at(asked.at).await?;
        let labels = asked.labels;
        let joined = labels.join(",");
        let text = asked.query.map(trim).unwrap_or_default();
        let sort = match asked.sort {
            IssueListSort::Created => "latest",
            IssueListSort::Updated => "recentupdate",
        };
        let mut params = IndexMap::from([
            ("type", "issues"),
            ("state", asked.state.as_str()),
            ("sort", sort),
        ]);
        if !labels.is_empty() {
            params.insert("labels", &joined);
        }
        if !text.is_empty() {
            params.insert("q", text);
        }
        let viewer = asked.viewer.unwrap_or_default();
        let involvement = match asked.involvement {
            IssueInvolvement::Assigned => Some("assigned_by"),
            IssueInvolvement::Authored => Some("created_by"),
            IssueInvolvement::Mentioned => Some("mentioned_by"),
            IssueInvolvement::All => None,
        };
        if let Some(name) = involvement {
            params.insert(name, viewer);
        }
        if let Some(assignee) = asked.assignee {
            params.insert("assigned_by", assignee);
        }
        // `assigned_by` names one person, so the viewer's own are picked from
        // the rows beside a named assignee.
        let also_mine = (asked.involvement == IssueInvolvement::Assigned
            && asked.assignee.is_some())
        .then(|| viewer.to_lowercase());
        let params = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(&params)
            .finish();
        let path = session.repo(&format!("/issues?{params}"));
        let read = session.page_of::<shape::Issue>(&path, cursor.page, cursor.seen, false);
        let (rows, next) = match read.await {
            Ok(read) => read,
            // A repository whose issues live elsewhere answers 404 here.
            Err(ForgejoError::NotFound) => match session.repository().await {
                Ok(repository) if repository.issues_elsewhere() => (Vec::new(), None),
                _ => return Err(refused(&ForgejoError::NotFound)),
            },
            Err(error) => return Err(refused(&error)),
        };
        let matches: Vec<Map<String, Value>> = rows
            .iter()
            .filter(|issue| !issue.is_pull_request())
            .map(shape::summary)
            .filter(|issue| {
                let key = issue["key"].as_str().unwrap_or_default();
                let carried = |name: &String| {
                    let mut carried = issue["labels"].as_array().into_iter().flatten();
                    carried.any(|label| label["name"] == name.as_str())
                };
                // Forgejo matches any of the labels; all were asked.
                !cursor.emitted.contains(key)
                    && labels.iter().all(carried)
                    && also_mine.as_ref().is_none_or(|mine| {
                        let mut assignees = issue["assignees"].as_array().into_iter().flatten();
                        assignees.any(|actor| {
                            let login = actor["login"].as_str().unwrap_or_default();
                            login.to_lowercase() == *mine
                        })
                    })
            })
            .collect();
        let limit = (asked.limit as usize).clamp(1, PAGE_SIZE);
        if matches.len() > limit {
            let mut items = matches;
            items.truncate(limit);
            let mut emitted: IndexSet<String> = items
                .iter()
                .filter_map(|issue| issue["key"].as_str().map(str::to_owned))
                .collect();
            for row in &rows {
                let key = row.number.to_string();
                if cursor.emitted.contains(&key) {
                    emitted.insert(key);
                }
            }
            let keys: Vec<String> = emitted.into_iter().collect();
            let next = format!("{}:{}:{}", cursor.page, cursor.seen, keys.join(","));
            return Ok(Page {
                items,
                next_cursor: Some(next),
            });
        }
        let next_cursor = next.map(|next| format!("{next}:{}", cursor.seen + rows.len()));
        Ok(Page {
            items: matches,
            next_cursor,
        })
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let (session, _, path) = self.issue_at(at).await?;
        let reactions = format!("{path}/reactions");
        // Five reads, three at a time, in upstream's order.
        let turns = Semaphore::new(3);
        macro_rules! turn {
            ($read:expr) => {
                async {
                    let _turn = turns.acquire().await;
                    $read.await
                }
            };
        }
        let (issue, repository, viewer, timeline, reactions) = tokio::try_join!(
            turn!(session.issue(&path)),
            turn!(session.repository()),
            turn!(session.viewer()),
            turn!(session.timeline(&path)),
            turn!(session.array::<shape::Reaction>(&reactions)),
        )?;
        let (conversation, linked) = tokio::try_join!(
            session.comments(&path, None, &viewer),
            session.linked(&timeline),
        )?;
        let (comments, cursor) = conversation;
        let events: Vec<Value> = timeline.iter().filter_map(shape::event).collect();
        let rest = shape::entries([
            (
                "viewerPermissions",
                permissions(&repository, &issue, &viewer),
            ),
            ("states", shape::states()),
            ("viewer", json!(viewer)),
            ("body", json!(issue.body())),
            ("reactions", json!(shape::reactions(&reactions, &viewer))),
            ("comments", json!(comments)),
            ("commentsCursor", json!(cursor)),
            ("events", json!(events)),
            ("linkedPullRequests", json!(linked)),
        ]);
        Ok(IssueDetail {
            summary: shape::summary(&issue),
            rest,
        })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let before = comments_cursor(cursor).ok_or_else(foreign_cursor)?;
        let (session, _, path) = self.issue_at(at).await?;
        let viewer = session.viewer().await?;
        let (comments, next) = session.comments(&path, Some(before), &viewer).await?;
        Ok(json!({ "comments": comments, "nextCursor": next }))
    }

    async fn templates(&self, at: Scope<'_>) -> Result<Value, TrackerError> {
        let session = self.at(at).await?;
        let templates = session.repo("/issue_templates");
        let config = session.repo("/issue_config");
        let (templates, blank) =
            tokio::try_join!(session.array::<shape::Template>(&templates), async {
                // Without a config the blank issue stays.
                match session.read::<shape::Config>(&config).await {
                    Ok(config) => Ok(config.blank_issues_enabled != Some(false)),
                    Err(error) if matches!(error.reason, Reason::NotFound | Reason::Failed) => {
                        Ok(true)
                    }
                    Err(error) => Err(error),
                }
            },)?;
        let templates: Vec<Value> = templates.iter().filter_map(shape::template).collect();
        Ok(json!({ "templates": templates, "blankIssuesEnabled": blank }))
    }

    async fn candidates(&self, at: Scope<'_>, _query: Option<&str>) -> Result<Value, TrackerError> {
        let session = self.at(at).await?;
        let labels = session.repo("/labels");
        let assignees = session.repo("/assignees");
        let ((own, more), (organization, more_there), assignees) = tokio::try_join!(
            session.page::<shape::Label>(&labels, 1, 0),
            session.org_labels(1, 0),
            session.array::<shape::User>(&assignees),
        )?;
        let mut names = IndexSet::new();
        let labels: Vec<Value> = own
            .iter()
            .chain(&organization)
            .filter(|label| names.insert(label.name.as_str()))
            .map(shape::label_choice)
            .collect();
        let assignees: Vec<Value> = assignees
            .iter()
            .filter_map(shape::assignee_choice)
            .collect();
        let truncated = more.is_some() || more_there.is_some();
        Ok(json!({ "labels": labels, "assignees": assignees, "truncated": truncated }))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let session = self.at(issue.at).await?;
        let labels = session.label_ids(issue.labels).await?;
        let body = json!({
            "title": issue.title,
            "body": issue.body,
            "labels": labels,
            "assignees": issue.assignees,
        });
        let path = session.repo("/issues");
        let sent = session.ask("POST", &path, Some(&body)).await;
        let sent = sent.map_err(|error| refused(&error))?;
        let made: shape::Issue = serde_json::from_str(&sent.body).map_err(|_| unreadable())?;
        Ok(json!({
            "key": made.number.to_string(),
            "displayKey": format!("#{}", made.number),
            "url": made.html_url,
        }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let (session, _, path) = self.issue_at(at).await?;
        let path = format!("{path}/comments");
        session.write("POST", &path, json!({ "body": body })).await
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        let (session, _, path) = self.issue_at(at).await?;
        // Found before anything is written: an unknown label changes nothing.
        let labels = match changes.labels {
            Some(names) => Some(session.label_ids(names).await?),
            None => None,
        };
        let mut body = Map::new();
        if let Some(title) = changes.title {
            body.insert("title".into(), json!(title));
        }
        if let Some(text) = changes.body {
            body.insert("body".into(), json!(text));
        }
        if let Some(assignees) = changes.assignees {
            body.insert("assignees".into(), json!(assignees));
        }
        if !body.is_empty() {
            session.write("PATCH", &path, Value::Object(body)).await?;
        }
        if let Some(labels) = labels {
            let path = format!("{path}/labels");
            session
                .write("PUT", &path, json!({ "labels": labels }))
                .await?;
        }
        Ok(())
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let mut states = shape::STATES.iter();
        let Some((category, _)) = states.find(|(_, name)| *name == state) else {
            let detail = format!("A Forgejo issue has no \"{state}\" state.");
            return Err(TrackerError::failed(detail));
        };
        let (session, _, path) = self.issue_at(at).await?;
        session
            .write("PATCH", &path, json!({ "state": category }))
            .await
    }

    async fn react(
        &self,
        at: At<'_>,
        subject: Option<&str>,
        content: IssueReactionContent,
        reacted: bool,
    ) -> Result<(), TrackerError> {
        let (session, _, path) = self.issue_at(at).await?;
        let path = match subject {
            None => format!("{path}/reactions"),
            Some(id) => {
                let id = positive(id).ok_or_else(|| {
                    TrackerError::failed("The comment id names no Forgejo comment.")
                })?;
                session.repo(&format!("/issues/comments/{id}/reactions"))
            }
        };
        let method = if reacted { "POST" } else { "DELETE" };
        let body = json!({ "content": shape::reaction_name(content) });
        session.write(method, &path, body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_is_one_handed_out_or_refused() {
        let read = |cursor| issues_cursor(Some(cursor)).map(|c| (c.page, c.seen, c.emitted.len()));
        assert_eq!(read("2"), Some((2, 50, 0)));
        assert_eq!(read("2:30"), Some((2, 30, 0)));
        assert_eq!(read("1:0:7,9"), Some((1, 0, 2)));
        for bad in [
            "", "0", "01", "a", "1:", "1:2:", "1:2:0", "1:2:7,7", "1:2:3:4",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        let comment = |cursor| comments_cursor(cursor).map(|key| (key.at, key.id));
        assert_eq!(comment("0.5"), Some((0, 5)));
        assert_eq!(comment("-1000.5"), Some((-1000, 5)));
        for bad in ["5", "-0.5", "01.5", "1.0", "1.-5", ".5", "1."] {
            assert_eq!(comment(bad), None, "{bad}");
        }
    }
}
