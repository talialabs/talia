//! A TanStack Source repository's pull requests on the pages: the list, one of
//! them, its conversation and its changes
//! (`TanStackSourcePullRequestProvider`). What is written is in
//! `tanstack_write.rs`.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::{join, join_all, join3};
use futures_util::stream::{self, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::answers::About;
use crate::breakdown;
use crate::detail::ref_key;
use crate::github::retry_hint;
use crate::github::rows::ListRow;
use crate::gitlab_page::Listed;
use crate::hosted::{Api, ApiError, Forge, HostReason};
use crate::list::{
    Cursor, Listing, Repository, author_filter, cursor_at, entry, matches_filters, parse_cursor,
    unsent,
};
use crate::remote::encode_component;
use crate::summary::ReadFailure;
use crate::tanstack::{
    self, Client, KIND, contents_path, decoded, failed, public_repository, read_failure,
    unavailable,
};
use crate::tanstack_json::{self as wire, Pull, iso};
use crate::tanstack_listing::{self, Merged, Place, Read};
use crate::tanstack_write;

const TTL_MS: i64 = 30_000;
const VIEWER_TTL_MS: i64 = 5 * 60_000;
/// How many pages of each state one list follows, how often it reads on past
/// an empty answer, and how many slices a filtered list takes.
const LIST_PAGES: usize = 5;
const LIST_SCANS: usize = 5;
const FILTERED_READS: usize = 5;
/// How many of a list's rows are read at once.
const ROWS_AT_ONCE: usize = 8;

impl tanstack_listing::Row for wire::Row {
    fn place(&self) -> Place {
        (self.created_at as i64, self.number as i64)
    }
}

/// A pull request as a row of the list, and who may see it.
fn list_row(host: &str, repository: &str, pull: &Pull) -> (ListRow, Option<String>) {
    let row = &pull.row;
    let fields = json!({
        "title": row.title,
        "url": wire::pull_url(host, repository, row.number),
        "author": wire::actor(row.author.as_deref(), host),
        "headBranch": wire::head_branch(&row.head),
        "baseBranch": pull.base,
        "state": row.state.name(),
        "isDraft": row.draft,
        "mergeability": wire::mergeability(pull.mergeable),
        "additions": 0,
        "deletions": 0,
        "createdAt": iso(row.created_at),
        "labels": wire::labels(&row.labels),
    });
    let listed = ListRow {
        repository: None,
        number: row.number,
        node_id: None,
        // TanStack Source says no time of the last change.
        updated_at: iso(row.created_at),
        is_draft: row.draft,
        review_decision: None,
        checks_state: None,
        requested: pull.review_requests.clone(),
        team_requested: false,
        stack: None,
        fields: fields.as_object().cloned().unwrap_or_default(),
    };
    (listed, wire::visibility(row).map(str::to_owned))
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

    /// The query of a repository's list, without its state and page.
    fn query(&self, viewer: &str) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        let words = self.input["query"].as_str().unwrap_or_default();
        let words = talia_prims::js::trim(words);
        if !words.is_empty() {
            query.append_pair("query", words);
        }
        let involvement = self.input["involvement"].as_str();
        let mine = involvement == Some("authored");
        if mine {
            query.append_pair("author", "@me");
        }
        if involvement == Some("reviewing") {
            query.append_pair("reviewRequested", "@me");
        }
        let filters = self.filters();
        if let Some(author) = filters.and_then(|f| f["author"].as_str())
            && !mine
        {
            query.append_pair("author", author_filter(author, viewer));
        }
        // One label of one group is all TanStack Source filters by.
        let labels = filters.and_then(|f| f["labels"][0].as_array());
        if let Some([label]) = labels.map(Vec::as_slice)
            && let Some(label) = label.as_str()
        {
            query.append_pair("label", label);
        }
        if let Some(draft) = filters.and_then(|f| f["draft"].as_str()) {
            let only = if draft == "only" { "true" } else { "false" };
            query.append_pair("draft", only);
        }
        query.finish()
    }

    fn state(&self) -> &str {
        self.input["state"].as_str().unwrap_or("open")
    }
}

/// `listChangeRequests`: the rows from `resume` on, and where they carry on.
/// TanStack Source says open and closed pull requests apart.
async fn rows(
    client: Client<'_>,
    viewer: &str,
    asked: &Asked<'_>,
    resume: Option<&str>,
) -> Result<Merged<wire::Row>, ApiError> {
    let base = client.base()?;
    let query = asked.query(viewer);
    let wanted = asked.state();
    let states: &[&'static str] = match wanted {
        "all" => &["open", "closed"],
        "open" => &["open"],
        _ => &["closed"],
    };
    let limit = asked.limit.max(1);
    let mut cursor = resume.map(str::to_owned);
    let mut scans = 1;
    loop {
        let listing = tanstack_listing::Listing {
            states,
            cursor: cursor.as_deref(),
            limit,
            max_pages: LIST_PAGES,
        };
        let read_page = |state: &'static str, page: Option<String>| {
            let mut path = url::form_urlencoded::Serializer::new(query.clone());
            path.append_pair("state", state);
            if let Some(page) = page {
                path.append_pair("cursor", &page);
            }
            let path = format!("{base}/pulls?{}", path.finish());
            async move {
                let rows: wire::Rows = client.read(&path).await?;
                Ok::<_, ApiError>(Read {
                    items: rows.items,
                    next: rows.next,
                })
            }
        };
        let listed = listing.read(read_page, |row: &wire::Row| {
            wanted == "all" || row.state.name() == wanted
        });
        let listed = listed.await?;
        if !listed.items.is_empty() || listed.next.is_none() || scans >= LIST_SCANS {
            return Ok(listed);
        }
        cursor = listed.next;
        scans += 1;
    }
}

/// One repository's part of the list.
struct Part {
    entries: Vec<Value>,
    errors: Vec<Value>,
    truncated: bool,
    next: Option<String>,
}

/// `told` for an error of the repository's own read, whose kind is said; not
/// for one that stopped the whole host.
fn unread(repository: &Repository, error: &ApiError, told: bool) -> Value {
    let name = &repository.name;
    let message = match (error.reason, error.retry_at) {
        (HostReason::RateLimited, Some(at)) => format!(
            "Reads of {name} are paused due to a rate limit. {}",
            retry_hint(at)
        ),
        _ => format!("{name} could not be read."),
    };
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
    if let Some(reason) = reason.filter(|_| told) {
        said["reason"] = json!(reason);
    }
    said
}

/// The TanStack Source projects' part of a list.
#[derive(Default)]
pub(crate) struct TanStackListed {
    pub listed: Listed,
    /// Why nothing of the host could be read, for a list that has nothing else.
    pub failure: Option<ApiError>,
}

/// The text, unless it is empty: upstream leaves such a field out.
fn filled(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

impl Listing {
    /// Who the server is signed in as, held for the credential that was asked
    /// with.
    pub(crate) async fn tanstack_viewer(&self, api: &Api, host: &str) -> Result<String, ApiError> {
        let client = Client {
            api,
            host,
            repository: "",
        };
        let login = api.logins.get(Forge::TanStackSource, host).await;
        let login = login.map_err(|error| ApiError {
            reason: error.reason,
            detail: error.message,
            retry_at: None,
            unclear: false,
            status: None,
        })?;
        let mark = URL_SAFE_NO_PAD.encode(Sha256::digest(login.token.expose()));
        let key = format!("tanstack viewer {host} {mark}");
        if let Some(Value::String(held)) = self.held(&key, VIEWER_TTL_MS, VIEWER_TTL_MS) {
            return Ok(held);
        }
        let user: wire::User = client.read("/user").await?;
        self.hold(key, json!(user.username));
        Ok(user.username)
    }

    /// One slice of a repository's list, from the cursor `from`.
    async fn tanstack_slice(
        &self,
        api: &Api,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        from: Option<&str>,
    ) -> Result<Part, ApiError> {
        let cursor: Option<Cursor> = from.and_then(parse_cursor);
        let cursor = cursor.as_ref();
        // TanStack Source's own place follows what every host's cursor says.
        let resume = from.and_then(|from| from.splitn(4, '|').nth(3));
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let observed = self.clock.now_millis();
        let listed = rows(client, viewer, asked, resume).await?;
        // A row names no base, which the list shows: each is read in full.
        let numbers: Vec<u64> = listed.items.iter().map(|row| row.number).collect();
        let pulls: Vec<Result<Pull, ApiError>> = stream::iter(numbers)
            .map(|number| async move { client.pull(number).await })
            .buffered(ROWS_AT_ONCE)
            .collect()
            .await;
        let mut found = Vec::new();
        for pull in pulls {
            found.push(list_row(&repository.host, &repository.name, &pull?));
        }
        let items: Vec<&(ListRow, Option<String>)> = found
            .iter()
            .filter(|(row, _)| unsent(row, cursor))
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
            .filter(|(row, _)| matches_filters(row, filters.as_ref(), viewer))
            .map(|(row, visibility)| {
                let mut entry = entry(repository, row, viewer, observed);
                entry["provider"] = json!(KIND);
                if let Some(visibility) = visibility {
                    entry["visibility"] = json!(visibility);
                }
                entry
            })
            .collect();
        let fetched: Vec<(u64, &str)> = found
            .iter()
            .map(|(row, _)| (row.number, row.updated_at.as_str()))
            .collect();
        let oldest = fetched.iter().map(|(_, at)| *at).min();
        let next = listed.next.as_deref().map(|after| {
            // A host that filters its own rows can empty a whole slice and
            // still have a place to carry on from.
            let boundary = oldest.unwrap_or_else(|| {
                cursor.map_or("1970-01-01T00:00:00.000Z", |c| c.updated_before.as_str())
            });
            let at = cursor_at(cursor, boundary, &fetched, items.len());
            format!("{at}|{after}")
        });
        Ok(Part {
            entries,
            errors: Vec::new(),
            truncated: next.is_some(),
            next,
        })
    }

    /// Reads a repository until it has a page of rows that pass the filters.
    async fn tanstack_repository(
        &self,
        api: &Api,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        given: Option<&str>,
    ) -> Part {
        let read = self.tanstack_slice(api, repository, viewer, asked, given);
        let mut part = match read.await {
            Ok(part) => part,
            Err(error) => {
                return Part {
                    entries: Vec::new(),
                    errors: vec![unread(repository, &error, true)],
                    // The same slice is tried again with the next load.
                    truncated: given.is_some(),
                    next: given.map(str::to_owned),
                };
            }
        };
        let mut reads = 1;
        while asked.filters().is_some()
            && part.entries.len() < asked.limit
            && reads < FILTERED_READS
        {
            let Some(at) = part.next.clone() else {
                break;
            };
            let next = self.tanstack_slice(api, repository, viewer, asked, Some(&at));
            // A slice that failed keeps the cursor before it.
            let Ok(next) = next.await else { break };
            let mut entries = std::mem::take(&mut part.entries);
            entries.extend(next.entries);
            part = Part { entries, ..next };
            reads += 1;
        }
        part
    }

    /// The TanStack Source projects' part of `pullRequests.list`. `cursors`
    /// are those of a list that is carried on, which reads only what they name.
    pub(crate) async fn tanstack_list(
        &self,
        api: &Api,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
        cursors: Option<&HashMap<String, Cursor>>,
    ) -> TanStackListed {
        let mut found = TanStackListed::default();
        let listed = &mut found.listed;
        let asked = Asked { input, limit };
        let mut hosts: Vec<&str> = Vec::new();
        for repository in repositories {
            if !hosts.contains(&repository.host.as_str()) {
                hosts.push(&repository.host);
            }
        }
        let viewers = join_all(hosts.iter().map(|host| self.tanstack_viewer(api, host))).await;
        let mut readable: Vec<(&Repository, &str)> = Vec::new();
        for (host, viewer) in hosts.iter().zip(&viewers) {
            let detail = match viewer {
                Ok(login) => {
                    listed.viewers.insert((*host).to_owned(), json!(login));
                    listed.read = true;
                    Value::Null
                }
                Err(error) => json!(tanstack::requirement(error)),
            };
            let on_host = repositories.iter().filter(|r| r.host == *host);
            listed.providers.push(json!({
                "host": host,
                "kind": KIND,
                "searchesOnHost": true,
                "actions": tanstack_write::ACTIONS,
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
            let given = input["cursors"][repository.key()].as_str();
            self.tanstack_repository(api, repository, viewer, &asked, given)
        });
        let parts = join_all(reads).await;
        for ((repository, _), part) in readable.iter().zip(parts) {
            listed.truncated |= part.truncated;
            listed.entries.extend(part.entries);
            listed.errors.extend(part.errors);
            if let Some(next) = part.next {
                listed.next.insert(repository.key(), json!(next));
            }
        }
        found
    }

    /// `pullRequests.detail` of a TanStack Source pull request.
    pub(crate) async fn tanstack_detail(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        let detail = self.tanstack_read(api, repository, number).await;
        let detail = detail.map_err(|error| unavailable(&error, "detail"))?;
        self.hold_read(key, about, mark, detail.clone());
        Ok(detail)
    }

    async fn tanstack_read(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ApiError> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let observed_at = self.clock.now_millis();
        let pull = client.pull(number).await?;
        let (checks, files, viewer) = join3(
            client.checks(number, pull.head_sha.as_deref()),
            client.files(number),
            self.tanstack_viewer(api, &repository.host),
        )
        .await;
        let (checks, rules) = checks?;
        let files = files.ok().and_then(|files| files.files);
        let viewer = viewer.ok();
        let row = &pull.row;
        let may_merge = rules.as_ref().is_none_or(|rules| rules.may_merge);
        let counted = |count: fn(&wire::File) -> Option<u64>| {
            let files = files.iter().flatten();
            files.map(|file| count(file).unwrap_or(0)).sum::<u64>()
        };
        let changed = files.as_ref().map(Vec::len);
        let changed = pull.changed_files.or(changed.map(|count| count as u64));
        let base_comparison = match rules.as_ref().and_then(|rules| rules.up_to_date) {
            Some(true) => "up-to-date",
            Some(false) => "behind",
            None => "unknown",
        };
        let mut detail = json!({
            "provider": KIND,
            "capabilities": tanstack_write::capabilities(),
            "projectId": repository.project_id,
            "projectTitle": repository.title,
            "workspaceRoot": repository.root,
            "repository": repository.name,
            "number": number,
            "title": row.title,
            "body": pull.body.as_deref().unwrap_or_default(),
            "url": wire::pull_url(&repository.host, &repository.name, number),
            "author": wire::actor(row.author.as_deref(), &repository.host),
            "state": row.state.name(),
            "isDraft": row.draft,
            "mergeability": wire::mergeability(pull.mergeable),
            "additions": counted(|file| file.additions),
            "deletions": counted(|file| file.deletions),
            "changedFiles": changed.unwrap_or(0),
            "headBranch": wire::head_branch(&row.head),
            "headRepositoryNameWithOwner": pull.head_repo,
            "baseBranch": pull.base,
            "createdAt": iso(row.created_at),
            "updatedAt": iso(row.created_at),
            "observedAt": observed_at,
            "mergedAt": pull.merged_at.map(iso),
            "closedAt": null,
            "reviewers": [],
            "labels": wire::labels(&row.labels),
            "checks": checks,
            "mergeCapabilities": { "merge": may_merge, "squash": may_merge, "rebase": false },
            "viewerPermissions": tanstack_write::viewer_permissions(&pull, viewer.as_deref(), may_merge),
            "baseComparison": base_comparison,
            "autoMergeEnabled": pull.auto_merge.is_some(),
        });
        if let Some(sha) = filled(pull.head_sha.as_deref()) {
            detail["headSha"] = json!(sha);
        }
        if let Some(sha) = filled(pull.merge_commit_sha.as_deref()) {
            detail["mergeCommitSha"] = json!(sha);
        }
        if let Some(by) = wire::actor(pull.merged_by.as_deref(), &repository.host) {
            detail["mergedBy"] = by;
        }
        if let Some(method) = auto_merge_method(&pull) {
            detail["autoMergeMethod"] = json!(method);
        }
        if let Some(visibility) = wire::visibility(row) {
            detail["visibility"] = json!(visibility);
        }
        if let Some(viewer) = filled(viewer.as_deref()) {
            detail["viewer"] = json!(viewer);
        }
        Ok(detail)
    }

    /// The `state` and `checks` of a TanStack Source pull request, read alone.
    pub(crate) async fn tanstack_checks(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let failed = |error: ApiError| unavailable(&error, "checks");
        let pull = client.pull(number).await.map_err(failed)?;
        let checks = client.checks(number, pull.head_sha.as_deref()).await;
        let (checks, _) = checks.map_err(failed)?;
        Ok(json!({ "state": pull.row.state.name(), "checks": checks }))
    }

    /// The head of the preview of a TanStack Source pull request.
    pub(crate) async fn tanstack_preview(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let pull = client.pull(number).await;
        let pull = pull.map_err(|error| unavailable(&error, "preview"))?;
        let row = &pull.row;
        Ok(json!({
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": number,
            "title": row.title,
            "url": wire::pull_url(&repository.host, &repository.name, number),
            "author": wire::actor(row.author.as_deref(), &repository.host),
            "state": row.state.name(),
            "isDraft": row.draft,
            "createdAt": iso(row.created_at),
        }))
    }

    /// A pull request as the sync of linked ones reads it, never an earlier
    /// answer.
    pub(crate) async fn tanstack_summary(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let observed_at = self.clock.now_millis();
        let pull = client.pull(number).await;
        let pull = pull.map_err(|error| read_failure(&error, "summary"))?;
        let checks = client.checks(number, pull.head_sha.as_deref()).await;
        let checks = checks.map(|(checks, _)| checks).unwrap_or_default();
        let row = &pull.row;
        let mut summary = json!({
            "provider": KIND,
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": number,
            "title": row.title,
            "url": wire::pull_url(&repository.host, &repository.name, number),
            "state": row.state.name(),
            "headBranch": wire::head_branch(&row.head),
            "baseBranch": pull.base,
            "closedAt": null,
            "mergedAt": pull.merged_at.map(iso),
            "updatedAt": iso(row.created_at),
            "observedAt": observed_at,
            "isDraft": row.draft,
            "author": wire::actor(row.author.as_deref(), &repository.host),
            "mergeability": wire::mergeability(pull.mergeable),
            "autoMergeEnabled": pull.auto_merge.is_some(),
        });
        if let Some(changed) = pull.changed_files {
            summary["changedFiles"] = json!(changed);
        }
        if let Some(state) = wire::checks_state(&checks) {
            summary["checksState"] = json!(state);
        }
        if let Some(head) = filled(pull.head_sha.as_deref()) {
            summary["headSha"] = json!(head);
        }
        if let Some(method) = auto_merge_method(&pull) {
            summary["autoMergeMethod"] = json!(method);
        }
        Ok(summary)
    }

    /// `pullRequests.summary` of a pull request on TanStack Source, held a
    /// short while; `None` for one on another forge.
    pub(crate) async fn tanstack_asked_summary(
        &self,
        reference: &Value,
    ) -> Option<Result<Value, ReadFailure>> {
        let (api, repository) = self.on_tanstack(reference).await?;
        let number = reference["number"].as_u64().unwrap_or_default();
        let key = ref_key("summary", &repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Some(Ok(held));
        }
        let about = About::of(&repository, number);
        let mark = self.mark(&about);
        let read = self.tanstack_summary(api, &repository, number).await;
        if let Ok(summary) = &read {
            self.hold_read(key, about, mark, summary.clone());
        }
        Some(read)
    }

    /// `pullRequests.activity` of a TanStack Source pull request.
    pub(crate) async fn tanstack_activity(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let read = async {
            let base = client.base()?;
            let path = client.pull_path(number)?;
            let timeline = format!("{base}/issues/{number}");
            let threads = format!("{path}/comments");
            let commits = format!("{path}/commits");
            let (timeline, threads, commits) = join3(
                client.read::<wire::Timeline>(&timeline),
                client.read::<Vec<wire::Thread>>(&threads),
                client.read::<wire::Commits>(&commits),
            )
            .await;
            let (timeline, threads) = (timeline?, threads?);
            Ok(wire::activity(
                &timeline,
                &threads,
                &commits.unwrap_or_default(),
                &repository.host,
                &repository.name,
                number,
            ))
        };
        read.await
            .map_err(|error: ApiError| unavailable(&error, "activity"))
    }

    /// The stack a TanStack Source pull request is in, or null.
    pub(crate) async fn tanstack_stack(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let stack = client.stack(number).await;
        let stack = stack.map_err(|error| unavailable(&error, "stack"))?;
        let drawn = wire::stack(&stack, &repository.host, &repository.name);
        Ok(drawn.unwrap_or_default())
    }

    /// `pullRequests.diff` of a TanStack Source pull request.
    pub(crate) async fn tanstack_diff(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let read = async {
            if !input["path"].is_null() {
                return Err(failed(
                    "This host cannot read one file of a change request's diff.",
                ));
            }
            if input["commit"].as_str().is_some() {
                return Err(failed(
                    "TanStack Source cannot show one commit's diff here yet.",
                ));
            }
            let path = format!("{}/diff", client.pull_path(number)?);
            let (diff, files) = join(client.read::<wire::Diff>(&path), client.files(number)).await;
            let diff = diff?;
            let Some(patch) = diff.patch.filter(|_| diff.available) else {
                return Err(failed(
                    "TanStack Source has no diff for this pull request right now.",
                ));
            };
            let sections = wire::patch_sections(&patch);
            // Files the cut-off patch leaves out still show, as counts.
            let files = files.ok().and_then(|files| files.files);
            let omitted: Vec<Value> = files
                .iter()
                .flatten()
                .filter(|file| !sections.contains_key(&file.path))
                .map(|file| {
                    json!({
                        "path": file.path,
                        "additions": file.additions.unwrap_or(0),
                        "deletions": file.deletions.unwrap_or(0),
                    })
                })
                .collect();
            let truncated = diff.truncated == Some(true) || !omitted.is_empty();
            let mut answer = json!({
                "patch": patch,
                "truncated": truncated,
                "nextCursor": null,
            });
            if !omitted.is_empty() {
                answer["omittedFileStats"] = Value::Array(omitted);
            }
            Ok(answer)
        };
        read.await
            .map_err(|error: ApiError| unavailable(&error, "diff"))
    }

    /// The names a TanStack Source pull request's files had and have.
    pub(crate) async fn tanstack_changed_paths(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Vec<(String, String)>, Value> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let files = client.files(number).await;
        let files = files.map_err(|error| unavailable(&error, "diffFileContents"))?;
        let files = files.files.unwrap_or_default().into_iter();
        Ok(files
            .map(|file| {
                let old = file.old_path.unwrap_or_else(|| file.path.clone());
                (old, file.path)
            })
            .collect())
    }

    /// `pullRequests.diffFileContents` of a TanStack Source pull request.
    pub(crate) async fn tanstack_contents(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let read = async {
            let (pull, files) = join(client.pull(number), client.files(number)).await;
            let (pull, files) = (pull?, files?);
            let (Some(old_commit), Some(new_commit)) = (files.merge_base_sha, files.head_sha)
            else {
                return Err(failed(
                    "TanStack Source has not reported the diff's commits.",
                ));
            };
            let kind = input["changeType"].as_str();
            let old_path = input["oldPath"].as_str().unwrap_or_default();
            let new_path = input["newPath"].as_str().unwrap_or_default();
            let head = pull.head_repo.as_deref().unwrap_or(&repository.name);
            let old = async {
                match kind {
                    Some("new") => Ok(String::new()),
                    _ => {
                        let of = public_repository(&repository.name);
                        file_at(client, of, &old_commit, old_path).await
                    }
                }
            };
            let new = async {
                match kind {
                    Some("deleted") => Ok(String::new()),
                    _ => file_at(client, head, &new_commit, new_path).await,
                }
            };
            let (old, new) = join(old, new).await;
            Ok(json!({ "oldContents": old?, "newContents": new? }))
        };
        read.await
            .map_err(|error: ApiError| unavailable(&error, "diffFileContents"))
    }

    /// The changed lines of a TanStack Source pull request by what they are.
    pub(crate) async fn tanstack_breakdown(
        &self,
        api: &Api,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let files = client.files(number).await;
        let files = files.map_err(|error| unavailable(&error, "changeBreakdown"))?;
        let counted: Vec<Value> = files
            .files
            .iter()
            .flatten()
            .map(|file| {
                json!({
                    "path": file.path,
                    "additions": file.additions.unwrap_or(0),
                    "deletions": file.deletions.unwrap_or(0),
                })
            })
            .collect();
        Ok(breakdown::summarized(&counted))
    }
}

fn auto_merge_method(pull: &Pull) -> Option<&str> {
    let method = pull.auto_merge.as_ref()?.method.as_deref()?;
    matches!(method, "merge" | "squash").then_some(method)
}

/// The text of `path` in `repository` at `commit`.
async fn file_at(
    client: Client<'_>,
    repository: &str,
    commit: &str,
    path: &str,
) -> Result<String, ApiError> {
    let base = contents_path(client.host, repository)?;
    let segments: Vec<String> = path.split('/').map(encode_component).collect();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("ref", commit)
        .finish();
    let address = format!("{base}/contents/{}?{query}", segments.join("/"));
    let file: wire::Contents = decoded(&client.get(&address).await?)?;
    match file.content {
        Some(content) if !file.binary && !file.truncated => Ok(content),
        _ => Err(failed(format!("{path} is too large or binary to show."))),
    }
}
