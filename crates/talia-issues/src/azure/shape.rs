//! What `az boards` and the `wit` REST area answer, and the issues they make
//! (`azureDevOpsIssueJson.ts`). Azure keeps everything under `fields`, keyed
//! by reference name, and a project may add fields of its own, so only the
//! ones every work item type carries are read.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexSet;
use regex::Regex;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_prims::js::{decode_uri_component, encode_uri_component, trim};
use url::Url;

/// Lower-cased names of the states a project treats as finished, in the order
/// the types name them.
pub(super) type Closed = IndexSet<String>;

/// The finished states of Azure's stock processes, for a project whose types
/// report none.
const STOCK_CLOSED: [&str; 5] = ["closed", "done", "removed", "resolved", "completed"];

/// The stock Basic, Agile and Scrum states, for a work item whose type reports
/// none.
const STOCK_STATES: [(&str, &str); 8] = [
    ("open", "New"),
    ("open", "To Do"),
    ("open", "Active"),
    ("open", "Doing"),
    ("closed", "Resolved"),
    ("closed", "Done"),
    ("closed", "Closed"),
    ("closed", "Removed"),
];

const REPRO_STEPS: &str = "Microsoft.VSTS.TCM.ReproSteps";
const DESCRIPTION: &str = "System.Description";

fn finished(category: &str) -> bool {
    matches!(category, "Resolved" | "Completed" | "Removed")
}

/// `raw` as a `T`, or `None` where upstream's schema would refuse it.
pub(super) fn decoded<T: DeserializeOwned>(raw: &str) -> Option<T> {
    serde_json::from_str(raw).ok()
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.map(trim).filter(|text| !text.is_empty())
}

#[derive(Deserialize)]
pub(super) struct Id {
    pub id: i64,
}

/// What a WIQL query answers.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Found {
    pub work_items: Option<Vec<Id>>,
}

#[derive(Deserialize)]
pub(super) struct Types {
    pub value: Vec<WorkItemType>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkItemType {
    pub name: String,
    #[serde(default)]
    pub is_disabled: bool,
    #[serde(default)]
    states: Vec<TypeState>,
}

#[derive(Clone, Deserialize)]
struct TypeState {
    name: String,
    category: String,
}

/// The states the types call finished. Custom processes name their own
/// columns, so the category, not the name, says whether one is.
pub(super) fn closed_names(types: &[WorkItemType]) -> Closed {
    let named: Closed = types
        .iter()
        .flat_map(|one| &one.states)
        .filter(|state| finished(&state.category))
        .map(|state| state.name.to_lowercase())
        .collect();
    match named.is_empty() {
        true => STOCK_CLOSED.iter().map(|&name| name.to_owned()).collect(),
        false => named,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    display_name: Option<String>,
    unique_name: Option<String>,
    image_url: Option<String>,
}

/// An identity is an object; a project rule can leave a plain string.
#[derive(Deserialize)]
#[serde(untagged)]
enum Person {
    Identity(Identity),
    Text(String),
}

fn actor_of(identity: &Identity) -> Option<Value> {
    let name = filled(identity.display_name.as_deref());
    let login = filled(identity.unique_name.as_deref()).or(name)?;
    Some(json!({
        "login": login,
        "name": name,
        "avatarUrl": filled(identity.image_url.as_deref()),
    }))
}

fn actor(person: Option<&Person>) -> Option<Value> {
    match person? {
        Person::Identity(identity) => actor_of(identity),
        Person::Text(text) => {
            let login = filled(Some(text))?;
            Some(json!({ "login": login, "name": null, "avatarUrl": null }))
        }
    }
}

#[derive(Default, Deserialize)]
struct Fields {
    #[serde(rename = "System.CommentCount")]
    comment_count: Option<i64>,
    #[serde(rename = "System.Title")]
    title: Option<String>,
    #[serde(rename = "System.State")]
    state: Option<String>,
    #[serde(rename = "System.CreatedDate")]
    created: Option<String>,
    #[serde(rename = "System.ChangedDate")]
    changed: Option<String>,
    #[serde(rename = "Microsoft.VSTS.Common.ClosedDate")]
    closed: Option<String>,
    #[serde(rename = "System.Description")]
    description: Option<String>,
    #[serde(rename = "Microsoft.VSTS.TCM.ReproSteps")]
    repro_steps: Option<String>,
    #[serde(rename = "System.Tags")]
    tags: Option<String>,
    #[serde(rename = "System.TeamProject")]
    project: Option<String>,
    #[serde(rename = "System.WorkItemType")]
    kind: Option<String>,
    #[serde(rename = "System.CreatedBy")]
    created_by: Option<Person>,
    #[serde(rename = "System.AssignedTo")]
    assigned_to: Option<Person>,
}

#[derive(Deserialize)]
pub(super) struct Relation {
    rel: String,
    url: String,
}

#[derive(Deserialize)]
struct RawItem {
    id: i64,
    url: Option<String>,
    fields: Option<Fields>,
    relations: Option<Vec<Relation>>,
}

/// A work item that can be shown: with a title, dates and a project to build
/// its link from.
pub(super) struct Item {
    pub summary: Map<String, Value>,
    pub body: String,
    /// The field the item keeps its text in, which an edit of its body writes.
    pub body_field: &'static str,
    pub project: Option<String>,
    kind: Option<String>,
    pub relations: Vec<Relation>,
}

impl Item {
    pub fn text(&self, key: &str) -> &str {
        self.summary[key].as_str().unwrap_or_default()
    }
}

/// The organization link `az` returns addresses the REST resource; a reader
/// wants the board's own item.
fn browser_url(api_url: Option<&str>, id: i64, project: Option<&str>) -> Option<String> {
    static API: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"(?i)^(https?://([^/]+))(?:/([^/]+))?(?:/[^/]+)?/_apis/wit/workItems/").ok()
    });
    let found = API.as_ref()?.captures(api_url?)?;
    let project = encode_uri_component(project?).ok()?;
    let origin = found.get(1)?.as_str();
    // A legacy organization is its hostname, so the path starts with a project.
    let legacy = found
        .get(2)?
        .as_str()
        .to_lowercase()
        .ends_with(".visualstudio.com");
    let base = match legacy {
        true => origin.to_owned(),
        false => format!("{origin}/{}", found.get(3)?.as_str()),
    };
    Some(format!("{base}/{project}/_workitems/edit/{id}"))
}

fn state_of(name: Option<&str>, closed: &Closed) -> (&'static str, String) {
    let name = filled(name).unwrap_or("New");
    let category = match closed.contains(&name.to_lowercase()) {
        true => "closed",
        false => "open",
    };
    (category, name.to_owned())
}

/// Azure keeps tags as one `;`-separated string, with no colour anywhere.
fn tags(text: Option<&str>) -> IndexSet<String> {
    let parts = text.unwrap_or_default().split(';');
    parts
        .filter_map(|tag| filled(Some(tag)).map(str::to_owned))
        .collect()
}

fn item(raw: RawItem, closed: &Closed) -> Option<Item> {
    let fields = raw.fields.unwrap_or_default();
    let title = filled(fields.title.as_deref())?;
    let created = filled(fields.created.as_deref())?;
    let updated = filled(fields.changed.as_deref()).unwrap_or(created);
    let project = filled(fields.project.as_deref());
    let url = browser_url(raw.url.as_deref(), raw.id, project)?;
    if raw.id <= 0 {
        return None;
    }
    let kind = filled(fields.kind.as_deref());
    // A Bug has Repro Steps where other types have a Description, and in some
    // processes no Description.
    let bug = kind.is_some_and(|kind| kind.eq_ignore_ascii_case("bug"));
    let repro = filled(fields.description.as_deref()).is_none()
        && (bug || filled(fields.repro_steps.as_deref()).is_some());
    let (body_field, body) = match repro {
        true => (REPRO_STEPS, fields.repro_steps.clone()),
        false => (DESCRIPTION, fields.description.clone()),
    };
    let (category, state) = state_of(fields.state.as_deref(), closed);
    let labels: Vec<Value> = tags(fields.tags.as_deref())
        .into_iter()
        .map(|name| json!({ "name": name, "color": null }))
        .collect();
    let assignees: Vec<Value> = actor(fields.assigned_to.as_ref()).into_iter().collect();
    let summary = entries([
        ("key", json!(raw.id.to_string())),
        ("displayKey", json!(format!("#{}", raw.id))),
        ("title", json!(title)),
        ("url", json!(url)),
        ("author", json!(actor(fields.created_by.as_ref()))),
        ("state", json!({ "category": category, "name": state })),
        ("createdAt", json!(created)),
        ("updatedAt", json!(updated)),
        ("closedAt", json!(filled(fields.closed.as_deref()))),
        ("assignees", json!(assignees)),
        ("labels", json!(labels)),
        (
            "commentCount",
            json!(fields.comment_count.unwrap_or(0).max(0)),
        ),
    ]);
    Some(Item {
        summary,
        body: body.unwrap_or_default(),
        body_field,
        project: project.map(str::to_owned),
        kind: kind.map(str::to_owned),
        relations: raw.relations.unwrap_or_default(),
    })
}

pub(super) fn entries<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// One work item; the outer `None` for an answer that cannot be read, the
/// inner for an item that cannot be placed.
pub(super) fn work_item(raw: &str, closed: &Closed) -> Option<Option<Item>> {
    Some(item(decoded(raw)?, closed))
}

#[derive(Deserialize)]
struct Values {
    value: Option<Vec<Value>>,
}

/// The page `wit/workitemsbatch` answers; a row that cannot be placed is
/// skipped.
pub(super) fn work_items(raw: &str, closed: &Closed) -> Option<Vec<Item>> {
    let page: Values = decoded(raw)?;
    let rows = page.value.unwrap_or_default().into_iter();
    Some(
        rows.filter_map(|row| item(serde_json::from_value(row).ok()?, closed))
            .collect(),
    )
}

/// The states a work item can be in: its own type's, in the order Azure lists
/// them, with the current one always among them.
pub(super) fn states(types: &[WorkItemType], of: &Item) -> Vec<Value> {
    let kind = of.kind.as_deref().map(str::to_lowercase);
    let own = types
        .iter()
        .find(|one| Some(one.name.to_lowercase()) == kind)
        .map(|one| one.states.as_slice())
        .unwrap_or_default();
    let mut states: Vec<Value> = own
        .iter()
        .filter_map(|state| {
            let name = filled(Some(&state.name))?;
            let category = match finished(&state.category) {
                true => "closed",
                false => "open",
            };
            Some(json!({ "category": category, "name": name }))
        })
        .collect();
    if states.is_empty() {
        states = STOCK_STATES
            .iter()
            .map(|(category, name)| json!({ "category": category, "name": name }))
            .collect();
    }
    let current = &of.summary["state"];
    if !states.iter().any(|state| state["name"] == current["name"]) {
        states.push(current.clone());
    }
    states
}

/// Azure names comment reactions after its own icons.
const REACTIONS: [(&str, &str); 6] = [
    ("like", "thumbs-up"),
    ("dislike", "thumbs-down"),
    ("heart", "heart"),
    ("hooray", "hooray"),
    ("smile", "laugh"),
    ("confused", "confused"),
];

pub(super) fn reaction_type(content: &str) -> Option<&'static str> {
    let found = REACTIONS.iter().find(|(_, mapped)| *mapped == content);
    found.map(|(kind, _)| *kind)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    id: i64,
    text: Option<String>,
    created_date: String,
    created_by: Option<Identity>,
    #[serde(default)]
    is_deleted: bool,
    reactions: Option<Vec<Reaction>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reaction {
    #[serde(rename = "type")]
    kind: String,
    count: i64,
    #[serde(default)]
    is_current_user_engaged: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentsPage {
    comments: Option<Vec<Value>>,
    continuation_token: Option<String>,
}

/// A page of comments, newest first as asked, and where the older ones start.
pub(super) fn comments(raw: &str) -> Option<(Vec<Value>, Option<String>)> {
    let page: CommentsPage = decoded(raw)?;
    let rows = page.comments.unwrap_or_default().into_iter();
    let comments = rows
        .filter_map(|row| serde_json::from_value::<Comment>(row).ok())
        .filter(|comment| !comment.is_deleted)
        .map(|comment| {
            let reactions: Vec<Value> = comment
                .reactions
                .unwrap_or_default()
                .iter()
                .filter_map(|reaction| {
                    let named = reaction.kind.to_lowercase();
                    let (_, content) = REACTIONS.iter().find(|(kind, _)| *kind == named)?;
                    // Azure counts and says whether the reader is among them,
                    // but names nobody.
                    (reaction.count > 0).then(|| {
                        json!({
                            "content": content,
                            "count": reaction.count,
                            "actors": [],
                            "viewerHasReacted": reaction.is_current_user_engaged,
                        })
                    })
                })
                .collect();
            json!({
                "id": comment.id.to_string(),
                "author": comment.created_by.as_ref().and_then(actor_of),
                "body": comment.text.unwrap_or_default(),
                "createdAt": comment.created_date,
                "url": null,
                "reactions": reactions,
            })
        })
        .collect();
    let next = filled(page.continuation_token.as_deref()).map(str::to_owned);
    Some((comments, next))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    old_value: Option<Value>,
    new_value: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    id: i64,
    revised_date: String,
    revised_by: Option<Identity>,
    fields: Option<BTreeMap<String, Change>>,
}

fn login_of(value: Option<&Value>) -> Option<String> {
    let person: Person = serde_json::from_value(value?.clone()).ok()?;
    let actor = actor(Some(&person))?;
    actor["login"].as_str().map(str::to_owned)
}

/// The timeline, read out of each revision's changed fields, and how many
/// revisions the page held.
pub(super) fn events(raw: &str, closed: &Closed) -> Option<(Vec<Value>, usize)> {
    let page: Values = decoded(raw)?;
    let rows = page.value.unwrap_or_default();
    let count = rows.len();
    let mut events = Vec::new();
    for row in rows {
        let Ok(update) = serde_json::from_value::<Update>(row) else {
            continue;
        };
        if update.id == 1 {
            continue;
        }
        let fields = update.fields.unwrap_or_default();
        let changed = fields.get("System.ChangedDate");
        let changed = changed.and_then(|change| change.new_value.as_ref()?.as_str());
        let created = changed.unwrap_or(&update.revised_date);
        let who = update.revised_by.as_ref().and_then(actor_of);
        let first = events.len();
        let mut add = |kind: &str, detail: Option<String>| {
            let at = events.len() - first;
            events.push(json!({
                "id": format!("update-{}-{at}", update.id),
                "kind": kind,
                "actor": who,
                "createdAt": created,
                "detail": detail,
            }));
        };
        let text = |name: &str| {
            let change = fields.get(name)?;
            Some((
                change.old_value.as_ref()?.as_str()?,
                change.new_value.as_ref()?.as_str()?,
            ))
        };
        if let Some((was, now)) = text("System.State") {
            let (was, _) = state_of(Some(was), closed);
            let (now, name) = state_of(Some(now), closed);
            let kind = match (was == now, now) {
                (true, _) => "state-changed",
                (false, "closed") => "closed",
                (false, _) => "reopened",
            };
            add(kind, Some(name));
        }
        if let Some((_, title)) = text("System.Title") {
            add("renamed", filled(Some(title)).map(str::to_owned));
        }
        if let Some(change) = fields.get("System.Tags") {
            let of = |value: &Option<Value>| tags(value.as_ref().and_then(Value::as_str));
            let (before, after) = (of(&change.old_value), of(&change.new_value));
            for tag in before.difference(&after) {
                add("unlabeled", Some(tag.clone()));
            }
            for tag in after.difference(&before) {
                add("labeled", Some(tag.clone()));
            }
        }
        if let Some(change) = fields.get("System.AssignedTo") {
            let before = login_of(change.old_value.as_ref());
            let after = login_of(change.new_value.as_ref());
            if before != after {
                if let Some(before) = before {
                    add("unassigned", Some(before));
                }
                if let Some(after) = after {
                    add("assigned", Some(after));
                }
            }
        }
    }
    Some((events, count))
}

/// The pull request a relation links, spelled
/// `vstfs:///Git/PullRequestId/{project}/{repo}/{id}`.
pub(super) fn pull_request_number(relation: &Relation) -> Option<u64> {
    if relation.rel != "ArtifactLink" {
        return None;
    }
    let rest = relation.url.strip_prefix("vstfs:///Git/PullRequestId/")?;
    let decoded = decode_uri_component(rest).ok()?;
    positive(decoded.rsplit('/').next()?)
}

/// Up to ten decimal digits without a sign or leading zero.
pub(super) fn positive(text: &str) -> Option<u64> {
    let digits = (1..=10).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && !text.starts_with('0');
    digits.then(|| text.parse().ok()).flatten()
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name: Option<String>,
    web_url: Option<String>,
    project: Option<Named>,
}

#[derive(Deserialize)]
struct Web {
    href: Option<String>,
}

#[derive(Deserialize)]
struct Links {
    web: Option<Web>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    pull_request_id: u64,
    title: String,
    status: Option<String>,
    is_draft: Option<bool>,
    source_ref_name: String,
    target_ref_name: String,
    #[serde(rename = "creationDate")]
    _creation_date: String,
    url: Option<String>,
    repository: Option<Repository>,
    #[serde(rename = "_links")]
    links: Option<Links>,
}

/// The organization a REST address of Azure's belongs to.
fn organization_of(rest_url: &str) -> Option<String> {
    let url = Url::parse(rest_url).ok()?;
    let host = url.host_str()?.to_lowercase();
    let mut parts = url.path().split('/').filter(|part| !part.is_empty());
    if !url
        .path()
        .split('/')
        .any(|part| part.eq_ignore_ascii_case("_apis"))
    {
        return None;
    }
    let origin = url.origin().ascii_serialization();
    if host == "dev.azure.com" {
        return Some(format!("{origin}/{}", parts.next()?));
    }
    host.ends_with(".visualstudio.com").then_some(origin)
}

/// The linked pull request of an issue, `None` where Azure says too little of
/// it; the outer `None` for an answer that cannot be read.
pub(super) fn linked_pull_request(raw: &str) -> Option<Option<Value>> {
    let pull: PullRequest = decoded(raw)?;
    let repository = pull.repository.as_ref();
    let name = filled(repository.and_then(|one| one.name.as_deref()));
    let project = repository.and_then(|one| one.project.as_ref());
    let project = filled(project.and_then(|one| one.name.as_deref()));
    let (Some(name), Some(project)) = (name, project) else {
        return Some(None);
    };
    let branch = |name: &str| {
        let name = trim(name);
        !name.strip_prefix("refs/heads/").unwrap_or(name).is_empty()
    };
    if !branch(&pull.source_ref_name) || !branch(&pull.target_ref_name) {
        return Some(None);
    }
    let web = pull.links.as_ref().and_then(|links| links.web.as_ref());
    let web = filled(web.and_then(|web| web.href.as_deref())).map(str::to_owned);
    let of_repository = filled(repository.and_then(|one| one.web_url.as_deref()));
    let of_repository = of_repository.map(|url| {
        format!(
            "{}/pullrequest/{}",
            url.trim_end_matches('/'),
            pull.pull_request_id
        )
    });
    let rest = filled(pull.url.as_deref());
    let built = || {
        let base = organization_of(rest?)?;
        let project = encode_uri_component(project).ok()?;
        let name = encode_uri_component(name).ok()?;
        let number = pull.pull_request_id;
        Some(format!("{base}/{project}/_git/{name}/pullrequest/{number}"))
    };
    let Some(url) = web
        .or(of_repository)
        .or_else(built)
        .or_else(|| rest.map(str::to_owned))
    else {
        return Some(None);
    };
    let status = pull.status.as_deref().map(trim).map(str::to_lowercase);
    let state = match status.as_deref() {
        Some("completed") => "merged",
        Some("abandoned") => "closed",
        _ => "open",
    };
    Some(Some(json!({
        "repository": format!("{project}/{name}"),
        "number": pull.pull_request_id,
        "title": pull.title,
        "url": url,
        "state": state,
        "isDraft": pull.is_draft.unwrap_or(false),
        // Azure never says whether completing a pull request resolves the item.
        "closesIssue": false,
    })))
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct Tags {
    value: Vec<Tag>,
}

pub(super) fn labels(raw: &str) -> Option<Vec<Value>> {
    let tags: Tags = decoded(raw)?;
    let labels = tags.value.iter();
    Some(
        labels
            .map(|tag| json!({ "name": tag.name, "color": null, "description": null }))
            .collect(),
    )
}

#[derive(Deserialize)]
pub(super) struct Team {
    pub id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemberIdentity {
    unique_name: String,
    display_name: Option<String>,
    image_url: Option<String>,
    is_container: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct Member {
    identity: MemberIdentity,
}

/// The people among the members of the teams, each once.
pub(super) fn assignees(members: &[Member]) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for Member { identity } in members {
        let login = trim(&identity.unique_name);
        if identity.is_container == Some(true)
            || login.is_empty()
            || !seen.insert(login.to_lowercase())
        {
            continue;
        }
        found.push(json!({
            "login": login,
            "name": filled(identity.display_name.as_deref()),
            "avatarUrl": filled(identity.image_url.as_deref()),
            "id": login,
        }));
    }
    found
}
