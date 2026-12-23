//! A Forgejo or Gitea repository's pull requests on the pages: the list, one
//! of them, its conversation, its changes and its labels, asked through `gt`
//! (`ForgejoPullRequestProvider`). Labels are written here, the rest in
//! `forgejo_act`.

use std::collections::HashMap;

use futures_util::future::{join, join_all, join3, join5};
use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;

use crate::act::Refused;
use crate::answers::About;
use crate::detail::ref_key;
use crate::forgejo::{ForgejoCli, ForgejoError, Reply, Target, encoded};
use crate::forgejo_act::{ACTIONS, Permissions, capabilities};
use crate::forgejo_checks::{checks, mark_required};
use crate::github::rows::ListRow;
use crate::gitlab_page::Listed;
use crate::list::{
    Cursor, Listing, Repository, author_filter, cursor_at, entry, matches_filters, parse_cursor,
    unsent,
};
use crate::summary::{ReadFailure, Reason};
use crate::talk::LABEL_REFUSAL;

/// Forgejo's default page limit.
const PAGE: usize = 50;
const LIMIT: usize = 500;
const FILTERED_READS: usize = 5;
const TTL_MS: i64 = 30_000;
const VIEWER_TTL_MS: i64 = 10 * 60_000;

const MISSING: &str = "Install Forgejo CLI (`fj` 0.6 or later) from https://codeberg.org/forgejo-contrib/forgejo-cli or Gitea CLI (`gt` 2.0 or later) from https://gitea.com/gitea/cli to browse Forgejo pull requests.";
const UNAUTHENTICATED: &str = "Authenticate your Forgejo or Gitea server with `fj --host <server-url> auth add-token` on the T3 Code server. If fj is missing or unconfigured for that server, use `gt auth login`. A configured fj account must be repaired with fj.";

/// One repository as `gt` reaches it.
pub(crate) struct Forge<'a> {
    gt: &'a ForgejoCli,
    cwd: &'a str,
    target: Target,
}

/// A repository's labels with its organization's.
struct Labels {
    /// Each name once, the repository's own first.
    items: Vec<Value>,
    all: Vec<Value>,
    of_organization: Vec<u64>,
    truncated: bool,
}

fn invalid() -> ForgejoError {
    ForgejoError::Failed("Forgejo returned an invalid response.".to_owned())
}

fn rows(value: Value) -> Result<Vec<Value>, ForgejoError> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(rows) => Ok(rows),
        _ => Err(invalid()),
    }
}

impl<'a> Forge<'a> {
    pub(crate) async fn new(
        gt: &'a ForgejoCli,
        repository: &'a Repository,
    ) -> Result<Forge<'a>, ForgejoError> {
        let (root, host) = (repository.root.as_str(), repository.host.as_str());
        let target = gt.target(root, host, &repository.name).await?;
        Ok(Forge {
            gt,
            cwd: root,
            target,
        })
    }

    pub(crate) fn repo(&self) -> &str {
        &self.target.repository
    }

    pub(crate) fn pull(&self, number: u64) -> String {
        format!("{}/pulls/{number}", self.repo())
    }

    pub(crate) fn issue(&self, number: u64) -> String {
        format!("{}/issues/{number}", self.repo())
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Value, ForgejoError> {
        let reply = self
            .gt
            .api(self.cwd, &self.target, "GET", path, None)
            .await?;
        reply.json()
    }

    pub(crate) async fn write(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(), ForgejoError> {
        self.gt
            .api(self.cwd, &self.target, method, path, body)
            .await?;
        Ok(())
    }

    /// A write whose answer is read.
    pub(crate) async fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Reply, ForgejoError> {
        self.gt
            .api(self.cwd, &self.target, method, path, body)
            .await
    }

    /// Page `index` of a list, and whether another follows.
    async fn page(&self, path: &str, index: usize) -> Result<(Vec<Value>, bool), ForgejoError> {
        let joint = if path.contains('?') { '&' } else { '?' };
        let path = format!("{path}{joint}limit={PAGE}&page={index}");
        let reply = self
            .gt
            .api(self.cwd, &self.target, "GET", &path, None)
            .await?;
        let found = rows(reply.json()?)?;
        let more = !found.is_empty() && reply.next.unwrap_or(true);
        Ok((found, more))
    }

    /// The whole of a list up to `limit`, and whether it was cut there.
    async fn all(&self, path: &str, limit: usize) -> Result<(Vec<Value>, bool), ForgejoError> {
        let mut items = Vec::new();
        for index in 1.. {
            if items.len() >= limit {
                break;
            }
            let (found, more) = self.page(path, index).await?;
            items.extend(found);
            if !more {
                return Ok((items, false));
            }
        }
        Ok((items, true))
    }

    async fn labels(&self) -> Result<Labels, ForgejoError> {
        let owner = self.repo().split('/').nth(1).unwrap_or_default();
        let repo_path = format!("{}/labels", self.repo());
        let org_path = format!("orgs/{owner}/labels");
        let (own, shared) = join(self.all(&repo_path, LIMIT), self.all(&org_path, LIMIT)).await;
        let (own, cut) = own?;
        // A personal owner answers 404, a token without the scope 403.
        let (shared, shared_cut) = match shared {
            Err(ForgejoError::NotFound | ForgejoError::Forbidden(_)) => (Vec::new(), false),
            other => other?,
        };
        let of_organization = shared.iter().filter_map(|l| l["id"].as_u64()).collect();
        let all: Vec<Value> = own.into_iter().chain(shared).collect();
        let mut items: Vec<Value> = Vec::new();
        for label in &all {
            if !items.iter().any(|held| held["name"] == label["name"]) {
                items.push(label.clone());
            }
        }
        Ok(Labels {
            items,
            all,
            of_organization,
            truncated: cut || shared_cut,
        })
    }

    async fn permissions_of(&self, number: u64) -> Result<bool, ForgejoError> {
        let pull = self.pull(number);
        let (repo, pull, viewer) =
            join3(self.get(self.repo()), self.get(&pull), self.get("user")).await;
        let repo = repo?;
        pull?;
        viewer?;
        Ok(may_label(&repo))
    }
}

fn may_label(repo: &Value) -> bool {
    repo["permissions"]["push"] == true && repo["archived"] != true
}

fn iso(value: &Value) -> Value {
    let Some(text) = value.as_str() else {
        return Value::Null;
    };
    match DateTimeUtc::parse(text) {
        Some(at) => json!(at.format_iso()),
        None => json!(text),
    }
}

fn some(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

pub(crate) fn actor(user: &Value) -> Option<Value> {
    let login = some(&user["login"])?;
    Some(json!({
        "login": login,
        "name": some(&user["full_name"]),
        "avatarUrl": some(&user["avatar_url"]),
    }))
}

/// Forgejo's default `WORK_IN_PROGRESS_PREFIXES`.
pub(crate) fn is_wip(title: &str) -> bool {
    let start = talia_prims::js::trim(title).to_ascii_lowercase();
    start.starts_with("wip:") || start.starts_with("[wip]")
}

pub(crate) fn is_draft(pull: &Value) -> bool {
    let title = pull["title"].as_str().unwrap_or_default();
    pull["draft"].as_bool().unwrap_or_else(|| is_wip(title))
}

fn state(pull: &Value) -> &'static str {
    if pull["merged"] == true {
        "merged"
    } else if pull["state"] == "closed" {
        "closed"
    } else {
        "open"
    }
}

/// The branch's name, which a deleted one keeps only in `label`
/// (`forgejoHeadBranch`).
fn head_branch(pull: &Value) -> Option<&str> {
    let head = &pull["head"];
    let named = head["ref"].as_str()?;
    let label = some(&head["label"]);
    match label {
        Some(label)
            if named.starts_with("refs/pull/") && !head["repo"].is_null() && pull["flow"] != 1 =>
        {
            Some(label)
        }
        _ => Some(named),
    }
}

fn labels_of(pull: &Value) -> Vec<Value> {
    let labels = pull["labels"].as_array().into_iter().flatten();
    labels
        .filter_map(|label| {
            Some(json!({
                "name": label["name"].as_str()?,
                "color": label["color"].as_str(),
                "description": some(&label["description"]),
            }))
        })
        .collect()
}

/// A pull request's commit statuses, those its base branch requires marked.
async fn checks_of(forge: &Forge<'_>, pull: &Value) -> Result<Vec<Value>, ForgejoError> {
    let head = pull["head"]["sha"].as_str().ok_or_else(invalid)?;
    let base = pull["base"]["ref"].as_str().ok_or_else(invalid)?;
    let base = base.split('/').map(encoded).collect::<Vec<_>>().join("/");
    let statuses = format!(
        "{}/statuses/{}?sort=recentupdate",
        forge.repo(),
        encoded(head)
    );
    let branch = format!("{}/branches/{base}", forge.repo());
    let (statuses, branch) = join(forge.all(&statuses, LIMIT), forge.get(&branch)).await;
    let branch = match branch {
        Err(ForgejoError::Forbidden(_) | ForgejoError::NotFound) => Value::Null,
        other => other?,
    };
    let url = pull["html_url"].as_str().unwrap_or_default();
    Ok(mark_required(checks(&statuses?.0, url), &branch))
}

/// A pull request's fields as the list and the page say them
/// (`forgejoChangeRequest`); `None` for one without what they need.
fn fields(pull: &Value) -> Option<Map<String, Value>> {
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("title", json!(pull["title"].as_str()?));
    put("url", json!(pull["html_url"].as_str()?));
    put("author", actor(&pull["user"]).unwrap_or(Value::Null));
    put("headBranch", json!(head_branch(pull)?));
    put("baseBranch", json!(pull["base"]["ref"].as_str()?));
    put("state", json!(state(pull)));
    put("isDraft", json!(is_draft(pull)));
    let mergeable = pull["mergeable"] == true;
    put(
        "mergeability",
        json!(if mergeable { "mergeable" } else { "unknown" }),
    );
    put("additions", json!(pull["additions"].as_u64().unwrap_or(0)));
    put("deletions", json!(pull["deletions"].as_u64().unwrap_or(0)));
    put("createdAt", iso(&pull["created_at"]));
    put("labels", json!(labels_of(pull)));
    Some(fields)
}

fn row(pull: &Value) -> Option<ListRow> {
    let requested = pull["requested_reviewers"].as_array().into_iter().flatten();
    Some(ListRow {
        repository: None,
        number: pull["number"].as_u64()?,
        node_id: None,
        updated_at: iso(&pull["updated_at"]).as_str()?.to_owned(),
        is_draft: is_draft(pull),
        review_decision: None,
        checks_state: None,
        requested: requested
            .filter_map(|user| user["login"].as_str().map(str::to_owned))
            .collect(),
        team_requested: false,
        stack: None,
        fields: fields(pull)?,
    })
}

fn requirement(error: &ForgejoError) -> Option<&'static str> {
    match error {
        ForgejoError::Missing | ForgejoError::WrongCli(_) => Some(MISSING),
        ForgejoError::SignedOut | ForgejoError::Unauthenticated(_) | ForgejoError::NoLogin => {
            Some(UNAUTHENTICATED)
        }
        _ => None,
    }
}

fn reason(error: &ForgejoError) -> Option<&'static str> {
    match error {
        ForgejoError::Missing | ForgejoError::WrongCli(_) => Some("missing-tool"),
        ForgejoError::SignedOut | ForgejoError::Unauthenticated(_) | ForgejoError::NoLogin => {
            Some("unauthenticated")
        }
        ForgejoError::RateLimited => Some("rate-limited"),
        ForgejoError::NotFound => Some("not-found"),
        _ => None,
    }
}

/// Upstream's `PullRequestError` for a failed `operation`.
pub(crate) fn unavailable(error: &ForgejoError, operation: &str) -> Value {
    if let Some(requirement) = requirement(error) {
        let missing = matches!(error, ForgejoError::Missing | ForgejoError::WrongCli(_));
        return json!({
            "_tag": "PullRequestUnavailableError",
            "reason": if missing { "cli-missing" } else { "cli-unauthenticated" },
            "provider": "forgejo",
            "requirement": requirement,
        });
    }
    let mut wire = json!({
        "_tag": "PullRequestOperationError",
        "operation": operation,
        "detail": error.to_string(),
    });
    if let Some(reason) = reason(error) {
        wire["reason"] = json!(reason);
    }
    wire
}

fn unread(repository: &Repository, error: Option<&ForgejoError>) -> Value {
    let mut said = json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": format!("{} could not be read.", repository.name),
    });
    if let Some(reason) = error.and_then(reason) {
        said["reason"] = json!(reason);
    }
    said
}

/// The rows of one read of a repository.
struct Slice {
    rows: Vec<ListRow>,
    truncated: bool,
    /// The next slice starts where this one ended.
    continues: bool,
    /// The rows of the server's list it used up.
    advance: usize,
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
    fn state(&self) -> &str {
        self.input["state"].as_str().unwrap_or("open")
    }

    fn filters(&self) -> Option<&Value> {
        self.input.get("filters").filter(|f| !f.is_null())
    }
}

/// The id of the one label every row must carry, when the filters name one that
/// is not ambiguous; the server can narrow by no more than that.
async fn narrowing(forge: &Forge<'_>, asked: &Asked<'_>) -> Result<Option<u64>, ForgejoError> {
    let groups = asked
        .filters()
        .and_then(|filters| filters["labels"].as_array());
    let single =
        groups
            .into_iter()
            .flatten()
            .find_map(|group| match group.as_array()?.as_slice() {
                [only] => only.as_str(),
                _ => None,
            });
    let Some(single) = single else {
        return Ok(None);
    };
    let labels = match forge.labels().await {
        Ok(labels) => labels,
        Err(
            error @ (ForgejoError::SignedOut
            | ForgejoError::Unauthenticated(_)
            | ForgejoError::NoLogin),
        ) => return Err(error),
        Err(_) => return Ok(None),
    };
    let wanted = talia_prims::js::trim(single).to_lowercase();
    let mut ids: Vec<u64> = labels
        .all
        .iter()
        .filter(|label| {
            let name = label["name"].as_str();
            name.is_some_and(|name| name.to_lowercase() == wanted)
        })
        .filter_map(|label| label["id"].as_u64())
        .collect();
    ids.dedup();
    Ok(match ids.as_slice() {
        [only] => Some(*only),
        _ => None,
    })
}

/// `listChangeRequests`: the rows from where `delivered` left off.
async fn slice(
    forge: &Forge<'_>,
    viewer: &str,
    asked: &Asked<'_>,
    delivered: usize,
) -> Result<Slice, ForgejoError> {
    let wanted = asked.state();
    let listed = if wanted == "merged" { "closed" } else { wanted };
    let label = narrowing(forge, asked).await?;
    let author = asked
        .filters()
        .and_then(|filters| filters["author"].as_str());
    let path = {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("state", listed);
        query.append_pair("sort", "recentupdate");
        if let Some(id) = label {
            query.append_pair("labels", &id.to_string());
        }
        if let Some(author) = author {
            query.append_pair("poster", author_filter(author, viewer));
        }
        format!("{}/pulls?{}", forge.repo(), query.finish())
    };
    // A server may cap its pages below 50: the first says how long they are.
    let first = match forge.page(&path, 1).await {
        // Forgejo answers 400 to a `poster` that names no account.
        Err(ForgejoError::Failed(detail)) if author.is_some() && detail.contains("(HTTP 400)") => {
            return Ok(Slice {
                rows: Vec::new(),
                truncated: false,
                continues: false,
                advance: 0,
            });
        }
        other => other?,
    };
    let size = if first.0.is_empty() {
        PAGE
    } else {
        first.0.len()
    };
    let first_index = delivered / size + 1;
    let mut first = Some(first);
    let mut found = Vec::new();
    let mut consumed = 0;
    let mut more = true;
    let mut index = first_index;
    while more && found.len() < asked.limit {
        let page = match first.take().filter(|_| index == 1) {
            Some(page) => page,
            None => forge.page(&path, index).await?,
        };
        let start = if index == first_index {
            delivered % size
        } else {
            0
        };
        let before = consumed;
        for raw in page.0.iter().skip(start) {
            if found.len() >= asked.limit {
                break;
            }
            consumed += 1;
            let row = row(raw).ok_or_else(invalid)?;
            // There is no `merged` list: `closed` has both kinds.
            if wanted == "all" || row.fields["state"] == wanted {
                found.push(row);
            }
        }
        more = page.1 || page.0.len().saturating_sub(start) > consumed - before;
        index += 1;
    }
    Ok(Slice {
        rows: found,
        truncated: more,
        continues: true,
        advance: consumed,
    })
}

/// The patch of a pull request, whose `index` lines say the head's blobs
/// (`getFileRevisions`).
pub(crate) async fn patch(
    gt: &ForgejoCli,
    repository: &Repository,
    number: u64,
) -> Result<String, ForgejoError> {
    let forge = Forge::new(gt, repository).await?;
    let path = format!("{}.diff", forge.pull(number));
    let reply = gt.api(forge.cwd, &forge.target, "GET", &path, None).await?;
    Ok(reply.body)
}

impl Listing {
    pub(crate) async fn forgejo_viewer(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
    ) -> Result<String, ForgejoError> {
        let key = format!("forgejo viewer {}", repository.host);
        if let Some(Value::String(held)) = self.held(&key, VIEWER_TTL_MS, VIEWER_TTL_MS) {
            return Ok(held);
        }
        let forge = Forge::new(gt, repository).await?;
        let user = forge.get("user").await?;
        let login = some(&user["login"]).ok_or_else(invalid)?;
        self.hold(key, json!(login));
        Ok(login.to_owned())
    }

    /// One slice of a repository's list, from `cursor`.
    async fn forgejo_slice(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let delivered = cursor.map_or(0, |c| usize::try_from(c.delivered).unwrap_or(usize::MAX));
        let read = async {
            let forge = Forge::new(gt, repository).await?;
            slice(&forge, viewer, asked, delivered).await
        };
        let observed = self.clock.now_millis();
        match read.await {
            Ok(page) => {
                let items: Vec<&ListRow> =
                    page.rows.iter().filter(|row| unsent(row, cursor)).collect();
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
                        entry["provider"] = json!("forgejo");
                        entry
                    })
                    .collect();
                let oldest = page.rows.iter().map(|row| row.updated_at.as_str()).min();
                let next = oldest
                    .filter(|_| page.continues && page.truncated)
                    .map(|oldest| {
                        let fetched: Vec<(u64, &str)> = page
                            .rows
                            .iter()
                            .map(|row| (row.number, row.updated_at.as_str()))
                            .collect();
                        cursor_at(cursor, oldest, &fetched, page.advance)
                    });
                Part {
                    entries,
                    errors: Vec::new(),
                    truncated: page.truncated,
                    next,
                }
            }
            Err(error) => Part {
                entries: Vec::new(),
                errors: vec![unread(repository, Some(&error))],
                // The same slice is tried again with the next load.
                truncated: cursor.is_some(),
                next: cursor.and(given).map(str::to_owned),
            },
        }
    }

    /// Reads a repository until it has a page of rows that pass the filters.
    async fn forgejo_repository(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        viewer: &str,
        asked: &Asked<'_>,
        cursor: Option<&Cursor>,
        given: Option<&str>,
    ) -> Part {
        let mut part = self
            .forgejo_slice(gt, repository, viewer, asked, cursor, given)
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
                .forgejo_slice(gt, repository, viewer, asked, Some(&at), given)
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

    /// The Forgejo projects' part of `pullRequests.list`. `cursors` are those
    /// of a list that is carried on, which reads only what they name.
    pub(crate) async fn forgejo_list(
        &self,
        gt: &ForgejoCli,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
        cursors: Option<&HashMap<String, Cursor>>,
    ) -> Listed {
        let mut listed = Listed::default();
        let asked = Asked { input, limit };
        let mut hosts: Vec<&Repository> = Vec::new();
        for repository in repositories {
            if !hosts.iter().any(|each| each.host == repository.host) {
                hosts.push(repository);
            }
        }
        let viewers = join_all(hosts.iter().map(|one| self.forgejo_viewer(gt, one))).await;
        let mut readable: Vec<(&Repository, &str)> = Vec::new();
        for (one, viewer) in hosts.iter().zip(&viewers) {
            let detail = match viewer {
                Ok(login) => {
                    listed.viewers.insert(one.host.clone(), json!(login));
                    listed.read = true;
                    Value::Null
                }
                Err(error) => {
                    json!(requirement(error).map_or_else(|| error.to_string(), str::to_owned))
                }
            };
            let on_host = repositories.iter().filter(|r| r.host == one.host);
            listed.providers.push(json!({
                "host": one.host,
                "kind": "forgejo",
                "searchesOnHost": false,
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
                    Err(_) => {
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
            self.forgejo_repository(gt, repository, viewer, &asked, cursor, given)
        });
        for ((repository, _), part) in readable.iter().zip(join_all(reads).await) {
            listed.truncated |= part.truncated;
            listed.entries.extend(part.entries);
            listed.errors.extend(part.errors);
            if let Some(next) = part.next {
                listed.next.insert(repository.key(), json!(next));
            }
        }
        listed
    }

    /// The `state` and `checks` of a Forgejo pull request, read alone.
    pub(crate) async fn forgejo_checks(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, Value> {
        let read = async {
            let forge = Forge::new(gt, repository).await?;
            let pull = forge.get(&forge.pull(number)).await?;
            let state = fields(&pull).ok_or_else(invalid)?.remove("state");
            let checks = checks_of(&forge, &pull).await?;
            Ok::<_, ForgejoError>(json!({ "state": state, "checks": checks }))
        };
        read.await.map_err(|error| unavailable(&error, "checks"))
    }

    /// `pullRequests.detail` of a Forgejo pull request.
    pub(crate) async fn forgejo_detail(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let detail = self.forgejo_read(gt, repository, number).await;
        let detail = detail.map_err(|error| unavailable(&error, "detail"))?;
        self.hold_about(key, About::of(repository, number), detail.clone());
        Ok(detail)
    }

    /// `pullRequests.preview`, of a detail already held where there is one.
    pub(crate) async fn forgejo_preview(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        if let Some(held) = self.held_preview(repository, number) {
            return Ok(held);
        }
        let read = async {
            let forge = Forge::new(gt, repository).await?;
            let pull = forge.get(&forge.pull(number)).await?;
            let fields = fields(&pull).ok_or_else(invalid)?;
            Ok::<_, ForgejoError>(fields)
        };
        let fields = read.await.map_err(|error| unavailable(&error, "preview"))?;
        let preview = json!({
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": number,
            "title": fields["title"],
            "url": fields["url"],
            "author": fields["author"],
            "state": fields["state"],
            "isDraft": fields["isDraft"],
            "createdAt": fields["createdAt"],
        });
        let key = ref_key("preview", repository, number);
        self.hold_about(key, About::of(repository, number), preview.clone());
        Ok(preview)
    }

    /// A pull request as the sync of linked ones reads it, never an earlier
    /// answer.
    pub(crate) async fn forgejo_summary(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let read = async {
            let forge = Forge::new(gt, repository).await?;
            let observed_at = self.clock.now_millis();
            let pull = forge.get(&forge.pull(number)).await?;
            let mut fields = fields(&pull).ok_or_else(invalid)?;
            for (name, from) in [
                ("updatedAt", "updated_at"),
                ("closedAt", "closed_at"),
                ("mergedAt", "merged_at"),
            ] {
                fields.insert(name.to_owned(), iso(&pull[from]));
            }
            fields.insert("provider".to_owned(), json!("forgejo"));
            fields.insert("number".to_owned(), json!(number));
            fields.insert("observedAt".to_owned(), json!(observed_at));
            Ok(Value::Object(fields))
        };
        read.await.map_err(|error: ForgejoError| ReadFailure {
            reason: match &error {
                ForgejoError::Missing | ForgejoError::WrongCli(_) => Reason::MissingTool,
                ForgejoError::NotFound => Reason::NotFound,
                error if requirement(error).is_some() => Reason::Unauthenticated,
                _ => Reason::Failed,
            },
            detail: error.to_string(),
            operation: "summary",
        })
    }

    async fn forgejo_read(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ForgejoError> {
        let forge = Forge::new(gt, repository).await?;
        let path = forge.pull(number);
        let observed_at = self.clock.now_millis();
        let (pull, repo, viewer) =
            join3(forge.get(&path), forge.get(forge.repo()), forge.get("user")).await;
        let (pull, repo, viewer) = (pull?, repo?, viewer?);
        let viewer = some(&viewer["login"]).ok_or_else(invalid)?;
        let mut fields = fields(&pull).ok_or_else(invalid)?;
        let open = fields["state"] == "open";
        let head = pull["head"]["sha"].as_str().ok_or_else(invalid)?;
        let checks = checks_of(&forge, &pull).await?;
        // The reply never says whether a merge is scheduled; the timeline does.
        let auto_merge = match open {
            false => None,
            true => {
                let timeline = format!("{}/timeline", forge.issue(number));
                let timeline = forge.all(&timeline, LIMIT).await.ok();
                timeline.filter(|(_, cut)| !cut).map(|(events, _)| {
                    let last =
                        events
                            .iter()
                            .rev()
                            .find_map(|event| match event["type"].as_str()? {
                                "pull_scheduled_merge" => Some(true),
                                "pull_cancel_scheduled_merge" => Some(false),
                                _ => None,
                            });
                    last.unwrap_or(false)
                })
            }
        };

        let mut put = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        put("provider", json!("forgejo"));
        put("capabilities", capabilities());
        put("projectId", json!(repository.project_id));
        put("projectTitle", json!(repository.title));
        put("workspaceRoot", json!(repository.root));
        put("repository", json!(repository.name));
        put("number", json!(number));
        put("body", json!(pull["body"].as_str().unwrap_or_default()));
        put(
            "changedFiles",
            json!(pull["changed_files"].as_u64().unwrap_or(0)),
        );
        put(
            "headRepositoryNameWithOwner",
            json!(pull["head"]["repo"]["full_name"].as_str()),
        );
        put("headSha", json!(head));
        if let Some(sha) = some(&pull["merge_commit_sha"]) {
            put("mergeCommitSha", json!(sha));
        }
        if let Some(merged_by) = actor(&pull["merged_by"]) {
            put("mergedBy", merged_by);
        }
        put("updatedAt", iso(&pull["updated_at"]));
        put("observedAt", json!(observed_at));
        put("mergedAt", iso(&pull["merged_at"]));
        put("closedAt", iso(&pull["closed_at"]));
        let reviewers = pull["requested_reviewers"].as_array().into_iter().flatten();
        put(
            "reviewers",
            json!(reviewers.filter_map(actor).collect::<Vec<_>>()),
        );
        put("checks", json!(checks));
        let allows = |key: &str, unsaid: bool| repo[key].as_bool().unwrap_or(unsaid);
        put(
            "mergeCapabilities",
            json!({
                "merge": allows("allow_merge_commits", true),
                "squash": allows("allow_squash_merge", true),
                "rebase": allows("allow_rebase", true),
                "fast-forward": allows("allow_fast_forward_only_merge", false),
            }),
        );
        put(
            "viewerPermissions",
            Permissions::new(&repo, &pull, viewer).wire(),
        );
        put("viewer", json!(viewer));
        let comparison = match some(&pull["merge_base"]) {
            None => "unknown",
            Some(found) if pull["base"]["sha"] == found => "up-to-date",
            Some(_) => "behind",
        };
        put("baseComparison", json!(comparison));
        if let Some(scheduled) = auto_merge {
            put("autoMergeEnabled", json!(scheduled));
        }
        Ok(Value::Object(fields))
    }

    /// `pullRequests.activity` of a Forgejo pull request.
    pub(crate) async fn forgejo_activity(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let read = async {
            let forge = Forge::new(gt, repository).await?;
            conversation(&forge, number).await
        };
        read.await.map_err(|error| unavailable(&error, "activity"))
    }

    /// `pullRequests.diff` of a Forgejo pull request, or of one of its commits.
    pub(crate) async fn forgejo_diff(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let read = async {
            let forge = Forge::new(gt, repository).await?;
            let path = match input["commit"].as_str() {
                Some(sha) if !sha.is_empty() => {
                    format!("{}/git/commits/{}.diff", forge.repo(), encoded(sha))
                }
                _ => format!("{}.diff", forge.pull(number)),
            };
            let reply = gt.api(forge.cwd, &forge.target, "GET", &path, None).await?;
            Ok::<_, ForgejoError>(json!({
                "patch": reply.body,
                "truncated": false,
                "nextCursor": null,
            }))
        };
        read.await.map_err(|error| unavailable(&error, "diff"))
    }

    /// `pullRequests.labelCandidates` of a Forgejo pull request.
    pub(crate) async fn forgejo_label_choices(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let operation = "labelCandidates";
        let number = input["number"].as_u64().unwrap_or_default();
        let failed = |error: ForgejoError| unavailable(&error, operation);
        let forge = Forge::new(gt, repository).await.map_err(failed)?;
        if !forge.permissions_of(number).await.map_err(failed)? {
            return Err(Refused::say(operation, LABEL_REFUSAL).0);
        }
        let path = forge.pull(number);
        let (pull, labels) = join(forge.get(&path), forge.labels()).await;
        let (pull, labels) = (pull.map_err(failed)?, labels.map_err(failed)?);
        let applied = pull["labels"].as_array().cloned().unwrap_or_default();
        let candidates: Vec<Value> = labels
            .items
            .iter()
            .filter_map(|label| {
                Some(json!({
                    "name": label["name"].as_str()?,
                    "color": label["color"].as_str(),
                    "description": label["description"].as_str(),
                    "isApplied": applied.iter().any(|each| each["id"] == label["id"]),
                }))
            })
            .collect();
        Ok(json!({ "candidates": candidates, "truncated": labels.truncated }))
    }

    /// `pullRequests.setLabels` of a Forgejo pull request.
    pub(crate) async fn forgejo_set_labels(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let operation = "setLabels";
        let number = input["number"].as_u64().unwrap_or_default();
        let failed = |error: ForgejoError| unavailable(&error, operation);
        let forge = Forge::new(gt, repository).await.map_err(failed)?;
        if !forge.permissions_of(number).await.map_err(failed)? {
            return Err(Refused::say(operation, LABEL_REFUSAL).0);
        }
        let named: Vec<&str> = input["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let list = format!("{}/labels", forge.issue(number));
        if input["applied"] == true {
            let labels = forge.labels().await.map_err(failed)?;
            let ids: Vec<u64> = labels
                .items
                .iter()
                .filter(|label| label["name"].as_str().is_some_and(|n| named.contains(&n)))
                .filter_map(|label| label["id"].as_u64())
                .collect();
            if ids.len() != named.len() {
                let detail = "One or more requested labels could not be found.";
                return Err(Refused::say(operation, detail).0);
            }
            let body = json!({ "labels": ids });
            return forge
                .write("POST", &list, Some(&body))
                .await
                .map_err(failed);
        }
        let path = forge.pull(number);
        let (pull, labels) = join(forge.get(&path), forge.labels()).await;
        let (pull, labels) = (pull.map_err(failed)?, labels.map_err(failed)?);
        let removed: Vec<u64> = carried(&pull)
            .map_err(failed)?
            .into_iter()
            .filter(|(_, name)| named.contains(name))
            .map(|(id, _)| id)
            .collect();
        let (shared, own): (Vec<u64>, Vec<u64>) = removed
            .into_iter()
            .partition(|id| labels.of_organization.contains(id));
        for id in own {
            let one = format!("{list}/{id}");
            forge.write("DELETE", &one, None).await.map_err(failed)?;
        }
        if shared.is_empty() {
            return Ok(());
        }
        // Forgejo 17 refuses to delete an organization's label by id, so the
        // set is replaced, read right before to keep another's edit.
        let current = forge.get(&path).await.map_err(failed)?;
        let kept: Vec<u64> = carried(&current)
            .map_err(failed)?
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| !shared.contains(id))
            .collect();
        let body = json!({ "labels": kept });
        forge.write("PUT", &list, Some(&body)).await.map_err(failed)
    }
}

/// The ids and names of the labels a pull request carries. An answer that does
/// not say them all is refused: a set written from it would drop the rest.
fn carried(pull: &Value) -> Result<Vec<(u64, &str)>, ForgejoError> {
    let labels = pull["labels"].as_array().ok_or_else(invalid)?;
    let read = labels
        .iter()
        .map(|label| Some((label["id"].as_u64()?, label["name"].as_str()?)));
    read.collect::<Option<_>>().ok_or_else(invalid)
}

/// `forgejoReactions`: each emoji with who gave it.
fn reactions(given: &[Value], viewer: &str) -> Vec<Value> {
    const EMOJI: [(&str, &str); 8] = [
        ("thumbs-up", "+1"),
        ("thumbs-down", "-1"),
        ("laugh", "laugh"),
        ("hooray", "hooray"),
        ("confused", "confused"),
        ("heart", "heart"),
        ("rocket", "rocket"),
        ("eyes", "eyes"),
    ];
    EMOJI
        .iter()
        .filter_map(|(content, emoji)| {
            let matching: Vec<&Value> = given.iter().filter(|r| r["content"] == *emoji).collect();
            let logins = matching.iter().filter_map(|r| some(&r["user"]["login"]));
            let actors: Vec<&str> = logins.filter(|login| *login != viewer).collect();
            let mine = matching.iter().any(|r| r["user"]["login"] == viewer);
            (!matching.is_empty()).then(|| {
                json!({
                    "content": content,
                    "count": matching.len(),
                    "actors": actors,
                    "viewerHasReacted": mine,
                })
            })
        })
        .collect()
}

fn comment(raw: &Value) -> Option<Map<String, Value>> {
    let created = iso(&raw["created_at"]);
    let edited = iso(&raw["updated_at"]);
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("id", json!(raw["id"].as_u64()?.to_string()));
    put("kind", json!("issue-comment"));
    put("author", actor(&raw["user"]).unwrap_or(Value::Null));
    put("body", json!(raw["body"].as_str()?));
    if !edited.is_null() && edited != created {
        put("editedAt", edited);
    }
    put("createdAt", created);
    put("url", json!(some(&raw["html_url"])));
    put("path", Value::Null);
    put("reviewState", Value::Null);
    Some(fields)
}

/// The comment a review's reactions are kept on, which its address names.
pub(crate) fn review_comment_id(review: &Value) -> Option<u64> {
    let url = review["html_url"].as_str()?;
    let id = url.rsplit_once("#issuecomment-")?.1;
    id.parse().ok().filter(|id| *id > 0)
}

fn review(raw: &Value) -> Option<Map<String, Value>> {
    let state = raw["state"].as_str()?;
    let state = match state {
        _ if raw["dismissed"] == true => "DISMISSED",
        "REQUEST_CHANGES" => "CHANGES_REQUESTED",
        "COMMENT" => "COMMENTED",
        other => other,
    };
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("id", json!(format!("review:{}", raw["id"].as_u64()?)));
    put("kind", json!("review"));
    put("author", actor(&raw["user"]).unwrap_or(Value::Null));
    put("body", json!(raw["body"].as_str()?));
    put("createdAt", iso(&raw["submitted_at"]));
    put("url", json!(some(&raw["html_url"])));
    put("path", Value::Null);
    put("reviewState", json!(state));
    Some(fields)
}

fn commit(raw: &Value) -> Option<Value> {
    let said = &raw["commit"];
    let signature = said["author"]["name"].as_str().map(talia_prims::js::trim);
    let author = actor(&raw["author"]).or_else(|| {
        let name = signature.filter(|name| !name.is_empty())?;
        Some(json!({ "login": name, "name": name, "avatarUrl": null }))
    });
    let message = said["message"].as_str()?;
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("oid", json!(raw["sha"].as_str()?));
    put(
        "messageHeadline",
        json!(message.split('\n').next().unwrap_or_default()),
    );
    put("committedDate", iso(&said["committer"]["date"]));
    put("authors", json!(author.into_iter().collect::<Vec<_>>()));
    for key in ["additions", "deletions"] {
        if let Some(count) = raw["stats"][key].as_u64() {
            put(key, json!(count));
        }
    }
    Some(Value::Object(fields))
}

async fn conversation(forge: &Forge<'_>, number: u64) -> Result<Value, ForgejoError> {
    let comments = format!("{}/comments", forge.issue(number));
    let reviews = format!("{}/reviews", forge.pull(number));
    // Commit file lists can be larger than an answer may be.
    let commits = format!(
        "{}/commits?files=false&verification=false",
        forge.pull(number)
    );
    let on_issue = format!("{}/reactions", forge.issue(number));
    let (comments, reviews, commits, on_issue, viewer) = join5(
        forge.get(&comments),
        forge.all(&reviews, LIMIT),
        forge.all(&commits, LIMIT),
        forge.all(&on_issue, LIMIT),
        forge.get("user"),
    )
    .await;
    // Issue comments have no pages.
    let mut comments = rows(comments?)?;
    let comments_cut = comments.len() > LIMIT;
    comments.truncate(LIMIT);
    let (reviews, reviews_cut) = reviews?;
    let (commits, _) = commits?;
    let (on_issue, _) = on_issue?;
    let viewer = viewer?;
    let viewer = some(&viewer["login"]).ok_or_else(invalid)?;

    let with_lines = reviews.iter().filter(|review| {
        review["comments_count"].as_u64().unwrap_or(0) > 0 && review["state"] != "PENDING"
    });
    let paths: Vec<String> = with_lines
        .filter_map(|review| review["id"].as_u64())
        .map(|id| format!("{}/reviews/{id}/comments", forge.pull(number)))
        .collect();
    let mut inline = Vec::new();
    for found in join_all(paths.iter().map(|path| forge.get(path))).await {
        inline.extend(rows(found?)?);
    }
    let inline_cut = inline.len() > LIMIT;
    inline.truncate(LIMIT);

    // Each with the comment its reactions are on.
    let mut entries: Vec<(Map<String, Value>, Option<u64>)> = Vec::new();
    for raw in &comments {
        let said = comment(raw).ok_or_else(invalid)?;
        entries.push((said, raw["id"].as_u64()));
    }
    for raw in &reviews {
        if raw["state"] == "PENDING" || raw["state"] == "REQUEST_REVIEW" {
            continue;
        }
        let said = review(raw).ok_or_else(invalid)?;
        entries.push((said, review_comment_id(raw)));
    }
    for raw in &inline {
        let mut said = comment(raw).ok_or_else(invalid)?;
        said.insert("kind".to_owned(), json!("review-comment"));
        said.insert("path".to_owned(), raw["path"].clone());
        entries.push((said, raw["id"].as_u64()));
    }
    let given = join_all(entries.iter().map(|(_, id)| async move {
        match id {
            None => Ok(Vec::new()),
            Some(id) => {
                let path = format!("{}/issues/comments/{id}/reactions", forge.repo());
                rows(forge.get(&path).await?)
            }
        }
    }))
    .await;
    let mut timeline = Vec::new();
    for ((mut said, _), given) in entries.into_iter().zip(given) {
        said.insert("reactions".to_owned(), json!(reactions(&given?, viewer)));
        timeline.push(Value::Object(said));
    }
    let threads: Vec<Value> = inline
        .iter()
        .filter_map(|raw| {
            let id = raw["id"].as_u64()?.to_string();
            let position = raw["position"].as_u64().unwrap_or(0);
            let original = raw["original_position"].as_u64().unwrap_or(0);
            let old = position == 0 && original > 0;
            let line = if old { original } else { position };
            let said = timeline.iter().find(|said| said["id"] == id.as_str())?;
            Some(json!({
                "id": id,
                "path": raw["path"],
                "line": (line > 0).then_some(line),
                "side": if old { "left" } else { "right" },
                "isResolved": !raw["resolver"].is_null(),
                "isOutdated": false,
                "comments": [said],
            }))
        })
        .collect();
    timeline.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    Ok(json!({
        "comments": timeline,
        "commentCount": timeline.len(),
        "commentsTruncated": comments_cut || reviews_cut || inline_cut,
        "reviewThreads": threads,
        "commits": commits.iter().filter_map(commit).collect::<Vec<_>>(),
        "reactions": reactions(&on_issue, viewer),
    }))
}
