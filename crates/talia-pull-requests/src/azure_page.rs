//! An Azure DevOps repository's pull requests on the pages: the list, one of
//! them, its conversation, checks and changes
//! (`AzureDevOpsPullRequestProvider`). Nothing is written.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::future::{join, join_all, join3};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

use crate::answers::About;
use crate::azure::{Az, AzError, Changes, Wanted};
use crate::azure_act::{ACTIONS, MERGE_METHODS};
use crate::azure_diff::{
    DiffCursor, FilePatch, MAX_FILE_EDITS, MAX_SLICE_BYTES, MAX_SLICE_EDITS, MAX_SLICE_FILES,
    file_patch, parse_cursor as parse_diff_cursor, unreadable,
};
use crate::azure_json::{Change, Item, Iteration, Location, Pull};
use crate::detail::ref_key;
use crate::github::rows::ListRow;
use crate::gitlab_page::Listed;
use crate::list::{
    Cursor, Listing, Repository, author_filter, cursor_at, entry, matches_filters, parse_cursor,
    unsent,
};
use crate::summary::{ReadFailure, Reason};

const PROVIDER: &str = "azure-devops";
const TTL_MS: i64 = 30_000;
const PREVIEW_TTL_MS: i64 = 60_000;
const MERGED_PREVIEW_TTL_MS: i64 = 10 * 60_000;
const CHECKS_TTL_MS: i64 = 15_000;
const VIEWER_TTL_MS: i64 = 10 * 60_000;
const FILTERED_READS: usize = 5;
/// How many files of a diff are read at once, and how many `az` of its may run
/// among all the diffs.
const FILE_CONCURRENCY: usize = 4;
const DIFF_SPAWNS: usize = 2 * FILE_CONCURRENCY;
const BLOB_BATCH_FILES: usize = 100;
const LOCATIONS: usize = 128;
const CHANGE_LISTS: usize = 32;

const MISSING: &str = "Azure CLI (`az`) with the Azure DevOps extension is required. Install `az`, then run `az extension add --name azure-devops`.";
const UNAUTHENTICATED: &str = "Azure CLI is not signed in. Run `az login` and retry.";

/// The reader of the pages, and what it knows that does not change: where a
/// pull request's repository is, and what a pushed iteration holds.
pub(crate) struct AzurePages {
    pub(crate) az: Az,
    spawns: Semaphore,
    locations: Mutex<IndexMap<String, Location>>,
    iterations: Mutex<IndexMap<String, Vec<Iteration>>>,
    changes: Mutex<IndexMap<String, Arc<Changes>>>,
}

fn recall<V: Clone>(cache: &Mutex<IndexMap<String, V>>, key: &str) -> Option<V> {
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    let held = cache.shift_remove(key)?;
    cache.insert(key.to_owned(), held.clone());
    Some(held)
}

fn remember<V>(cache: &Mutex<IndexMap<String, V>>, capacity: usize, key: String, value: V) {
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    cache.shift_remove(&key);
    while cache.len() >= capacity {
        cache.shift_remove_index(0);
    }
    cache.insert(key, value);
}

impl AzurePages {
    pub(crate) fn new(az: Az) -> Self {
        Self {
            az,
            spawns: Semaphore::new(DIFF_SPAWNS),
            locations: Mutex::default(),
            iterations: Mutex::default(),
            changes: Mutex::default(),
        }
    }

    pub(crate) async fn pull(&self, cwd: &str, number: u64) -> Result<Pull, AzError> {
        let pull = self.az.pull(cwd, number).await?;
        if let Some(location) = &pull.location {
            let key = format!("{cwd} {number}");
            remember(&self.locations, LOCATIONS, key, location.clone());
        }
        Ok(pull)
    }

    async fn location_of(&self, cwd: &str, number: u64) -> Result<Option<Location>, AzError> {
        if let Some(held) = recall(&self.locations, &format!("{cwd} {number}")) {
            return Ok(Some(held));
        }
        Ok(self.pull(cwd, number).await?.location)
    }

    /// The blob of each file the latest iteration changes, and whether the
    /// list was followed to its end (`getFileRevisions`).
    pub(crate) async fn head_blobs(
        &self,
        cwd: &str,
        number: u64,
    ) -> Result<(HashMap<String, String>, bool), AzError> {
        let Some((location, iterations)) = self.scope(cwd, number, None).await? else {
            return Ok((HashMap::new(), false));
        };
        let Some(latest) = iterations.last() else {
            return Ok((HashMap::new(), true));
        };
        let listed = self.changes(cwd, &location, number, latest.id).await?;
        let blobs = listed
            .files
            .iter()
            .filter_map(|change| Some((change.path.clone(), change.object_id.clone()?)));
        Ok((blobs.collect(), !listed.truncated))
    }

    /// A later slice of a diff names its iteration, which the list it was cut
    /// from already holds.
    async fn scope(
        &self,
        cwd: &str,
        number: u64,
        iteration: Option<i64>,
    ) -> Result<Option<(Location, Vec<Iteration>)>, AzError> {
        let Some(location) = self.location_of(cwd, number).await? else {
            return Ok(None);
        };
        let key = format!("{cwd} {number}");
        if let Some(held) = recall(&self.iterations, &key)
            && iteration.is_some_and(|wanted| held.iter().any(|one| one.id == wanted))
        {
            return Ok(Some((location, held)));
        }
        let found = self.az.iterations(cwd, &location, number).await?;
        remember(&self.iterations, LOCATIONS, key, found.clone());
        Ok(Some((location, found)))
    }

    async fn changes(
        &self,
        cwd: &str,
        location: &Location,
        number: u64,
        iteration: i64,
    ) -> Result<Arc<Changes>, AzError> {
        let key = format!("{cwd} {number} {iteration}");
        if let Some(held) = recall(&self.changes, &key) {
            return Ok(held);
        }
        let found = self.az.changes(cwd, location, number, iteration).await?;
        let found = Arc::new(found);
        remember(&self.changes, CHANGE_LISTS, key, Arc::clone(&found));
        Ok(found)
    }

    async fn item(
        &self,
        cwd: &str,
        location: &Location,
        path: &str,
        commit: &str,
    ) -> Result<Item, AzError> {
        let _permit = self.spawns.acquire().await.map_err(|_| AzError::Failed)?;
        self.az.item(cwd, location, path, commit).await
    }

    async fn blobs(
        &self,
        cwd: &str,
        location: &Location,
        ids: &[&str],
    ) -> Result<HashMap<String, Item>, AzError> {
        let _permit = self.spawns.acquire().await.map_err(|_| AzError::Failed)?;
        self.az.blobs(cwd, location, ids).await
    }

    /// Both sides of a file; Azure fails a read of one that is not there.
    async fn texts(
        &self,
        cwd: &str,
        location: &Location,
        iteration: &Iteration,
        kind: &str,
        old_path: &str,
        path: &str,
    ) -> Result<(Item, Item), AzError> {
        let old = async {
            match kind {
                "new" => Ok(Item::default()),
                _ => {
                    self.item(cwd, location, old_path, &iteration.merge_base)
                        .await
                }
            }
        };
        let new = async {
            match kind {
                "deleted" => Ok(Item::default()),
                _ => self.item(cwd, location, path, &iteration.head).await,
            }
        };
        let (old, new) = join(old, new).await;
        Ok((old?, new?))
    }

    /// The two sides of one file of a diff, `None` where they cannot be read.
    async fn read_file(
        &self,
        cwd: &str,
        location: &Location,
        iteration: &Iteration,
        change: &Change,
        held: Option<(Item, Item)>,
    ) -> Result<Option<(Item, Item)>, AzError> {
        if held.is_some() {
            return Ok(held);
        }
        let (kind, old, new) = (change.kind, &change.old_path, &change.path);
        match self.texts(cwd, location, iteration, kind, old, new).await {
            Ok(texts) => Ok(Some(texts)),
            // A refused sign-in and a rate limit reach the caller.
            Err(error) if error.is_of_the_request() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// One slice of the patch, from `cursor`.
    async fn diff(&self, cwd: &str, number: u64, cursor: Option<&str>) -> Result<Value, AzError> {
        let cursor = cursor.and_then(parse_diff_cursor);
        let empty = || json!({ "patch": "", "truncated": false, "nextCursor": null });
        let wanted = cursor.as_ref().map(|cursor| cursor.iteration);
        let Some((location, iterations)) = self.scope(cwd, number, wanted).await? else {
            return Ok(empty());
        };
        let iteration = match &cursor {
            None => iterations.last(),
            Some(cursor) => iterations.iter().find(|one| one.id == cursor.iteration),
        };
        let Some(iteration) = iteration else {
            return Ok(empty());
        };
        let listed = self.changes(cwd, &location, number, iteration.id).await?;
        let files = &listed.files;
        let mut patch = String::new();
        let mut truncated = listed.truncated;
        let (mut sections, mut edits) = (0, 0);
        let mut index = cursor.as_ref().map_or(0, |cursor: &DiffCursor| cursor.file);
        let mut full = false;
        let mut blobs = HashMap::new();
        let mut blobs_until = index;
        while !full && index < files.len() {
            if index >= blobs_until {
                blobs_until = index + BLOB_BATCH_FILES;
                let batch = &files[index..files.len().min(blobs_until)];
                let mut ids = Vec::new();
                for change in batch {
                    ids.extend(blob_ids(change));
                }
                blobs = match self.blobs(cwd, &location, &ids).await {
                    Ok(found) => found,
                    // Reads of each file then answer, or fail.
                    Err(error) if error.is_of_the_request() => HashMap::new(),
                    Err(error) => return Err(error),
                };
            }
            let width = batch_width(sections, patch.len(), edits);
            let end = files.len().min(index + width).min(blobs_until);
            let mut reads = Vec::with_capacity(end - index);
            for change in &files[index..end] {
                let held = from_blobs(change, &blobs);
                reads.push(self.read_file(cwd, &location, iteration, change, held));
            }
            let read = join_all(reads).await.into_iter();
            let read = read.collect::<Result<Vec<_>, _>>()?;
            for (change, texts) in files[index..end].iter().zip(read) {
                // Each comparison runs without a break, so let others run.
                tokio::task::yield_now().await;
                let file: FilePatch = match texts {
                    Some((old, new)) => file_patch(change, &old, &new),
                    None => unreadable(change),
                };
                patch.push_str(&file.section);
                sections += 1;
                edits += file.edits;
                truncated |= file.truncated;
                index += 1;
                // A file is taken before the budgets are looked at, so that one
                // over them cannot stall the cursor.
                if patch.len() >= MAX_SLICE_BYTES
                    || edits + MAX_FILE_EDITS > MAX_SLICE_EDITS
                    || sections >= MAX_SLICE_FILES
                    || file.abandoned
                {
                    full = true;
                    break;
                }
            }
        }
        let next = (index < files.len()).then(|| format!("{}:{index}", iteration.id));
        Ok(json!({ "patch": patch, "truncated": truncated, "nextCursor": next }))
    }
}

/// Equal blob ids prove that a rename has no changed bytes, binary or not.
fn identical_rename(change: &Change) -> bool {
    change.kind == "rename-pure"
        && change.original_object_id.is_some()
        && change.original_object_id == change.object_id
}

/// The blobs a file's two sides need, as the change list names them.
fn blob_ids(change: &Change) -> Vec<&str> {
    let old = change.original_object_id.as_deref();
    let old = old.filter(|_| change.kind != "new");
    let new = change.object_id.as_deref();
    let new = new.filter(|_| change.kind != "deleted");
    if identical_rename(change) {
        return Vec::new();
    }
    [old, new].into_iter().flatten().collect()
}

fn from_blobs(change: &Change, blobs: &HashMap<String, Item>) -> Option<(Item, Item)> {
    if identical_rename(change) {
        return Some((Item::default(), Item::default()));
    }
    let side = |absent: &str, id: &Option<String>| match change.kind == absent {
        true => Some(Item::default()),
        false => blobs.get(&id.as_deref()?.to_lowercase()).cloned(),
    };
    Some((
        side("new", &change.original_object_id)?,
        side("deleted", &change.object_id)?,
    ))
}

/// Files read past the end of a slice are read again, so fewer are asked for
/// as it fills.
fn batch_width(sections: usize, bytes: usize, edits: usize) -> usize {
    if sections == 0 {
        return FILE_CONCURRENCY;
    }
    let admits = |left: usize, spent: usize| {
        let each = (spent as f64 / sections as f64).max(1.0);
        (left as f64 / each).ceil() as usize
    };
    FILE_CONCURRENCY
        .min(MAX_SLICE_FILES.saturating_sub(sections))
        .min(admits(MAX_SLICE_BYTES.saturating_sub(bytes), bytes))
        .min(admits(
            MAX_SLICE_EDITS.saturating_sub(MAX_FILE_EDITS + edits),
            edits,
        ))
        .max(1)
}

/// `rollupCheckStatuses`.
fn rollup(checks: &[Value]) -> Option<&'static str> {
    let any = |wanted: &[&str]| {
        let status = |check: &Value| wanted.iter().any(|status| check["status"] == *status);
        checks.iter().any(status)
    };
    if any(&["failure", "cancelled"]) {
        Some("failing")
    } else if any(&["pending", "action-required"]) {
        Some("pending")
    } else {
        any(&["success"]).then_some("passing")
    }
}

/// Upstream's `PullRequestError` for a failed `operation`.
pub(crate) fn unavailable(error: AzError, operation: &str) -> Value {
    let requirement = match error {
        AzError::Missing => Some(("cli-missing", MISSING)),
        AzError::Auth => Some(("cli-unauthenticated", UNAUTHENTICATED)),
        _ => None,
    };
    if let Some((reason, requirement)) = requirement {
        return json!({
            "_tag": "PullRequestUnavailableError",
            "reason": reason,
            "provider": PROVIDER,
            "requirement": requirement,
        });
    }
    let mut wire = json!({
        "_tag": "PullRequestOperationError",
        "operation": operation,
        "detail": error.to_string(),
    });
    if error == AzError::NotFound {
        wire["reason"] = json!("not-found");
    }
    wire
}

fn unread(repository: &Repository, error: Option<AzError>) -> Value {
    let mut said = json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": format!("{} could not be read.", repository.name),
    });
    if let Some(reason) = error.map(AzError::reason)
        && reason != "failed"
    {
        said["reason"] = json!(reason);
    }
    said
}

fn row(pull: &Pull) -> ListRow {
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("title", json!(pull.title));
    put("url", json!(pull.url));
    put("author", json!(pull.author));
    put("headBranch", json!(pull.head_branch));
    put("baseBranch", json!(pull.base_branch));
    put("state", json!(pull.state));
    put("isDraft", json!(pull.is_draft));
    put("mergeability", json!(pull.mergeability));
    // Azure says no line counts.
    put("additions", json!(0));
    put("deletions", json!(0));
    put("createdAt", json!(pull.created_at));
    put("labels", json!(pull.labels));
    ListRow {
        repository: None,
        number: pull.number,
        node_id: None,
        updated_at: pull.updated_at.clone(),
        is_draft: pull.is_draft,
        review_decision: None,
        checks_state: None,
        requested: pull.reviewer_logins(),
        team_requested: false,
        stack: None,
        fields,
    }
}

/// The Azure DevOps projects' part of a list.
#[derive(Default)]
pub(crate) struct AzureListed {
    pub listed: Listed,
    /// Why nothing of a host could be read, for a list that has nothing else.
    pub failure: Option<AzError>,
}

/// One repository's part of the list.
struct Part {
    entries: Vec<Value>,
    errors: Vec<Value>,
    truncated: bool,
    next: Option<String>,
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

    fn text(&self, name: &str, absent: &'static str) -> &str {
        self.input[name].as_str().unwrap_or(absent)
    }
}

impl Listing {
    pub(crate) async fn azure_viewer(
        &self,
        pages: &AzurePages,
        host: &str,
        cwd: &str,
    ) -> Result<String, AzError> {
        let key = format!("azure viewer {host}");
        if let Some(Value::String(held)) = self.held(&key, VIEWER_TTL_MS, VIEWER_TTL_MS) {
            return Ok(held);
        }
        let login = pages.az.viewer(cwd).await?;
        self.hold(key, json!(login));
        Ok(login)
    }

    /// One slice of a repository's list, from `cursor`.
    async fn azure_slice(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let author = asked
            .filters()
            .and_then(|filters| filters["author"].as_str());
        let wanted = Wanted {
            repository: &repository.name,
            state: asked.text("state", "open"),
            involvement: asked.text("involvement", "all"),
            viewer,
            author: author.map(|author| author_filter(author, viewer)),
            limit: asked.limit,
            skip: cursor.map_or(0, |cursor| cursor.delivered),
        };
        let observed = self.clock.now_millis();
        let found = match pages.az.list(&repository.root, &wanted).await {
            Ok(found) => found,
            Err(error) => {
                return Part {
                    entries: Vec::new(),
                    errors: vec![unread(repository, Some(error))],
                    // The same slice is tried again with the next load.
                    truncated: cursor.is_some(),
                    next: cursor.and(given).map(str::to_owned),
                };
            }
        };
        let rows: Vec<ListRow> = found.items.iter().map(row).collect();
        // What the list does not say passes a filter on it.
        let filters = asked.filters().map(|filters| {
            let mut filters = filters.clone();
            if let Some(filters) = filters.as_object_mut() {
                filters.remove("review");
                filters.remove("checks");
            }
            filters
        });
        let entries = rows
            .iter()
            .filter(|row| unsent(row, cursor))
            .filter(|row| matches_filters(row, filters.as_ref(), viewer))
            .map(|row| {
                let mut entry = entry(repository, row, viewer, observed);
                entry["provider"] = json!(PROVIDER);
                entry
            })
            .collect();
        let oldest = rows.iter().map(|row| row.updated_at.as_str()).min();
        let next = oldest.filter(|_| found.truncated).map(|oldest| {
            let fetched: Vec<(u64, &str)> = rows
                .iter()
                .map(|row| (row.number, row.updated_at.as_str()))
                .collect();
            let advance = usize::try_from(found.advance).unwrap_or(usize::MAX);
            cursor_at(cursor, oldest, &fetched, advance)
        });
        Part {
            entries,
            errors: Vec::new(),
            truncated: found.truncated,
            next,
        }
    }

    /// Reads a repository until it has a page of rows that pass the filters.
    async fn azure_repository(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let mut part = self
            .azure_slice(pages, repository, viewer, asked, cursor, given)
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
                .azure_slice(pages, repository, viewer, asked, Some(&at), given)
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

    /// The Azure DevOps projects' part of `pullRequests.list`. `cursors` are
    /// those of a list that is carried on, which reads only what they name.
    pub(crate) async fn azure_list(
        &self,
        pages: &AzurePages,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
        cursors: Option<&HashMap<String, Cursor>>,
    ) -> AzureListed {
        let mut found = AzureListed::default();
        let listed = &mut found.listed;
        let asked = Asked { input, limit };
        let mut hosts: Vec<(&str, &str)> = Vec::new();
        for repository in repositories {
            if !hosts.iter().any(|(host, _)| *host == repository.host) {
                hosts.push((&repository.host, &repository.root));
            }
        }
        let viewers = hosts
            .iter()
            .map(|&(host, root)| self.azure_viewer(pages, host, root));
        let viewers = join_all(viewers).await;
        let mut readable: Vec<(&Repository, &str)> = Vec::new();
        for (&(host, _), viewer) in hosts.iter().zip(&viewers) {
            let detail = match viewer {
                Ok(login) => {
                    listed.viewers.insert(host.to_owned(), json!(login));
                    listed.read = true;
                    Value::Null
                }
                Err(AzError::Missing) => json!(MISSING),
                Err(AzError::Auth) => json!(UNAUTHENTICATED),
                Err(error) => json!(error.to_string()),
            };
            let on_host = repositories.iter().filter(|r| r.host == host);
            listed.providers.push(json!({
                "host": host,
                "kind": PROVIDER,
                "searchesOnHost": false,
                // Nothing is written to Azure DevOps yet.
                "actions": ACTIONS,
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
                        found.failure.get_or_insert(*error);
                        listed.errors.push(unread(repository, None));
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
            self.azure_repository(pages, repository, viewer, &asked, cursor, given)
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

    /// `pullRequests.detail` of an Azure DevOps pull request.
    pub(crate) async fn azure_detail(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let detail = self.azure_read(pages, repository, number).await;
        let detail = detail.map_err(|error| unavailable(error, "detail"))?;
        self.hold_about(key, About::of(repository, number), detail.clone());
        self.seed_checks(repository, number, &detail);
        Ok(detail)
    }

    async fn azure_read(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, AzError> {
        let cwd = &repository.root;
        let observed_at = self.clock.now_millis();
        let pull = pages.pull(cwd, number).await?;
        let location = pull.location.as_ref();
        // The head and the number of files; the trial merge's source commit can
        // lag behind a push.
        let files = async {
            let Some(location) = location else {
                return (None, 0);
            };
            let found = pages.az.iterations(cwd, location, number).await;
            let Some(latest) = found.unwrap_or_default().pop() else {
                return (None, 0);
            };
            let listed = pages.changes(cwd, location, number, latest.id).await;
            let count = listed.map_or(0, |listed| listed.files.len());
            (Some(latest.head), count)
        };
        let labels = async {
            let found = match location {
                Some(location) => pages.az.labels(cwd, location, number).await.ok(),
                None => None,
            };
            found.unwrap_or_else(|| pull.labels.clone())
        };
        let checks = pages.az.policy_checks(cwd, number, pull.is_draft);
        let ((head, changed_files), checks, labels) = join3(files, checks, labels).await;
        let viewer = self.azure_viewer(pages, &repository.host, cwd).await?;
        let actions = json!(ACTIONS);
        let mut detail = json!({
            "provider": PROVIDER,
            "capabilities": {
                "diff": true,
                "comment": false,
                "actions": actions,
                "mergeMethods": MERGE_METHODS,
                "search": false,
                "reactions": false,
                "mentions": false,
                "referenceSigils": [],
                "review": {
                    "inlineComment": false,
                    "reply": false,
                    "resolve": false,
                    "verdicts": [],
                },
                "reviewers": {
                    "request": true,
                    "listCandidates": false,
                    "searchCandidates": false,
                },
                "edit": { "changeRequest": true, "comment": false },
                "viewedFiles": "environment",
            },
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
            "mergeability": pull.mergeability,
            "additions": 0,
            "deletions": 0,
            "changedFiles": changed_files,
            "headBranch": pull.head_branch,
            "baseBranch": pull.base_branch,
            "createdAt": pull.created_at,
            "updatedAt": pull.updated_at,
            "observedAt": observed_at,
            "mergedAt": pull.merged_at(),
            "closedAt": pull.closed_at(),
            "reviewers": pull.reviewers,
            "labels": labels,
            "checks": checks.unwrap_or_default(),
            "mergeCapabilities": { "merge": true, "squash": true, "rebase": false },
            "viewerPermissions": {
                "actions": actions,
                "comment": false,
                "resolve": false,
                "verdicts": [],
                "requestReviewers": true,
            },
            "viewer": viewer,
            "autoMergeEnabled": pull.auto_merge,
        });
        if let Some(head) = head {
            detail["headSha"] = json!(head);
        }
        if let Some(method) = pull.auto_merge_method {
            detail["autoMergeMethod"] = json!(method);
        }
        Ok(detail)
    }

    /// `pullRequests.checks`.
    pub(crate) async fn azure_checks(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let read = async {
            let pull = pages.pull(&repository.root, number).await?;
            let checks = pages
                .az
                .policy_checks(&repository.root, number, pull.is_draft)
                .await?;
            Ok::<_, AzError>(json!({ "state": pull.state, "checks": checks }))
        };
        read.await.map_err(|error| unavailable(error, "checks"))
    }

    /// The same as a page asks for it, held a short while.
    pub(crate) async fn azure_asked_checks(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let key = ref_key("checks", repository, number);
        if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
            return Ok(held);
        }
        let at = self.clock.now_millis();
        let mut checks = self.azure_checks(pages, repository, number).await?;
        checks["observedAt"] = json!(at);
        self.hold_about(key, About::of(repository, number), checks.clone());
        Ok(checks)
    }

    /// `pullRequests.preview`, of a detail already held where there is one.
    pub(crate) async fn azure_preview(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        const FIELDS: [&str; 9] = [
            "projectId",
            "repository",
            "number",
            "title",
            "url",
            "author",
            "state",
            "isDraft",
            "createdAt",
        ];
        let detail = ref_key("detail", repository, number);
        if let Some(held) = self.held(&detail, PREVIEW_TTL_MS, MERGED_PREVIEW_TTL_MS) {
            let fields = FIELDS
                .into_iter()
                .filter_map(|field| Some((field.to_owned(), held.get(field)?.clone())));
            return Ok(Value::Object(fields.collect()));
        }
        let key = ref_key("preview", repository, number);
        if let Some(held) = self.held(&key, PREVIEW_TTL_MS, MERGED_PREVIEW_TTL_MS) {
            return Ok(held);
        }
        let pull = pages.pull(&repository.root, number).await;
        let pull = pull.map_err(|error| unavailable(error, "preview"))?;
        let preview = json!({
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": pull.number,
            "title": pull.title,
            "url": pull.url,
            "author": pull.author,
            "state": pull.state,
            "isDraft": pull.is_draft,
            "createdAt": pull.created_at,
        });
        self.hold_about(key, About::of(repository, number), preview.clone());
        Ok(preview)
    }

    /// A pull request as the sync of linked ones reads it, never an earlier
    /// answer.
    async fn azure_summarized(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, AzError> {
        let observed_at = self.clock.now_millis();
        let pull = pages.pull(&repository.root, number).await?;
        let checks = pages
            .az
            .policy_checks(&repository.root, number, pull.is_draft)
            .await;
        let mut summary = json!({
            "provider": PROVIDER,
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
            "mergeability": pull.mergeability,
        });
        // Left out keeps the last known state; `null` would claim no checks.
        if let Ok(checks) = checks {
            summary["checksState"] = json!(rollup(&checks));
        }
        Ok(summary)
    }

    pub(crate) async fn azure_summary(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let read = self.azure_summarized(pages, repository, number).await;
        read.map_err(|error| ReadFailure {
            reason: match error {
                AzError::Auth => Reason::Unauthenticated,
                AzError::NotFound => Reason::NotFound,
                AzError::RateLimit => Reason::RateLimited(None),
                _ => Reason::Failed,
            },
            detail: error.to_string(),
            operation: "summary",
        })
    }

    /// `pullRequests.summary` of a pull request on Azure DevOps, held a short
    /// while; `None` for one on another forge.
    pub(crate) async fn asked_azure_summary(
        &self,
        reference: &Value,
    ) -> Option<Result<Value, Value>> {
        let (pages, repository) = self.on_azure(reference).await?;
        let number = reference["number"].as_u64().unwrap_or_default();
        let key = ref_key("summary", &repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Some(Ok(held));
        }
        let read = self.azure_summarized(pages, &repository, number).await;
        let read = read.map_err(|error| unavailable(error, "summary"));
        if let Ok(summary) = &read {
            let about = About::of(&repository, number);
            self.readings.note(about.clone(), summary);
            self.hold_about(key, about, summary.clone());
        }
        Some(read)
    }

    /// `pullRequests.activity` of an Azure DevOps pull request.
    pub(crate) async fn azure_activity(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let location = pages.location_of(&repository.root, number).await;
        let location = location.map_err(|error| unavailable(error, "activity"))?;
        let threads = match &location {
            Some(location) => pages
                .az
                .threads(&repository.root, location, number)
                .await
                .ok(),
            None => None,
        };
        let truncated = threads.is_none();
        let comments = threads.unwrap_or_default();
        Ok(json!({
            "commentCount": comments.len(),
            "comments": comments,
            "commentsTruncated": truncated,
            "reviewThreads": [],
            "commits": [],
        }))
    }

    /// `pullRequests.diff` of an Azure DevOps pull request. Azure lists no
    /// commits, so there is only the whole change.
    pub(crate) async fn azure_diff(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let cursor = input["cursor"].as_str();
        let read = pages.diff(&repository.root, number, cursor).await;
        read.map_err(|error| unavailable(error, "diff"))
    }

    /// Both sides of one file of the change, as its latest iteration has them.
    pub(crate) async fn azure_file_contents(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let cwd = &repository.root;
        let text = |name: &str| input[name].as_str().unwrap_or_default();
        let read = async {
            let scope = pages.scope(cwd, number, None).await?;
            let found = scope.and_then(|(location, mut iterations)| {
                iterations.pop().map(|latest| (location, latest))
            });
            let Some((location, latest)) = found else {
                return Ok::<_, AzError>(json!({ "oldContents": "", "newContents": "" }));
            };
            let (old, new) = pages
                .texts(
                    cwd,
                    &location,
                    &latest,
                    text("changeType"),
                    text("oldPath"),
                    text("newPath"),
                )
                .await?;
            Ok(json!({ "oldContents": old.contents, "newContents": new.contents }))
        };
        read.await
            .map_err(|error| unavailable(error, "diffFileContents"))
    }
}
