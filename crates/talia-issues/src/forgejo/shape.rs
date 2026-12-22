//! What Forgejo answers, and upstream's shapes of it (`forgejoIssueJson.ts`
//! and the parts of `forgejoPullRequestJson.ts` it takes). A response that is
//! not what was asked for is a failure as a whole.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::IssueReactionContent;
use talia_prims::DateTimeUtc;
use talia_prims::js::trim;

#[derive(Deserialize)]
pub(super) struct User {
    pub login: String,
    full_name: Option<String>,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Label {
    pub id: i64,
    pub name: String,
    color: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct Cites {
    #[allow(dead_code)]
    merged: bool,
}

#[derive(Deserialize)]
pub(super) struct Issue {
    pub number: i64,
    title: String,
    body: Option<String>,
    pub html_url: String,
    user: Option<User>,
    state: String,
    created_at: String,
    updated_at: String,
    closed_at: Option<String>,
    assignees: Option<Vec<User>>,
    labels: Option<Vec<Label>>,
    comments: Option<i64>,
    is_locked: Option<bool>,
    /// Present on a row that is really a pull request.
    pull_request: Option<Cites>,
}

impl Issue {
    pub fn is_pull_request(&self) -> bool {
        self.pull_request.is_some()
    }

    pub fn body(&self) -> &str {
        self.body.as_deref().unwrap_or_default()
    }

    pub fn is_locked(&self) -> bool {
        self.is_locked == Some(true)
    }

    pub fn written_by(&self, login: &str) -> bool {
        self.user.as_ref().is_some_and(|user| user.login == login)
    }
}

#[derive(Deserialize)]
struct Permissions {
    push: bool,
    #[allow(dead_code)]
    admin: bool,
}

#[derive(Deserialize)]
pub(super) struct Repository {
    #[allow(dead_code)]
    full_name: String,
    permissions: Option<Permissions>,
    archived: Option<bool>,
    has_issues: Option<bool>,
    external_tracker: Option<Value>,
}

impl Repository {
    pub fn pushes(&self) -> bool {
        self.permissions
            .as_ref()
            .is_some_and(|permissions| permissions.push)
    }

    pub fn archived(&self) -> bool {
        self.archived == Some(true)
    }

    /// Whether its issues are kept somewhere else, or nowhere.
    pub fn issues_elsewhere(&self) -> bool {
        self.has_issues == Some(false) || self.external_tracker.is_some()
    }
}

#[derive(Deserialize)]
struct Cited {
    full_name: String,
}

#[derive(Deserialize)]
pub(super) struct Reference {
    pub number: i64,
    #[allow(dead_code)]
    html_url: String,
    repository: Option<Cited>,
    pull_request: Option<Cites>,
}

/// One row of an issue's timeline.
#[derive(Deserialize)]
pub(super) struct Entry {
    id: i64,
    r#type: String,
    body: Option<String>,
    user: Option<User>,
    created_at: String,
    assignee: Option<User>,
    removed_assignee: Option<bool>,
    new_title: Option<String>,
    label: Option<Label>,
    ref_issue: Option<Reference>,
}

impl Entry {
    /// The pull request an entry cites, and its repository where it says one.
    pub fn cited(&self) -> Option<(Option<&str>, i64)> {
        let cited = self.ref_issue.as_ref()?;
        (self.r#type == "pull_ref" && cited.pull_request.is_some()).then(|| {
            let repository = cited.repository.as_ref();
            (
                repository.map(|cited| cited.full_name.as_str()),
                cited.number,
            )
        })
    }
}

#[derive(Deserialize)]
pub(super) struct Comment {
    pub id: i64,
    body: String,
    user: Option<User>,
    pub created_at: String,
    html_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Reaction {
    content: String,
    user: Option<User>,
}

#[derive(Deserialize)]
pub(super) struct Template {
    file_name: String,
    name: Option<String>,
    about: Option<String>,
    title: Option<String>,
    content: Option<String>,
    labels: Option<Vec<String>>,
    assignees: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(super) struct Config {
    pub blank_issues_enabled: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct Pull {
    number: i64,
    title: String,
    html_url: String,
    state: String,
    merged: bool,
    draft: Option<bool>,
}

/// `toIsoUtc`: what is no time is passed on as it is.
fn iso(text: &str) -> String {
    DateTimeUtc::parse(text).map_or_else(|| text.to_owned(), DateTimeUtc::format_iso)
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

pub(super) fn actor(user: Option<&User>) -> Option<Value> {
    let user = user.filter(|user| !user.login.is_empty())?;
    Some(json!({
        "login": user.login,
        "name": filled(user.full_name.as_deref()),
        "avatarUrl": filled(user.avatar_url.as_deref()),
    }))
}

/// Forgejo has exactly these, by category and name.
pub(super) const STATES: [(&str, &str); 2] = [("open", "Open"), ("closed", "Closed")];

fn state(closed: bool) -> Value {
    let (category, name) = STATES[usize::from(closed)];
    json!({ "category": category, "name": name })
}

pub(super) fn states() -> Value {
    json!([state(false), state(true)])
}

pub(super) fn entries<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

pub(super) fn summary(issue: &Issue) -> Map<String, Value> {
    let assignees = issue.assignees.iter().flatten();
    let labels = issue.labels.iter().flatten();
    let closed_at = filled(issue.closed_at.as_deref());
    entries([
        ("key", json!(issue.number.to_string())),
        ("displayKey", json!(format!("#{}", issue.number))),
        ("title", json!(issue.title)),
        ("url", json!(issue.html_url)),
        ("author", json!(actor(issue.user.as_ref()))),
        ("state", state(issue.state == "closed")),
        ("createdAt", json!(iso(&issue.created_at))),
        ("updatedAt", json!(iso(&issue.updated_at))),
        ("closedAt", json!(closed_at.map(iso))),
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
            json!(
                labels
                    .map(|label| json!({ "name": label.name, "color": label.color }))
                    .collect::<Vec<_>>()
            ),
        ),
        ("commentCount", json!(issue.comments.unwrap_or(0).max(0))),
    ])
}

pub(super) fn comment(comment: &Comment) -> Map<String, Value> {
    entries([
        ("id", json!(comment.id.to_string())),
        ("author", json!(actor(comment.user.as_ref()))),
        ("body", json!(comment.body)),
        ("createdAt", json!(iso(&comment.created_at))),
        ("url", json!(filled(comment.html_url.as_deref()))),
    ])
}

/// `None` for an entry with no kind of its own, which is left out.
pub(super) fn event(entry: &Entry) -> Option<Value> {
    let (kind, detail) = match entry.r#type.as_str() {
        "close" => ("closed", None),
        "reopen" => ("reopened", None),
        "assignees" => {
            let kind = match entry.removed_assignee {
                Some(true) => "unassigned",
                _ => "assigned",
            };
            let who = entry.assignee.as_ref().map(|user| user.login.clone());
            (kind, who)
        }
        "change_title" => ("renamed", entry.new_title.clone()),
        "label" => {
            // A `1` in the body marks a labelling and nothing a removal.
            let kind = match entry.body.as_deref() {
                Some("1") => "labeled",
                _ => "unlabeled",
            };
            (kind, entry.label.as_ref().map(|label| label.name.clone()))
        }
        "issue_ref" | "commit_ref" | "comment_ref" | "pull_ref" => {
            let cited = entry.ref_issue.as_ref();
            (
                "referenced",
                cited.map(|cited| format!("#{}", cited.number)),
            )
        }
        _ => return None,
    };
    Some(json!({
        "id": entry.id.to_string(),
        "kind": kind,
        "actor": actor(entry.user.as_ref()),
        "createdAt": iso(&entry.created_at),
        "detail": detail.filter(|detail| !detail.is_empty()),
    }))
}

/// The name Forgejo gives a reaction (`FORGEJO_REACTIONS`), in its order.
const REACTIONS: [(IssueReactionContent, &str, &str); 8] = [
    (IssueReactionContent::ThumbsUp, "thumbs-up", "+1"),
    (IssueReactionContent::ThumbsDown, "thumbs-down", "-1"),
    (IssueReactionContent::Laugh, "laugh", "laugh"),
    (IssueReactionContent::Hooray, "hooray", "hooray"),
    (IssueReactionContent::Confused, "confused", "confused"),
    (IssueReactionContent::Heart, "heart", "heart"),
    (IssueReactionContent::Rocket, "rocket", "rocket"),
    (IssueReactionContent::Eyes, "eyes", "eyes"),
];

pub(super) fn reaction_name(content: IssueReactionContent) -> &'static str {
    let mut known = REACTIONS.iter();
    known
        .find(|(each, ..)| *each == content)
        .map_or("+1", |(_, _, name)| name)
}

pub(super) fn reactions(given: &[Reaction], viewer: &str) -> Vec<Value> {
    REACTIONS
        .iter()
        .filter_map(|(_, content, name)| {
            let matching: Vec<&Reaction> = given
                .iter()
                .filter(|reaction| reaction.content == *name)
                .collect();
            if matching.is_empty() {
                return None;
            }
            let logins = matching
                .iter()
                .filter_map(|reaction| reaction.user.as_ref().map(|user| user.login.as_str()));
            let others: Vec<&str> = logins
                .clone()
                .filter(|login| !login.is_empty() && *login != viewer)
                .collect();
            Some(json!({
                "content": content,
                "count": matching.len(),
                "actors": others,
                "viewerHasReacted": logins.clone().any(|login| login == viewer),
            }))
        })
        .collect()
}

/// Only a markdown template has a body; a YAML form is a questionnaire.
pub(super) fn template(template: &Template) -> Option<Value> {
    let key = trim(&template.file_name);
    if !key.to_ascii_lowercase().ends_with(".md") {
        return None;
    }
    let name = template.name.as_deref().map(trim);
    Some(json!({
        "key": key,
        "name": filled(name).unwrap_or(key),
        "about": template.about.as_deref().unwrap_or_default(),
        "title": template.title.as_deref().unwrap_or_default(),
        "body": template.content.as_deref().unwrap_or_default(),
        "labels": template.labels.clone().unwrap_or_default(),
        "assignees": template.assignees.clone().unwrap_or_default(),
    }))
}

/// A label or a person that can be given to an issue.
pub(super) fn label_choice(label: &Label) -> Value {
    json!({
        "name": label.name,
        "color": label.color,
        "description": label.description,
    })
}

pub(super) fn assignee_choice(user: &User) -> Option<Value> {
    let mut actor = actor(Some(user))?;
    actor["id"] = json!(user.login);
    Some(actor)
}

/// Forgejo's default `WORK_IN_PROGRESS_PREFIXES`.
fn is_wip(title: &str) -> bool {
    let start = trim(title).to_ascii_lowercase();
    start.starts_with("wip:") || start.starts_with("[wip]")
}

/// A pull request of `repository` that cites the issue. The timeline does not
/// say whether it closes it.
pub(super) fn linked(repository: &str, pull: &Pull) -> Value {
    let state = if pull.merged {
        "merged"
    } else if pull.state == "closed" {
        "closed"
    } else {
        "open"
    };
    json!({
        "repository": repository,
        "number": pull.number,
        "title": pull.title,
        "url": pull.html_url,
        "state": state,
        "isDraft": pull.draft.unwrap_or_else(|| is_wip(&pull.title)),
        "closesIssue": false,
    })
}
