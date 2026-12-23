//! What `az` prints, read as strictly and as leniently as upstream reads it
//! (`azureDevOpsPullRequestJson.ts`, `azureDevOpsPullRequests.ts`).

use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;
use url::Url;

use crate::remote::encode_component;

/// A field of the wrong type, which fails what holds it.
pub(crate) struct Wrong;

type Read<T> = Result<T, Wrong>;

/// The largest integer a number of JavaScript's holds exactly.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn object(value: &Value) -> Read<&Map<String, Value>> {
    value.as_object().ok_or(Wrong)
}

fn integer(value: &Value) -> Read<i64> {
    let number = value.as_f64().ok_or(Wrong)?;
    if number.fract() != 0.0 || number.abs() > MAX_SAFE_INTEGER as f64 {
        return Err(Wrong);
    }
    Ok(number as i64)
}

/// The fields of one object, each absent, `null` or of its own type.
struct Fields<'a>(&'a Map<String, Value>);

impl<'a> Fields<'a> {
    fn of(value: &'a Value) -> Read<Self> {
        object(value).map(Self)
    }

    fn set(&self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    fn text(&self, name: &str) -> Read<Option<&'a str>> {
        self.set(name).map(|v| v.as_str().ok_or(Wrong)).transpose()
    }

    fn flag(&self, name: &str) -> Read<Option<bool>> {
        self.set(name).map(|v| v.as_bool().ok_or(Wrong)).transpose()
    }

    fn whole(&self, name: &str) -> Read<Option<i64>> {
        self.set(name).map(integer).transpose()
    }

    fn within(&self, name: &str) -> Read<Option<Fields<'a>>> {
        self.set(name).map(Fields::of).transpose()
    }

    fn list(&self, name: &str) -> Read<&'a [Value]> {
        match self.set(name) {
            None => Ok(&[]),
            Some(value) => value.as_array().map(Vec::as_slice).ok_or(Wrong),
        }
    }

    /// A string that may be left out but not be `null`.
    fn optional_text(&self, name: &str) -> Read<Option<&'a str>> {
        self.0
            .get(name)
            .map(|v| v.as_str().ok_or(Wrong))
            .transpose()
    }

    /// The same for an object.
    fn optional_within(&self, name: &str) -> Read<Option<Fields<'a>>> {
        self.0.get(name).map(Fields::of).transpose()
    }

    /// `TrimmedNonEmptyString`.
    fn required(&self, name: &str) -> Read<&'a str> {
        let value = self.0.get(name).and_then(Value::as_str).ok_or(Wrong)?;
        trimmed(Some(value)).ok_or(Wrong)
    }
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    let value = talia_prims::js::trim(value?);
    (!value.is_empty()).then_some(value)
}

fn lowered(value: Option<&str>) -> String {
    talia_prims::js::trim(value.unwrap_or_default()).to_lowercase()
}

/// `normalizeRefName`.
fn branch(name: &str) -> &str {
    name.strip_prefix("refs/heads/").unwrap_or(name)
}

fn state(status: Option<&str>) -> &'static str {
    match lowered(status).as_str() {
        "completed" => "merged",
        "abandoned" => "closed",
        _ => "open",
    }
}

/// The organization's address, out of an address of its REST API.
fn organization_of(address: &str) -> Option<String> {
    let url = Url::parse(trimmed(Some(address))?).ok()?;
    let host = url.host_str()?.to_lowercase();
    let segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    if !segments.iter().any(|s| s.eq_ignore_ascii_case("_apis")) {
        return None;
    }
    let origin = url.origin().ascii_serialization();
    if host == "dev.azure.com" {
        return Some(format!("{origin}/{}", segments.first()?));
    }
    host.ends_with(".visualstudio.com").then_some(origin)
}

/// `azureDevOpsPullRequestWebUrl`.
fn web_url(raw: &Fields<'_>, number: i64) -> Read<String> {
    let link = match raw.within("_links")? {
        Some(links) => links.within("web")?,
        None => None,
    };
    let link = link.map(|web| web.text("href")).transpose()?.flatten();
    let repository = raw.within("repository")?;
    let part = |name| repository.as_ref().map(|r| r.text(name)).transpose();
    let repository_url = part("webUrl")?.flatten();
    let name = part("name")?.flatten();
    let project = match &repository {
        Some(repository) => repository.within("project")?,
        None => None,
    };
    let project = project.map(|p| p.text("name")).transpose()?.flatten();
    Ok(spelled_url(
        number,
        link,
        repository_url,
        raw.text("url")?,
        project,
        name,
    ))
}

fn spelled_url(
    number: i64,
    link: Option<&str>,
    repository_url: Option<&str>,
    rest_url: Option<&str>,
    project: Option<&str>,
    name: Option<&str>,
) -> String {
    if let Some(link) = trimmed(link) {
        return link.to_owned();
    }
    if let Some(repository) = trimmed(repository_url) {
        return format!("{}/pullrequest/{number}", repository.trim_end_matches('/'));
    }
    let organization = rest_url.and_then(organization_of);
    if let (Some(organization), Some(project), Some(name)) =
        (organization, trimmed(project), trimmed(name))
    {
        let (project, name) = (encode_component(project), encode_component(name));
        return format!("{organization}/{project}/_git/{name}/pullrequest/{number}");
    }
    trimmed(rest_url).unwrap_or_default().to_owned()
}

/// Logins match the email from `az account show`.
fn actor(raw: Option<&Value>) -> Read<Option<Value>> {
    let Some(raw) = raw.filter(|raw| !raw.is_null()) else {
        return Ok(None);
    };
    let raw = Fields::of(raw)?;
    let name = trimmed(raw.text("displayName")?);
    let login = trimmed(raw.text("uniqueName")?).or(name);
    let avatar = trimmed(raw.text("imageUrl")?);
    Ok(login.map(|login| json!({ "login": login, "name": name, "avatarUrl": avatar })))
}

fn label(raw: &Value) -> Read<Option<Value>> {
    let name = trimmed(Fields::of(raw)?.text("name")?);
    Ok(name.map(|name| json!({ "name": name, "color": null })))
}

/// Where a pull request's repository is, as its REST routes name it.
#[derive(Clone, Debug)]
pub(crate) struct Location {
    pub project: String,
    pub repository: String,
}

/// A pull request as the pages read it.
pub(crate) struct Pull {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: Option<Value>,
    pub head_branch: String,
    pub base_branch: String,
    pub state: &'static str,
    pub is_draft: bool,
    pub mergeability: &'static str,
    pub created_at: String,
    pub updated_at: String,
    pub closed_date: Option<String>,
    pub body: String,
    pub reviewers: Vec<Value>,
    pub labels: Vec<Value>,
    pub location: Option<Location>,
    pub auto_merge: bool,
    pub auto_merge_method: Option<&'static str>,
}

impl Pull {
    pub(crate) fn closed_at(&self) -> Option<&str> {
        self.closed_date
            .as_deref()
            .filter(|_| self.state == "closed")
    }

    pub(crate) fn merged_at(&self) -> Option<&str> {
        self.closed_date
            .as_deref()
            .filter(|_| self.state == "merged")
    }

    pub(crate) fn reviewer_logins(&self) -> Vec<String> {
        let logins = self.reviewers.iter().filter_map(|r| r["login"].as_str());
        logins.map(str::to_owned).collect()
    }
}

/// One pull request; `Ok(None)` where Azure says too little of it.
pub(crate) fn pull(raw: &Value) -> Read<Option<Pull>> {
    let raw = Fields::of(raw)?;
    let number = integer(raw.0.get("pullRequestId").ok_or(Wrong)?)?;
    let title = raw.0.get("title").and_then(Value::as_str).ok_or(Wrong)?;
    let source = raw.required("sourceRefName")?;
    let target = raw.required("targetRefName")?;
    let created = raw.required("creationDate")?;

    let auto_merge_by = raw.set("autoCompleteSetBy");
    actor(auto_merge_by)?;
    let options = raw.within("completionOptions")?;
    let strategy = options.as_ref().map(|o| o.text("mergeStrategy"));
    let strategy = lowered(strategy.transpose()?.flatten());
    let squash = options.as_ref().map(|o| o.flag("squashMerge"));
    let squash = squash.transpose()?.flatten() == Some(true);
    let auto_merge_method = auto_merge_by.and_then(|_| match strategy.as_str() {
        "squash" => Some("squash"),
        "rebase" | "rebasemerge" => Some("rebase"),
        "nofastforward" => Some("merge"),
        _ => squash.then_some("squash"),
    });

    let mut reviewers = Vec::new();
    for reviewer in raw.list("reviewers")? {
        object(reviewer)?;
        reviewers.extend(actor(Some(reviewer))?);
    }
    let mut labels = Vec::new();
    for raw in raw.list("labels")? {
        labels.extend(label(raw)?);
    }
    let author = actor(raw.set("createdBy"))?;
    let closed = trimmed(raw.text("closedDate")?);
    let description = raw.text("description")?.unwrap_or_default();
    let is_draft = raw.flag("isDraft")? == Some(true);
    let status = raw.text("status")?;
    let mergeability = match lowered(raw.text("mergeStatus")?).as_str() {
        "succeeded" => "mergeable",
        "conflicts" | "failure" | "rejectedbypolicy" => "conflicting",
        _ => "unknown",
    };

    let url = web_url(&raw, number)?;
    let repository = raw.within("repository")?;
    let location = match &repository {
        Some(repository) => {
            let project = repository.within("project")?;
            let project = project.map(|p| p.text("name")).transpose()?.flatten();
            let name = repository.text("name")?;
            trimmed(project)
                .zip(trimmed(name))
                .map(|(project, repository)| Location {
                    project: project.to_owned(),
                    repository: repository.to_owned(),
                })
        }
        None => None,
    };

    let url = trimmed(Some(&url));
    let (head, base) = (branch(source), branch(target));
    let (Some(url), false, false) = (url, head.is_empty(), base.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(Pull {
        number: u64::try_from(number).map_err(|_| Wrong)?,
        title: title.to_owned(),
        url: url.to_owned(),
        author,
        head_branch: head.to_owned(),
        base_branch: base.to_owned(),
        state: state(status),
        is_draft,
        mergeability,
        created_at: created.to_owned(),
        updated_at: closed.unwrap_or(created).to_owned(),
        closed_date: closed.map(str::to_owned),
        body: description.to_owned(),
        reviewers,
        labels,
        location,
        auto_merge: auto_merge_by.is_some(),
        auto_merge_method,
    }))
}

/// A list of pull requests. Rows that cannot be read are skipped and counted.
pub(crate) struct Batch {
    /// Each with its index among all the rows.
    pub items: Vec<(usize, Pull)>,
    pub raw_count: usize,
}

pub(crate) fn pull_list(printed: &str) -> Option<Batch> {
    let rows: Vec<Value> = serde_json::from_str(printed).ok()?;
    let items = rows.iter().enumerate();
    let items = items.filter_map(|(at, row)| Some((at, pull(row).ok()??)));
    Some(Batch {
        items: items.collect(),
        raw_count: rows.len(),
    })
}

/// The `name` of `{"user": …}`, the signed-in account.
pub(crate) fn viewer(printed: &str) -> Read<Option<String>> {
    let user: Value = serde_json::from_str(printed).map_err(|_| Wrong)?;
    let Some(user) = (!user.is_null()).then_some(&user) else {
        return Ok(None);
    };
    Ok(trimmed(Fields::of(user)?.text("name")?).map(str::to_owned))
}

/// The entries of `{"value": […]}`.
fn page(printed: &str, field: &str) -> Option<Vec<Value>> {
    let mut page: Value = serde_json::from_str(printed).ok()?;
    match page.get_mut(field)?.take() {
        Value::Array(entries) => Some(entries),
        _ => None,
    }
}

pub(crate) fn labels(printed: &str) -> Option<Vec<Value>> {
    let entries = page(printed, "value")?;
    let labels = entries.iter().filter_map(|raw| label(raw).ok().flatten());
    Some(labels.collect())
}

fn thread(raw: &Value, comments: &mut Vec<Value>) -> Read<()> {
    let raw = Fields::of(raw)?;
    let id = integer(raw.0.get("id").ok_or(Wrong)?)?;
    let deleted = raw.flag("isDeleted")? == Some(true);
    let context = raw.within("threadContext")?;
    let path = context.map(|c| c.text("filePath")).transpose()?.flatten();
    let path = repository_path(path);
    let mut kept = Vec::new();
    for comment in raw.list("comments")? {
        let comment = Fields::of(comment)?;
        let number = comment.whole("id")?;
        let content = comment.text("content")?.unwrap_or_default();
        let author = actor(comment.set("author"))?;
        let published = trimmed(comment.text("publishedDate")?);
        let gone = comment.flag("isDeleted")? == Some(true);
        let system = lowered(comment.text("commentType")?) == "system";
        let (Some(published), false, false) = (published, gone, system) else {
            continue;
        };
        if talia_prims::js::trim(content).is_empty() {
            continue;
        }
        kept.push(json!({
            "id": format!("{id}:{}", number.unwrap_or_default()),
            "kind": if path.is_some() { "review-comment" } else { "issue-comment" },
            "author": author,
            "body": content,
            "createdAt": published,
            "url": null,
            "path": path,
            "reviewState": null,
        }));
    }
    if !deleted {
        comments.append(&mut kept);
    }
    Ok(())
}

pub(crate) fn threads(printed: &str) -> Option<Vec<Value>> {
    let mut comments = Vec::new();
    for raw in page(printed, "value")? {
        // A thread that cannot be read is left out whole.
        let _ = thread(&raw, &mut comments);
    }
    comments.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    Some(comments)
}

const BUILD_POLICY: &str = "0609b952-1397-4640-95ec-e00a01b2c241";
const STATUS_POLICY: &str = "cbdc66da-9728-4af8-aada-9a5a32e4a226";

/// One policy evaluation as a check; `Ok(None)` for one that is none.
fn check(raw: &Value, is_draft: bool) -> Read<Option<Value>> {
    let raw = Fields::of(raw)?;
    let status = raw.0.get("status").and_then(Value::as_str).ok_or(Wrong)?;
    let status = lowered(Some(status));
    let context = raw.within("context")?;
    let context = context.as_ref();
    let build = context.map(|c| c.whole("buildId")).transpose()?.flatten();
    let definition = context.map(|c| c.text("buildDefinitionName"));
    let definition = definition.transpose()?.flatten();
    let expired = context.map(|c| c.flag("isExpired")).transpose()?.flatten() == Some(true);
    let configuration = Fields::of(raw.0.get("configuration").ok_or(Wrong)?)?;
    let address = configuration.text("url")?.unwrap_or_default();
    let blocking = configuration.flag("isBlocking")? == Some(true);
    let enabled = configuration.flag("isEnabled")? != Some(false);
    let deleted = configuration.flag("isDeleted")? == Some(true);
    let kind = Fields::of(configuration.0.get("type").ok_or(Wrong)?)?;
    let kind_id = kind.0.get("id").and_then(Value::as_str).ok_or(Wrong)?;
    let kind_id = kind_id.to_lowercase();
    let kind_name = kind.text("displayName")?;
    let settings = configuration.within("settings")?;
    let settings = settings.as_ref();
    let setting = |name| settings.map(|s| s.text(name)).transpose();
    let name = setting("displayName")?.flatten();
    let default_name = setting("defaultDisplayName")?.flatten();
    let status_name = setting("statusName")?.flatten();
    let manual = settings.map(|s| s.flag("manualQueueOnly")).transpose()?;
    let manual = manual.flatten() == Some(true);

    // Other policies wait on people or restrict pushes, so they would read as
    // checks that never end.
    if ![BUILD_POLICY, STATUS_POLICY].contains(&kind_id.as_str()) || !enabled || deleted {
        return Ok(None);
    }
    // A build Azure holds back on a draft stays out: nothing would finish it.
    if is_draft && status == "queued" && build.is_none() {
        return Ok(None);
    }
    let settled = |status| (status, None);
    let (progress, description) = match status.as_str() {
        "approved" => settled("success"),
        "rejected" | "broken" => settled("failure"),
        "running" => settled("pending"),
        "notapplicable" => settled("skipped"),
        "queued" if expired || manual => (
            if blocking {
                "action-required"
            } else {
                "skipped"
            },
            Some(if expired {
                "Expired. Queue it again on Azure DevOps."
            } else {
                "Queue it on Azure DevOps."
            }),
        ),
        _ => settled("pending"),
    };
    let name = [name, default_name, definition, status_name, kind_name]
        .into_iter()
        .find_map(trimmed)
        .unwrap_or("Policy");
    let url = address
        .split_once("/_apis/")
        .zip(build)
        .map(|((project, _), build)| format!("{project}/_build/results?buildId={build}"));
    Ok(Some(json!({
        "name": name,
        "status": progress,
        "description": description,
        "url": url,
        "required": blocking,
    })))
}

/// A page of policy evaluations and how many it held of every type. One bad row
/// fails the page: a lost required check reads as passed.
pub(crate) fn checks(printed: &str, is_draft: bool) -> Option<(Vec<Value>, usize)> {
    let rows: Vec<Value> = serde_json::from_str(printed).ok()?;
    let mut checks = Vec::new();
    for row in &rows {
        checks.extend(check(row, is_draft).ok()?);
    }
    Some((checks, rows.len()))
}

#[derive(Clone, Debug)]
pub(crate) struct Iteration {
    pub id: i64,
    pub head: String,
    pub merge_base: String,
}

fn iteration(raw: &Value) -> Read<Option<Iteration>> {
    let raw = Fields::of(raw)?;
    let id = integer(raw.0.get("id").ok_or(Wrong)?)?;
    let commit = |name| -> Read<Option<String>> {
        let at = raw.within(name)?;
        let id = at.map(|at| at.text("commitId")).transpose()?.flatten();
        Ok(trimmed(id).map(str::to_owned))
    };
    let (head, merge_base) = (commit("sourceRefCommit")?, commit("commonRefCommit")?);
    Ok(head.zip(merge_base).map(|(head, merge_base)| Iteration {
        id,
        head,
        merge_base,
    }))
}

pub(crate) fn iterations(printed: &str) -> Option<Vec<Iteration>> {
    let entries = page(printed, "value")?;
    let mut found: Vec<Iteration> = entries
        .iter()
        .filter_map(|raw| iteration(raw).ok().flatten())
        .collect();
    found.sort_by_key(|iteration| iteration.id);
    Some(found)
}

/// One file of a change.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub path: String,
    pub old_path: String,
    /// As `changeType` of `pullRequests.diffFileContents` spells it.
    pub kind: &'static str,
    pub object_id: Option<String>,
    pub original_object_id: Option<String>,
}

/// A path without its leading slashes, its whitespace kept to match patches and
/// viewed marks.
fn repository_path(value: Option<&str>) -> Option<String> {
    let path = value?.trim_start_matches('/');
    (!path.is_empty()).then(|| path.to_owned())
}

fn change(raw: &Value) -> Read<Option<Change>> {
    let raw = Fields::of(raw)?;
    let kind = lowered(raw.text("changeType")?);
    let parts: Vec<&str> = kind.split(',').map(talia_prims::js::trim).collect();
    let has = |part: &str| parts.contains(&part);
    let server = raw.text("sourceServerItem")?;
    let original = raw.text("originalPath")?;
    // Azure names a rename's source in either, by route and version.
    let source = repository_path(server).or_else(|| repository_path(original));
    let item = raw.within("item")?;
    let item = item.as_ref();
    let text = |name| item.map(|item| item.text(name)).transpose();
    let item_path = text("path")?.flatten();
    let object_id = text("objectId")?.flatten();
    let original_id = text("originalObjectId")?.flatten();
    let object_type = text("gitObjectType")?.flatten();
    let folder = item.map(|item| item.flag("isFolder")).transpose()?;
    let folder = folder.flatten() == Some(true);
    let deleted = has("delete");
    // A deleted file has no `item.path`; only the source fields name it.
    let path = repository_path(item_path).or_else(|| source.clone().filter(|_| deleted));
    let Some(path) = path else { return Ok(None) };
    if folder || object_type.is_some_and(|kind| kind.to_lowercase() != "blob") {
        return Ok(None);
    }
    let old_path = source.unwrap_or_else(|| path.clone());
    let kind = if deleted {
        "deleted"
    } else if old_path != path || has("rename") {
        if has("edit") {
            "rename-changed"
        } else {
            "rename-pure"
        }
    } else if has("add") {
        "new"
    } else {
        "change"
    };
    let id = |id: Option<&str>| trimmed(id).map(str::to_owned);
    Ok(Some(Change {
        kind,
        // Viewed marks read a deleted file at the empty revision.
        object_id: id(object_id).filter(|_| !deleted),
        original_object_id: id(original_id),
        path,
        old_path,
    }))
}

/// A page of the changes and where the next starts.
pub(crate) fn changes(printed: &str) -> Option<(Vec<Change>, Option<u64>)> {
    let page: Value = serde_json::from_str(printed).ok()?;
    let entries = page.get("changeEntries")?.as_array()?;
    let next = match page.get("nextSkip") {
        None | Some(Value::Null) => None,
        Some(next) => {
            next.as_f64()?;
            integer(next).ok().and_then(|next| u64::try_from(next).ok())
        }
    };
    let changes = entries.iter().filter_map(|raw| change(raw).ok().flatten());
    Some((changes.collect(), next.filter(|next| *next > 0)))
}

/// A file's text, and whether Azure says it is not text.
#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    pub contents: String,
    pub binary: bool,
}

pub(crate) fn item(printed: &str) -> Option<Item> {
    let raw: Value = serde_json::from_str(printed).ok()?;
    let read = || -> Read<Item> {
        let raw = Fields::of(&raw)?;
        let metadata = raw.within("contentMetadata")?;
        let binary = metadata.map(|m| m.flag("isBinary")).transpose()?.flatten();
        Ok(Item {
            contents: raw.text("content")?.unwrap_or_default().to_owned(),
            binary: binary == Some(true),
        })
    };
    read().ok()
}

/// A pull request as the lookup of a branch and a thread read it
/// (`NormalizedAzureDevOpsPullRequestRecord`).
pub(crate) struct Record {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub base_ref: String,
    pub head_ref: String,
    pub head_sha: Option<String>,
    pub state: &'static str,
    pub is_draft: bool,
    pub is_cross_repository: bool,
    pub updated_at: Option<i64>,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
}

pub(crate) fn record(raw: &Value) -> Option<Record> {
    let read = || -> Read<Option<Record>> {
        let raw = Fields::of(raw)?;
        let number = integer(raw.0.get("pullRequestId").ok_or(Wrong)?)?;
        let number = u64::try_from(number).ok().filter(|n| *n >= 1);
        let number = number.ok_or(Wrong)?;
        let title = raw.required("title")?;
        let rest_url = raw.optional_text("url")?;
        let repository = raw.optional_within("repository")?;
        let part = |name| {
            repository
                .as_ref()
                .map(|r| r.optional_text(name))
                .transpose()
        };
        let name = part("name")?.flatten();
        let repository_url = part("webUrl")?.flatten();
        let project = match &repository {
            Some(repository) => repository.optional_within("project")?,
            None => None,
        };
        let project = project.map(|p| p.optional_text("name")).transpose()?;
        let project = project.flatten();
        let links = raw.optional_within("_links")?;
        let web = links
            .map(|l| l.optional_within("web"))
            .transpose()?
            .flatten();
        let link = match web {
            Some(web) => Some(web.0.get("href").and_then(Value::as_str).ok_or(Wrong)?),
            None => None,
        };
        let source = raw.required("sourceRefName")?;
        let target = raw.required("targetRefName")?;
        let merge = raw.within("lastMergeSourceCommit")?;
        let head_sha = merge.map(|m| m.text("commitId")).transpose()?.flatten();
        let status = raw.0.get("status").and_then(Value::as_str).ok_or(Wrong)?;
        let draft = raw.0.get("isDraft").map(|v| v.as_bool().ok_or(Wrong));
        let date = |name| -> Read<Option<DateTimeUtc>> {
            let text = raw.text(name)?;
            text.map(|text| DateTimeUtc::parse(text).ok_or(Wrong))
                .transpose()
        };
        let (created, closed) = (date("creationDate")?, date("closedDate")?);
        let state = state(Some(status));
        let ended = |of: &str| closed.filter(|_| state == of).map(DateTimeUtc::format_iso);
        let number_text = i64::try_from(number).map_err(|_| Wrong)?;
        Ok(Some(Record {
            number,
            title: title.to_owned(),
            url: spelled_url(number_text, link, repository_url, rest_url, project, name),
            base_ref: branch(target).to_owned(),
            head_ref: branch(source).to_owned(),
            head_sha: trimmed(head_sha).map(str::to_owned),
            state,
            is_draft: draft.transpose()? == Some(true),
            is_cross_repository: raw.set("forkSource").is_some(),
            updated_at: closed.or(created).map(DateTimeUtc::millis),
            closed_at: ended("closed"),
            merged_at: ended("merged"),
        }))
    };
    read().ok().flatten()
}

/// The records of a list; rows that cannot be read are skipped.
pub(crate) fn records(printed: &str) -> Option<Vec<Record>> {
    let rows: Vec<Value> = serde_json::from_str(printed).ok()?;
    Some(rows.iter().filter_map(record).collect())
}
