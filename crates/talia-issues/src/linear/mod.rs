//! Linear as an issue tracker (`LinearIssueTracker.ts`). A scope is a team key
//! (`ENG`) and an issue key its identifier (`ENG-123`). A workflow state is
//! closed when its type is `completed`, `canceled` or `duplicate`, so closing
//! picks the team's state of that name, as Linear's own "Done" does.

mod api;

use std::sync::Arc;

use async_trait::async_trait;
use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueListState, IssueReactionContent,
};
use talia_prims::Clock;
use talia_prims::js::{to_lower_case, to_upper_case, trim};

use crate::http::Http;
use crate::secrets::{Credential, Credentials};
use crate::standalone::{
    CredentialForm, Descriptor, Probe, Refused, ScopeOption, StandaloneTracker,
};
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

pub(crate) use api::API_URL;
use api::{KIND, Linear, Signed, TeamScope, User};

const DESCRIPTOR: Descriptor = Descriptor {
    tracker: KIND,
    display_name: "Linear",
    host: "linear.app",
    scope_noun: "team",
    credential: CredentialForm {
        label: "Personal API key",
        help_url: Some("https://linear.app/settings/account/security"),
        fields: &[],
    },
};

const CAPABILITIES: Capabilities = Capabilities {
    create: true,
    edit: true,
    comment: true,
    labels: true,
    assignees: true,
    reactions: true,
    templates: true,
    linked_pull_requests: true,
    events: true,
    search: true,
    internal_comments: false,
};

const COMMENTS_PAGE: usize = 50;
const CLOSED_STATE_TYPES: [&str; 3] = ["completed", "canceled", "duplicate"];
/// The order Linear lists a workflow in; within a type, its own `position`
/// decides.
const STATE_TYPE_ORDER: [&str; 7] = [
    "triage",
    "backlog",
    "unstarted",
    "started",
    "completed",
    "canceled",
    "duplicate",
];

/// Linear reacts with the emoji itself, takes it on a write and answers with
/// its short name, so a read knows both.
const EMOJI: [(IssueReactionContent, &str, &str); 8] = [
    (IssueReactionContent::ThumbsUp, "👍", "+1"),
    (IssueReactionContent::ThumbsDown, "👎", "-1"),
    (IssueReactionContent::Laugh, "😄", "smile"),
    (IssueReactionContent::Hooray, "🎉", "tada"),
    (IssueReactionContent::Confused, "😕", "confused"),
    (IssueReactionContent::Heart, "❤️", "heart"),
    (IssueReactionContent::Rocket, "🚀", "rocket"),
    (IssueReactionContent::Eyes, "👀", "eyes"),
];

fn content_of(emoji: &str) -> Option<IssueReactionContent> {
    let known = EMOJI
        .iter()
        .find(|(_, sign, name)| *sign == emoji || *name == emoji);
    known.map(|(content, ..)| *content)
}

fn emoji_of(content: IssueReactionContent) -> &'static str {
    let known = EMOJI.iter().find(|(found, ..)| *found == content);
    known.map_or("", |(_, sign, _)| sign)
}

fn failed(detail: impl Into<String>) -> TrackerError {
    TrackerError::failed(detail)
}

fn not_found() -> TrackerError {
    TrackerError {
        reason: Reason::NotFound,
        detail: "Linear has no issue by that identifier, or this account cannot see it.".to_owned(),
        retry_at: None,
    }
}

/// `ENG-123`, or nothing for anything that is not a Linear identifier.
fn identifier(key: &str) -> Result<String, TrackerError> {
    let key = trim(key);
    let shaped = key.split_once('-').is_some_and(|(team, number)| {
        team.starts_with(|c: char| c.is_ascii_alphabetic())
            && team.chars().all(|c| c.is_ascii_alphanumeric())
            && number.starts_with(|c: char| ('1'..='9').contains(&c))
            && number.chars().all(|c| c.is_ascii_digit())
    });
    if shaped {
        Ok(to_upper_case(key))
    } else {
        Err(not_found())
    }
}

fn team_key(scope: &str) -> String {
    to_upper_case(trim(scope))
}

fn is_closed(state: &api::State) -> bool {
    CLOSED_STATE_TYPES.contains(&state.kind.as_str())
}

fn to_state(state: &api::State) -> Value {
    if is_closed(state) {
        json!({ "category": "closed", "name": state.name, "closeReason": state.kind })
    } else {
        json!({ "category": "open", "name": state.name })
    }
}

fn in_workflow_order(states: &[api::State]) -> Vec<Value> {
    let rank = |state: &api::State| {
        let at = STATE_TYPE_ORDER.iter().position(|kind| *kind == state.kind);
        at.map_or(-1, |at| i32::try_from(at).unwrap_or(0))
    };
    let mut ordered: Vec<&api::State> = states.iter().collect();
    ordered.sort_by(|a, b| {
        let position = |state: &api::State| state.position.unwrap_or(0.0);
        rank(a)
            .cmp(&rank(b))
            .then_with(|| position(a).total_cmp(&position(b)))
    });
    ordered.into_iter().map(to_state).collect()
}

/// The login is Linear's handle (its `displayName`, unique in a workspace),
/// which is what people see and what filters and writes are named by.
fn login(user: &User) -> &str {
    let shown = user.display_name.as_deref().filter(|name| !name.is_empty());
    shown.unwrap_or(&user.id)
}

fn to_actor(user: &User) -> Map<String, Value> {
    let mut actor = Map::new();
    actor.insert("login".into(), json!(login(user)));
    actor.insert("name".into(), json!(user.name));
    actor.insert("avatarUrl".into(), json!(user.avatar_url));
    actor
}

/// Who did it: the person, else the integration that acted (GitHub moving an
/// issue, a form filing one), which Linear reports beside an empty user.
fn actor_of(user: Option<&User>, bot: Option<&api::Bot>) -> Value {
    if let Some(user) = user {
        return Value::Object(to_actor(user));
    }
    let Some(bot) = bot else {
        return Value::Null;
    };
    let name = bot.user_display_name.as_deref().or(bot.name.as_deref());
    match name.filter(|name| !name.is_empty()) {
        None => Value::Null,
        Some(name) => json!({
            "isBot": true,
            "login": bot.name.as_deref().unwrap_or(name),
            "name": name,
            "avatarUrl": bot.avatar_url,
        }),
    }
}

/// How a user shows in a picker and an event.
fn user_name(user: &User) -> &str {
    let named = user.display_name.as_deref().or(user.name.as_deref());
    named.or(user.email.as_deref()).unwrap_or(&user.id)
}

/// What a listed issue and a read one share.
struct Summary<'a> {
    identifier: &'a str,
    title: &'a str,
    url: &'a str,
    author: Value,
    state: &'a api::State,
    created: &'a str,
    updated: &'a str,
    closed: Option<&'a str>,
    assignee: Option<&'a User>,
    labels: &'a [api::Label],
    /// Linear's connections report no totals, so a listing shows none.
    comments: usize,
}

impl Summary<'_> {
    fn value(self) -> Map<String, Value> {
        let assignees: Vec<Value> = self
            .assignee
            .map(|user| Value::Object(to_actor(user)))
            .into_iter()
            .collect();
        let labels: Vec<Value> = self
            .labels
            .iter()
            .map(|label| json!({ "name": label.name, "color": label.color }))
            .collect();
        let entries = [
            ("key", json!(self.identifier)),
            ("displayKey", json!(self.identifier)),
            ("title", json!(self.title)),
            ("url", json!(self.url)),
            ("author", self.author),
            ("state", to_state(self.state)),
            ("createdAt", json!(self.created)),
            ("updatedAt", json!(self.updated)),
            ("closedAt", json!(self.closed)),
            ("assignees", json!(assignees)),
            ("labels", json!(labels)),
            ("commentCount", json!(self.comments)),
        ];
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    }
}

fn listed(issue: &api::Issue) -> Map<String, Value> {
    Summary {
        identifier: &issue.identifier,
        title: &issue.title,
        url: &issue.url,
        author: actor_of(issue.creator.as_ref(), issue.bot_actor.as_ref()),
        state: &issue.state,
        created: &issue.created_at,
        updated: &issue.updated_at,
        closed: issue
            .completed_at
            .as_deref()
            .or(issue.canceled_at.as_deref()),
        assignee: issue.assignee.as_ref(),
        labels: &issue.labels.nodes,
        comments: 0,
    }
    .value()
}

fn to_reactions(reactions: &[api::Reaction], viewer: Option<&str>) -> Vec<Value> {
    let mut grouped: IndexMap<IssueReactionContent, (u64, Vec<&str>, bool)> = IndexMap::new();
    for reaction in reactions {
        let Some(content) = content_of(&reaction.emoji) else {
            continue;
        };
        let mine = reaction
            .user
            .as_ref()
            .is_some_and(|user| Some(user.id.as_str()) == viewer);
        let entry = grouped.entry(content).or_default();
        entry.0 += 1;
        entry.2 |= mine;
        if let Some(user) = reaction.user.as_ref().filter(|_| !mine) {
            entry.1.push(user_name(user));
        }
    }
    grouped
        .into_iter()
        .map(|(content, (count, actors, mine))| {
            json!({
                "content": content,
                "count": count,
                "actors": actors,
                "viewerHasReacted": mine,
            })
        })
        .collect()
}

fn to_comment(comment: &api::Comment, viewer: Option<&str>) -> Value {
    json!({
        "id": comment.id,
        "author": actor_of(comment.user.as_ref(), comment.bot_actor.as_ref()),
        "body": comment.body,
        "createdAt": comment.created_at,
        "url": comment.url,
        "reactions": to_reactions(&comment.reactions, viewer),
    })
}

fn to_events(history: &[api::History]) -> Vec<Value> {
    let mut events = Vec::new();
    for entry in history {
        let actor = actor_of(entry.actor.as_ref(), entry.bot_actor.as_ref());
        let mut add = |kind: &str, detail: &str, suffix: String| {
            events.push(json!({
                "id": format!("{}:{suffix}", entry.id),
                "kind": kind,
                "actor": actor,
                "createdAt": entry.created_at,
                "detail": detail,
            }));
        };
        let from = entry.from_state.as_ref();
        if let Some(to) = &entry.to_state
            && from.is_none_or(|from| from.id != to.id)
        {
            let was_closed = from.is_some_and(is_closed);
            let kind = match (is_closed(to), was_closed) {
                (true, false) => "closed",
                (false, true) => "reopened",
                _ => "state-changed",
            };
            add(kind, &to.name, "state".to_owned());
        }
        for label in entry.added_labels.iter().flatten() {
            add("labeled", &label.name, format!("label+{}", label.id));
        }
        for label in entry.removed_labels.iter().flatten() {
            add("unlabeled", &label.name, format!("label-{}", label.id));
        }
        let (before, after) = (entry.from_assignee.as_ref(), entry.to_assignee.as_ref());
        if let Some(before) = before.filter(|b| after.is_none_or(|a| a.id != b.id)) {
            add("unassigned", user_name(before), "unassigned".to_owned());
        }
        if let Some(after) = after.filter(|a| before.is_none_or(|b| b.id != a.id)) {
            add("assigned", user_name(after), "assigned".to_owned());
        }
        if let Some(title) = entry
            .to_title
            .as_ref()
            .filter(|title| Some(*title) != entry.from_title.as_ref())
        {
            add("renamed", title, "title".to_owned());
        }
    }
    events
}

/// Linear's GitHub and GitLab integrations record change requests as
/// attachments.
fn to_linked_pull_requests(attachments: &[api::Attachment]) -> Vec<Value> {
    static SHAPE: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^https://(?:github\.com/([^/]+/[^/]+)/pull",
            r"|gitlab\.com/(.+?)/-/merge_requests)/([0-9]+)/?(?:[?#]|$)",
        ))
        .ok()
    });
    let mut seen = IndexSet::new();
    let linked = attachments.iter().filter_map(|attachment| {
        let found = SHAPE.as_ref()?.captures(&attachment.url)?;
        if !seen.insert(attachment.url.as_str()) {
            return None;
        }
        let repository = found.get(1).or_else(|| found.get(2))?.as_str();
        let number: u64 = found.get(3)?.as_str().parse().ok()?;
        let status = attachment.metadata["status"].as_str();
        let title = trim(&attachment.title);
        Some(json!({
            "repository": repository,
            "number": number,
            "title": if title.is_empty() { &attachment.url } else { title },
            "url": attachment.url,
            "state": match status {
                Some("merged") => "merged",
                Some("closed") => "closed",
                _ => "open",
            },
            "isDraft": status == Some("draft") || attachment.metadata["draft"] == true,
            "closesIssue": false,
        }))
    });
    linked.collect()
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TemplateData {
    title: Option<String>,
    description: Option<Value>,
    description_data: Option<Value>,
    label_ids: Option<Vec<String>>,
    assignee_id: Option<String>,
}

/// A template the composer can hold (Markdown, no form fields), or else a link
/// into Linear, where the exact template renders.
enum Offered {
    Template(Value),
    Link(Value),
}

fn to_template(template: &api::Template, team: &str, labels: &IndexMap<&str, &str>) -> Offered {
    // Stored as an object or as the text of one.
    let data = match &template.template_data {
        Value::String(text) => serde_json::from_str::<TemplateData>(text).ok(),
        other => TemplateData::deserialize(other).ok(),
    }
    .unwrap_or_default();
    let described = data.description.as_ref().and_then(Value::as_str);
    let body = template.content.as_deref().or(described);
    let about = template.description.as_deref().unwrap_or_default();
    let rich = data.description_data.as_ref().is_some_and(|d| !d.is_null());
    if template.has_form_fields || (body.is_none() && rich) {
        let team = talia_prims::js::encode_uri_component(team).unwrap_or_default();
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("template", &template.id);
        let url = format!("https://linear.app/team/{team}/new?{}", query.finish());
        return Offered::Link(json!({ "name": template.name, "about": about, "url": url }));
    }
    let labels: Vec<&str> = data
        .label_ids
        .iter()
        .flatten()
        .filter_map(|id| labels.get(id.as_str()).copied())
        .collect();
    let assignees: Vec<String> = data
        .assignee_id
        .into_iter()
        .filter(|a| !a.is_empty())
        .collect();
    Offered::Template(json!({
        "key": template.id,
        "name": template.name,
        "about": about,
        "title": data.title.unwrap_or_default(),
        "body": body.unwrap_or_default(),
        "labels": labels,
        "assignees": assignees,
    }))
}

fn all_labels(scope: &TeamScope) -> impl Iterator<Item = &api::Label> {
    scope
        .team
        .labels
        .nodes
        .iter()
        .chain(&scope.workspace_labels)
}

/// Names to label ids, within the team's and the workspace's labels.
fn label_ids(scope: &TeamScope, names: &[String]) -> Result<Vec<String>, TrackerError> {
    let ids = names.iter().map(|name| {
        let wanted = to_lower_case(trim(name));
        let found = all_labels(scope).find(|label| to_lower_case(&label.name) == wanted);
        found.map(|label| label.id.clone()).ok_or_else(|| {
            failed(format!(
                "Linear has no label named \"{name}\" for this team."
            ))
        })
    });
    ids.collect()
}

/// Linear issues have a single assignee.
fn assignee_id(scope: &TeamScope, assignees: &[String]) -> Result<Option<String>, TrackerError> {
    let [first, rest @ ..] = assignees else {
        return Ok(None);
    };
    if !rest.is_empty() {
        return Err(failed("A Linear issue has one assignee at most."));
    }
    let wanted = to_lower_case(first);
    let same = |text: &Option<String>| text.as_deref().is_some_and(|t| to_lower_case(t) == wanted);
    let mut members = scope.team.members.nodes.iter();
    let member =
        members.find(|user| user.id == *first || same(&user.email) || same(&user.display_name));
    match member {
        Some(member) => Ok(Some(member.id.clone())),
        None => Err(failed(format!(
            "\"{first}\" is not a member of this Linear team."
        ))),
    }
}

async fn require_team(linear: &Signed<'_>, scope: &str) -> Result<TeamScope, TrackerError> {
    let team = linear.team(&team_key(scope)).await?;
    team.ok_or_else(|| failed(format!("No Linear team has the key \"{scope}\".")))
}

/// The issue a write names, refused unless it sits in the bound team: an
/// identifier from another team, or one that moved away, still resolves in
/// Linear.
async fn require_team_issue(linear: &Signed<'_>, at: At<'_>) -> Result<api::Detail, TrackerError> {
    let identifier = identifier(at.key)?;
    // One comment, not none: Linear refuses a page of zero.
    let issue = linear.issue(&identifier, 1).await?.ok_or_else(not_found)?;
    let team = team_key(at.scope);
    if issue.team.key != team {
        return Err(failed(format!(
            "{} belongs to Linear team {}, not {team}.",
            issue.identifier, issue.team.key
        )));
    }
    Ok(issue)
}

/// The calls of one account.
struct Account {
    linear: Arc<Linear>,
    account: Option<String>,
}

impl Account {
    async fn signed(&self) -> Result<Signed<'_>, TrackerError> {
        self.linear.stored(self.account.as_deref()).await
    }
}

#[async_trait]
impl IssueTracker for Account {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }

    async fn viewer(&self, _cwd: &str, _host: &str) -> Result<String, TrackerError> {
        let found = self.signed().await?.viewer().await?;
        Ok(login(&found.viewer).to_owned())
    }

    async fn list(&self, query: ListQuery<'_>) -> Result<Page, TrackerError> {
        let team = team_key(query.at.scope);
        // A qualified issue number applies only to its own team. Text can match
        // anywhere.
        let number = query.query.and_then(|text| {
            let text = trim(text);
            let (prefix, digits) = match text.rsplit_once('-') {
                Some((prefix, digits)) => (Some(prefix), digits),
                None => (None, text.strip_prefix('#').unwrap_or(text)),
            };
            let named = prefix.is_none_or(|prefix| {
                prefix.starts_with(|c: char| c.is_ascii_alphabetic())
                    && prefix.chars().all(|c| c.is_ascii_alphanumeric())
                    && to_upper_case(prefix) == team
            });
            let numeric = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
            (named && numeric).then(|| digits.parse::<u64>().ok())?
        });
        let viewer = query.viewer.unwrap_or_default();
        let mut filter = json!({ "team": { "key": { "eq": team } } });
        let person = json!({ "displayName": { "eq": viewer } });
        match query.involvement {
            IssueInvolvement::Assigned => filter["assignee"] = person,
            IssueInvolvement::Authored => filter["creator"] = person,
            IssueInvolvement::Mentioned => filter["subscribers"] = json!({ "some": person }),
            IssueInvolvement::All => {}
        }
        match query.state {
            IssueListState::All => {}
            IssueListState::Closed => {
                filter["state"] = json!({ "type": { "in": CLOSED_STATE_TYPES } });
            }
            IssueListState::Open => {
                filter["state"] = json!({ "type": { "nin": CLOSED_STATE_TYPES } });
            }
        }
        // Each is its own clause: an assignee filter must narrow "assigned to
        // me", not replace it.
        let mut clauses = Vec::new();
        if let Some(assignee) = query.assignee {
            clauses.push(json!({ "assignee": { "displayName": { "eq": assignee } } }));
        }
        for label in query.labels {
            clauses.push(json!({ "labels": { "some": { "name": { "eq": label } } } }));
        }
        if !clauses.is_empty() {
            filter["and"] = json!(clauses);
        }
        if let Some(text) = query.query {
            let mut any = vec![
                json!({ "title": { "containsIgnoreCase": text } }),
                json!({ "description": { "containsIgnoreCase": text } }),
            ];
            any.extend(number.map(|number| json!({ "number": { "eq": number } })));
            filter["or"] = json!(any);
        }
        let order = match query.sort {
            IssueListSort::Created => "createdAt",
            IssueListSort::Updated => "updatedAt",
        };
        let linear = self.signed().await?;
        let page = linear
            .issues(filter, query.limit, query.cursor, order)
            .await?;
        Ok(Page {
            next_cursor: page.next_cursor(),
            items: page.nodes.iter().map(listed).collect(),
        })
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let identifier = identifier(at.key)?;
        let linear = self.signed().await?;
        // One read of the viewer: the id matches reactions, the handle is what
        // the client sees. A missing issue does not wait for it.
        let issue = async {
            let found = linear.issue(&identifier, COMMENTS_PAGE).await?;
            found.ok_or_else(not_found)
        };
        let me = async { Ok::<_, TrackerError>(linear.viewer().await.ok()) };
        let (issue, me) = tokio::try_join!(issue, me)?;
        let me = me.map(|found| found.viewer);
        let viewer = me.as_ref().map(|me| me.id.as_str());
        let summary = Summary {
            identifier: &issue.identifier,
            title: &issue.title,
            url: &issue.url,
            author: actor_of(issue.creator.as_ref(), issue.bot_actor.as_ref()),
            state: &issue.state,
            created: &issue.created_at,
            updated: &issue.updated_at,
            closed: issue
                .completed_at
                .as_deref()
                .or(issue.canceled_at.as_deref()),
            assignee: issue.assignee.as_ref(),
            labels: &issue.all_labels.nodes,
            comments: issue.comments.nodes.len(),
        }
        .value();
        let comments = issue.comments.nodes.iter();
        let entries = [
            (
                "viewerPermissions",
                json!({
                    "setState": true,
                    "comment": true,
                    "edit": true,
                    "labels": true,
                    "assignees": true,
                }),
            ),
            ("states", json!(in_workflow_order(&issue.team.states.nodes))),
            ("viewer", json!(me.as_ref().map(login))),
            (
                "body",
                json!(issue.description.as_deref().unwrap_or_default()),
            ),
            ("reactions", json!(to_reactions(&issue.reactions, viewer))),
            (
                "comments",
                json!(comments.map(|c| to_comment(c, viewer)).collect::<Vec<_>>()),
            ),
            ("commentsCursor", json!(issue.comments.next_cursor())),
            ("events", json!(to_events(&issue.history.nodes))),
            (
                "linkedPullRequests",
                json!(to_linked_pull_requests(&issue.attachments.nodes)),
            ),
        ];
        let rest = entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let identifier = identifier(at.key)?;
        let linear = self.signed().await?;
        let page = linear.comments(&identifier, COMMENTS_PAGE, cursor).await?;
        let reacted = page.nodes.iter().any(|c| !c.reactions.is_empty());
        let me = match reacted {
            true => linear.viewer().await.ok(),
            false => None,
        };
        let viewer = me.as_ref().map(|found| found.viewer.id.as_str());
        let comments: Vec<Value> = page.nodes.iter().map(|c| to_comment(c, viewer)).collect();
        Ok(json!({ "comments": comments, "nextCursor": page.next_cursor() }))
    }

    async fn templates(&self, at: Scope<'_>) -> Result<Value, TrackerError> {
        let linear = self.signed().await?;
        let scope = require_team(&linear, at.scope).await?;
        let names: IndexMap<&str, &str> = all_labels(&scope)
            .map(|label| (label.id.as_str(), label.name.as_str()))
            .collect();
        let mut templates = Vec::new();
        let mut links = Vec::new();
        let listed = scope.team.templates.nodes.iter();
        for template in listed.filter(|template| template.kind == "issue") {
            match to_template(template, &scope.team.key, &names) {
                Offered::Template(found) => templates.push(found),
                Offered::Link(found) => links.push(found),
            }
        }
        Ok(json!({
            "templates": templates,
            "externalTemplates": links,
            "blankIssuesEnabled": true,
        }))
    }

    async fn candidates(&self, at: Scope<'_>, _query: Option<&str>) -> Result<Value, TrackerError> {
        let linear = self.signed().await?;
        let scope = require_team(&linear, at.scope).await?;
        let labels: Vec<Value> = all_labels(&scope)
            .map(|label| {
                json!({
                    "name": label.name,
                    "color": label.color,
                    "description": label.description,
                })
            })
            .collect();
        let assignees: Vec<Value> = scope
            .team
            .members
            .nodes
            .iter()
            .map(|user| {
                let mut actor = to_actor(user);
                actor.insert("id".into(), json!(user.id));
                Value::Object(actor)
            })
            .collect();
        Ok(json!({ "labels": labels, "assignees": assignees, "truncated": scope.truncated }))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let linear = self.signed().await?;
        let scope = require_team(&linear, issue.at.scope).await?;
        let labels = label_ids(&scope, issue.labels)?;
        let assignee = assignee_id(&scope, issue.assignees)?;
        let mut input = json!({
            "teamId": scope.team.id,
            "title": issue.title,
            "description": issue.body,
            "labelIds": labels,
        });
        if let Some(assignee) = assignee {
            input["assigneeId"] = json!(assignee);
        }
        let made = linear.create_issue(input).await?;
        Ok(json!({ "key": made.identifier, "displayKey": made.identifier, "url": made.url }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let linear = self.signed().await?;
        let issue = require_team_issue(&linear, at).await?;
        let input = json!({ "issueId": issue.id, "body": body });
        linear.create_comment(input).await
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        // Checked first so a malformed key does not start the team read.
        identifier(at.key)?;
        let linear = self.signed().await?;
        let named = changes.labels.is_some() || changes.assignees.is_some();
        let scope = async {
            match named {
                true => require_team(&linear, at.scope).await.map(Some),
                false => Ok(None),
            }
        };
        let (issue, scope) = tokio::try_join!(require_team_issue(&linear, at), scope)?;
        let mut input = Map::new();
        if let Some(title) = changes.title {
            input.insert("title".into(), json!(title));
        }
        if let Some(body) = changes.body {
            input.insert("description".into(), json!(body));
        }
        if let (Some(scope), Some(labels)) = (&scope, changes.labels) {
            input.insert("labelIds".into(), json!(label_ids(scope, labels)?));
        }
        if let (Some(scope), Some(assignees)) = (&scope, changes.assignees) {
            input.insert("assigneeId".into(), json!(assignee_id(scope, assignees)?));
        }
        linear
            .update_issue(&issue.identifier, Value::Object(input))
            .await
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let linear = self.signed().await?;
        let issue = require_team_issue(&linear, at).await?;
        let mut states = issue.team.states.nodes.iter();
        let wanted = states
            .find(|found| found.name == state)
            .ok_or_else(|| failed(format!("This team's workflow has no \"{state}\" state.")))?;
        let input = json!({ "stateId": wanted.id });
        linear.update_issue(&issue.identifier, input).await
    }

    async fn react(
        &self,
        at: At<'_>,
        subject: Option<&str>,
        content: IssueReactionContent,
        reacted: bool,
    ) -> Result<(), TrackerError> {
        let linear = self.signed().await?;
        let issue = require_team_issue(&linear, at).await?;
        let mut input = match subject {
            None => json!({ "issueId": issue.id }),
            Some(comment) => json!({ "commentId": comment }),
        };
        // Comment ids are global: prove the comment belongs to this issue before
        // writing.
        let present = match subject {
            None if reacted => None,
            None => Some(linear.issue_reactions(&issue.id).await?),
            Some(comment) => {
                let (of, reactions) = linear.comment_reactions(comment).await?;
                if of.as_deref() != Some(issue.id.as_str()) {
                    return Err(failed("The comment does not belong to the selected issue."));
                }
                Some(reactions)
            }
        };
        let Some(reactions) = present.filter(|_| !reacted) else {
            input["emoji"] = json!(emoji_of(content));
            return linear.create_reaction(input).await;
        };
        let matching: Vec<_> = reactions
            .iter()
            .filter_map(|r| {
                let user = r.user.as_ref()?;
                (content_of(&r.emoji) == Some(content)).then_some((&r.id, &user.id))
            })
            .collect();
        if matching.is_empty() {
            return Ok(());
        }
        let me = linear.viewer().await?.viewer.id;
        match matching.iter().find(|(_, user)| **user == me) {
            Some((id, _)) => linear.delete_reaction(id).await,
            None => Ok(()),
        }
    }
}

/// Linear as Settings connects it.
pub(crate) struct LinearTracker(Arc<Linear>);

impl LinearTracker {
    pub(crate) fn new(
        http: Arc<dyn Http>,
        credentials: Credentials,
        clock: Arc<dyn Clock>,
        url: String,
    ) -> Self {
        Self(Arc::new(Linear {
            http,
            credentials,
            clock,
            url,
        }))
    }
}

#[async_trait]
impl StandaloneTracker for LinearTracker {
    fn descriptor(&self) -> &'static Descriptor {
        &DESCRIPTOR
    }

    async fn probe(&self, credential: &Credential) -> Result<Probe, Refused> {
        let found = self.0.signed(credential.clone()).viewer().await;
        let found = found.map_err(|error| Refused {
            operation: "viewer",
            error,
        })?;
        Ok(Probe {
            account: user_name(&found.viewer).to_owned(),
            workspace: Some(found.workspace().to_owned()),
            scopes: found
                .teams
                .nodes
                .iter()
                .map(|team| ScopeOption {
                    key: team.key.clone(),
                    name: team.name.clone(),
                })
                .collect(),
        })
    }

    fn for_account(&self, account: Option<&str>) -> Arc<dyn IssueTracker> {
        Arc::new(Account {
            linear: Arc::clone(&self.0),
            account: account.map(ToOwned::to_owned),
        })
    }
}
