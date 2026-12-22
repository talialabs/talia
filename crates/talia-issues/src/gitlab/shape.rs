//! What `glab api` answers, and upstream's shapes of it
//! (`gitLabIssueJson.ts`). A row of a list that does not read is left out, a
//! response that does not is a failure.

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use talia_contracts_rpc::IssueReactionContent;
use talia_prims::js::trim;

/// A key that may be left out and may not be `null`.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// A response that is not what was asked for.
pub(super) struct Unreadable;

pub(super) fn one<T: DeserializeOwned>(raw: &str) -> Result<T, Unreadable> {
    serde_json::from_str(raw).map_err(|_| Unreadable)
}

fn list(raw: &str) -> Result<Vec<Value>, Unreadable> {
    one(raw)
}

fn rows<T: DeserializeOwned>(rows: Vec<Value>) -> impl Iterator<Item = T> {
    rows.into_iter().filter_map(|row| T::deserialize(row).ok())
}

#[derive(Deserialize)]
struct User {
    #[serde(default, deserialize_with = "present")]
    id: Option<i64>,
    username: String,
    name: Option<String>,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LabelRef {
    Name(String),
    Label {
        name: String,
        color: Option<String>,
        description: Option<String>,
    },
}

#[derive(Deserialize)]
struct Issue {
    iid: i64,
    title: String,
    web_url: String,
    description: Option<String>,
    author: Option<User>,
    state: Option<String>,
    created_at: String,
    updated_at: String,
    closed_at: Option<String>,
    assignees: Option<Vec<User>>,
    labels: Option<Vec<LabelRef>>,
    user_notes_count: Option<i64>,
}

fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(trim).filter(|text| !text.is_empty())
}

fn actor(raw: Option<&User>) -> Option<Value> {
    let raw = raw?;
    let login = trimmed(Some(&raw.username))?;
    Some(json!({
        "login": login,
        "name": trimmed(raw.name.as_deref()),
        "avatarUrl": trimmed(raw.avatar_url.as_deref()),
    }))
}

fn labels(raw: &[LabelRef]) -> Vec<Value> {
    raw.iter()
        .filter_map(|label| match label {
            LabelRef::Name(name) => {
                let name = trimmed(Some(name))?;
                Some(json!({ "name": name, "color": null }))
            }
            LabelRef::Label {
                name,
                color,
                description,
            } => Some(json!({
                "name": trimmed(Some(name))?,
                "color": trimmed(color.as_deref()),
                "description": trimmed(description.as_deref()),
            })),
        })
        .collect()
}

fn state(category: &str, name: &str) -> Value {
    json!({ "category": category, "name": name })
}

/// What an issue can be moved to: the state's name and whether it closes.
pub(super) const STATES: [(&str, &str); 2] = [("open", "Open"), ("closed", "Closed")];

pub(super) fn states() -> Vec<Value> {
    STATES
        .iter()
        .map(|(category, name)| state(category, name))
        .collect()
}

fn entries<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn summary(raw: &Issue) -> Map<String, Value> {
    let closed = raw
        .state
        .as_deref()
        .is_some_and(|state| trim(state).to_lowercase() == "closed");
    let (category, name) = STATES[usize::from(closed)];
    let assignees = raw.assignees.iter().flatten();
    entries([
        ("key", json!(raw.iid.to_string())),
        ("displayKey", json!(format!("#{}", raw.iid))),
        ("title", json!(raw.title)),
        ("url", json!(raw.web_url)),
        ("author", json!(actor(raw.author.as_ref()))),
        ("state", state(category, name)),
        ("createdAt", json!(raw.created_at)),
        ("updatedAt", json!(raw.updated_at)),
        ("closedAt", json!(trimmed(raw.closed_at.as_deref()))),
        (
            "assignees",
            json!(
                assignees
                    .filter_map(|user| actor(Some(user)))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "labels",
            json!(labels(raw.labels.as_deref().unwrap_or_default())),
        ),
        (
            "commentCount",
            json!(raw.user_notes_count.unwrap_or_default().max(0)),
        ),
    ])
}

pub(super) struct Issues {
    pub items: Vec<Map<String, Value>>,
    /// How many rows came, those that did not read included.
    pub raw_count: u64,
}

pub(super) fn issues(raw: &str) -> Result<Issues, Unreadable> {
    let found = list(raw)?;
    let raw_count = found.len() as u64;
    let items = rows::<Issue>(found).map(|issue| summary(&issue)).collect();
    Ok(Issues { items, raw_count })
}

/// An issue's summary and its body.
pub(super) type WithBody = (Map<String, Value>, String);

/// The one issue of a list asked for by number; here every row has to read.
pub(super) fn issue(raw: &str) -> Result<Option<WithBody>, Unreadable> {
    let found: Vec<Issue> = one(raw)?;
    Ok(found.first().map(|issue| {
        (
            summary(issue),
            issue.description.clone().unwrap_or_default(),
        )
    }))
}

/// The number and address of an issue just filed.
pub(super) fn created(raw: &str) -> Result<(i64, String), Unreadable> {
    let issue: Issue = one(raw)?;
    Ok((issue.iid, issue.web_url))
}

pub(super) fn user_ids(raw: &str) -> Result<Vec<i64>, Unreadable> {
    Ok(rows::<User>(list(raw)?)
        .filter_map(|user| user.id)
        .collect())
}

/// The signed-in account, or `None` for an answer that names nobody.
pub(super) fn viewer(raw: &str) -> Result<Option<String>, Unreadable> {
    #[derive(Deserialize)]
    struct Viewer {
        username: Option<String>,
    }
    let viewer: Viewer = one(raw)?;
    Ok(trimmed(viewer.username.as_deref()).map(ToOwned::to_owned))
}

#[derive(Deserialize)]
struct Note {
    id: i64,
    body: Option<String>,
    author: Option<User>,
    created_at: String,
    #[serde(default, deserialize_with = "present")]
    system: Option<bool>,
}

/// `toLegacyNewTitle`: the new title of `changed title from **a** to **b**`,
/// where deleted parts of the old one may hold the words in between.
fn legacy_new_title(text: &str) -> Option<&str> {
    const PREFIX: &str = "changed title from **";
    const BOUNDARY: &str = "** to **";
    if !text.starts_with(PREFIX) || !text.ends_with("**") {
        return None;
    }
    let mut index = PREFIX.len();
    let mut deletions_close = true;
    while index < text.len() && !text.as_bytes()[index..].starts_with(BOUNDARY.as_bytes()) {
        if deletions_close && text.as_bytes()[index..].starts_with(b"{-") {
            match text.get(index + 2..).and_then(|rest| rest.find("-}")) {
                Some(end) => {
                    index += 2 + end + 2;
                    continue;
                }
                None => deletions_close = false,
            }
        }
        index += 1;
    }
    let start = index + BOUNDARY.len();
    (start + 2 <= text.len())
        .then(|| text.get(start..text.len() - 2))
        .flatten()
}

/// The text without what `open` and `close` enclose, the marks included.
fn without_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        match after.find(['<', '>']) {
            Some(end) if after.as_bytes()[end] == b'>' => {
                text.push_str(&rest[..start]);
                rest = &after[end + 1..];
            }
            _ => {
                text.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    text.push_str(rest);
    text
}

fn unescaped(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    'marks: while let Some(start) = rest.find('&') {
        plain.push_str(&rest[..start]);
        rest = &rest[start..];
        for (mark, meant) in [
            ("&amp;", '&'),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&quot;", '"'),
            ("&#39;", '\''),
        ] {
            if let Some(after) = rest.strip_prefix(mark) {
                plain.push(meant);
                rest = after;
                continue 'marks;
            }
        }
        plain.push('&');
        rest = &rest[1..];
    }
    plain.push_str(rest);
    plain
}

/// The new title of the HTML form of a renaming.
fn html_new_title(text: &str) -> Option<String> {
    const OPENED: &str = r#" to <code class="idiff">"#;
    let title = &text[text.find(OPENED)? + OPENED.len()..];
    let title = title
        .strip_suffix("</code></p>")
        .or_else(|| title.strip_suffix("</code></div>"))?;
    Some(unescaped(&without_tags(title)))
}

/// `{+added+}` without its marks.
fn without_additions(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{+") {
        let Some(end) = rest[start + 2..].find("+}") else {
            break;
        };
        plain.push_str(&rest[..start]);
        plain.push_str(&rest[start + 2..start + 2 + end]);
        rest = &rest[start + 2 + end + 2..];
    }
    plain.push_str(rest);
    plain
}

/// The names of an assignment without their `@`.
fn without_at(list: &str) -> String {
    let mut plain = String::with_capacity(list.len());
    let mut start = true;
    for c in list.chars() {
        if !(start && c == '@') {
            plain.push(c);
        }
        start = c.is_whitespace();
    }
    plain
}

/// What a note GitLab writes itself tells the timeline.
fn system_event(body: &str) -> Option<(&'static str, Option<String>)> {
    let text = trim(body);
    let kept = |detail: &str| trimmed(Some(detail)).map(ToOwned::to_owned);
    if text == "closed" {
        return Some(("closed", None));
    }
    if text == "reopened" {
        return Some(("reopened", None));
    }
    if let Some(list) = text.strip_prefix("assigned to ") {
        return Some(("assigned", kept(&without_at(list))));
    }
    if let Some(list) = text.strip_prefix("unassigned ") {
        return Some(("unassigned", kept(&without_at(list))));
    }
    if let Some(what) = text.strip_prefix("mentioned in ") {
        return Some(("referenced", kept(what)));
    }
    let html = ["<p>changed title", "<div>changed title"]
        .iter()
        .any(|start| {
            text.strip_prefix(start).is_some_and(|after| {
                !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
        });
    if html {
        return Some((
            "renamed",
            html_new_title(text).and_then(|title| kept(&title)),
        ));
    }
    if text.starts_with("changed title") {
        let title = legacy_new_title(text).map(without_additions);
        return Some(("renamed", title.and_then(|title| kept(&title))));
    }
    None
}

pub(super) struct Notes {
    /// Without their reactions.
    pub comments: Vec<Map<String, Value>>,
    pub events: Vec<Value>,
    pub raw_count: u64,
}

pub(super) fn notes(raw: &str) -> Result<Notes, Unreadable> {
    let found = list(raw)?;
    let mut notes = Notes {
        comments: Vec::new(),
        events: Vec::new(),
        raw_count: found.len() as u64,
    };
    for note in rows::<Note>(found) {
        let body = note.body.unwrap_or_default();
        if note.system == Some(true) {
            let Some((kind, detail)) = system_event(&body) else {
                continue;
            };
            notes.events.push(json!({
                "id": format!("note-{}", note.id),
                "kind": kind,
                "actor": actor(note.author.as_ref()),
                "createdAt": note.created_at,
                "detail": detail,
            }));
            continue;
        }
        notes.comments.push(entries([
            ("id", json!(note.id.to_string())),
            ("author", json!(actor(note.author.as_ref()))),
            ("body", json!(body)),
            ("createdAt", json!(note.created_at)),
            ("url", Value::Null),
        ]));
    }
    Ok(notes)
}

/// `mentioned in merge request group/app!4` with what it points to, when the
/// issue's own address says where that is.
pub(super) fn with_reference(event: &mut Value, issue_url: &str, scope: &str) {
    if event["kind"] != "referenced" {
        return;
    }
    let detail = event["detail"].as_str().unwrap_or_default();
    let (kind, mark, rest) = match detail.strip_prefix("merge request ") {
        Some(rest) => ("pull-request", '!', rest),
        None => match detail.strip_prefix("issue ") {
            Some(rest) => ("issue", '#', rest),
            None => return,
        },
    };
    let Some((path, digits)) = rest.split_once(mark) else {
        return;
    };
    let word = |c: char| c.is_ascii_alphanumeric() || "_.-/".contains(c);
    let number = digits.starts_with(|c: char| ('1'..='9').contains(&c))
        && digits.bytes().all(|b| b.is_ascii_digit());
    let project = issue_url.split("/-/").next().unwrap_or_default();
    let within = project
        .to_lowercase()
        .ends_with(&format!("/{}", scope.to_lowercase()));
    let Some(number) = (number && within && path.chars().all(word))
        .then(|| digits.parse::<u64>().ok())
        .flatten()
    else {
        return;
    };
    let repository = if path.is_empty() {
        scope.to_owned()
    } else if path.contains('/') {
        path.to_owned()
    } else {
        let group = scope.rfind('/').map_or("", |at| &scope[..=at]);
        format!("{group}{path}")
    };
    let base = project
        .get(..project.len().saturating_sub(scope.len()))
        .unwrap_or_default();
    let section = match kind {
        "pull-request" => "merge_requests",
        _ => "issues",
    };
    let reference = json!({
        "repository": repository,
        "number": number,
        "kind": kind,
        "url": format!("{base}{repository}/-/{section}/{digits}"),
    });
    event["reference"] = reference;
}

pub(super) struct Events {
    pub events: Vec<Value>,
    pub raw_count: u64,
}

pub(super) fn label_events(raw: &str) -> Result<Events, Unreadable> {
    #[derive(Deserialize)]
    struct Label {
        #[serde(default, deserialize_with = "present")]
        name: Option<String>,
    }
    #[derive(Deserialize)]
    struct Event {
        id: i64,
        action: String,
        created_at: String,
        user: Option<User>,
        label: Option<Label>,
    }
    let found = list(raw)?;
    let raw_count = found.len() as u64;
    let events = rows::<Event>(found).filter_map(|event| {
        let kind = match trim(&event.action).to_lowercase().as_str() {
            "add" => "labeled",
            "remove" => "unlabeled",
            _ => return None,
        };
        let name = event.label.and_then(|label| label.name);
        Some(json!({
            "id": format!("label-{}", event.id),
            "kind": kind,
            "actor": actor(event.user.as_ref()),
            "createdAt": event.created_at,
            "detail": trimmed(name.as_deref()),
        }))
    });
    Ok(Events {
        events: events.collect(),
        raw_count,
    })
}

pub(super) fn state_events(raw: &str) -> Result<Events, Unreadable> {
    #[derive(Deserialize)]
    struct Event {
        id: i64,
        state: String,
        created_at: String,
        user: Option<User>,
    }
    let found = list(raw)?;
    let raw_count = found.len() as u64;
    let events = rows::<Event>(found).filter_map(|event| {
        matches!(event.state.as_str(), "closed" | "reopened").then(|| {
            json!({
                "id": format!("state-{}", event.id),
                "kind": event.state,
                "actor": actor(event.user.as_ref()),
                "createdAt": event.created_at,
                "detail": null,
            })
        })
    });
    Ok(Events {
        events: events.collect(),
        raw_count,
    })
}

/// A merge request of an issue, with its repository and number.
pub(super) struct Linked {
    pub key: (String, i64),
    pub value: Value,
}

pub(super) fn linked(raw: &str, closes_issue: bool) -> Result<Vec<Linked>, Unreadable> {
    #[derive(Deserialize)]
    struct References {
        full: Option<String>,
    }
    #[derive(Deserialize)]
    struct MergeRequest {
        iid: i64,
        title: String,
        web_url: String,
        state: Option<String>,
        #[serde(default, deserialize_with = "present")]
        draft: Option<bool>,
        #[serde(default, deserialize_with = "present")]
        work_in_progress: Option<bool>,
        references: Option<References>,
    }
    let found = rows::<MergeRequest>(list(raw)?).filter_map(|request| {
        let full = request.references.and_then(|references| references.full);
        let repository = full.as_deref().and_then(|full| full.split('!').next());
        let repository = trimmed(repository)?;
        let title = trimmed(Some(&request.title))?;
        let url = trimmed(Some(&request.web_url))?;
        if request.iid <= 0 {
            return None;
        }
        let state = trimmed(request.state.as_deref()).map(str::to_lowercase);
        let state = match state.as_deref() {
            Some("merged") => "merged",
            Some("closed") => "closed",
            _ => "open",
        };
        Some(Linked {
            key: (repository.to_owned(), request.iid),
            value: json!({
                "repository": repository,
                "number": request.iid,
                "title": title,
                "url": url,
                "state": state,
                "isDraft": request.draft.or(request.work_in_progress).unwrap_or(false),
                "closesIssue": closes_issue,
            }),
        })
    });
    Ok(found.collect())
}

pub(super) fn project_labels(raw: &str) -> Result<Vec<Value>, Unreadable> {
    #[derive(Deserialize)]
    struct Label {
        name: String,
        color: Option<String>,
        description: Option<String>,
    }
    let found = rows::<Label>(list(raw)?).filter_map(|label| {
        Some(json!({
            "name": trimmed(Some(&label.name))?,
            "color": trimmed(label.color.as_deref()),
            "description": label.description,
        }))
    });
    Ok(found.collect())
}

pub(super) fn project_members(raw: &str) -> Result<Vec<Value>, Unreadable> {
    let found = rows::<User>(list(raw)?).filter_map(|user| {
        let id = user.id?;
        let mut member = actor(Some(&user))?;
        member["id"] = json!(id.to_string());
        Some(member)
    });
    Ok(found.collect())
}

/// An issue template's file name and title.
pub(super) fn template_entries(raw: &str) -> Result<Vec<(String, String)>, Unreadable> {
    #[derive(Deserialize)]
    struct Entry {
        key: String,
        name: Option<String>,
    }
    let found = rows::<Entry>(list(raw)?).filter_map(|entry| {
        let key = trimmed(Some(&entry.key))?;
        let name = trimmed(entry.name.as_deref()).unwrap_or(key);
        Some((key.to_owned(), name.to_owned()))
    });
    Ok(found.collect())
}

pub(super) fn template(key: &str, name: &str, raw: &str) -> Result<Value, Unreadable> {
    #[derive(Deserialize)]
    struct Template {
        content: Option<String>,
    }
    let template: Template = one(raw)?;
    Ok(json!({
        "key": key,
        "name": name,
        "about": "",
        "title": "",
        "body": template.content.unwrap_or_default(),
        "labels": [],
        "assignees": [],
    }))
}

/// GitLab's name of each reaction.
pub(super) const AWARDS: [(IssueReactionContent, &str, &str); 8] = [
    (IssueReactionContent::ThumbsUp, "thumbs-up", "thumbsup"),
    (
        IssueReactionContent::ThumbsDown,
        "thumbs-down",
        "thumbsdown",
    ),
    (IssueReactionContent::Laugh, "laugh", "laughing"),
    (IssueReactionContent::Hooray, "hooray", "tada"),
    (IssueReactionContent::Confused, "confused", "confused"),
    (IssueReactionContent::Heart, "heart", "heart"),
    (IssueReactionContent::Rocket, "rocket", "rocket"),
    (IssueReactionContent::Eyes, "eyes", "eyes"),
];

pub(super) fn award_name(content: IssueReactionContent) -> &'static str {
    let mut awards = AWARDS.iter();
    awards
        .find(|(known, ..)| *known == content)
        .map_or("", |(_, _, name)| name)
}

#[derive(Deserialize)]
struct Login {
    username: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Award {
    name: Option<String>,
    user: Option<Login>,
}

/// An award as REST lists it.
#[derive(Deserialize)]
struct Listed {
    id: i64,
    #[serde(flatten)]
    award: Award,
}

/// The awards counted by reaction, the reader's own told apart.
fn reactions<'a>(awards: impl Iterator<Item = &'a Award>, viewer: Option<&str>) -> Vec<Value> {
    let viewer = viewer.map(str::to_lowercase);
    // Count, the others' names and whether the reader is among them.
    let mut groups: IndexMap<&str, (u64, Vec<&str>, bool)> = IndexMap::new();
    for award in awards {
        let name = trimmed(award.name.as_deref()).map(str::to_lowercase);
        let Some((_, content, _)) = AWARDS
            .iter()
            .find(|(.., known)| name.as_deref() == Some(*known))
        else {
            continue;
        };
        let login = award
            .user
            .as_ref()
            .and_then(|user| user.username.as_deref());
        let Some(login) = trimmed(login) else {
            continue;
        };
        let group = groups.entry(content).or_default();
        group.0 += 1;
        if viewer.as_deref() == Some(&login.to_lowercase()) {
            group.2 = true;
        } else {
            group.1.push(login);
        }
    }
    groups
        .into_iter()
        .map(|(content, (count, actors, own))| {
            json!({ "content": content, "count": count, "actors": actors, "viewerHasReacted": own })
        })
        .collect()
}

pub(super) fn awards(raw: &str) -> Result<Vec<Award>, Unreadable> {
    Ok(rows::<Listed>(list(raw)?)
        .map(|listed| listed.award)
        .collect())
}

pub(super) fn award_reactions(awards: &[Award], viewer: &str) -> Vec<Value> {
    reactions(awards.iter(), Some(viewer))
}

/// The reader's own award of a reaction on a page of awards, and whether the
/// page is empty.
pub(super) fn own_award(
    raw: &str,
    content: IssueReactionContent,
    viewer: &str,
) -> Result<(Option<i64>, bool), Unreadable> {
    let found = list(raw)?;
    let empty = found.is_empty();
    let wanted = award_name(content);
    let own = rows::<Listed>(found).find_map(|Listed { id, award }| {
        let name = trimmed(award.name.as_deref()).map(str::to_lowercase);
        let login = award
            .user
            .as_ref()
            .and_then(|user| user.username.as_deref());
        (name.as_deref() == Some(wanted) && trimmed(login) == Some(viewer)).then_some(id)
    });
    Ok((own, empty))
}

/// The awards of one page of comments, by note.
#[derive(Default)]
pub(super) struct AwardPage {
    pub by_note: IndexMap<String, Vec<Value>>,
    pub next_cursor: Option<String>,
}

pub(super) fn award_page(raw: &str) -> Result<AwardPage, Unreadable> {
    #[derive(Deserialize)]
    struct Nodes {
        nodes: Option<Vec<Option<Award>>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PageInfo {
        #[serde(default, deserialize_with = "present")]
        has_next_page: Option<bool>,
        end_cursor: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Note {
        id: Option<String>,
        award_emoji: Option<Nodes>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Comments {
        #[serde(default, deserialize_with = "present")]
        page_info: Option<PageInfo>,
        nodes: Vec<Option<Note>>,
    }
    #[derive(Deserialize)]
    struct Noted {
        notes: Option<Comments>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Project {
        merge_request: Option<Noted>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        current_user: Option<Login>,
        project: Option<Project>,
    }
    #[derive(Deserialize)]
    struct Response {
        data: Data,
    }
    let data = one::<Response>(raw)?.data;
    let viewer = data.current_user.and_then(|user| user.username);
    let viewer = trimmed(viewer.as_deref());
    let comments = data
        .project
        .and_then(|project| project.merge_request)
        .and_then(|request| request.notes);
    let mut page = AwardPage::default();
    let Some(comments) = comments else {
        return Ok(page);
    };
    for note in comments.nodes.iter().flatten() {
        let id = trimmed(note.id.as_deref()).and_then(|gid| gid.rsplit('/').next());
        let Some(id) = id.filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        let awards = note.award_emoji.iter().flat_map(|emoji| &emoji.nodes);
        let found = reactions(awards.flatten().flatten(), viewer);
        if !found.is_empty() {
            page.by_note.insert(id.to_owned(), found);
        }
    }
    if let Some(info) = comments.page_info
        && info.has_next_page == Some(true)
    {
        page.next_cursor = trimmed(info.end_cursor.as_deref()).map(ToOwned::to_owned);
    }
    Ok(page)
}
