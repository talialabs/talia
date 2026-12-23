//! A Cursor Origin repository's pull requests on the pages: the list, one of
//! them, its conversation, checks and changes (`OriginPullRequestProvider`).
//! What is written is in `origin_write.rs`.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use futures_util::future::{join, join_all, join3, join4};
use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::answers::About;
use crate::bitbucket::unwaited;
use crate::detail::ref_key;
use crate::github::retry_hint;
use crate::github::rows::ListRow;
use crate::gitlab_page::Listed;
use crate::list::{
    Cursor, Listing, Repository, cursor_at, entry, lock, matches_filters, parse_cursor, unsent,
};
use crate::origin::{
    HOST, Kind, Origin, OriginError, OriginHost, recovered, repository_path, segment, unavailable,
};
use crate::origin_json::{
    Actor, Avatars, CheckRuns, Comments, Commits, Files, GitRef, Mergeability, Paged, Pull, Pulls,
    Repo, Reviews, UNKNOWN_TIME, avatars_in, patch_of, threads, token_key,
};
use crate::origin_write;
use crate::summary::{ReadFailure, Reason};

const PROVIDER: &str = "cursor-origin";
/// Upstream's page size, and how far a list of one pull request is followed.
const PAGE: usize = 100;
const MAX_PAGES: usize = 10;
const FILTERED_READS: usize = 5;
/// How many places in lists are remembered.
const PLACES: usize = 256;
const TTL_MS: i64 = 60_000;
const CHECKS_TTL_MS: i64 = 15_000;
/// Opening a pull request asks for its detail, checks and conversation at
/// once: reads this close together share one request.
const SHARED_MS: i64 = 1_000;
const TIP_MS: i64 = 2_000;
/// How the keys of the bases' heads begin.
pub(crate) const BASE_TIP: &str = "origin tip ";
const SETTINGS_MS: i64 = 5 * 60_000;
/// What two commits decide does not change.
const COMMITS_MS: i64 = 60 * 60_000;

const EXPIRED: &str =
    "This list position has expired. Refresh the list to load more pull requests.";

/// The reader of the pages, and what it knows that Origin has no room for or
/// does not say.
pub(crate) struct OriginPages {
    pub(crate) origin: Arc<Origin>,
    /// Pictures by the ids of people, empty for one without.
    avatars: Mutex<Avatars>,
    /// Held while the program reads pictures, so that it runs once.
    reading: tokio::sync::Mutex<()>,
    /// Where a list carries on, by the name a cursor has for it.
    places: Mutex<IndexMap<String, String>>,
}

/// A list's items as far as it was followed, and whether more follow.
struct Items<T> {
    items: Vec<T>,
    truncated: bool,
}

fn query(pairs: &[(&str, &str)]) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.extend_pairs(pairs);
    query.finish()
}

impl OriginPages {
    pub(crate) fn new(host: OriginHost) -> Self {
        Self {
            origin: host.0,
            avatars: Mutex::default(),
            reading: tokio::sync::Mutex::default(),
            places: Mutex::default(),
        }
    }

    pub(crate) fn pull_path(name: &str, number: u64) -> Result<String, OriginError> {
        Ok(format!("{}/pulls/{number}", repository_path(name)?))
    }

    /// Every page of the list at `path`, up to `MAX_PAGES`.
    async fn pages<P: Paged + DeserializeOwned>(
        &self,
        cwd: &str,
        path: &str,
    ) -> Result<Items<P::Item>, OriginError> {
        let size = PAGE.to_string();
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut asked = vec![("pageSize", size.as_str())];
            asked.extend(token.as_deref().map(|token| ("pageToken", token)));
            let path = format!("{path}?{}", query(&asked));
            let page: P = self.origin.get(cwd, &path).await?;
            let (found, next) = page.taken();
            items.extend(found);
            let Some(next) = next else {
                return Ok(Items {
                    items,
                    truncated: false,
                });
            };
            // A token seen before would only read the same pages again.
            if !seen.insert(next.clone()) {
                break;
            }
            token = Some(next);
        }
        Ok(Items {
            items,
            truncated: true,
        })
    }

    fn missing(&self, people: &[Option<&Actor>]) -> Vec<String> {
        let held = lock(&self.avatars);
        let ids = people.iter().filter_map(|actor| actor.as_ref()?.id());
        ids.filter(|id| !held.contains_key(*id))
            .map(str::to_owned)
            .collect()
    }

    /// Reads the pictures that `args` prints. One that cannot be read leaves
    /// initials in its place, not a page unread.
    async fn read_avatars(&self, cwd: &str, args: &[&str], wanted: &[String]) {
        let Ok(printed) = self.origin.execute(cwd, args).await else {
            return;
        };
        let Ok(printed) = serde_json::from_str::<Value>(&printed) else {
            return;
        };
        let mut held = lock(&self.avatars);
        avatars_in(&printed, &mut held);
        for id in wanted {
            held.entry(id.clone()).or_default();
        }
    }

    /// The pictures of `people`, read once for as long as the server runs.
    async fn avatars_of(&self, cwd: &str, people: &[Option<&Actor>], args: &[&str]) -> Avatars {
        if !self.missing(people).is_empty() {
            let _reading = self.reading.lock().await;
            let missing = self.missing(people);
            if !missing.is_empty() {
                self.read_avatars(cwd, args, &missing).await;
            }
        }
        lock(&self.avatars).clone()
    }

    /// Starts the pictures beside the first list, which needs them.
    async fn first_avatars(&self, cwd: &str, args: &[&str]) {
        let _reading = self.reading.lock().await;
        if lock(&self.avatars).is_empty() {
            self.read_avatars(cwd, args, &[]).await;
        }
    }

    fn place(&self, token: String) -> String {
        let key = token_key(&token);
        let mut places = lock(&self.places);
        places.shift_remove(&key);
        while places.len() >= PLACES {
            places.shift_remove_index(0);
        }
        places.insert(key.clone(), token);
        key
    }

    /// `listChangeRequests`: one page, and the name of where it ended.
    async fn slice(
        &self,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
    ) -> Result<(Vec<ListRow>, Option<String>), OriginError> {
        let path = repository_path(&repository.name)?;
        let resume = cursor.and_then(|cursor| cursor.resume_after.as_ref());
        let token = match resume {
            None => None,
            Some(place) => match lock(&self.places).get(place) {
                Some(token) => Some(token.clone()),
                None => {
                    return Err(OriginError {
                        expired: true,
                        ..OriginError::new(Kind::Failed, EXPIRED)
                    });
                }
            },
        };
        let state = asked.state();
        let size = asked.limit.clamp(1, PAGE).to_string();
        let mut pairs = vec![
            ("state", state),
            ("pageSize", size.as_str()),
            ("sortBy", "updated"),
        ];
        if asked.input["involvement"] == "authored" {
            pairs.push(("author", viewer));
        }
        pairs.extend(token.as_deref().map(|token| ("pageToken", token)));
        let path = format!("{path}/pulls?{}", query(&pairs));
        let cwd = repository.root.as_str();
        let args = list_args(&repository.name, state, &size);
        let (page, ()) = join(
            self.origin.get::<Pulls>(cwd, &path),
            self.first_avatars(cwd, &args),
        )
        .await;
        let (pulls, next) = page?.taken();
        // `origin` prints a list's first page alone.
        let avatars = match cursor {
            None => {
                let people: Vec<_> = pulls.iter().map(|pull| pull.author.as_ref()).collect();
                self.avatars_of(cwd, &people, &args).await
            }
            Some(_) => lock(&self.avatars).clone(),
        };
        let rows = pulls.iter().map(|pull| pull.row(&avatars)).collect();
        Ok((rows, next.map(|token| self.place(token))))
    }
}

fn list_args<'a>(name: &'a str, state: &'a str, size: &'a str) -> [&'a str; 10] {
    [
        "pr", "list", "-R", name, "-s", state, "-L", size, "--json", "author",
    ]
}

/// `origin pr view` of one pull request, printing `fields`.
fn view_args<'a>(name: &'a str, number: &'a str, fields: &'a str) -> [&'a str; 7] {
    ["pr", "view", number, "-R", name, "--json", fields]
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

    fn state(&self) -> &str {
        self.input["state"].as_str().unwrap_or("open")
    }
}

/// One repository's part of the list.
struct Part {
    entries: Vec<Value>,
    errors: Vec<Value>,
    truncated: bool,
    next: Option<String>,
}

/// The Origin projects' part of a list.
#[derive(Default)]
pub(crate) struct OriginListed {
    pub listed: Listed,
    /// Why nothing could be read, for a list that has nothing else.
    pub failure: Option<OriginError>,
}

/// `told` for an error of the repository's own read, whose kind is said; not
/// for one that stopped the whole host.
fn unread(repository: &Repository, error: &OriginError, told: bool) -> Value {
    let name = &repository.name;
    let message = match error {
        OriginError {
            kind: Kind::RateLimited,
            retry_at: Some(at),
            ..
        } => format!(
            "Reads of {name} are paused due to a rate limit. {}",
            retry_hint(*at)
        ),
        error if error.expired => format!("{name} could not be read. {}", error.detail),
        _ => format!("{name} could not be read."),
    };
    let mut said = json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": message,
    });
    let reason = match error.kind {
        Kind::MissingTool => "missing-tool",
        Kind::Unauthenticated => "unauthenticated",
        Kind::RateLimited => "rate-limited",
        Kind::NotFound => "not-found",
        Kind::Failed => return said,
    };
    if told {
        said["reason"] = json!(reason);
    }
    said
}

fn failure(error: &OriginError) -> ReadFailure {
    ReadFailure {
        reason: match error.kind {
            Kind::MissingTool => Reason::MissingTool,
            Kind::Unauthenticated => Reason::Unauthenticated,
            Kind::NotFound => Reason::NotFound,
            Kind::RateLimited => Reason::RateLimited(error.retry_at),
            Kind::Failed => Reason::Failed,
        },
        detail: error.detail.clone(),
        operation: "summary",
    }
}

impl Listing {
    /// One slice of a repository's list, from `cursor`.
    async fn origin_slice(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let observed = self.clock.now_millis();
        let read = pages.slice(repository, viewer, asked, cursor);
        let (rows, next) = match pages.origin.guarded(false, read).await {
            Ok(read) => read,
            Err(error) => {
                return Part {
                    entries: Vec::new(),
                    errors: vec![unread(repository, &error, true)],
                    // The same slice is tried again with the next load.
                    truncated: cursor.is_some(),
                    next: cursor.and(given).map(str::to_owned),
                };
            }
        };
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
        let shown = items
            .iter()
            .filter(|row| matches_filters(row, filters.as_ref(), viewer));
        let entries = shown.map(|row| {
            let mut entry = entry(repository, row, viewer, observed);
            entry["provider"] = json!(PROVIDER);
            entry
        });
        let entries = entries.collect();
        let next = next.map(|place| {
            // A page may be empty and still not be the last.
            let oldest = rows.iter().map(|row| row.updated_at.as_str()).min();
            let before = cursor.map(|cursor| cursor.updated_before.as_str());
            let boundary = oldest.or(before).unwrap_or(UNKNOWN_TIME);
            let fetched: Vec<(u64, &str)> = rows
                .iter()
                .map(|row| (row.number, row.updated_at.as_str()))
                .collect();
            let at = cursor_at(cursor, boundary, &fetched, items.len());
            format!("{at}|{place}")
        });
        Part {
            entries,
            errors: Vec::new(),
            truncated: next.is_some(),
            next,
        }
    }

    /// Reads a repository until it has a page of rows that pass the filters.
    async fn origin_repository(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let mut part = self
            .origin_slice(pages, repository, viewer, asked, cursor, given)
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
                .origin_slice(pages, repository, viewer, asked, Some(&at), given)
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

    /// The Origin projects' part of `pullRequests.list`. `cursors` are those of
    /// a list that is carried on, which reads only what they name.
    pub(crate) async fn origin_list(
        &self,
        pages: &OriginPages,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
        cursors: Option<&HashMap<String, Cursor>>,
    ) -> OriginListed {
        let mut found = OriginListed::default();
        let Some(first) = repositories.first() else {
            return found;
        };
        let listed = &mut found.listed;
        let asked = Asked { input, limit };
        // All of them are on the one host.
        let viewer = pages.origin.viewer(&first.root).await;
        let detail = match &viewer {
            Ok(login) => {
                listed.viewers.insert(HOST.to_owned(), json!(login));
                listed.read = true;
                Value::Null
            }
            Err(error) => json!(error.detail),
        };
        listed.providers.push(json!({
            "host": HOST,
            "kind": PROVIDER,
            "searchesOnHost": false,
            "actions": origin_write::ACTIONS,
            "projectCount": repositories.len(),
            "configured": viewer.is_ok(),
            "detail": detail,
        }));
        let selected = repositories
            .iter()
            .filter(|it| cursors.is_none_or(|cursors| cursors.contains_key(&it.key())));
        let viewer = match viewer {
            Ok(viewer) => viewer,
            Err(error) => {
                for repository in selected {
                    listed.errors.push(unread(repository, &error, false));
                    if let Some(given) = input["cursors"].get(repository.key()) {
                        listed.next.insert(repository.key(), given.clone());
                    }
                }
                found.failure = Some(error);
                return found;
            }
        };
        let selected: Vec<&Repository> = selected.collect();
        let reads = selected.iter().map(|repository| {
            let cursor = cursors.and_then(|cursors| cursors.get(&repository.key()));
            let given = input["cursors"][repository.key()].as_str();
            self.origin_repository(pages, repository, &viewer, &asked, cursor, given)
        });
        for (repository, part) in selected.iter().zip(join_all(reads).await) {
            listed.truncated |= part.truncated;
            listed.entries.extend(part.entries);
            listed.errors.extend(part.errors);
            if let Some(next) = part.next {
                listed.next.insert(repository.key(), json!(next));
            }
        }
        found
    }

    /// What `read` finds, or what another found of `key` less than `ttl` ago.
    /// An answer of null is asked for again.
    async fn origin_shared(
        &self,
        key: String,
        ttl: i64,
        about: Option<About>,
        read: impl Future<Output = Result<Value, OriginError>>,
    ) -> Result<Value, OriginError> {
        let shared = self.origin_shared_since(key, ttl, about, read).await?;
        Ok(shared.0)
    }

    /// [`Self::origin_shared`], with when the host was asked for the answer:
    /// by this caller, or by the one whose read is shared.
    async fn origin_shared_since(
        &self,
        key: String,
        ttl: i64,
        about: Option<About>,
        read: impl Future<Output = Result<Value, OriginError>>,
    ) -> Result<(Value, i64), OriginError> {
        let flight = self.flight(key.clone());
        let _flight = flight.lock().await;
        if let Some(held) = self.held_since(&key, ttl, ttl) {
            return Ok(held);
        }
        let about = about.map(|about| {
            let mark = self.mark(&about);
            (about, mark)
        });
        let asked_at = self.clock.now_millis();
        let found = Box::pin(read).await?;
        match about {
            _ if found.is_null() => return Ok((found, asked_at)),
            None => self.hold(key.clone(), found.clone()),
            // Not what was read before the pull request was changed.
            Some((about, mark)) => self.hold_read(key.clone(), about, mark, found.clone()),
        }
        self.dated(&key, asked_at);
        Ok((found, asked_at))
    }

    pub(crate) async fn origin_pull(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Pull, OriginError> {
        let read = self.origin_pull_since(pages, repository, number);
        Ok(read.await?.0)
    }

    async fn origin_pull_since(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<(Pull, i64), OriginError> {
        let path = OriginPages::pull_path(&repository.name, number)?;
        let read = async {
            let raw: Value = pages.origin.get(&repository.root, &path).await?;
            pull_of(&raw).map(|_| raw)
        };
        let key = ref_key("origin pull", repository, number);
        let about = About::of(repository, number);
        let shared = self.origin_shared_since(key, SHARED_MS, Some(about), read);
        let (raw, asked_at) = shared.await?;
        Ok((pull_of(&raw)?, asked_at))
    }

    /// The checks of a commit, and when the host was asked for them.
    async fn origin_runs(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        sha: Option<&str>,
    ) -> Result<(Vec<Value>, Option<i64>), OriginError> {
        let Some(sha) = sha else {
            return Ok((Vec::new(), None));
        };
        let path = repository_path(&repository.name)?;
        let path = format!("{path}/commits/{}/check-runs", segment(sha)?);
        let read = async {
            let found = pages.pages::<CheckRuns>(&repository.root, &path).await?;
            let checks: Vec<Value> = found.items.iter().map(|run| run.shown()).collect();
            Ok(json!(checks))
        };
        let key = format!("origin checks {path}");
        let shared = self.origin_shared_since(key, SHARED_MS, None, read);
        let (found, asked_at) = shared.await?;
        let checks = match found {
            Value::Array(checks) => checks,
            _ => Vec::new(),
        };
        Ok((checks, Some(asked_at)))
    }

    /// Whether the pull request merges without conflicts (`mergeabilityOf`).
    /// Origin prepares a merge for each version, with the base as it was then:
    /// while the base has not moved, that is the answer for one read of a ref.
    async fn origin_mergeability(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        pull: &Pull,
    ) -> Result<&'static str, OriginError> {
        let Some(head) = pull.head_sha().filter(|_| pull.state() == "open") else {
            return Ok("unknown");
        };
        let cwd = &repository.root;
        let path = repository_path(&repository.name)?;
        let base = segment(&format!("heads/{}", pull.base.name))?;
        let at = format!("{path}/git/ref/{base}");
        let tip = self.origin_shared(format!("{BASE_TIP}{at}"), TIP_MS, None, async {
            let found: GitRef = pages.origin.get(cwd, &at).await?;
            Ok(json!(found.sha()))
        });
        let tip = recovered(tip.await)?;
        let Some(tip) = tip.as_ref().and_then(Value::as_str) else {
            return Ok("unknown");
        };
        if pull.prepared_base() == Some(tip) {
            return Ok(pull.prepared_mergeability());
        }
        let number = pull.number();
        let asked = query(&[("expectedHeadSha", head)]);
        let at = format!("{path}/pulls/{number}/mergeability?{asked}");
        let key = format!("origin merges {at} {tip} {}", pull.base.name);
        let found = self.origin_shared(key, COMMITS_MS, None, async {
            let found: Mergeability = pages.origin.get(cwd, &at).await?;
            Ok(match found.of(head) {
                "unknown" => Value::Null,
                known => json!(known),
            })
        });
        let found = recovered(found.await)?;
        Ok(match found.as_ref().and_then(Value::as_str) {
            Some("mergeable") => "mergeable",
            Some("conflicting") => "conflicting",
            _ => "unknown",
        })
    }

    /// Which merges the repository takes, which seldom changes.
    async fn origin_merges(
        &self,
        pages: &OriginPages,
        repository: &Repository,
    ) -> Result<Value, OriginError> {
        let path = repository_path(&repository.name)?;
        let key = format!("origin merges of {path}");
        let read = self.origin_shared(key, SETTINGS_MS, None, async {
            let found: Repo = pages.origin.get(&repository.root, &path).await?;
            Ok(Repo::merges(Some(&found)))
        });
        Ok(recovered(read.await)?.unwrap_or_else(|| Repo::merges(None)))
    }

    /// `pullRequests.detail` of an Origin pull request.
    pub(crate) async fn origin_detail(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        let read = self.origin_read(pages, repository, number);
        let detail = pages.origin.guarded(false, read).await;
        let detail = detail.map_err(|error| unavailable(&error, "detail"))?;
        if self.mark(&about) == mark {
            let key = ref_key("detail", repository, number);
            self.hold_about(key, about, detail.clone());
            self.seed_checks(repository, number, &detail);
        }
        Ok(detail)
    }

    async fn origin_read(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, OriginError> {
        let cwd = &repository.root;
        let asked = number.to_string();
        let of_pull = async {
            let (pull, pull_at) = self.origin_pull_since(pages, repository, number).await?;
            let people = [pull.author.as_ref()];
            let args = view_args(&repository.name, &asked, "author");
            let (runs, avatars, mergeability) = join3(
                self.origin_runs(pages, repository, pull.head_sha()),
                pages.avatars_of(cwd, &people, &args),
                self.origin_mergeability(pages, repository, &pull),
            )
            .await;
            let (checks, runs_at) = recovered(runs)?.unwrap_or_default();
            // The older of the two reads, one of which may be another's.
            let observed = runs_at.map_or(pull_at, |at| at.min(pull_at));
            Ok::<_, OriginError>((pull, checks, avatars, mergeability?, observed))
        };
        let (of_pull, merges, viewer) = join3(
            of_pull,
            self.origin_merges(pages, repository),
            // Who reads is not what a person waits for: without it the page is
            // shown all the same.
            unwaited(pages.origin.viewer(cwd)),
        )
        .await;
        let (pull, checks, avatars, mergeability, observed) = of_pull?;
        let merges = merges?;
        let mut detail = Value::Object(pull.fields(&avatars));
        let own = json!({
            "provider": PROVIDER,
            "capabilities": origin_write::capabilities(),
            "projectId": repository.project_id,
            "projectTitle": repository.title,
            "workspaceRoot": repository.root,
            "repository": repository.name,
            "number": number,
            "body": pull.body.as_deref().unwrap_or_default(),
            "mergeability": mergeability,
            "changedFiles": pull.changed_files(),
            "updatedAt": pull.updated_at(),
            "observedAt": observed,
            "mergedAt": pull.merged_at(),
            "closedAt": pull.closed_at(),
            "reviewers": [],
            "checks": checks,
            "mergeCapabilities": merges,
            "viewerPermissions": origin_write::viewer_permissions(),
        });
        if let (Some(detail), Value::Object(own)) = (detail.as_object_mut(), own) {
            detail.extend(own);
        }
        // An optional field is left out, as a client reads no null there.
        if let Some(head) = pull.head_sha() {
            detail["headSha"] = json!(head);
        }
        if let Ok(viewer) = viewer {
            detail["viewer"] = json!(viewer);
        }
        Ok(detail)
    }

    /// The `state` and `checks` of an Origin pull request, read alone.
    pub(crate) async fn origin_checks(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let read = self.origin_checks_since(pages, repository, number);
        Ok(read.await?.0)
    }

    async fn origin_checks_since(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<(Value, i64), Value> {
        let read = async {
            let (pull, pull_at) = self.origin_pull_since(pages, repository, number).await?;
            let runs = self.origin_runs(pages, repository, pull.head_sha());
            let (checks, runs_at) = runs.await?;
            let checks = json!({ "state": pull.state(), "checks": checks });
            Ok((checks, runs_at.map_or(pull_at, |at| at.min(pull_at))))
        };
        let read = pages.origin.guarded(false, read).await;
        read.map_err(|error| unavailable(&error, "checks"))
    }

    /// `pullRequests.checks`, held a short while.
    pub(crate) async fn origin_asked_checks(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let key = ref_key("checks", repository, number);
        if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
            return Ok(held);
        }
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        let read = self.origin_checks_since(pages, repository, number);
        let (mut checks, at) = read.await?;
        checks["observedAt"] = json!(at);
        self.hold_read(key, about, mark, checks.clone());
        Ok(checks)
    }

    /// `pullRequests.preview`, of a detail already held where there is one.
    pub(crate) async fn origin_preview(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        if let Some(held) = self.held_preview(repository, number) {
            return Ok(held);
        }
        let about = About::of(repository, number);
        let mark = self.mark(&about);
        let asked = number.to_string();
        let read = async {
            let pull = self.origin_pull(pages, repository, number).await?;
            let args = view_args(&repository.name, &asked, "author");
            let people = [pull.author.as_ref()];
            let avatars = pages.avatars_of(&repository.root, &people, &args).await;
            let mut preview = pull.fields(&avatars);
            preview.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "title" | "url" | "author" | "state" | "isDraft" | "createdAt"
                )
            });
            preview.insert("projectId".to_owned(), json!(repository.project_id));
            preview.insert("repository".to_owned(), json!(repository.name));
            preview.insert("number".to_owned(), json!(number));
            Ok(Value::Object(preview))
        };
        let preview = pages.origin.guarded(false, read).await;
        let preview = preview.map_err(|error| unavailable(&error, "preview"))?;
        let key = ref_key("preview", repository, number);
        self.hold_read(key, about, mark, preview.clone());
        Ok(preview)
    }

    /// One read, as linked pull requests are asked about again and again.
    async fn origin_summarized(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, OriginError> {
        let read = self.origin_pull_since(pages, repository, number);
        let (pull, observed) = pages.origin.guarded(false, read).await?;
        let avatars = lock(&pages.avatars).clone();
        let mut summary = pull.fields(&avatars);
        for unsaid in ["mergeability", "createdAt", "labels"] {
            summary.shift_remove(unsaid);
        }
        let mut summary = Value::Object(summary);
        summary["provider"] = json!(PROVIDER);
        summary["projectId"] = json!(repository.project_id);
        summary["repository"] = json!(repository.name);
        summary["number"] = json!(number);
        summary["closedAt"] = json!(pull.closed_at());
        summary["mergedAt"] = json!(pull.merged_at());
        summary["updatedAt"] = json!(pull.updated_at());
        summary["observedAt"] = json!(observed);
        summary["changedFiles"] = json!(pull.changed_files());
        Ok(summary)
    }

    /// A pull request as the sync of linked ones reads it.
    pub(crate) async fn origin_summary(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let read = self.origin_summarized(pages, repository, number).await;
        read.map_err(|error| failure(&error))
    }

    /// `pullRequests.summary` of a pull request on Origin, held a short while;
    /// `None` for one on another forge.
    pub(crate) async fn asked_origin_summary(
        &self,
        reference: &Value,
    ) -> Option<Result<Value, Value>> {
        let (pages, repository) = self.on_origin(reference).await?;
        let number = reference["number"].as_u64().unwrap_or_default();
        let key = ref_key("summary", &repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Some(Ok(held));
        }
        let about = About::of(&repository, number);
        let mark = self.mark(&about);
        let read = self.origin_summarized(pages, &repository, number).await;
        let read = read.map_err(|error| unavailable(&error, "summary"));
        if let Ok(summary) = &read {
            self.readings.note(about.clone(), summary);
            self.hold_read(key, about, mark, summary.clone());
        }
        Some(read)
    }

    /// `pullRequests.activity` of an Origin pull request.
    pub(crate) async fn origin_activity(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let read = self.origin_conversation(pages, repository, number);
        let read = pages.origin.guarded(false, read).await;
        read.map_err(|error| unavailable(&error, "activity"))
    }

    /// `getChangeRequestActivity`. A part that cannot be read is empty and said
    /// to be cut short; one that is not there is the pull request itself.
    async fn origin_conversation(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, OriginError> {
        fn part<T>(read: Result<Items<T>, OriginError>) -> Result<Items<T>, OriginError> {
            match read {
                Err(error) if error.recoverable() && error.kind != Kind::NotFound => Ok(Items {
                    items: Vec::new(),
                    truncated: true,
                }),
                read => read,
            }
        }
        let cwd = &repository.root;
        let path = OriginPages::pull_path(&repository.name, number)?;
        let at = ["comments", "reviews", "commits"].map(|part| format!("{path}/{part}"));
        let [comments, reviews, commits] = &at;
        let (comments, reviews, commits, pull) = join4(
            pages.pages::<Comments>(cwd, comments),
            pages.pages::<Reviews>(cwd, reviews),
            pages.pages::<Commits>(cwd, commits),
            self.origin_pull(pages, repository, number),
        )
        .await;
        let (comments, reviews, commits) = (part(comments)?, part(reviews)?, part(commits)?);
        let pull = recovered(pull)?;
        let mut people: Vec<_> = comments.items.iter().map(|it| it.author.as_ref()).collect();
        people.extend(reviews.items.iter().map(|review| review.author.as_ref()));
        let asked = number.to_string();
        let args = view_args(&repository.name, &asked, "author,reviews,comments");
        let avatars = pages.avatars_of(cwd, &people, &args).await;
        let mut said: Vec<Value> = comments
            .items
            .iter()
            .filter_map(|comment| comment.listed(&avatars))
            .collect();
        said.extend(reviews.items.iter().map(|review| review.listed(&avatars)));
        said.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
        let head = pull.as_ref().and_then(Pull::head_sha);
        let commits = commits.items.iter().map(|commit| commit.listed());
        Ok(json!({
            "commentCount": said.len(),
            "comments": said,
            "commentsTruncated": comments.truncated || reviews.truncated,
            "reviewThreadsTruncated": comments.truncated,
            "reviewThreads": threads(&comments.items, &avatars, head),
            "commits": commits.collect::<Vec<_>>(),
        }))
    }

    /// `pullRequests.diff` of an Origin pull request, or of one of its
    /// commits, which the caller looked up among its own.
    pub(crate) async fn origin_diff(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        if !input["path"].is_null() {
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "diff",
                "detail": "This host cannot read one file of a change request's diff.",
            }));
        }
        let number = input["number"].as_u64().unwrap_or_default();
        let read = async {
            match input["commit"].as_str() {
                Some(sha) => {
                    let path = repository_path(&repository.name)?;
                    let path = format!("{path}/commits/{}/files", segment(sha)?);
                    let read = origin_patch(pages, repository, &path);
                    self.origin_shared(format!("diff origin {path}"), COMMITS_MS, None, read)
                        .await
                }
                None => self.origin_changes(pages, repository, number).await,
            }
        };
        let read = pages.origin.guarded(false, read).await;
        read.map_err(|error| unavailable(&error, "diff"))
    }

    /// The patch of the whole pull request, kept by the two commits it
    /// compares, since reading the files counts five times against the limit.
    async fn origin_changes(
        &self,
        pages: &OriginPages,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, OriginError> {
        let pull = self.origin_pull(pages, repository, number).await?;
        let path = OriginPages::pull_path(&repository.name, number)?;
        let files = format!("{path}/files");
        let Some(version) = pull.version_key() else {
            return origin_patch(pages, repository, &files).await;
        };
        let key = format!("diff origin {path} {version}");
        let flight = self.flight(key.clone());
        let _flight = flight.lock().await;
        if let Some(held) = self.held(&key, COMMITS_MS, COMMITS_MS) {
            return Ok(held);
        }
        let patch = origin_patch(pages, repository, &files).await?;
        // The files are always the newest version's: what came with a push
        // during the read is not kept as the version before it.
        let now = pages.origin.get::<Pull>(&repository.root, &path).await;
        let now = recovered(now)?.and_then(|pull| pull.version_key());
        if now.as_ref() == Some(&version) {
            self.hold(key, patch.clone());
        }
        Ok(patch)
    }
}

fn pull_of(raw: &Value) -> Result<Pull, OriginError> {
    serde_json::from_value(raw.clone()).map_err(|_| OriginError::unreadable())
}

async fn origin_patch(
    pages: &OriginPages,
    repository: &Repository,
    path: &str,
) -> Result<Value, OriginError> {
    let files = pages.pages::<Files>(&repository.root, path).await?;
    // Origin leaves out what changed in a file too large to show.
    let withheld = files.items.iter().any(|file| file.patch.is_none());
    Ok(json!({
        "patch": patch_of(&files.items),
        "truncated": files.truncated || withheld,
        "nextCursor": null,
    }))
}
