//! A Bitbucket repository's pull requests on the pages: the list, one of them,
//! its conversation and its changes (`BitbucketPullRequestProvider`). What is
//! written is in `bitbucket_write.rs`.

use std::collections::HashMap;

use futures_util::future::{join, join_all, join4};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;

use crate::answers::About;
use crate::bitbucket::{Bitbucket, BitbucketError, unwaited};
use crate::bitbucket_write;
use crate::detail::ref_key;
use crate::github::retry_hint;
use crate::github::rows::ListRow;
use crate::gitlab_page::Listed;
use crate::list::{
    Cursor, Listing, Repository, author_filter, cursor_at, entry, matches_filters, parse_cursor,
    unsent,
};
use crate::remote::encode_component;
use crate::summary::{ReadFailure, Reason};

/// Upstream's page size, and how far a list and a conversation are followed.
pub(crate) const PAGE: usize = 50;
const LIST_PAGES: usize = 10;
const CONVERSATION_PAGES: usize = 10;
/// Upstream follows the other lists to their end; this stops a list that has
/// none.
pub(crate) const MAX_PAGES: usize = 200;
const FILTERED_READS: usize = 5;
const TTL_MS: i64 = 30_000;
const VIEWER_TTL_MS: i64 = 10 * 60_000;
/// How long a pair of commits keeps its line counts and conflicts.
const COMMITS_TTL_MS: i64 = 15 * 60_000;

/// A pull request as the API says it (`decodePullRequestJson`).
pub(crate) struct Pull {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub author: Option<Value>,
    pub state: &'static str,
    pub is_draft: bool,
    pub head_branch: String,
    pub base_branch: String,
    /// `workspace/repository` of the source, which a deleted fork has none of.
    pub head_repository: Option<String>,
    pub base_repository: Option<String>,
    /// The workspace of the source repository.
    pub head_owner: Option<String>,
    pub head_sha: Option<String>,
    pub base_sha: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_on: Option<String>,
    pub reviewers: Vec<Value>,
    /// Those who have said something of it, as activity entries.
    pub reviews: Vec<Value>,
}

impl Pull {
    fn closed_at(&self) -> Option<&str> {
        self.closed_on.as_deref().filter(|_| self.state == "closed")
    }

    fn merged_at(&self) -> Option<&str> {
        self.closed_on.as_deref().filter(|_| self.state == "merged")
    }

    /// The fields that the list and the summary say alike.
    fn fields(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        let mut put = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        put("title", json!(self.title));
        put("url", json!(self.url));
        put("author", json!(self.author));
        put("headBranch", json!(self.head_branch));
        put("baseBranch", json!(self.base_branch));
        put("state", json!(self.state));
        put("isDraft", json!(self.is_draft));
        put("mergeability", json!("unknown"));
        put("additions", json!(0));
        put("deletions", json!(0));
        put("createdAt", json!(self.created_at));
        put("labels", json!([]));
        fields
    }

    fn row(&self) -> ListRow {
        let requested = self.reviewers.iter();
        ListRow {
            repository: None,
            number: self.number,
            node_id: None,
            updated_at: self.updated_at.clone(),
            is_draft: self.is_draft,
            review_decision: None,
            checks_state: None,
            requested: requested
                .filter_map(|actor| actor["login"].as_str().map(str::to_owned))
                .collect(),
            team_requested: false,
            stack: None,
            fields: self.fields(),
        }
    }
}

pub(crate) fn trimmed(value: &Value) -> Option<&str> {
    let value = talia_prims::js::trim(value.as_str()?);
    (!value.is_empty()).then_some(value)
}

fn iso(text: &str) -> String {
    DateTimeUtc::parse(text).map_or_else(|| text.to_owned(), DateTimeUtc::format_iso)
}

pub(crate) fn actor(user: &Value) -> Option<Value> {
    let name = trimmed(&user["display_name"]);
    let login = trimmed(&user["nickname"]).or(name)?;
    Some(json!({
        "login": login,
        "name": name,
        "avatarUrl": trimmed(&user["links"]["avatar"]["href"]),
    }))
}

pub(crate) fn pull(raw: &Value) -> Option<Pull> {
    let number = raw["id"].as_u64()?;
    let (source, destination) = (&raw["source"], &raw["destination"]);
    let full_name = |end: &Value| match &end["repository"] {
        Value::Null => Some(None),
        repository => Some(Some(trimmed(&repository["full_name"])?.to_owned())),
    };
    let state = match trimmed(&raw["state"]).map(str::to_uppercase).as_deref() {
        Some("MERGED") => "merged",
        Some("DECLINED" | "SUPERSEDED") => "closed",
        _ => "open",
    };
    let sha = |end: &Value| trimmed(&end["commit"]["hash"]).map(str::to_owned);
    let head_repository = full_name(source)?;
    let owner = trimmed(&source["repository"]["workspace"]["slug"]).or_else(|| {
        let name = head_repository.as_deref()?;
        name.split_once('/').map(|(owner, _)| owner)
    });
    let head_owner = owner.map(str::to_owned);
    let participants = raw["participants"].as_array().into_iter().flatten();
    let reviews = participants.filter_map(|participant| {
        let at = trimmed(&participant["participated_on"])?;
        let approved = (participant["approved"] == true).then_some("approved");
        let said = trimmed(&participant["state"]).or(approved)?;
        let author = actor(&participant["user"])?;
        let login = author["login"].as_str()?.to_owned();
        Some(json!({
            "id": format!("{number}:{login}"),
            "kind": "review",
            "author": author,
            "body": "",
            "createdAt": iso(at),
            "url": null,
            "path": null,
            "reviewState": said,
        }))
    });
    let reviewers = raw["reviewers"].as_array().into_iter().flatten();
    Some(Pull {
        number,
        title: raw["title"].as_str()?.to_owned(),
        body: raw["description"].as_str().unwrap_or_default().to_owned(),
        url: trimmed(&raw["links"]["html"]["href"])?.to_owned(),
        author: actor(&raw["author"]),
        state,
        is_draft: raw["draft"] == true,
        head_branch: trimmed(&source["branch"]["name"])?.to_owned(),
        base_branch: trimmed(&destination["branch"]["name"])?.to_owned(),
        base_repository: full_name(destination)?,
        head_sha: sha(source),
        base_sha: sha(destination),
        head_repository,
        head_owner,
        created_at: iso(raw["created_on"].as_str()?),
        updated_at: iso(raw["updated_on"].as_str()?),
        closed_on: trimmed(&raw["closed_on"]).map(iso),
        reviewers: reviewers.filter_map(actor).collect(),
        reviews: reviews.collect(),
    })
}

/// The API's path of the repository named `workspace/repository`.
pub(crate) fn repository_path(name: &str) -> Result<String, BitbucketError> {
    let segments: Vec<&str> = name.split('/').map(talia_prims::js::trim).collect();
    match segments.as_slice() {
        [workspace, slug] if !workspace.is_empty() && !slug.is_empty() => Ok(format!(
            "/repositories/{}/{}",
            encode_component(workspace),
            encode_component(slug)
        )),
        _ => Err(BitbucketError::Repository),
    }
}

/// A quoted string of Bitbucket's filter language.
pub(crate) fn literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// One pull request, with when it was closed.
pub(crate) async fn read_pull(
    api: &Bitbucket,
    repository: &str,
    number: u64,
) -> Result<Pull, BitbucketError> {
    let path = repository_path(repository)?;
    let path = format!("{path}/pullrequests/{number}?fields=%2Bclosed_on");
    let raw = api.json(&path, "getPullRequest").await?;
    pull(&raw).ok_or(BitbucketError::Unreadable("getPullRequest"))
}

/// A list's pages up to `pages` of them, in the order asked, and whether more
/// follow.
pub(crate) async fn pages(
    api: &Bitbucket,
    first: String,
    operation: &'static str,
    pages: usize,
) -> Result<(Vec<Vec<Value>>, bool), BitbucketError> {
    let mut found = Vec::new();
    let mut next = Some(first);
    while found.len() < pages
        && let Some(url) = next
    {
        let (values, after) = api.page(&url, operation).await?;
        found.push(values);
        next = after;
    }
    Ok((found, next.is_some()))
}

fn check(status: &Value) -> Option<((String, String), Value)> {
    let key = trimmed(&status["key"]);
    let name = trimmed(&status["name"]).or(key)?;
    let state = match status["state"].as_str() {
        Some("SUCCESSFUL") => "success",
        Some("FAILED") => "failure",
        Some("STOPPED") => "cancelled",
        Some("INPROGRESS") => "pending",
        _ => "neutral",
    };
    let mut check = json!({
        "name": name,
        "status": state,
        "description": trimmed(&status["description"]),
        "url": trimmed(&status["url"]),
    });
    // The commit the status is on, for the log readers.
    if let Some(commit) = trimmed(&status["commit"]["hash"]).filter(|hash| is_commit_sha(hash)) {
        check["nativeId"] = json!(commit);
    }
    Some(((key.unwrap_or_default().to_owned(), name.to_owned()), check))
}

/// What failed or was stopped comes first.
fn failures_first(checks: &mut [Value]) {
    checks.sort_by_key(|check| !matches!(check["status"].as_str(), Some("failure" | "cancelled")));
}

/// One page's statuses, each once: a rerun reuses its key, and the last one
/// stands (`dedupeChecks`).
fn page_of_checks(statuses: &[Value]) -> Vec<Value> {
    let newest: IndexMap<_, _> = statuses.iter().filter_map(check).collect();
    let mut named: HashMap<&str, usize> = HashMap::new();
    for (_, name) in newest.keys() {
        *named.entry(name).or_default() += 1;
    }
    let mut checks: Vec<Value> = newest
        .iter()
        .map(|((key, name), check)| {
            let mut check = check.clone();
            if !key.is_empty() && named.get(name.as_str()).is_some_and(|count| *count > 1) {
                check["name"] = json!(format!("{key} / {name}"));
            }
            check
        })
        .collect();
    failures_first(&mut checks);
    checks
}

async fn checks_of(
    api: &Bitbucket,
    repository: &str,
    number: u64,
) -> Result<Vec<Value>, BitbucketError> {
    let mut checks = statuses_of(api, repository, number).await?;
    for check in &mut checks {
        if let Some(check) = check.as_object_mut() {
            check.shift_remove("nativeId");
        }
    }
    Ok(checks)
}

/// The checks with the commit each is on (`nativeId`), which no page is shown.
pub(crate) async fn statuses_of(
    api: &Bitbucket,
    repository: &str,
    number: u64,
) -> Result<Vec<Value>, BitbucketError> {
    let path = repository_path(repository)?;
    let first = format!("{path}/pullrequests/{number}/statuses?pagelen={PAGE}");
    let (found, _) = pages(api, first, "listChecks", MAX_PAGES).await?;
    let mut checks: Vec<Value> = found.iter().flat_map(|page| page_of_checks(page)).collect();
    failures_first(&mut checks);
    Ok(checks)
}

/// A part of a page that is left out where it cannot be read (`recoverRead`).
fn recovered<T>(read: Result<T, BitbucketError>) -> Result<Option<T>, BitbucketError> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.recoverable() => Ok(None),
        Err(error) => Err(error),
    }
}

/// `rollupCheckStatuses`.
fn rollup(checks: &[Value]) -> Option<&'static str> {
    let any = |wanted: &[&str]| {
        checks
            .iter()
            .any(|check| wanted.iter().any(|status| check["status"] == *status))
    };
    if any(&["failure", "cancelled"]) {
        Some("failing")
    } else if any(&["pending", "action-required"]) {
        Some("pending")
    } else {
        any(&["success"]).then_some("passing")
    }
}

async fn diff_stat(api: &Bitbucket, path: &str) -> Result<[u64; 3], BitbucketError> {
    let first = format!("{path}/diffstat?pagelen={PAGE}");
    let (found, _) = pages(api, first, "getDiffStat", MAX_PAGES).await?;
    let mut totals = [0; 3];
    for file in found.iter().flatten() {
        totals[0] += file["lines_added"].as_u64().unwrap_or(0);
        totals[1] += file["lines_removed"].as_u64().unwrap_or(0);
        totals[2] += 1;
    }
    Ok(totals)
}

async fn mergeability(api: &Bitbucket, path: &str) -> Result<&'static str, BitbucketError> {
    let (conflicts, _) = api
        .page(&format!("{path}/conflicts"), "getMergeability")
        .await?;
    Ok(if conflicts.is_empty() {
        "mergeable"
    } else {
        "conflicting"
    })
}

/// How large a pull request is, and whether it merges.
struct Size {
    additions: u64,
    deletions: u64,
    changed_files: u64,
    mergeability: &'static str,
}

/// Upstream's `PullRequestError` for a failed `operation`.
pub(crate) fn unavailable(error: &BitbucketError, operation: &str) -> Value {
    if error.reason() == "unauthenticated" {
        return json!({
            "_tag": "PullRequestUnavailableError",
            "reason": "cli-unauthenticated",
            "provider": "bitbucket",
            "requirement": error.to_string(),
        });
    }
    let mut wire = json!({
        "_tag": "PullRequestOperationError",
        "operation": operation,
        "detail": error.to_string(),
    });
    if error.reason() == "not-found" {
        wire["reason"] = json!("not-found");
    }
    wire
}

/// `told` for an error of the repository's own read, whose kind is said; not
/// for one that stopped the whole host.
fn unread(repository: &Repository, error: &BitbucketError, told: bool) -> Value {
    let name = &repository.name;
    let message = match error {
        BitbucketError::Limited(at) | BitbucketError::Paused(at) => format!(
            "Reads of {name} are paused due to a rate limit. {}",
            retry_hint(*at)
        ),
        _ => format!("{name} could not be read."),
    };
    let mut said = json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": message,
    });
    let reason = error.reason();
    if told && reason != "failed" {
        said["reason"] = json!(reason);
    }
    said
}

/// The Bitbucket projects' part of a list.
#[derive(Default)]
pub(crate) struct BitbucketListed {
    pub listed: Listed,
    /// Why nothing of a host could be read, for a list that has nothing else.
    pub failure: Option<BitbucketError>,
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

    /// The address of the first page of a repository's list.
    fn address(&self, path: &str, viewer: &str, cursor: Option<&Cursor>) -> String {
        let states: &[&str] = match self.input["state"].as_str() {
            Some("merged") => &["MERGED"],
            Some("closed") => &["DECLINED", "SUPERSEDED"],
            Some("all") => &["OPEN", "MERGED", "DECLINED", "SUPERSEDED"],
            _ => &["OPEN"],
        };
        let states: Vec<String> = states
            .iter()
            .map(|state| format!("state={state}"))
            .collect();
        let mut predicates = Vec::new();
        let query = self.input["query"].as_str().unwrap_or_default();
        let query = talia_prims::js::trim(query);
        if !query.is_empty() {
            let query = literal(query);
            predicates.push(format!(
                "(title ~ \"{query}\" OR description ~ \"{query}\")"
            ));
        }
        let filters = self.filters();
        if let Some(author) = filters.and_then(|f| f["author"].as_str()) {
            let author = literal(author_filter(author, viewer));
            predicates.push(format!(
                "(author.nickname = \"{author}\" OR author.display_name = \"{author}\")"
            ));
        }
        if let Some(draft) = filters.and_then(|f| f["draft"].as_str()) {
            predicates.push(format!("draft = {}", draft == "only"));
        }
        if let Some(cursor) = cursor {
            // Bitbucket keeps microseconds: the whole millisecond of the
            // cursor is asked for, and what was sent of it left out.
            let after =
                DateTimeUtc::parse(&cursor.updated_before).and_then(|at| at.checked_add_millis(1));
            predicates.push(match after {
                Some(after) => format!("updated_on < {}", after.format_iso()),
                None => format!("updated_on <= {}", cursor.updated_before),
            });
            let sent = cursor.seen_at.iter();
            predicates.extend(sent.map(|number| format!("id != {number}")));
        }
        let mut address = format!(
            "{path}/pullrequests?{}&pagelen={PAGE}&sort=-updated_on&fields=%2Bvalues.reviewers",
            states.join("&")
        );
        if !predicates.is_empty() {
            let predicates = encode_component(&predicates.join(" AND "));
            address.push_str(&format!("&q={predicates}"));
        }
        address
    }
}

/// `listPullRequests`: up to `limit` rows, and whether more follow.
async fn slice(
    api: &Bitbucket,
    repository: &Repository,
    viewer: &str,
    asked: &Asked<'_>,
    cursor: Option<&Cursor>,
) -> Result<(Vec<ListRow>, bool), BitbucketError> {
    let path = repository_path(&repository.name)?;
    let mut rows = Vec::new();
    let mut next = Some(asked.address(&path, viewer, cursor));
    for _ in 0..LIST_PAGES {
        let Some(url) = next.take() else { break };
        let (values, after) = api.page(&url, "listPullRequests").await?;
        rows.extend(values.iter().filter_map(pull).map(|pull| pull.row()));
        next = after;
        if rows.len() >= asked.limit {
            break;
        }
    }
    let truncated = next.is_some() || rows.len() > asked.limit;
    rows.truncate(asked.limit);
    Ok((rows, truncated))
}

/// One repository's part of the list.
struct Part {
    entries: Vec<Value>,
    errors: Vec<Value>,
    truncated: bool,
    next: Option<String>,
}

impl Listing {
    pub(crate) async fn bitbucket_viewer(
        &self,
        api: &Bitbucket,
        host: &str,
    ) -> Result<String, BitbucketError> {
        let key = format!("bitbucket viewer {host}");
        if let Some(Value::String(held)) = self.held(&key, VIEWER_TTL_MS, VIEWER_TTL_MS) {
            return Ok(held);
        }
        let user = api.json("/user", "getViewer").await?;
        let login = trimmed(&user["nickname"]).or_else(|| trimmed(&user["display_name"]));
        let login = login.ok_or(BitbucketError::NoAccount)?;
        self.hold(key, json!(login));
        Ok(login.to_owned())
    }

    /// One slice of a repository's list, from `cursor`.
    async fn bitbucket_slice(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let observed = self.clock.now_millis();
        match slice(api, repository, viewer, asked, cursor).await {
            Ok((rows, truncated)) => {
                let items: Vec<&ListRow> = rows.iter().filter(|row| unsent(row, cursor)).collect();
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
                        entry["provider"] = json!("bitbucket");
                        entry
                    })
                    .collect();
                let oldest = rows.iter().map(|row| row.updated_at.as_str()).min();
                let next = oldest.filter(|_| truncated).map(|oldest| {
                    let fetched: Vec<(u64, &str)> = rows
                        .iter()
                        .map(|row| (row.number, row.updated_at.as_str()))
                        .collect();
                    cursor_at(cursor, oldest, &fetched, items.len())
                });
                Part {
                    entries,
                    errors: Vec::new(),
                    truncated,
                    next,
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
    async fn bitbucket_repository(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let mut part = self
            .bitbucket_slice(api, repository, viewer, asked, cursor, given)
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
                .bitbucket_slice(api, repository, viewer, asked, Some(&at), given)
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

    /// The Bitbucket projects' part of `pullRequests.list`. `cursors` are those
    /// of a list that is carried on, which reads only what they name.
    pub(crate) async fn bitbucket_list(
        &self,
        api: &Bitbucket,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
        cursors: Option<&HashMap<String, Cursor>>,
    ) -> BitbucketListed {
        let mut found = BitbucketListed::default();
        let listed = &mut found.listed;
        let asked = Asked { input, limit };
        let mut hosts: Vec<&str> = Vec::new();
        for repository in repositories {
            if !hosts.contains(&repository.host.as_str()) {
                hosts.push(&repository.host);
            }
        }
        let viewers = join_all(hosts.iter().map(|host| self.bitbucket_viewer(api, host))).await;
        let mut readable: Vec<(&Repository, &str)> = Vec::new();
        for (host, viewer) in hosts.iter().zip(&viewers) {
            let detail = match viewer {
                Ok(login) => {
                    listed.viewers.insert((*host).to_owned(), json!(login));
                    listed.read = true;
                    Value::Null
                }
                Err(error) => json!(error.to_string()),
            };
            let on_host = repositories.iter().filter(|r| r.host == *host);
            listed.providers.push(json!({
                "host": host,
                "kind": "bitbucket",
                "searchesOnHost": true,
                "actions": bitbucket_write::ACTIONS,
                "projectCount": on_host.clone().count(),
                "configured": viewer.is_ok(),
                "detail": detail,
            }));
            let selected =
                on_host.filter(|r| cursors.is_none_or(|cursors| cursors.contains_key(&r.key())));
            for repository in selected {
                match viewer {
                    Ok(login) => readable.push((repository, login)),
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
            self.bitbucket_repository(api, repository, viewer, &asked, cursor, given)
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

    /// The line counts and conflicts of `pull`, which its two commits decide.
    async fn bitbucket_size(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        pull: &Pull,
    ) -> Result<Size, BitbucketError> {
        let path = repository_path(&repository.name)?;
        let path = format!("{path}/pullrequests/{}", pull.number);
        let commits = pull.head_sha.as_ref().zip(pull.base_sha.as_ref());
        let key = commits.map(|(head, base)| {
            let at = ref_key("bitbucket commits", repository, pull.number);
            (
                format!("{at} stat {head} {base}"),
                format!("{at} conflicts {head} {base}"),
            )
        });
        let held = |key: Option<&String>| {
            key.and_then(|key| self.held(key, COMMITS_TTL_MS, COMMITS_TTL_MS))
        };
        let hold = |key: Option<&String>, value: Value| {
            if let Some(key) = key {
                let about = About::of(repository, pull.number);
                self.hold_about(key.clone(), about, value);
            }
        };
        let (stat_key, conflicts_key) = (key.as_ref().map(|k| &k.0), key.as_ref().map(|k| &k.1));
        let stat = async {
            let cached = held(stat_key).and_then(|held| serde_json::from_value(held).ok());
            if let Some(totals) = cached {
                return Ok::<[u64; 3], BitbucketError>(totals);
            }
            let totals = diff_stat(api, &path).await?;
            hold(stat_key, json!(totals));
            Ok(totals)
        };
        let conflicts = async {
            match held(conflicts_key).as_ref().and_then(Value::as_str) {
                Some("mergeable") => return Ok("mergeable"),
                Some("conflicting") => return Ok("conflicting"),
                _ => {}
            }
            let found = recovered(mergeability(api, &path).await)?;
            if let Some(found) = found {
                hold(conflicts_key, json!(found));
            }
            Ok::<_, BitbucketError>(found.unwrap_or("unknown"))
        };
        let (stat, conflicts) = join(stat, conflicts).await;
        let [additions, deletions, changed_files] = stat?;
        Ok(Size {
            additions,
            deletions,
            changed_files,
            mergeability: conflicts?,
        })
    }

    /// The `state` and `checks` of a Bitbucket pull request, read alone.
    pub(crate) async fn bitbucket_checks(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let (pull, checks) = join(
            read_pull(api, &repository.name, number),
            checks_of(api, &repository.name, number),
        )
        .await;
        let failed = |error: BitbucketError| unavailable(&error, "checks");
        let state = pull.map_err(failed)?.state;
        Ok(json!({ "state": state, "checks": checks.map_err(failed)? }))
    }

    /// `pullRequests.detail` of a Bitbucket pull request.
    pub(crate) async fn bitbucket_detail(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let detail = self.bitbucket_read(api, repository, number).await;
        let detail = detail.map_err(|error| unavailable(&error, "detail"))?;
        self.hold_about(key, About::of(repository, number), detail.clone());
        Ok(detail)
    }

    async fn bitbucket_read(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, BitbucketError> {
        let observed_at = self.clock.now_millis();
        let pull = read_pull(api, &repository.name, number).await?;
        let (size, checks, writes, viewer) = join4(
            self.bitbucket_size(api, repository, &pull),
            checks_of(api, &repository.name, number),
            bitbucket_write::can_write(api, &repository.name),
            // Who reads is not what a person waits for: a pause leaves it out.
            unwaited(self.bitbucket_viewer(api, &repository.host)),
        )
        .await;
        let (size, checks) = (size?, recovered(checks)?);
        let viewer = match viewer {
            Ok(viewer) => Some(viewer),
            Err(BitbucketError::Paused(_) | BitbucketError::Refused { status: 429, .. }) => None,
            Err(error) => return Err(error),
        };
        // Unknown is taken for yes: Bitbucket refuses what may not be done.
        let writes = recovered(writes)?.unwrap_or(true);
        let mut detail = json!({
            "provider": "bitbucket",
            "capabilities": bitbucket_write::capabilities(),
            "projectId": repository.project_id,
            "projectTitle": repository.title,
            "workspaceRoot": repository.root,
            "repository": repository.name,
            "number": number,
            "title": pull.title,
            "body": pull.body,
            "url": pull.url,
            "author": pull.author,
            "state": pull.state,
            "isDraft": pull.is_draft,
            "mergeability": size.mergeability,
            "additions": size.additions,
            "deletions": size.deletions,
            "changedFiles": size.changed_files,
            "headBranch": pull.head_branch,
            "headRepositoryNameWithOwner": pull.head_repository,
            "headSha": pull.head_sha,
            "baseBranch": pull.base_branch,
            "createdAt": pull.created_at,
            "updatedAt": pull.updated_at,
            "observedAt": observed_at,
            "mergedAt": pull.merged_at(),
            "closedAt": pull.closed_at(),
            "reviewers": pull.reviewers,
            "labels": [],
            "checks": checks.unwrap_or_default(),
            "mergeCapabilities": { "merge": true, "squash": true, "rebase": true },
            "viewerPermissions": bitbucket_write::viewer_permissions(writes),
        });
        if let Some(viewer) = viewer {
            detail["viewer"] = json!(viewer);
        }
        Ok(detail)
    }

    /// A pull request as the sync of linked ones reads it, never an earlier
    /// answer.
    pub(crate) async fn bitbucket_summary(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let observed_at = self.clock.now_millis();
        let read = async {
            let pull = read_pull(api, &repository.name, number).await?;
            let (size, checks) = join(
                self.bitbucket_size(api, repository, &pull),
                checks_of(api, &repository.name, number),
            )
            .await;
            let (size, checks) = (size?, recovered(checks)?);
            let mut summary = json!({
                "provider": "bitbucket",
                "projectId": repository.project_id,
                "repository": repository.name,
                "number": number,
                "title": pull.title,
                "url": pull.url,
                "state": pull.state,
                "headBranch": pull.head_branch,
                "baseBranch": pull.base_branch,
                "closedAt": pull.closed_at(),
                "mergedAt": pull.merged_at(),
                "updatedAt": pull.updated_at,
                "observedAt": observed_at,
                "isDraft": pull.is_draft,
                "author": pull.author,
                "additions": size.additions,
                "deletions": size.deletions,
                "changedFiles": size.changed_files,
            });
            if let Some(checks) = checks {
                summary["checksState"] = json!(rollup(&checks));
            }
            summary["mergeability"] = json!(size.mergeability);
            if let Some(head) = &pull.head_sha {
                summary["headSha"] = json!(head);
            }
            Ok(summary)
        };
        read.await.map_err(|error: BitbucketError| ReadFailure {
            reason: match error.reason() {
                "unauthenticated" => Reason::Unauthenticated,
                "not-found" => Reason::NotFound,
                "rate-limited" => Reason::RateLimited(None),
                _ => Reason::Failed,
            },
            detail: error.to_string(),
            operation: "summary",
        })
    }

    /// `pullRequests.summary` of a pull request on Bitbucket, held a short
    /// while; `None` for one on another forge.
    pub(crate) async fn asked_summary(
        &self,
        reference: &Value,
    ) -> Option<Result<Value, ReadFailure>> {
        if let Some(read) = self.tanstack_asked_summary(reference).await {
            return Some(read);
        }
        let (api, repository) = self.on_bitbucket(reference).await?;
        let number = reference["number"].as_u64().unwrap_or_default();
        let key = ref_key("summary", &repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Some(Ok(held));
        }
        let read = self.bitbucket_summary(api, &repository, number).await;
        if let Ok(summary) = &read {
            let about = About::of(&repository, number);
            self.readings.note(about.clone(), summary);
            self.hold_about(key, about, summary.clone());
        }
        Some(read)
    }

    /// `pullRequests.activity` of a Bitbucket pull request.
    pub(crate) async fn bitbucket_activity(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let read = conversation(api, &repository.name, number).await;
        read.map_err(|error| unavailable(&error, "activity"))
    }

    /// `pullRequests.diff` of a Bitbucket pull request, or of one of its
    /// commits.
    pub(crate) async fn bitbucket_diff(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let read = async {
            let path = repository_path(&repository.name)?;
            let path = match input["commit"].as_str() {
                Some(sha) if !sha.is_empty() => {
                    if !is_commit_sha(sha) {
                        return Err(BitbucketError::Commit);
                    }
                    format!("{path}/diff/{sha}")
                }
                _ => format!("{path}/pullrequests/{number}/diff"),
            };
            let body = api.get(&path).await?;
            Ok(json!({
                "patch": String::from_utf8_lossy(&body.bytes),
                "truncated": body.truncated,
                "nextCursor": null,
            }))
        };
        read.await.map_err(|error| unavailable(&error, "diff"))
    }
}

fn is_commit_sha(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A comment that is shown: not deleted, not pending and not blank.
fn shown(comment: &Value) -> bool {
    let body = comment["content"]["raw"].as_str().unwrap_or_default();
    comment["id"].is_u64()
        && comment["created_on"].is_string()
        && comment["deleted"] != true
        && comment["pending"] != true
        && !talia_prims::js::trim(body).is_empty()
}

fn inline_path(comment: &Value) -> Option<&str> {
    let path = comment["inline"]["path"].as_str();
    path.filter(|path| !path.is_empty())
}

/// What a comment says in the list and in its thread alike.
fn said(comment: &Value) -> Value {
    json!({
        "id": comment["id"].as_u64().unwrap_or_default().to_string(),
        "author": actor(&comment["user"]),
        "body": comment["content"]["raw"],
        "createdAt": iso(comment["created_on"].as_str().unwrap_or_default()),
        "url": trimmed(&comment["links"]["html"]["href"]),
    })
}

fn listed_comment(comment: &Value) -> Value {
    let said = said(comment);
    let path = inline_path(comment);
    json!({
        "id": said["id"],
        "kind": if path.is_some() { "review-comment" } else { "issue-comment" },
        "author": said["author"],
        "body": said["body"],
        "createdAt": said["createdAt"],
        "url": said["url"],
        "path": path,
        "reviewState": null,
    })
}

/// The comment that `comment` answers, directly or through other answers.
fn root_of<'a>(by_id: &HashMap<u64, &'a Value>, mut comment: &'a Value) -> u64 {
    for _ in 0..by_id.len() {
        let parent = comment["parent"]["id"].as_u64();
        match parent.and_then(|id| by_id.get(&id)) {
            Some(parent) => comment = parent,
            None => break,
        }
    }
    comment["id"].as_u64().unwrap_or_default()
}

/// The threads on lines of code, in the order their first comments came
/// (`buildReviewThreads`).
fn threads(comments: &[Value]) -> Vec<Value> {
    let by_id: HashMap<u64, &Value> = comments
        .iter()
        .filter_map(|comment| Some((comment["id"].as_u64()?, comment)))
        .collect();
    let mut roots: Vec<u64> = Vec::new();
    let mut replies: HashMap<u64, Vec<&Value>> = HashMap::new();
    for comment in comments {
        let root = root_of(&by_id, comment);
        let Some(first) = by_id.get(&root).filter(|c| inline_path(c).is_some()) else {
            continue;
        };
        if first["id"] == comment["id"] {
            roots.push(root);
        }
        replies.entry(root).or_default().push(comment);
    }
    let mut thread = |root: &u64| {
        let first = by_id.get(root)?;
        let mut within = replies.remove(root)?;
        within.sort_by_key(|comment| comment["created_on"].as_str());
        let inline = &first["inline"];
        let side = if inline["to"].is_null() {
            "left"
        } else {
            "right"
        };
        let line = if side == "left" { "from" } else { "to" };
        Some(json!({
            "id": root.to_string(),
            "path": inline_path(first),
            "line": inline[line].as_u64().filter(|line| *line > 0),
            "side": side,
            "isResolved": !first["resolution"].is_null(),
            "isOutdated": inline["outdated"] == true,
            "comments": within.into_iter().map(said).collect::<Vec<_>>(),
        }))
    };
    roots.iter().filter_map(&mut thread).collect()
}

fn commit(raw: &Value) -> Option<Value> {
    let date = trimmed(&raw["date"])?;
    let raw_author = trimmed(&raw["author"]["raw"]);
    let authors: Vec<Value> = actor(&raw["author"]["user"])
        .or_else(|| raw_author.map(|raw| json!({ "login": raw, "name": raw, "avatarUrl": null })))
        .into_iter()
        .collect();
    let message = raw["message"].as_str().unwrap_or_default();
    Some(json!({
        "oid": trimmed(&raw["hash"])?,
        "messageHeadline": message.split('\n').next().unwrap_or_default(),
        "committedDate": iso(date),
        "authors": authors,
    }))
}

/// `getChangeRequestActivity`.
async fn conversation(
    api: &Bitbucket,
    repository: &str,
    number: u64,
) -> Result<Value, BitbucketError> {
    let pull = read_pull(api, repository, number).await?;
    let path = repository_path(repository)?;
    let path = format!("{path}/pullrequests/{number}");
    let (comments, commits) = join(
        pages(
            api,
            format!("{path}/comments?pagelen={PAGE}"),
            "listComments",
            CONVERSATION_PAGES,
        ),
        pages(
            api,
            format!("{path}/commits?pagelen={PAGE}"),
            "listCommits",
            MAX_PAGES,
        ),
    )
    .await;
    let comments = recovered(comments)?;
    let truncated = comments.as_ref().is_none_or(|(_, more)| *more);
    let kept: Vec<Value> = comments
        .into_iter()
        .flat_map(|(pages, _)| pages.into_iter().flatten())
        .filter(shown)
        .collect();
    let mut entries: Vec<Value> = kept.iter().map(listed_comment).collect();
    entries.extend(pull.reviews);
    entries.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    let count = entries.len();
    // Each page lists its commits newest first, and a later page older ones.
    let commits = recovered(commits)?.map(|(pages, _)| pages);
    let commits: Vec<Value> = commits
        .unwrap_or_default()
        .into_iter()
        .rev()
        .flat_map(|page| page.into_iter().rev())
        .filter_map(|raw| commit(&raw))
        .collect();
    Ok(json!({
        "comments": entries,
        "commentCount": count,
        "commentsTruncated": truncated,
        "reviewThreads": threads(&kept),
        "commits": commits,
    }))
}
