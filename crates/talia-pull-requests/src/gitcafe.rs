//! `GitCafe`'s pull request reads (`GitCafePullRequestProvider.ts`): the
//! requests over its API, what each answer must have, and the line counts.

use std::sync::{Arc, Mutex};

use futures_util::future::join_all;
use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_prims::uuid::UuidSource;
use url::form_urlencoded::Serializer;

use crate::gitcafe_json::{detailable_paths, with_details};
use crate::hosted::{Api, ApiError, Forge};
use crate::list::lock;
use crate::remote::encode_component;

const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10;
/// `GitCafe`'s cap on paths per `diff-files` read, and so one diff page.
pub(crate) const DIFF_FILES_BATCH: usize = 64;
/// Changed-path pages carry no hunks, so they can be read in larger pages.
pub(crate) const CHANGES_PAGE_LIMIT: usize = 500;
/// Line totals need hunk reads; a larger change has none.
const LINE_STATS_MAX_FILES: usize = DIFF_FILES_BATCH * 4;
const MAX_CHANGE_PAGES: usize = 20;
const LINE_STATS_CACHE_SIZE: usize = 256;
const KNOWN_AUTHORS_LIMIT: usize = 10_000;

const UNREADABLE: &str = "GitCafe returned an unreadable response.";
pub(crate) const OTHER_REVISION: &str =
    "GitCafe answered from a different revision of the pull request. Refresh the diff.";

/// How large a pull request is. No lines where the hunks could not be read.
#[derive(Clone, Copy)]
pub(crate) struct Stats {
    pub changed_files: usize,
    pub lines: Option<(u64, u64)>,
}

/// The version and the two commits a diff is between.
pub(crate) struct Revision {
    pub version: u64,
    pub head: String,
    pub base: String,
}

impl Revision {
    fn of(page: &Value) -> Option<Self> {
        Some(Self {
            version: page["version"].as_u64()?,
            head: page["headOid"].as_str()?.to_owned(),
            base: page["comparisonBaseOid"].as_str()?.to_owned(),
        })
    }
}

/// One page of the changed files, and the cursor of the next.
pub(crate) struct Changes {
    pub items: Vec<Value>,
    pub revision: Revision,
    pub next: Option<String>,
}

pub(crate) struct GitCafe {
    pub(crate) api: Arc<Api>,
    /// Line totals by the two commits compared.
    totals: Mutex<IndexMap<String, (u64, u64)>>,
    /// Stats by the pull request's tips, which need no listing to look up.
    tips: Mutex<IndexMap<String, Stats>>,
    /// The actors of GitHub authors seen in listings, by host and login.
    authors: Mutex<IndexMap<String, String>>,
    /// None where nothing is written that the host is to know again.
    ids: Option<Arc<dyn UuidSource>>,
}

fn remember<V>(cache: &Mutex<IndexMap<String, V>>, key: String, value: V, most: usize) {
    let mut cache = lock(cache);
    if cache.len() >= most {
        cache.shift_remove_index(0);
    }
    cache.insert(key, value);
}

pub(crate) fn unreadable() -> ApiError {
    ApiError::failed(UNREADABLE)
}

/// A query of a request, written as `URLSearchParams` writes it.
pub(crate) fn query(params: &[(&str, &str)]) -> String {
    let mut query = Serializer::new(String::new());
    query.extend_pairs(params);
    query.finish()
}

/// The API's path of the repository named `owner/name`.
pub(crate) fn repository_path(name: &str) -> Result<String, ApiError> {
    let part = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    match name.split_once('/') {
        Some((owner, name)) if part(owner) && part(name) => Ok(format!("/repos/{owner}/{name}")),
        _ => Err(ApiError::failed(
            "GitCafe serves owner/name repositories on git.cafe and staging.git.cafe.",
        )),
    }
}

pub(crate) fn pull_path(repository: &str, number: u64) -> Result<String, ApiError> {
    Ok(format!("{}/pulls/{number}", repository_path(repository)?))
}

/// A part of a path out of an answer, which must not lead elsewhere.
pub(crate) fn segment(text: &str) -> Result<String, ApiError> {
    match text {
        "" | "." | ".." => Err(unreadable()),
        text => Ok(encode_component(text)),
    }
}

/// Whether a pull request has what upstream's schema asks of one.
fn is_pull(pull: &Value) -> bool {
    let text = |key: &str| pull[key].as_str().is_some_and(|text| !text.is_empty());
    pull["number"].as_u64().is_some_and(|number| number > 0)
        && [
            "title",
            "createdAt",
            "updatedAt",
            "sourceBranch",
            "targetBranch",
        ]
        .into_iter()
        .all(text)
        && matches!(pull["state"].as_str(), Some("open" | "closed" | "merged"))
        && pull["author"]["kind"].is_string()
        && pull["version"].is_u64()
}

impl GitCafe {
    pub(crate) fn new(api: Arc<Api>) -> Self {
        Self {
            api,
            ids: None,
            totals: Mutex::default(),
            tips: Mutex::default(),
            authors: Mutex::default(),
        }
    }

    pub(crate) fn serves(host: &str) -> bool {
        Forge::GitCafe.host(host).is_some()
    }

    pub(crate) async fn send(
        &self,
        host: &str,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ApiError> {
        let text = self.api.request(Forge::GitCafe, host, method, path, body);
        // Every answer of the host is an object; another would be written into
        // or read as if it said nothing.
        let answer: Option<Value> = serde_json::from_str(&text.await?).ok();
        // A write that was answered so may have been made.
        answer.filter(Value::is_object).ok_or_else(|| ApiError {
            unclear: method != "GET",
            ..unreadable()
        })
    }

    /// With the ids of the requests that acting on a pull request sends.
    pub(crate) fn with_ids(mut self, ids: Arc<dyn UuidSource>) -> Self {
        self.ids = Some(ids);
        self
    }

    /// A write whose answer is not read.
    pub(crate) async fn done(
        &self,
        host: &str,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(), ApiError> {
        let sent = self.api.request(Forge::GitCafe, host, method, path, body);
        sent.await.map(drop)
    }

    /// The host's own words, as they may be shown.
    pub(crate) async fn quoted(&self, host: &str, text: &str) -> Option<String> {
        self.api.quoted(Forge::GitCafe, host, text).await
    }

    /// The id by which the host knows a request it is sent twice.
    pub(crate) fn request_id(&self) -> Option<String> {
        self.ids.as_ref().map(|ids| ids.v4())
    }

    pub(crate) async fn get(&self, host: &str, path: &str) -> Result<Value, ApiError> {
        self.send(host, "GET", path, None).await
    }

    /// A page of a list: its items, and where the next one starts.
    async fn page(&self, host: &str, path: &str) -> Result<(Vec<Value>, Option<String>), ApiError> {
        let mut page = self.get(host, path).await?;
        let next = page["next"].as_str().map(str::to_owned);
        let Value::Array(items) = page["items"].take() else {
            return Err(unreadable());
        };
        Ok((items, next))
    }

    /// A list's pages, and whether more follow.
    pub(crate) async fn pages(
        &self,
        host: &str,
        path: &str,
    ) -> Result<(Vec<Value>, bool), ApiError> {
        let mut items = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let limit = PAGE_SIZE.to_string();
            let mut params = vec![("limit", limit.as_str())];
            params.extend(next.as_deref().map(|after| ("after", after)));
            let (batch, after) = self
                .page(host, &format!("{path}?{}", query(&params)))
                .await?;
            let stuck = after == next || batch.is_empty();
            items.extend(batch);
            next = after;
            if next.is_none() || stuck {
                break;
            }
        }
        Ok((items, next.is_some()))
    }

    pub(crate) async fn pull(
        &self,
        host: &str,
        repository: &str,
        number: u64,
    ) -> Result<Value, ApiError> {
        let pull = self.get(host, &pull_path(repository, number)?).await?;
        if !is_pull(&pull) {
            return Err(unreadable());
        }
        Ok(pull)
    }

    /// A page of a repository's pull requests; the GitHub authors on it are
    /// remembered, as their actors are learned nowhere else.
    pub(crate) async fn listed(
        &self,
        host: &str,
        path: &str,
    ) -> Result<(Vec<Value>, Option<String>), ApiError> {
        let (items, next) = self.page(host, path).await?;
        if !items.iter().all(is_pull) {
            return Err(unreadable());
        }
        for author in items.iter().map(|pull| &pull["author"]) {
            if author["kind"] == "github"
                && let (Some(login), Some(actor)) =
                    (author["login"].as_str(), author["actorId"].as_str())
            {
                let key = author_key(host, login);
                remember(&self.authors, key, actor.to_owned(), KNOWN_AUTHORS_LIMIT);
            }
        }
        Ok((items, next))
    }

    pub(crate) fn known_author(&self, host: &str, login: &str) -> Option<String> {
        lock(&self.authors).get(&author_key(host, login)).cloned()
    }

    /// The token's principal: its actor and its handle.
    pub(crate) async fn principal(&self, host: &str) -> Result<(String, String), ApiError> {
        let found = self.get(host, "/auth/principal").await?;
        let text = |key: &str| found[key].as_str().filter(|text| !text.is_empty());
        let (actor, handle) = text("actorId").zip(text("handle")).ok_or_else(unreadable)?;
        Ok((actor.to_owned(), handle.to_owned()))
    }

    /// A page of a pull request's changed files at `version`.
    pub(crate) async fn changes(
        &self,
        host: &str,
        repository: &str,
        number: u64,
        version: u64,
        limit: usize,
        after: Option<&str>,
    ) -> Result<Changes, ApiError> {
        let (version, limit) = (version.to_string(), limit.to_string());
        let mut params = vec![("expectedVersion", version.as_str()), ("limit", &limit)];
        params.extend(after.map(|after| ("after", after)));
        let path = pull_path(repository, number)?;
        let path = format!("{path}/changes?{}", query(&params));
        let mut page = self.get(host, &path).await?;
        let revision = Revision::of(&page).ok_or_else(unreadable)?;
        let next = page["next"].as_str().map(str::to_owned);
        let Value::Array(items) = page["items"].take() else {
            return Err(unreadable());
        };
        Ok(Changes {
            items,
            revision,
            next,
        })
    }

    /// The hunks of the files at `paths`.
    pub(crate) async fn diff_files(
        &self,
        host: &str,
        repository: &str,
        number: u64,
        revision: &Revision,
        paths: &[&str],
    ) -> Result<Vec<Value>, ApiError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let path = pull_path(repository, number)?;
        let body = json!({ "paths": paths, "expectedVersion": revision.version });
        let path = format!("{path}/diff-files");
        let mut files = self.send(host, "POST", &path, Some(&body)).await?;
        let answered = Revision::of(&files).ok_or_else(unreadable)?;
        if (answered.version, &answered.head, &answered.base)
            != (revision.version, &revision.head, &revision.base)
        {
            return Err(ApiError::failed(OTHER_REVISION));
        }
        match files["items"].take() {
            Value::Array(items) => Ok(items),
            _ => Err(unreadable()),
        }
    }

    /// The stats, whether every page was listed and the hunks read, and the
    /// head they are of.
    async fn count_lines(
        &self,
        host: &str,
        repository: &str,
        number: u64,
        version: u64,
    ) -> Result<(Stats, bool, String), ApiError> {
        let mut files = Vec::new();
        let mut revision = None;
        let mut after: Option<String> = None;
        for _ in 0..MAX_CHANGE_PAGES {
            let limit = CHANGES_PAGE_LIMIT;
            let page = self
                .changes(host, repository, number, version, limit, after.as_deref())
                .await?;
            revision.get_or_insert(page.revision);
            let stuck = page.next == after || page.items.is_empty();
            files.extend(page.items);
            after = page.next;
            if after.is_none() || stuck {
                break;
            }
        }
        let revision = revision.ok_or_else(unreadable)?;
        let listed = after.is_none();
        let changed_files = files.len();
        let stats = |lines| Stats {
            changed_files,
            lines,
        };
        let key = format!(
            "{host} {} {number} {} {}",
            repository.to_lowercase(),
            revision.base,
            revision.head
        );
        if let Some(held) = lock(&self.totals).get(&key).copied() {
            return Ok((stats(Some(held)), listed, revision.head));
        }
        let too_many = changed_files > LINE_STATS_MAX_FILES;
        let counted = if files.iter().any(|file| file["additions"].is_u64()) {
            Some(files)
        } else if too_many {
            None
        } else {
            let paths = detailable_paths(&files);
            let reads = paths
                .chunks(DIFF_FILES_BATCH)
                .map(|paths| self.diff_files(host, repository, number, &revision, paths));
            let read: Result<Vec<_>, _> = join_all(reads).await.into_iter().collect();
            read.ok().map(|batches| batches.concat())
        };
        // Unread hunks leave the lines unknown, not zero.
        let Some(counted) = counted else {
            return Ok((stats(None), listed && too_many, revision.head));
        };
        let total = |key: &str| counted.iter().filter_map(|file| file[key].as_u64()).sum();
        let lines = (total("additions"), total("deletions"));
        if listed {
            remember(&self.totals, key, lines, LINE_STATS_CACHE_SIZE);
        }
        Ok((stats(Some(lines)), listed, revision.head))
    }

    /// The line counts of `pull`, which has a head.
    pub(crate) async fn line_stats(
        &self,
        host: &str,
        repository: &str,
        pull: &Value,
    ) -> Result<Stats, ApiError> {
        let number = pull["number"].as_u64().unwrap_or_default();
        let head = pull["headOid"].as_str();
        let tips = head
            .zip(pull["observedBaseOid"].as_str())
            .map(|(head, base)| {
                format!(
                    "{host} {} {number} {} {base} {head}",
                    repository.to_lowercase(),
                    pull["targetBranch"].as_str().unwrap_or_default()
                )
            });
        if let Some(held) = tips
            .as_ref()
            .and_then(|key| lock(&self.tips).get(key).copied())
        {
            return Ok(held);
        }
        let version = pull["version"].as_u64().unwrap_or_default();
        let (stats, complete, counted) =
            self.count_lines(host, repository, number, version).await?;
        if let Some(key) = tips
            && complete
            && Some(counted.as_str()) == head
        {
            remember(&self.tips, key, stats, LINE_STATS_CACHE_SIZE);
        }
        Ok(stats)
    }
}

fn author_key(host: &str, login: &str) -> String {
    format!("{}\n{}", host.to_lowercase(), login.to_lowercase())
}

/// The page of the diff that `input` asks for, of at most `limit` files.
pub(crate) async fn diff_page(
    api: &GitCafe,
    host: &str,
    repository: &str,
    input: &Value,
    limit: usize,
) -> Result<(Changes, Option<String>), ApiError> {
    if input["commit"].is_string() {
        return Err(ApiError::failed(
            "GitCafe commit diffs are not supported yet.",
        ));
    }
    let number = input["number"].as_u64().unwrap_or_default();
    let cursor: Option<Value> = input["cursor"]
        .as_str()
        .map(|cursor| {
            let found: Option<Value> = serde_json::from_str(cursor).ok();
            found
                .filter(|cursor| {
                    cursor["version"].is_u64()
                        && ["headOid", "baseOid", "after"]
                            .iter()
                            .all(|key| cursor[*key].is_string())
                })
                .ok_or_else(|| ApiError::failed("Invalid GitCafe diff cursor."))
        })
        .transpose()?;
    // A pull request without a head yet has nothing to pin; its version is.
    let (version, head) = match &cursor {
        Some(cursor) => (cursor["version"].as_u64(), cursor["headOid"].clone()),
        None => {
            let pull = api.pull(host, repository, number).await?;
            (pull["version"].as_u64(), pull["headOid"].clone())
        }
    };
    let version = version.unwrap_or_default();
    let after = cursor.as_ref().and_then(|cursor| cursor["after"].as_str());
    let page = api
        .changes(host, repository, number, version, limit, after)
        .await?;
    let found = &page.revision;
    if found.version != version
        || head.as_str().is_some_and(|head| head != found.head)
        || cursor
            .as_ref()
            .is_some_and(|cursor| cursor["baseOid"] != found.base.as_str())
    {
        return Err(ApiError::failed(OTHER_REVISION));
    }
    if after.is_some() && page.next.as_deref() == after {
        return Err(ApiError::failed(
            "GitCafe returned a repeated diff page cursor.",
        ));
    }
    let next = page.next.as_ref().map(|after| {
        json!({
            "version": found.version,
            "headOid": found.head,
            "baseOid": found.base,
            "after": after,
        })
        .to_string()
    });
    Ok((page, next))
}

/// The files of one page of the diff with their hunks, and the next cursor.
pub(crate) async fn diff_slice(
    api: &GitCafe,
    host: &str,
    repository: &str,
    input: &Value,
) -> Result<(Vec<Value>, Option<String>), ApiError> {
    let number = input["number"].as_u64().unwrap_or_default();
    let (page, next) = diff_page(api, host, repository, input, DIFF_FILES_BATCH).await?;
    let paths = detailable_paths(&page.items);
    let details = api
        .diff_files(host, repository, number, &page.revision, &paths)
        .await?;
    Ok((with_details(&page.items, &details), next))
}
