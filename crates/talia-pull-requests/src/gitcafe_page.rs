//! A `GitCafe` repository's pull requests on the pages: the list, one of them,
//! its conversation and its changes (`GitCafePullRequestProvider`). What is
//! written is in `gitcafe_write.rs`.

use std::collections::HashMap;

use futures_util::future::{join, join_all, join4};
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use crate::answers::About;
use crate::detail::ref_key;
use crate::gitcafe::{self, GitCafe, pull_path, query, repository_path, segment, unreadable};
use crate::gitcafe_json as said;
use crate::gitcafe_write;
use crate::github::rows::ListRow;
use crate::gitlab_page::Listed;
use crate::hosted::{ApiError, HostReason};
use crate::list::{
    Cursor, Listing, Repository, author_filter, cursor_at, entry, matches_filters, parse_cursor,
    unsent,
};
use crate::remote::encode_component;
use crate::summary::{ReadFailure, Reason};

const FILTERED_READS: usize = 5;
/// How many pages of everyone's pull requests are read to learn a GitHub
/// author's actor.
const AUTHOR_PAGES: usize = 5;
const PAGE: usize = 100;
const TTL_MS: i64 = 30_000;
const VIEWER_TTL_MS: i64 = 10 * 60_000;
/// The largest file a diff is opened up with.
const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const STACK_READS: usize = 4;
const UNBOUNDED: &str = "GitCafe cannot provide this source file as bounded text.";

/// Upstream's `PullRequestError` for a failed `operation`.
pub(crate) fn unavailable(error: &ApiError, operation: &str) -> Value {
    let missing = match error.reason {
        HostReason::Unauthenticated => Some("cli-unauthenticated"),
        HostReason::MissingTool => Some("cli-missing"),
        _ => None,
    };
    if let Some(reason) = missing {
        return json!({
            "_tag": "PullRequestUnavailableError",
            "reason": reason,
            "provider": "gitcafe",
        });
    }
    let mut wire = json!({
        "_tag": "PullRequestOperationError",
        "operation": operation,
        "detail": error.detail,
    });
    if error.reason == HostReason::NotFound {
        wire["reason"] = json!("not-found");
    }
    wire
}

fn failure(error: &ApiError) -> ReadFailure {
    ReadFailure {
        reason: match error.reason {
            HostReason::MissingTool => Reason::MissingTool,
            HostReason::Unauthenticated => Reason::Unauthenticated,
            HostReason::NotFound => Reason::NotFound,
            HostReason::RateLimited => Reason::RateLimited(error.retry_at),
            HostReason::Failed => Reason::Failed,
        },
        detail: error.detail.clone(),
        operation: "summary",
    }
}

/// An error that stops more than the one request it came of.
fn stops(error: &ApiError) -> bool {
    matches!(
        error.reason,
        HostReason::Unauthenticated | HostReason::RateLimited
    )
}

fn number_of(input: &Value) -> u64 {
    input["number"].as_u64().unwrap_or_default()
}

fn unread(repository: &Repository, error: &ApiError, told: bool) -> Value {
    let name = &repository.name;
    // Nothing is paused after a rate limit here, so it is not said.
    let message = format!("{name} could not be read.");
    let mut said = json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": message,
    });
    let reason = match error.reason {
        HostReason::MissingTool => Some("missing-tool"),
        HostReason::Unauthenticated => Some("unauthenticated"),
        HostReason::NotFound => Some("not-found"),
        HostReason::RateLimited => Some("rate-limited"),
        HostReason::Failed => None,
    };
    if told && let Some(reason) = reason {
        said["reason"] = json!(reason);
    }
    said
}

/// The `GitCafe` projects' part of a list.
#[derive(Default)]
pub(crate) struct GitCafeListed {
    pub listed: Listed,
    /// Why nothing of a host could be read, for a list that has nothing else.
    pub failure: Option<ApiError>,
}

/// What the list asks for.
struct Asked<'a> {
    input: &'a Value,
    limit: usize,
}

impl Asked<'_> {
    fn filters(&self) -> Option<&Value> {
        self.input.get("filters").filter(|f| !f.is_null())
    }

    fn filter(&self, name: &str) -> Option<&str> {
        self.filters().and_then(|filters| filters[name].as_str())
    }
}

/// Who reads: the actor and the handle.
type Viewer = (String, String);

/// A slice of a repository's list as the provider answers it.
struct Slice {
    rows: Vec<ListRow>,
    truncated: bool,
    /// The next slice starts where this one ended.
    continues: bool,
    resume_after: Option<String>,
}

impl Slice {
    fn none(truncated: bool) -> Self {
        Self {
            rows: Vec::new(),
            truncated,
            continues: false,
            resume_after: None,
        }
    }
}

/// The labels of `repository`, by their names in lower case.
async fn label_ids(
    api: &GitCafe,
    repository: &Repository,
) -> Result<HashMap<String, String>, ApiError> {
    let path = repository_path(&repository.name)?;
    let (labels, _) = api
        .pages(&repository.host, &format!("{path}/labels"))
        .await?;
    Ok(labels
        .iter()
        .filter_map(|label| {
            let name = label["name"].as_str()?.to_lowercase();
            Some((name, label["id"].as_str()?.to_owned()))
        })
        .collect())
}

/// The list's parameters for the draft and label filters.
async fn filter_params(
    api: &GitCafe,
    repository: &Repository,
    asked: &Asked<'_>,
) -> Result<Vec<(&'static str, String)>, ApiError> {
    let mut params = Vec::new();
    if let Some(draft) = asked.filter("draft") {
        let name = match draft == "only" {
            true => "states",
            false => "stateNots",
        };
        params.push((name, json!(["draft"]).to_string()));
    }
    let filters = asked.filters();
    let groups = filters.and_then(|f| f["labels"].as_array());
    let excluded = filters.and_then(|f| f["excludedLabels"].as_array());
    let named = |list: Option<&Vec<Value>>| list.is_some_and(|list| !list.is_empty());
    if !named(groups) && !named(excluded) {
        return Ok(params);
    }
    let ids = label_ids(api, repository).await?;
    let id = |name: &Value| ids.get(&name.as_str()?.to_lowercase()).cloned();
    let mut groups = groups.into_iter().flatten();
    // Only one group of labels of which any will do can be asked for.
    let wanted: Option<Vec<String>> = groups.find_map(|group| {
        let names = group.as_array()?;
        names.iter().map(&id).collect()
    });
    if let Some(wanted) = wanted {
        params.push(("labels", json!(wanted).to_string()));
    }
    let not: Vec<String> = excluded.into_iter().flatten().filter_map(id).collect();
    if !not.is_empty() {
        params.push(("labelNots", json!(not).to_string()));
    }
    Ok(params)
}

/// A time as `Date.parse` reads it: as text, one with a fraction of a second
/// sorts before the whole second it follows.
fn instant(text: &str) -> Option<i64> {
    DateTimeUtc::parse(text).map(DateTimeUtc::millis)
}

/// Where the last slice ended: the creation time and the number.
fn resumed(cursor: Option<&Cursor>) -> Option<(i64, u64)> {
    let (created, number) = cursor?.resume_after.as_deref()?.rsplit_once('~')?;
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let number = number.parse().ok().filter(|_| digits)?;
    Some((instant(created)?, number))
}

/// The actor of `handle`, and whether pages of everyone's pull requests have to
/// be read to learn it.
async fn author_actor(api: &GitCafe, host: &str, handle: &str) -> Result<Option<String>, ApiError> {
    let path = format!("/users/{}", encode_component(handle));
    match api.get(host, &path).await {
        Ok(found) => Ok(found["actorId"].as_str().map(str::to_owned)),
        Err(error) if stops(&error) => Err(error),
        Err(_) => Ok(api.known_author(host, handle)),
    }
}

/// `listPullRequests` of the provider.
async fn slice(
    api: &GitCafe,
    repository: &Repository,
    viewer: &str,
    asked: &Asked<'_>,
    cursor: Option<&Cursor>,
) -> Result<Slice, ApiError> {
    let host = repository.host.as_str();
    let involvement = asked.input["involvement"].as_str().unwrap_or("all");
    let mut actor = None;
    if matches!(involvement, "authored" | "reviewing") {
        match api.principal(host).await {
            Ok((_, handle)) if !handle.eq_ignore_ascii_case(viewer) => {
                return Ok(Slice::none(false));
            }
            Ok((id, _)) => actor = Some(id),
            // Without the reader's id "to review" cannot be asked for, and
            // every open pull request is not an answer to it.
            Err(error) if stops(&error) || involvement == "reviewing" => return Err(error),
            Err(_) => {}
        }
    }
    let filters = filter_params(api, repository, asked).await?;
    let mut authors: Vec<String> = Vec::new();
    let mut reviewers: Vec<String> = Vec::new();
    let mut unresolved = None;
    let narrowed = involvement == "authored" && actor.is_some();
    match (involvement, actor) {
        ("authored", Some(id)) => authors.push(id),
        ("reviewing", Some(id)) => reviewers.push(id),
        _ => {}
    }
    if !narrowed && let Some(author) = asked.filter("author") {
        let handle = author_filter(author, viewer);
        match author_actor(api, host, handle).await? {
            Some(id) => authors.push(id),
            None => unresolved = Some(handle.to_owned()),
        }
    }
    let path = format!("{}/pulls", repository_path(&repository.name)?);
    let after = resumed(cursor);
    let state = asked.input["state"].as_str().unwrap_or("open");
    let words = asked.input["query"].as_str().unwrap_or_default();
    let words = talia_prims::js::trim(words);
    let request = async |limit: usize, next: Option<&str>, narrowed: &[(&str, String)]| {
        let limit = limit.to_string();
        let mut params = vec![("limit", limit.as_str()), ("sort", "newest")];
        if state != "all" {
            params.push(("state", state));
        }
        if !words.is_empty() {
            params.push(("q", words));
        }
        params.extend(narrowed.iter().map(|(name, value)| (*name, value.as_str())));
        params.extend(next.map(|next| ("after", next)));
        api.listed(host, &format!("{path}?{}", query(&params)))
            .await
    };
    if let Some(handle) = unresolved {
        let mut next: Option<String> = None;
        let mut known = None;
        for _ in 0..AUTHOR_PAGES {
            let (items, following) = request(PAGE, next.as_deref(), &[]).await?;
            known = api.known_author(host, &handle);
            next = following.filter(|_| !items.is_empty());
            if known.is_some() || next.is_none() {
                break;
            }
        }
        match known {
            Some(id) => authors.push(id),
            None => return Ok(Slice::none(next.is_some())),
        }
    }
    let mut narrowed = filters;
    if !reviewers.is_empty() {
        narrowed.push(("reviewers", json!(reviewers).to_string()));
    }
    if !authors.is_empty() {
        narrowed.push(("authors", json!(authors).to_string()));
    }
    let limit = asked.limit.max(1);
    let is_new = |pull: &Value| {
        after.is_none_or(|(created, number)| {
            let at = pull["createdAt"].as_str().and_then(instant);
            at.is_some_and(|at| {
                at < created || (at == created && pull["number"].as_u64() < Some(number))
            })
        })
    };
    let mut items: Vec<Value> = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let size = match after {
            None => PAGE.min(limit - items.len()),
            Some(_) => PAGE,
        };
        let (batch, following) = request(size, next.as_deref(), &narrowed).await?;
        let stuck = batch.is_empty() || following == next;
        items.extend(batch.into_iter().filter(&is_new));
        next = following;
        if next.is_none() || stuck || items.len() >= limit {
            break;
        }
    }
    let truncated = next.is_some() || items.len() > limit;
    items.truncate(limit);
    let resume_after = items.last().and_then(|last| {
        let created = last["createdAt"].as_str()?;
        Some(format!("{created}~{}", last["number"].as_u64()?))
    });
    let mut rows: Vec<ListRow> = items
        .iter()
        .map(|pull| said::row(pull, host, &repository.name))
        .collect();
    if involvement == "reviewing" {
        for row in &mut rows {
            row.requested.push(viewer.to_owned());
        }
    }
    Ok(Slice {
        rows,
        truncated,
        continues: true,
        resume_after,
    })
}

/// One repository's part of the list.
struct Part {
    entries: Vec<Value>,
    errors: Vec<Value>,
    truncated: bool,
    next: Option<String>,
}

/// The cursor after `slice`: upstream's, with where the host's own list goes on.
fn next_cursor(cursor: Option<&Cursor>, slice: &Slice, delivered: usize) -> Option<String> {
    if !slice.truncated || !slice.continues {
        return None;
    }
    let oldest = slice.rows.iter().map(|row| row.updated_at.as_str()).min();
    let boundary = match oldest {
        Some(oldest) => oldest,
        None => {
            slice
                .resume_after
                .as_ref()
                .or(cursor?.resume_after.as_ref())?;
            cursor.map_or("1970-01-01T00:00:00.000Z", |c| &c.updated_before)
        }
    };
    let fetched: Vec<(u64, &str)> = slice
        .rows
        .iter()
        .map(|row| (row.number, row.updated_at.as_str()))
        .collect();
    let mut next = cursor_at(cursor, boundary, &fetched, delivered);
    if let Some(resume) = &slice.resume_after {
        next.push('|');
        next.push_str(resume);
    }
    Some(next)
}

impl Listing {
    /// Who the token of `host` is.
    pub(crate) async fn gitcafe_viewer(
        &self,
        api: &GitCafe,
        host: &str,
    ) -> Result<Viewer, ApiError> {
        let key = format!("gitcafe viewer {host}");
        let held = self.held(&key, VIEWER_TTL_MS, VIEWER_TTL_MS);
        if let Some(held) = held.and_then(|held| serde_json::from_value(held).ok()) {
            return Ok(held);
        }
        let viewer = api.principal(host).await?;
        self.hold(key, json!(viewer));
        Ok(viewer)
    }

    async fn gitcafe_slice(
        &self,
        api: &GitCafe,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let observed = self.clock.now_millis();
        match slice(api, repository, viewer, asked, cursor).await {
            Ok(found) => {
                let items: Vec<&ListRow> = found
                    .rows
                    .iter()
                    .filter(|row| unsent(row, cursor))
                    .collect();
                // What the list does not say passes a filter on it.
                let filters = asked.filters().map(|filters| {
                    let mut filters = filters.clone();
                    if let Some(filters) = filters.as_object_mut() {
                        filters.remove("review");
                        filters.remove("checks");
                    }
                    filters
                });
                let entries = items
                    .iter()
                    .filter(|row| matches_filters(row, filters.as_ref(), viewer))
                    .map(|row| {
                        let mut entry = entry(repository, row, viewer, observed);
                        entry["provider"] = json!("gitcafe");
                        entry
                    })
                    .collect();
                Part {
                    entries,
                    errors: Vec::new(),
                    truncated: found.truncated,
                    next: next_cursor(cursor, &found, items.len()),
                }
            }
            Err(error) => Part {
                entries: Vec::new(),
                errors: vec![unread(repository, &error, true)],
                // The same slice is tried again with the next load.
                truncated: cursor.is_some(),
                next: cursor.and(given).map(str::to_owned),
            },
        }
    }

    /// Reads a repository until it has a page of rows that pass the filters.
    async fn gitcafe_repository(
        &self,
        api: &GitCafe,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let mut part = self
            .gitcafe_slice(api, repository, viewer, asked, cursor, given)
            .await;
        let mut reads = 1;
        while asked.filters().is_some()
            && part.errors.is_empty()
            && part.entries.len() < asked.limit
            && reads < FILTERED_READS
        {
            let Some(at) = part.next.as_deref().and_then(parse_cursor) else {
                break;
            };
            let next = self
                .gitcafe_slice(api, repository, viewer, asked, Some(&at), given)
                .await;
            // A slice that failed keeps the cursor before it.
            if !next.errors.is_empty() {
                break;
            }
            let mut entries = std::mem::take(&mut part.entries);
            entries.extend(next.entries);
            part = Part { entries, ..next };
            reads += 1;
        }
        part
    }

    /// The `GitCafe` projects' part of `pullRequests.list`. `cursors` are those
    /// of a list that is carried on, which reads only what they name.
    pub(crate) async fn gitcafe_list(
        &self,
        api: &GitCafe,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
        cursors: Option<&HashMap<String, Cursor>>,
    ) -> GitCafeListed {
        let mut found = GitCafeListed::default();
        let listed = &mut found.listed;
        let asked = Asked { input, limit };
        let mut hosts: Vec<&str> = Vec::new();
        for repository in repositories {
            if !hosts.contains(&repository.host.as_str()) {
                hosts.push(&repository.host);
            }
        }
        let viewers = join_all(hosts.iter().map(|host| self.gitcafe_viewer(api, host))).await;
        let mut readable: Vec<(&Repository, &str)> = Vec::new();
        for (host, viewer) in hosts.iter().zip(&viewers) {
            let detail = match viewer {
                Ok((_, handle)) => {
                    listed.viewers.insert((*host).to_owned(), json!(handle));
                    listed.read = true;
                    Value::Null
                }
                Err(error) => json!(error.detail),
            };
            let on_host = repositories.iter().filter(|r| r.host == *host);
            listed.providers.push(json!({
                "host": host,
                "kind": "gitcafe",
                "searchesOnHost": true,
                "actions": gitcafe_write::ACTIONS,
                "projectCount": on_host.clone().count(),
                "configured": viewer.is_ok(),
                "detail": detail,
            }));
            let selected =
                on_host.filter(|r| cursors.is_none_or(|cursors| cursors.contains_key(&r.key())));
            for repository in selected {
                match viewer {
                    Ok((_, handle)) => readable.push((repository, handle)),
                    Err(error) => {
                        found.failure.get_or_insert_with(|| error.clone());
                        listed.errors.push(unread(repository, error, false));
                        if let Some(given) = input["cursors"].get(repository.key()) {
                            listed.next.insert(repository.key(), given.clone());
                        }
                    }
                }
            }
        }
        let reads = readable.iter().map(|&(repository, viewer)| {
            let cursor = cursors.and_then(|cursors| cursors.get(&repository.key()));
            let given = input["cursors"][repository.key()].as_str();
            self.gitcafe_repository(api, repository, viewer, &asked, cursor, given)
        });
        for ((repository, _), part) in readable.iter().zip(join_all(reads).await) {
            listed.truncated |= part.truncated;
            listed.entries.extend(part.entries);
            listed.errors.extend(part.errors);
            if let Some(next) = part.next {
                listed.next.insert(repository.key(), json!(next));
            }
        }
        found
    }

    /// `pullRequests.preview` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_preview(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = number_of(input);
        if let Some(held) = self.held_preview(repository, number) {
            return Ok(held);
        }
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        let pull = api.pull(&repository.host, &repository.name, number).await;
        let pull = pull.map_err(|error| unavailable(&error, "preview"))?;
        let mut preview = json!({
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": pull["number"],
            "title": pull["title"],
            "url": said::page_url(&repository.host, &repository.name, answered(&pull, number)),
            "author": said::actor(&pull["author"], &repository.host),
            "state": pull["state"],
            "isDraft": pull["draft"] == true,
            "createdAt": pull["createdAt"],
        });
        if let Some(merged_at) = said::settled_merge(&pull) {
            preview["state"] = json!("merged");
            preview["mergedAt"] = merged_at.clone();
        }
        let key = ref_key("preview", repository, number);
        self.hold_read(key, about, mark, preview.clone());
        Ok(preview)
    }

    /// `pullRequests.detail` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_detail(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = number_of(input);
        let key = ref_key("detail", repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        let detail = self.gitcafe_read(api, repository, number).await;
        let detail = detail.map_err(|error| unavailable(&error, "detail"))?;
        self.hold_read(key, about, mark, detail.clone());
        Ok(detail)
    }

    async fn gitcafe_read(
        &self,
        api: &GitCafe,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ApiError> {
        let (host, name) = (repository.host.as_str(), repository.name.as_str());
        let observed_at = self.clock.now_millis();
        let pull = api.pull(host, name, number).await?;
        let path = pull_path(name, number)?;
        let status = async { api.get(host, &format!("{path}/status")).await };
        let stats = async {
            match pull["headOid"].is_string() {
                true => api.line_stats(host, name, &pull).await.ok(),
                false => None,
            }
        };
        let people = async {
            let reviewers = async {
                match api.pages(host, &format!("{path}/reviewers")).await {
                    Ok((reviewers, _)) => Ok(reviewers),
                    Err(error) if error.status == Some(403) => Ok(Vec::new()),
                    Err(error) => Err(error),
                }
            };
            let labels = async { api.pages(host, &format!("{path}/labels")).await };
            join(reviewers, labels).await
        };
        let (status, checks, stats, (reviewers, labels)) =
            join4(status, check_runs(api, repository, &pull), stats, people).await;
        let status = status?;
        let (runs, _) = checks?;
        let (reviewers, (labels, _)) = (reviewers?, labels?);
        let merge = &status["merge"];
        if !merge.is_object() || !status["checks"].is_object() {
            return Err(unreadable());
        }
        // Not knowing who reads does not fail the page, as upstream's does not.
        let viewer = self.gitcafe_viewer(api, host).await.ok();
        let viewer = viewer.map(|(_, handle)| handle);
        let checks = said::checks(&runs);
        let merging = merge["reasons"].as_array().is_some_and(|reasons| {
            reasons.iter().any(|reason| {
                reason == "provider-merge-pending" || reason == "native-operation-pending"
            })
        });
        let open = |strategy| said::strategy_open(merge, strategy);
        let mergeability = match merge["conflicts"].as_str() {
            Some("conflicting") => "conflicting",
            Some("none") => "mergeable",
            _ => "unknown",
        };
        let lines = stats.and_then(|stats| stats.lines).unwrap_or_default();
        let mut detail = json!({
            "provider": "gitcafe",
            "capabilities": gitcafe_write::capabilities(),
            "projectId": repository.project_id,
            "projectTitle": repository.title,
            "workspaceRoot": repository.root,
            "repository": repository.name,
            "number": answered(&pull, number),
            "title": pull["title"],
            "body": pull["description"].as_str().unwrap_or_default(),
            "url": said::page_url(host, name, answered(&pull, number)),
            "author": said::actor(&pull["author"], host),
            "state": pull["state"],
            "isDraft": pull["draft"] == true,
            "mergeability": mergeability,
            "additions": lines.0,
            "deletions": lines.1,
            "changedFiles": stats.map_or(0, |stats| stats.changed_files),
            "headBranch": pull["sourceBranch"],
        });
        if pull["headOid"].is_string() {
            detail["headSha"] = pull["headOid"].clone();
        }
        let source = &pull["sourceRepo"];
        if let (Some(owner), Some(name)) = (source["owner"].as_str(), source["name"].as_str()) {
            detail["headRepositoryNameWithOwner"] = json!(format!("{owner}/{name}"));
        }
        let merge_commit = [
            &pull["mergeResultOid"],
            &pull["providerMerge"]["mergeCommitOid"],
        ]
        .into_iter()
        .find(|oid| oid.as_str().is_some_and(|oid| !oid.is_empty()));
        let rest = json!({
            "baseBranch": pull["targetBranch"],
            "createdAt": pull["createdAt"],
            "updatedAt": pull["updatedAt"],
            "observedAt": observed_at,
            "mergedAt": pull["mergedAt"],
            "closedAt": pull["closedAt"],
            "reviewers": said::actors(&json!(reviewers), host),
            "labels": said::labels(&json!({ "labels": labels })),
            "checks": checks,
        });
        if let (Some(detail), Value::Object(rest)) = (detail.as_object_mut(), rest) {
            detail.extend(rest);
        }
        if let Some(merge_commit) = merge_commit {
            detail["mergeCommitSha"] = merge_commit.clone();
        }
        detail["mergeCapabilities"] = json!({
            "merge": open("merge"),
            "squash": open("squash"),
            "rebase": open("rebase"),
        });
        let mut permissions = said::viewer_permissions(&pull);
        // No merge is offered that the host would not take, or a second one
        // while the first still runs.
        if (merge["permitted"] == false || merging)
            && let Some(actions) = permissions["actions"].as_array_mut()
        {
            actions.retain(|action| action != "merge");
        }
        detail["viewerPermissions"] = permissions;
        if let Some(viewer) = viewer {
            detail["viewer"] = json!(viewer);
        }
        detail["baseComparison"] = json!(match merge["fastForward"].as_bool() {
            None => "unknown",
            Some(true) => "up-to-date",
            Some(false) => "behind",
        });
        detail["autoMergeEnabled"] = json!(merging);
        if let Some(merged_at) = said::settled_merge(&pull) {
            detail["state"] = json!("merged");
            detail["mergedAt"] = merged_at.clone();
        }
        Ok(detail)
    }

    /// A pull request as the sync of linked ones reads it, never an earlier
    /// answer.
    pub(crate) async fn gitcafe_summary(
        &self,
        api: &GitCafe,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let (host, name) = (repository.host.as_str(), repository.name.as_str());
        let observed_at = self.clock.now_millis();
        let pull = api.pull(host, name, number).await;
        let pull = pull.map_err(|error| failure(&error))?;
        let stats = match pull["headOid"].is_string() {
            true => api.line_stats(host, name, &pull).await.ok(),
            false => None,
        };
        let mut summary = json!({
            "provider": "gitcafe",
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": answered(&pull, number),
            "title": pull["title"],
            "url": said::page_url(host, name, answered(&pull, number)),
            "state": pull["state"],
            "headBranch": pull["sourceBranch"],
            "baseBranch": pull["targetBranch"],
            "closedAt": pull["closedAt"],
            "mergedAt": pull["mergedAt"],
            "updatedAt": pull["updatedAt"],
            "observedAt": observed_at,
            "isDraft": pull["draft"] == true,
            "author": said::actor(&pull["author"], host),
        });
        if let Some(stats) = stats {
            if let Some((additions, deletions)) = stats.lines {
                summary["additions"] = json!(additions);
                summary["deletions"] = json!(deletions);
            }
            summary["changedFiles"] = json!(stats.changed_files);
        }
        summary["mergeability"] = json!("unknown");
        if let Some(merged_at) = said::settled_merge(&pull) {
            summary["state"] = json!("merged");
            summary["mergedAt"] = merged_at.clone();
        }
        Ok(summary)
    }

    /// `pullRequests.summary` of a pull request on `GitCafe`, held a short
    /// while; `None` for one on another forge.
    pub(crate) async fn gitcafe_asked_summary(
        &self,
        reference: &Value,
    ) -> Option<Result<Value, ReadFailure>> {
        let (api, repository) = self.on_gitcafe(reference).await?;
        let number = number_of(reference);
        let key = ref_key("summary", &repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Some(Ok(held));
        }
        let about = About::of(&repository, number);
        let mark = self.mark(&about);
        let read = self.gitcafe_summary(api, &repository, number).await;
        if let Ok(summary) = &read {
            self.hold_read(key, about, mark, summary.clone());
        }
        Some(read)
    }

    /// `pullRequests.stack` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_stack(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let (host, name) = (repository.host.as_str(), repository.name.as_str());
        let read = async {
            let stack = stack_read(api, host, name, number_of(input)).await?;
            Ok(match stack.is_null() {
                true => Value::Null,
                false => said::stack(&stack, host, name),
            })
        };
        read.await
            .map_err(|error: ApiError| unavailable(&error, "stack"))
    }

    /// `pullRequests.activity` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_activity(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let read = conversation(api, repository, number_of(input)).await;
        read.map_err(|error| unavailable(&error, "activity"))
    }

    /// `pullRequests.diff` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_diff(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let read = gitcafe::diff_slice(api, &repository.host, &repository.name, input).await;
        let (files, next) = read.map_err(|error| unavailable(&error, "diff"))?;
        Ok(said::diff(&files, next))
    }

    /// A page of the paths the diff shows, as `changes_file` compares them.
    pub(crate) async fn gitcafe_paths(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let limit = gitcafe::CHANGES_PAGE_LIMIT;
        let read = gitcafe::diff_page(api, &repository.host, &repository.name, input, limit).await;
        let (page, next) = read.map_err(|error| unavailable(&error, "diff"))?;
        let files: Vec<Value> = page
            .items
            .iter()
            .map(|file| {
                let old = file["oldPath"]
                    .as_str()
                    .map_or(&file["path"], |_| &file["oldPath"]);
                json!([old, file["path"]])
            })
            .collect();
        Ok(json!({ "files": files, "nextCursor": next }))
    }

    /// `pullRequests.diffFileContents` of a `GitCafe` pull request.
    pub(crate) async fn gitcafe_file_contents(
        &self,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let read = sides(api, repository, input).await;
        read.map_err(|error| unavailable(&error, "diffFileContents"))
    }
}

/// The checks of the head of `pull`, and whether more follow.
/// The number the host answered with, which a redirect may change.
fn answered(pull: &Value, asked: u64) -> u64 {
    pull["number"].as_u64().unwrap_or(asked)
}

async fn check_runs(
    api: &GitCafe,
    repository: &Repository,
    pull: &Value,
) -> Result<(Vec<Value>, bool), ApiError> {
    let Some(head) = pull["headOid"].as_str() else {
        return Ok((Vec::new(), false));
    };
    let path = repository_path(&repository.name)?;
    let path = format!("{path}/commits/{}/checks", segment(head)?);
    api.pages(&repository.host, &path).await
}

async fn conversation(
    api: &GitCafe,
    repository: &Repository,
    number: u64,
) -> Result<Value, ApiError> {
    let (host, name) = (repository.host.as_str(), repository.name.as_str());
    let pull = api.pull(host, name, number).await?;
    let path = pull_path(name, number)?;
    let list = async |part: &str| api.pages(host, &format!("{path}/{part}")).await;
    let commits = async {
        if !pull["headOid"].is_string() {
            return Ok(Vec::new());
        }
        match list("commits").await {
            Ok((commits, _)) => Ok(commits),
            Err(error) if error.reason == HostReason::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    };
    let (comments, reviews, commits, reactions) = join4(
        list("comments"),
        list("reviews"),
        commits,
        list("reactions/"),
    )
    .await;
    let ((comments, more_comments), (reviews, more_reviews)) = (comments?, reviews?);
    let commits = commits?;
    let reactions = reactions.ok().map(|(reactions, _)| reactions);
    Ok(said::activity(
        &said::Conversation {
            comments: &comments,
            reviews: &reviews,
            commits: &commits,
            reactions: reactions.as_deref(),
            head: pull["headOid"].as_str(),
            truncated: more_comments || more_reviews,
        },
        host,
    ))
}

/// A file as it is at `commit` of the repository at `path`.
async fn source(
    api: &GitCafe,
    host: &str,
    repository: &str,
    commit: &str,
    path: &str,
) -> Result<String, ApiError> {
    let address = format!(
        "{}/blob?{}",
        repository_path(repository)?,
        query(&[("oid", commit), ("path", path)])
    );
    let found = match api.get(host, &address).await {
        Ok(found) => found,
        Err(error) if matches!(error.status, Some(413 | 501)) => {
            return Err(ApiError::failed(UNBOUNDED));
        }
        Err(error) => return Err(error),
    };
    if found["commit"] != commit || found["path"] != path {
        return Err(ApiError::failed(
            "GitCafe answered with a different source revision or path.",
        ));
    }
    let bounded = found["content"].as_str().filter(|content| {
        found["binary"] != true
            && found["size"].as_u64().unwrap_or(0) <= MAX_SOURCE_BYTES as u64
            && content.len() <= MAX_SOURCE_BYTES
            && !content.contains('\0')
    });
    bounded
        .map(str::to_owned)
        .ok_or_else(|| ApiError::failed(UNBOUNDED))
}

/// Both sides of a changed file, between the commits of the diff.
async fn sides(api: &GitCafe, repository: &Repository, input: &Value) -> Result<Value, ApiError> {
    let (host, name) = (repository.host.as_str(), repository.name.as_str());
    let number = number_of(input);
    let pull = api.pull(host, name, number).await?;
    let head = pull["headOid"].as_str().filter(|head| {
        head.len() == 40 && head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    let head = head.ok_or_else(|| {
        ApiError::failed("GitCafe has not reported an immutable pull request head.")
    })?;
    let version = pull["version"].as_u64().unwrap_or_default();
    let found = api
        .changes(host, name, number, version, 1, None)
        .await?
        .revision;
    if found.version != version || found.head != head {
        return Err(ApiError::failed(
            "GitCafe changed the pull request revision. Refresh the diff.",
        ));
    }
    let fork = &pull["sourceRepo"];
    let fork = fork["owner"]
        .as_str()
        .zip(fork["name"].as_str())
        .map(|(owner, name)| format!("{owner}/{name}"));
    let change = input["changeType"].as_str();
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    let old = async {
        match change == Some("new") {
            true => Ok(String::new()),
            false => source(api, host, name, &found.base, text("oldPath")).await,
        }
    };
    let new = async {
        match change == Some("deleted") {
            true => Ok(String::new()),
            false => {
                let from = fork.as_deref().unwrap_or(name);
                source(api, host, from, &found.head, text("newPath")).await
            }
        }
    };
    let (old, new) = join(old, new).await;
    Ok(json!({ "oldContents": old?, "newContents": new? }))
}

/// The stack a pull request is in as the host says it, each member that is not
/// merged with its head, which the stack does not say; null when in none.
pub(crate) async fn stack_read(
    api: &GitCafe,
    host: &str,
    name: &str,
    number: u64,
) -> Result<Value, ApiError> {
    let path = pull_path(name, number)?;
    let mut found = api.get(host, &format!("{path}/stack")).await?;
    let mut stack = found["stack"].take();
    if stack.is_null() {
        return Ok(stack);
    }
    let Some(members) = stack["members"].as_array_mut() else {
        return Err(unreadable());
    };
    let open: Vec<(usize, u64)> = members
        .iter()
        .enumerate()
        .filter(|(_, member)| member["state"] != "merged")
        .filter_map(|(at, member)| Some((at, member["pullRequestNumber"].as_u64()?)))
        .collect();
    for some in open.chunks(STACK_READS) {
        let reads = some.iter().map(|&(_, number)| api.pull(host, name, number));
        for (&(at, _), pull) in some.iter().zip(join_all(reads).await) {
            members[at]["headOid"] = pull?["headOid"].clone();
        }
    }
    Ok(stack)
}
