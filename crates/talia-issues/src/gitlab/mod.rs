//! GitLab's issues over `glab api` (`GitLabIssueTracker.ts`). GitLab pages by
//! offset, so a cursor is a page number. Notes, label and state events, linked
//! merge requests and awards are endpoints of their own, joined into the detail.

mod api;
mod shape;

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueListState, IssueReactionContent,
};
use talia_prims::collate::locale_compare;
use talia_prims::js::{encode_uri_component, trim};
use tokio::sync::Semaphore;

use crate::cli::Tools;
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

use api::{Glab, Request, unreadable};
use shape::Unreadable;

const PAGE_SIZE: u64 = 100;
/// How many pages the timeline reads from each paged source.
const MAX_ACTIVITY_PAGES: usize = 20;
/// How many templates of a project are read, each a request of its own.
const TEMPLATE_LIMIT: usize = 20;
/// A list of issues carries their descriptions even when only summaries are
/// kept.
const SUMMARIES_MAX_BYTES: usize = 8_000_000;
/// The largest number that is one in JavaScript.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const CONCURRENCY: usize = 4;

const AWARD_QUERY: &str = include_str!("awards.graphql");

/// The tracker of the projects whose repository is on a GitLab.
pub(crate) fn gitlab_issues(tools: Arc<dyn Tools>) -> Arc<dyn IssueTracker> {
    Arc::new(GitLab(tools))
}

struct GitLab(Arc<dyn Tools>);

fn encoded(text: &str) -> String {
    encode_uri_component(text).unwrap_or_default()
}

/// The REST API addresses a project by its encoded full path.
fn project(scope: &str) -> String {
    format!("projects/{}", encoded(trim(scope)))
}

fn query(params: &[(&str, &str)]) -> String {
    let params = params.iter();
    let params = params.map(|(key, value)| format!("{key}={}", encoded(value)));
    params.collect::<Vec<_>>().join("&")
}

fn paged(path: &str, page: u64) -> String {
    let (size, page) = (PAGE_SIZE.to_string(), page.to_string());
    format!("{path}?{}", query(&[("per_page", &size), ("page", &page)]))
}

/// A positive integer written without a sign or leading zero.
fn positive(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|b| b.is_ascii_digit()) && !text.starts_with('0');
    digits
        .then(|| text.parse().ok())
        .flatten()
        .filter(|&number| number <= MAX_SAFE_INTEGER)
}

/// A page number this tracker handed out.
fn page_number(cursor: &str) -> Option<u64> {
    (cursor.len() <= 7).then(|| positive(cursor)).flatten()
}

/// A comments cursor: the next page of notes and, after a colon, where the
/// awards of that page start.
fn comments_cursor(cursor: &str) -> Option<(u64, Option<&str>)> {
    let (page, awards) = match cursor.split_once(':') {
        Some((page, awards)) => (page, Some(awards)),
        None => (cursor, None),
    };
    let fits = |text: &str| {
        let units = text.encode_utf16().count();
        (1..=512).contains(&units) && !text.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
    };
    let page = page_number(page)?;
    awards.is_none_or(fits).then_some((page, awards))
}

fn next_cursor(notes: Option<u64>, awards: Option<&str>) -> Option<String> {
    let notes = notes?;
    Some(match awards {
        Some(awards) => format!("{notes}:{awards}"),
        None => notes.to_string(),
    })
}

/// What `glab api --include` says of the next page: nothing without headers,
/// `Some(None)` on the last one.
fn split_paged(raw: &str) -> (&str, Option<Option<u64>>) {
    if !raw.starts_with("HTTP/") {
        return (raw, None);
    }
    let end = ["\n\r\n", "\n\n"].iter().filter_map(|blank| {
        let at = raw.find(blank)?;
        Some((at, at + blank.len()))
    });
    let (headers, body) = match end.min() {
        Some((at, after)) => (&raw[..at], &raw[after..]),
        None => (raw, ""),
    };
    let next = headers.lines().find_map(|line| {
        let name = line.get(..12)?;
        if !name.eq_ignore_ascii_case("x-next-page:") {
            return None;
        }
        let value = line[12..].trim_matches([' ', '\t', '\r']);
        match value {
            "" => Some(None),
            _ => page_number(value).map(Some),
        }
    });
    (body, next)
}

fn not_found() -> TrackerError {
    TrackerError {
        reason: Reason::NotFound,
        detail: "GitLab could not find the requested issue.".into(),
        retry_at: None,
    }
}

/// An issue's number and its address in the API.
fn issue_path(at: At<'_>) -> Result<(u64, String), TrackerError> {
    let number = positive(at.key).ok_or_else(not_found)?;
    Ok((number, format!("{}/issues/{number}", project(at.scope))))
}

/// One page of an issue's notes.
struct NotesPage {
    comments: Vec<Map<String, Value>>,
    events: Vec<Value>,
    next: Option<u64>,
}

impl Glab<'_> {
    /// The signed-in account; every comparison needs its name.
    async fn viewer(&self, operation: &str) -> Result<String, TrackerError> {
        let login = self.read(operation, Request::get("user"), shape::viewer);
        login.await?.ok_or_else(|| {
            TrackerError::failed("GitLab returned no username for the signed-in account.")
        })
    }

    /// The comments of a page, newest page first, or its system events.
    async fn notes(
        &self,
        operation: &str,
        path: &str,
        page: u64,
        activity: bool,
    ) -> Result<NotesPage, TrackerError> {
        let (size, number) = (PAGE_SIZE.to_string(), page.to_string());
        let (sort, filter) = match activity {
            true => ("asc", "only_activity"),
            false => ("desc", "only_comments"),
        };
        let params = query(&[
            ("per_page", &size),
            ("page", &number),
            ("order_by", "created_at"),
            ("sort", sort),
            ("activity_filter", filter),
        ]);
        let path = format!("{path}/notes?{params}");
        let decode = |raw: &str| {
            let (body, next) = split_paged(raw);
            let notes = shape::notes(body)?;
            let next = next.unwrap_or_else(|| (notes.raw_count >= PAGE_SIZE).then_some(page + 1));
            let mut comments = notes.comments;
            comments.reverse();
            Ok(NotesPage {
                comments,
                events: notes.events,
                next,
            })
        };
        self.read(operation, Request::paged(&path), decode).await
    }

    /// Every system note, wherever it falls among the comments.
    async fn activity(&self, path: &str) -> Result<Vec<Value>, TrackerError> {
        let mut events = Vec::new();
        let mut page = 1;
        for _ in 0..MAX_ACTIVITY_PAGES {
            let notes = self.notes("getIssue", path, page, true).await?;
            events.extend(notes.events);
            let Some(next) = notes.next else {
                break;
            };
            page = next;
        }
        Ok(events)
    }

    async fn events(
        &self,
        path: &str,
        decode: impl Fn(&str) -> Result<shape::Events, Unreadable>,
    ) -> Result<Vec<Value>, TrackerError> {
        let mut events = Vec::new();
        let mut page = 1;
        for _ in 0..MAX_ACTIVITY_PAGES {
            let address = paged(path, page);
            let read = |raw: &str| {
                let (body, next) = split_paged(raw);
                let found = decode(body)?;
                let next =
                    next.unwrap_or_else(|| (found.raw_count >= PAGE_SIZE).then_some(page + 1));
                Ok((found.events, next))
            };
            let (found, next) = self
                .read("getIssue", Request::paged(&address), read)
                .await?;
            events.extend(found);
            match next {
                Some(next) if next > page => page = next,
                _ => break,
            }
        }
        Ok(events)
    }

    /// The awards of a page of comments; `None` where the request fails, as on
    /// a GitLab before 16.1, whose comments then show without reactions.
    async fn comment_awards(
        &self,
        operation: &str,
        scope: &str,
        number: u64,
        cursor: Option<&str>,
    ) -> Result<Option<shape::AwardPage>, TrackerError> {
        let body = json!({
            "query": AWARD_QUERY,
            "variables": {
                "fullPath": trim(scope),
                "iid": number.to_string(),
                "cursor": cursor,
            },
        });
        let request = Request::send("POST", "graphql", Some(body));
        match self.read(operation, request, shape::award_page).await {
            Ok(page) => Ok(Some(page)),
            Err(error) if error.reason == Reason::Failed => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn linked(
        &self,
        path: &str,
        endpoint: &str,
        closes: bool,
    ) -> Result<Vec<shape::Linked>, TrackerError> {
        let address = paged(&format!("{path}/{endpoint}"), 1);
        let decode = |raw: &str| shape::linked(raw, closes);
        self.read("getIssue", Request::get(&address), decode).await
    }

    /// GitLab writes assignees by number; a person the issue already has is
    /// named by username and looked up.
    async fn assignee_ids(
        &self,
        operation: &str,
        assignees: &[String],
    ) -> Result<Vec<u64>, TrackerError> {
        let mut ids = Vec::new();
        for assignee in assignees {
            if let Some(id) = positive(assignee) {
                ids.push(id);
                continue;
            }
            let path = format!("users?{}", query(&[("username", assignee)]));
            let found = self.read(operation, Request::get(&path), shape::user_ids);
            let first = found.await?.first().copied();
            let id = first.and_then(|id| u64::try_from(id).ok());
            ids.push(id.ok_or_else(|| {
                TrackerError::failed(format!("GitLab has no user named {assignee}."))
            })?);
        }
        Ok(ids)
    }

    async fn write(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<(), TrackerError> {
        self.run(Request::send(method, path, body)).await?;
        Ok(())
    }
}

/// Comments with the reactions of their notes.
fn with_reactions(
    comments: Vec<Map<String, Value>>,
    awards: Option<&shape::AwardPage>,
) -> Vec<Value> {
    let comments = comments.into_iter().map(|mut comment| {
        let id = comment
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let found = awards.and_then(|awards| awards.by_note.get(id));
        comment.insert(
            "reactions".into(),
            json!(found.cloned().unwrap_or_default()),
        );
        Value::Object(comment)
    });
    comments.collect()
}

impl GitLab {
    fn glab<'a>(&'a self, cwd: &'a str, host: &'a str) -> Glab<'a> {
        Glab {
            tools: &self.0,
            cwd,
            host,
        }
    }
}

#[async_trait]
impl IssueTracker for GitLab {
    fn kind(&self) -> &'static str {
        "gitlab"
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
        self.glab(cwd, host).viewer("getViewer").await
    }

    async fn list(&self, asked: ListQuery<'_>) -> Result<Page, TrackerError> {
        let page = match asked.cursor {
            None => Some(1),
            Some(cursor) => page_number(cursor),
        };
        let page =
            page.ok_or_else(|| TrackerError::failed("The cursor was not one GitLab handed out."))?;
        let per_page = asked.limit.clamp(1, PAGE_SIZE);
        let text = asked.query.map(trim).unwrap_or_default();
        let viewer = asked.viewer.unwrap_or_default();
        // A named assignee takes the one assignee parameter GitLab reads, so
        // the viewer's own are then picked from the rows.
        let also_mine = (asked.involvement == IssueInvolvement::Assigned
            && asked.assignee.is_some())
        .then(|| viewer.to_lowercase());
        let state = match asked.state {
            IssueListState::Open => "opened",
            other => other.as_str(),
        };
        let labels = asked.labels.join(",");
        let order = match asked.sort {
            IssueListSort::Created => "created_at",
            IssueListSort::Updated => "updated_at",
        };
        let (size, number) = (per_page.to_string(), page.to_string());
        let mut params = vec![("state", state)];
        match asked.involvement {
            IssueInvolvement::Authored => params.push(("author_username", viewer)),
            IssueInvolvement::Assigned if asked.assignee.is_none() => {
                params.push(("assignee_username", viewer));
            }
            _ => {}
        }
        if !text.is_empty() {
            params.push(("search", text));
        }
        if !labels.is_empty() {
            params.push(("labels", &labels));
        }
        if let Some(assignee) = asked.assignee {
            params.push(("assignee_username", assignee));
        }
        params.extend([
            ("order_by", order),
            ("sort", "desc"),
            ("with_labels_details", "true"),
            ("per_page", &size),
            ("page", &number),
        ]);
        let path = format!("{}/issues?{}", project(asked.at.scope), query(&params));
        let glab = self.glab(asked.at.cwd, asked.at.host);
        let found = glab
            .read("listIssues", Request::get(&path), shape::issues)
            .await?;
        let next_cursor = (found.raw_count >= per_page).then(|| (page + 1).to_string());
        let mut items = found.items;
        if let Some(mine) = also_mine {
            items.retain(|issue| {
                let mut assignees = issue["assignees"].as_array().into_iter().flatten();
                assignees.any(|actor| {
                    let login = actor["login"].as_str().unwrap_or_default();
                    login.to_lowercase() == mine
                })
            });
        }
        Ok(Page { items, next_cursor })
    }

    fn reads_summaries(&self) -> bool {
        true
    }

    async fn summaries(
        &self,
        at: Scope<'_>,
        keys: &[&str],
    ) -> Result<Vec<Map<String, Value>>, TrackerError> {
        let mut iids: Vec<&str> = Vec::new();
        for &key in keys {
            if positive(key).is_some() && !iids.contains(&key) {
                iids.push(key);
            }
        }
        // Without `iids[]` the endpoint would list unrelated issues.
        if iids.is_empty() {
            return Ok(Vec::new());
        }
        let glab = self.glab(at.cwd, at.host);
        let mut pending = vec![iids];
        let mut items = Vec::new();
        while let Some(batch) = pending.pop() {
            let size = batch.len().to_string();
            let mut params = vec![("scope", "all"), ("per_page", size.as_str())];
            params.extend(batch.iter().map(|&iid| ("iids[]", iid)));
            let path = format!("{}/issues?{}", project(at.scope), query(&params));
            let mut request = Request::get(&path);
            request.max_output = SUMMARIES_MAX_BYTES;
            let output = glab.run(request).await?;
            if output.truncated {
                // Only an oversized batch is asked for again, in halves; one
                // issue too large on its own stays unknown.
                if batch.len() > 1 {
                    let (first, second) = batch.split_at(batch.len() / 2);
                    pending.push(second.to_vec());
                    pending.push(first.to_vec());
                }
                continue;
            }
            let found = shape::issues(&output.stdout)
                .map_err(|Unreadable| unreadable("getIssueSummaries"))?;
            let asked = found.items.into_iter().filter(|issue| {
                let key = issue["key"].as_str().unwrap_or_default();
                batch.contains(&key)
            });
            items.extend(asked);
        }
        Ok(items)
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let (number, path) = issue_path(at)?;
        let glab = self.glab(at.cwd, at.host);
        let turns = Semaphore::new(CONCURRENCY);
        // Ten reads, four at a time, in upstream's order.
        macro_rules! turn {
            ($read:expr) => {
                async {
                    let _turn = turns.acquire().await;
                    $read.await
                }
            };
        }
        let this = number.to_string();
        let asked = [
            ("iids[]", this.as_str()),
            ("with_labels_details", "true"),
            ("per_page", "1"),
        ];
        let asked = format!("{}/issues?{}", project(at.scope), query(&asked));
        let labels = format!("{path}/resource_label_events");
        let states = format!("{path}/resource_state_events");
        let emoji = paged(&format!("{path}/award_emoji"), 1);
        let (
            (summary, body),
            viewer,
            notes,
            system_events,
            label_events,
            state_events,
            closing,
            related,
            awards,
            own_awards,
        ) = tokio::try_join!(
            turn!(async {
                let found = glab.read("getIssue", Request::get(&asked), shape::issue);
                found.await?.ok_or_else(not_found)
            }),
            turn!(glab.viewer("getIssue")),
            turn!(glab.notes("getIssue", &path, 1, false)),
            turn!(glab.activity(&path)),
            turn!(glab.events(&labels, shape::label_events)),
            turn!(glab.events(&states, shape::state_events)),
            turn!(glab.linked(&path, "closed_by", true)),
            turn!(glab.linked(&path, "related_merge_requests", false)),
            turn!(glab.comment_awards("getIssue", at.scope, number, None)),
            turn!(glab.read("getIssue", Request::get(&emoji), shape::awards)),
        )?;
        let url = summary["url"].as_str().unwrap_or_default().to_owned();
        let mut events = system_events;
        for event in &mut events {
            shape::with_reference(event, &url, at.scope);
        }
        events.extend(label_events);
        events.extend(state_events);
        events.sort_by(|left, right| {
            let when = |event: &Value| event["createdAt"].as_str().unwrap_or_default().to_owned();
            locale_compare(&when(left), &when(right))
        });
        // A merge request that closes the issue outranks its mention of it.
        let closes: Vec<_> = closing.iter().map(|link| link.key.clone()).collect();
        let related = related
            .into_iter()
            .filter(|link| !closes.contains(&link.key));
        let linked: Vec<_> = closing
            .into_iter()
            .chain(related)
            .map(|link| link.value)
            .collect();
        let cursor = next_cursor(
            notes.next,
            awards.as_ref().and_then(|page| page.next_cursor.as_deref()),
        );
        let everything = json!({ "setState": true, "comment": true, "edit": true, "labels": true, "assignees": true });
        let rest = [
            ("viewerPermissions", everything),
            ("states", json!(shape::states())),
            ("viewer", json!(viewer)),
            ("body", json!(body)),
            (
                "reactions",
                json!(shape::award_reactions(&own_awards, &viewer)),
            ),
            (
                "comments",
                json!(with_reactions(notes.comments, awards.as_ref())),
            ),
            ("commentsCursor", json!(cursor)),
            ("events", json!(events)),
            ("linkedPullRequests", json!(linked)),
        ];
        let rest = rest
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let (page, awards) = comments_cursor(cursor)
            .ok_or_else(|| TrackerError::failed("The cursor was not one GitLab handed out."))?;
        let (number, path) = issue_path(at)?;
        let glab = self.glab(at.cwd, at.host);
        let (notes, awards) =
            tokio::try_join!(glab.notes("getComments", &path, page, false), async {
                // Without its cursor a later page's awards cannot be found.
                match awards {
                    None if page > 1 => Ok(None),
                    _ => {
                        glab.comment_awards("getComments", at.scope, number, awards)
                            .await
                    }
                }
            },)?;
        let next = next_cursor(
            notes.next,
            awards.as_ref().and_then(|page| page.next_cursor.as_deref()),
        );
        Ok(json!({
            "comments": with_reactions(notes.comments, awards.as_ref()),
            "nextCursor": next,
        }))
    }

    async fn templates(&self, at: Scope<'_>) -> Result<Value, TrackerError> {
        let glab = self.glab(at.cwd, at.host);
        let directory = format!("{}/templates/issues", project(at.scope));
        let mut entries = glab
            .read(
                "listTemplates",
                Request::get(&directory),
                shape::template_entries,
            )
            .await?;
        entries.truncate(TEMPLATE_LIMIT);
        let reads = entries.iter().map(|(key, name)| {
            let path = format!("{directory}/{}", encoded(key));
            async move {
                let decode = |raw: &str| shape::template(key, name, raw);
                glab.read("listTemplates", Request::get(&path), decode)
                    .await
            }
        });
        let reads: Vec<_> = reads.collect();
        let templates: Vec<Value> = stream::iter(reads)
            .buffered(CONCURRENCY)
            .try_collect()
            .await?;
        // GitLab has no switch that forbids an issue filed from nothing.
        Ok(json!({ "templates": templates, "blankIssuesEnabled": true }))
    }

    async fn candidates(&self, at: Scope<'_>, _query: Option<&str>) -> Result<Value, TrackerError> {
        let glab = self.glab(at.cwd, at.host);
        let labels = paged(&format!("{}/labels", project(at.scope)), 1);
        let members = paged(&format!("{}/members/all", project(at.scope)), 1);
        let (labels, assignees) = tokio::try_join!(
            glab.read(
                "listCandidates",
                Request::get(&labels),
                shape::project_labels
            ),
            glab.read(
                "listCandidates",
                Request::get(&members),
                shape::project_members
            ),
        )?;
        let size = PAGE_SIZE as usize;
        let truncated = labels.len() >= size || assignees.len() >= size;
        Ok(json!({ "labels": labels, "assignees": assignees, "truncated": truncated }))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let glab = self.glab(issue.at.cwd, issue.at.host);
        let assignees = glab.assignee_ids("create", issue.assignees).await?;
        let body = json!({
            "title": issue.title,
            "description": issue.body,
            "labels": issue.labels.join(","),
            "assignee_ids": assignees,
        });
        let path = format!("{}/issues", project(issue.at.scope));
        let request = Request::send("POST", &path, Some(body));
        let (number, url) = glab.read("create", request, shape::created).await?;
        Ok(json!({ "key": number.to_string(), "displayKey": format!("#{number}"), "url": url }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let (_, path) = issue_path(at)?;
        let glab = self.glab(at.cwd, at.host);
        let path = format!("{path}/notes");
        glab.write("POST", &path, Some(json!({ "body": body })))
            .await
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        let (_, path) = issue_path(at)?;
        let glab = self.glab(at.cwd, at.host);
        let assignees = match changes.assignees {
            Some(assignees) => Some(glab.assignee_ids("update", assignees).await?),
            None => None,
        };
        let mut body = Map::new();
        if let Some(title) = changes.title {
            body.insert("title".into(), json!(title));
        }
        if let Some(text) = changes.body {
            body.insert("description".into(), json!(text));
        }
        if let Some(labels) = changes.labels {
            body.insert("labels".into(), json!(labels.join(",")));
        }
        if let Some(assignees) = assignees {
            body.insert("assignee_ids".into(), json!(assignees));
        }
        glab.write("PUT", &path, Some(Value::Object(body))).await
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let mut states = shape::STATES.iter();
        let Some((category, _)) = states.find(|(_, name)| *name == state) else {
            let detail = format!("A GitLab issue has no \"{state}\" state.");
            return Err(TrackerError::failed(detail));
        };
        let (_, path) = issue_path(at)?;
        let event = match *category {
            "closed" => "close",
            _ => "reopen",
        };
        let glab = self.glab(at.cwd, at.host);
        glab.write("PUT", &path, Some(json!({ "state_event": event })))
            .await
    }

    async fn react(
        &self,
        at: At<'_>,
        subject: Option<&str>,
        content: IssueReactionContent,
        reacted: bool,
    ) -> Result<(), TrackerError> {
        let (_, path) = issue_path(at)?;
        let subject = match subject {
            None => format!("{path}/award_emoji"),
            Some(note) if positive(note).is_some() => format!("{path}/notes/{note}/award_emoji"),
            Some(_) => {
                return Err(TrackerError::failed("The comment id names no GitLab note."));
            }
        };
        let glab = self.glab(at.cwd, at.host);
        if reacted {
            let path = format!(
                "{subject}?{}",
                query(&[("name", shape::award_name(content))])
            );
            return glab.write("POST", &path, None).await;
        }
        // GitLab deletes an award by its id, so the reader's own is looked up;
        // nothing to delete is success.
        let login = glab.viewer("setReaction").await?;
        let mut page = 1;
        loop {
            let address = paged(&subject, page);
            let decode = |raw: &str| shape::own_award(raw, content, &login);
            let (own, empty) = glab
                .read("setReaction", Request::get(&address), decode)
                .await?;
            if let Some(id) = own {
                return glab.write("DELETE", &format!("{subject}/{id}"), None).await;
            }
            if empty {
                return Ok(());
            }
            page += 1;
        }
    }
}
