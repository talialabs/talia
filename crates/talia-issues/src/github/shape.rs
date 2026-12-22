//! GitHub's replies as the client reads issues (`gitHubIssueJson.ts`). Keys
//! are written in upstream's order.

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_prims::js::trim;
use talia_pull_requests::reactions;

use super::replies::{
    Actor, Comment, Comments, Event, FirstPage, Found, Label, LabelCandidate, PullRequest, Row,
    Status, all,
};

pub(super) fn trimmed(text: &str) -> Option<&str> {
    Some(trim(text)).filter(|text| !text.is_empty())
}

fn optional(text: Option<&str>) -> Option<&str> {
    text.and_then(trimmed)
}

/// `IssueActor`, or nothing for someone without a login.
pub(super) fn actor(raw: Option<&Actor>) -> Option<Value> {
    let raw = raw?;
    let login = trimmed(&raw.login)?;
    Some(json!({
        "login": login,
        "name": optional(raw.name.as_deref()),
        "avatarUrl": optional(raw.avatar_url.as_deref()),
    }))
}

fn actors(raw: &[Actor]) -> Vec<Value> {
    raw.iter().filter_map(|each| actor(Some(each))).collect()
}

fn labels(raw: &[Label]) -> Vec<Value> {
    raw.iter()
        .filter_map(|label| {
            let name = trimmed(&label.name)?;
            Some(json!({ "name": name, "color": trimmed(&label.color) }))
        })
        .collect()
}

fn state(category: &str, name: &str, close_reason: Option<&str>) -> Value {
    let mut state = json!({ "category": category, "name": name });
    if let Some(reason) = close_reason {
        state["closeReason"] = json!(reason);
    }
    state
}

/// What an issue can be moved to in a repository without issue statuses, with
/// the reason GitHub records for a closed one.
pub(super) const STATES: [(&str, &str, Option<&str>); 4] = [
    ("open", "Open", None),
    ("closed", "Completed", Some("completed")),
    ("closed", "Not planned", Some("not-planned")),
    ("closed", "Duplicate", Some("duplicate")),
];

pub(super) fn states() -> Vec<Value> {
    STATES
        .iter()
        .map(|&(category, name, reason)| state(category, name, reason))
        .collect()
}

/// A status's category decides whether it opens or closes the issue, and why
/// it closed: its category and close reason.
pub(super) fn planned(status: &Status) -> (&'static str, Option<String>) {
    if status.category.state != "CLOSED" {
        return ("open", None);
    }
    let reason = status.category.state_reason.as_deref();
    let reason = reason
        .filter(|reason| *reason != "REOPENED")
        .map(|reason| reason.to_lowercase().replacen('_', "-", 1));
    ("closed", reason)
}

pub(super) fn planning_state(status: &Status) -> Value {
    let (category, reason) = planned(status);
    state(category, &status.name, reason.as_deref())
}

fn issue_state(row: &Row, status: Option<&Status>) -> Value {
    if let Some(status) = status {
        return planning_state(status);
    }
    if trim(&row.state).to_uppercase() != "CLOSED" {
        return state("open", "Open", None);
    }
    let reason = row.state_reason.as_deref().map(|r| trim(r).to_uppercase());
    let index = match reason.as_deref() {
        Some("COMPLETED") => 1,
        Some("NOT_PLANNED") => 2,
        Some("DUPLICATE") => 3,
        _ => return state("closed", "Closed", None),
    };
    let (category, name, reason) = STATES[index];
    state(category, name, reason)
}

/// `TrackerIssueSummary`.
pub(super) fn summary(
    row: &Row,
    status: Option<&Status>,
    assignees: &[Actor],
    names: &[Label],
    comments: i64,
) -> Map<String, Value> {
    let number = row.number.to_string();
    let entries = [
        ("key", json!(number)),
        ("displayKey", json!(format!("#{number}"))),
        ("title", json!(row.title)),
        ("url", json!(row.url)),
        ("author", json!(actor(row.author.as_ref()))),
        ("state", issue_state(row, status)),
        ("createdAt", json!(row.created_at)),
        ("updatedAt", json!(row.updated_at)),
        ("closedAt", json!(optional(row.closed_at.as_deref()))),
        ("assignees", json!(actors(assignees))),
        ("labels", json!(labels(names))),
        ("commentCount", json!(comments.max(0))),
    ];
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

pub(super) fn found(found: Found) -> Map<String, Value> {
    summary(
        &found.row,
        found.status.as_ref(),
        &found.assignees.into_vec(),
        &all(found.labels),
        found.comments.total_count,
    )
}

fn pull_request_state(value: &str) -> &'static str {
    match trim(value).to_uppercase().as_str() {
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ => "open",
    }
}

/// The pull requests that belong to an issue, by repository and number: the
/// closing ones lead, and one seen twice keeps the stronger relation.
#[derive(Default)]
pub(super) struct Linked(IndexMap<String, Value>);

impl Linked {
    fn key(repository: &str, number: i64) -> String {
        format!("{}#{number}", repository.to_lowercase())
    }

    pub fn closing(&mut self, raw: &PullRequest) {
        let key = Self::key(&raw.repository.name_with_owner, raw.number);
        let link = linked(
            &raw.repository.name_with_owner,
            raw.number,
            &raw.title,
            &raw.url,
            &raw.state,
            raw.is_draft,
            true,
        );
        self.0.insert(key, link);
    }

    /// A pull request that mentions the issue.
    fn mentioned(&mut self, event: &Event) {
        let Some(source) = event.source.as_ref().filter(|s| s.kind == "PullRequest") else {
            return;
        };
        let (Some(repository), Some(number)) = (&source.repository, source.number) else {
            return;
        };
        let name = &repository.name_with_owner;
        self.0.entry(Self::key(name, number)).or_insert_with(|| {
            linked(
                name,
                number,
                source.title.as_deref().unwrap_or_default(),
                source.url.as_deref().unwrap_or_default(),
                source.state.as_deref().unwrap_or_default(),
                source.is_draft.unwrap_or_default(),
                false,
            )
        });
    }

    pub fn into_vec(self) -> Vec<Value> {
        self.0.into_values().collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn linked(
    repository: &str,
    number: i64,
    title: &str,
    url: &str,
    state: &str,
    is_draft: bool,
    closes: bool,
) -> Value {
    json!({
        "repository": repository,
        "number": number,
        "title": title,
        "url": url,
        "state": pull_request_state(state),
        "isDraft": is_draft,
        "closesIssue": closes,
    })
}

/// What an entry of the timeline says happened: its kind, detail and
/// reference. Nothing for a kind the page has no word for.
fn change(event: &Event) -> Option<(&'static str, Option<String>, Option<Value>)> {
    let login = || {
        let login = event.assignee.as_ref().and_then(|a| a.login.as_deref());
        optional(login).map(str::to_owned)
    };
    let label = || {
        let name = event.label.as_ref().map(|label| label.name.as_str());
        optional(name).map(str::to_owned)
    };
    Some(match event.kind.as_str() {
        "ClosedEvent" => ("closed", None, None),
        "ReopenedEvent" => ("reopened", None, None),
        "LabeledEvent" => ("labeled", label(), None),
        "UnlabeledEvent" => ("unlabeled", label(), None),
        "AssignedEvent" => ("assigned", login(), None),
        "UnassignedEvent" => ("unassigned", login(), None),
        "RenamedTitleEvent" => {
            let title = optional(event.current_title.as_deref()).map(str::to_owned);
            ("renamed", title, None)
        }
        "CrossReferencedEvent" => referenced(event),
        _ => return None,
    })
}

fn referenced(event: &Event) -> (&'static str, Option<String>, Option<Value>) {
    let nothing = ("referenced", None, None);
    let Some(source) = event.source.as_ref() else {
        return nothing;
    };
    let kind = match source.kind.as_str() {
        "PullRequest" => "pull-request",
        "Issue" => "issue",
        _ => return nothing,
    };
    let repository = source.repository.as_ref();
    let repository = repository.and_then(|r| trimmed(&r.name_with_owner));
    let (Some(repository), Some(number)) = (repository, source.number.filter(|n| *n > 0)) else {
        return nothing;
    };
    let reference = optional(source.url.as_deref())
        .map(|url| json!({ "repository": repository, "number": number, "kind": kind, "url": url }));
    (
        "referenced",
        Some(format!("{repository}#{number}")),
        reference,
    )
}

/// The events of the timeline, adding the pull requests it mentions to
/// `links`.
pub(super) fn events(timeline: Vec<Event>, links: &mut Linked) -> Vec<Value> {
    let mut events = Vec::new();
    for entry in timeline {
        if entry.kind == "CrossReferencedEvent" {
            links.mentioned(&entry);
        }
        let Some((kind, detail, reference)) = change(&entry) else {
            continue;
        };
        let id = optional(entry.id.as_deref());
        let created = optional(entry.created_at.as_deref());
        let (Some(id), Some(created)) = (id, created) else {
            continue;
        };
        let mut event = json!({
            "id": id,
            "kind": kind,
            "actor": actor(entry.actor.as_ref()),
            "createdAt": created,
            "detail": detail,
        });
        if let Some(reference) = reference {
            event["reference"] = reference;
        }
        events.push(event);
    }
    events
}

fn comment(raw: Comment, viewer: Option<&str>) -> Option<Value> {
    let id = trimmed(&raw.id)?;
    let groups = raw.reaction_groups.unwrap_or_default();
    Some(json!({
        "id": id,
        "author": actor(raw.author.as_ref()),
        "body": raw.body,
        "createdAt": raw.created_at,
        "url": trimmed(&raw.url),
        "reactions": reactions(&groups, viewer),
    }))
}

/// The comments of a page, and where the ones before them begin.
pub(super) fn comments(page: Comments, viewer: Option<&str>) -> (Vec<Value>, Option<String>) {
    let cursor = page
        .page_info
        .start_cursor
        .filter(|_| page.page_info.has_previous_page);
    let comments = page
        .nodes
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|each| comment(each, viewer))
        .collect();
    (comments, cursor)
}

pub(super) fn candidates(
    names: Option<FirstPage<LabelCandidate>>,
    people: FirstPage<Actor>,
) -> Value {
    let truncated = names
        .as_ref()
        .is_some_and(|page| page.page_info.has_next_page)
        || people.page_info.has_next_page;
    let names: Vec<Value> = names
        .and_then(|page| page.nodes)
        .into_iter()
        .flatten()
        .flatten()
        .map(|label| {
            json!({
                "name": label.name,
                "color": label.color,
                "description": label.description,
            })
        })
        .collect();
    let people: Vec<Value> = people
        .nodes
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|each| {
            let mut person = actor(Some(&each))?;
            person["id"] = person["login"].clone();
            Some(person)
        })
        .collect();
    json!({ "labels": names, "assignees": people, "truncated": truncated })
}
