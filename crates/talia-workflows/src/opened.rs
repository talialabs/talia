//! What starts a run for each issue or pull request opened since the trigger
//! last looked: `issues.opened` and `pullRequests.opened`. Upstream:
//! `fireOpened` of `WorkflowEngine.ts`, with the two listings of
//! `WorkflowForge.ts`.
//!
//! A trigger's row of `workflow_triggers` holds the creation time it has got to,
//! which the first look only sets: no run starts for what was already there. A
//! run is keyed by the item's address, so an item seen twice (two of one moment,
//! a look that read only some repositories, a stop before the row moved on) is
//! one run.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_kernel::{IssueActions, PullRequestActions};
use talia_prims::DateTimeUtc;
use talia_shell::ProjectShells;

use crate::definitions::Trigger;
use crate::engine::{Engine, RunError};
use crate::runs::{Seen, cut};
use crate::triggers::watched;
use crate::turns::is_project_path;

/// Trackers and hosts count requests, and nothing here is in that much of a
/// hurry.
const LOOK_EVERY_MS: i64 = 60_000;
const LOOK_AT_MOST: usize = 100;
const REFERENCE_TITLE_KEPT: usize = 300;

/// What the two listings are asked of.
#[derive(Clone)]
pub(crate) struct Forge {
    pub(crate) issues: Arc<dyn IssueActions>,
    pub(crate) pull_requests: Arc<dyn PullRequestActions>,
    pub(crate) projects: Arc<dyn ProjectShells>,
}

/// What one engine remembers of its looks.
#[derive(Default)]
pub(crate) struct Looks {
    last: HashMap<String, i64>,
    /// Said once per engine: the same item is in every look until newer ones
    /// push it out.
    turned_down: HashSet<String>,
    /// When a waited-on pull request was last looked at, by run and wait.
    pub(crate) watched: HashMap<String, i64>,
    pub(crate) no_checks_since: HashMap<String, i64>,
}

pub(crate) struct Listed {
    pub(crate) entries: Vec<Value>,
    cursors: Option<Value>,
    /// A repository or a tracker scope could not be read, which may hide an
    /// earlier opening until the next look.
    incomplete: bool,
}

/// A listing answers with what it could read. One that read nothing is a
/// failure.
pub(crate) fn page(mut result: Value) -> Result<Listed, String> {
    let entries = match result["entries"].take() {
        Value::Array(entries) => entries,
        _ => Vec::new(),
    };
    let problem = result["errors"]
        .as_array()
        .and_then(|errors| errors.first());
    if entries.is_empty()
        && let Some(problem) = problem
    {
        return Err(problem.to_string());
    }
    let incomplete = problem.is_some();
    let cursors = Some(result["nextCursors"].take()).filter(|cursors| {
        cursors
            .as_object()
            .is_some_and(|cursors| !cursors.is_empty())
    });
    Ok(Listed {
        entries,
        cursors,
        incomplete,
    })
}

/// A host writes times in its own format and the mark is ours, so both are
/// compared as times.
fn millis_of(at: &Value) -> Option<i64> {
    DateTimeUtc::parse(at.as_str()?).map(DateTimeUtc::millis)
}

impl Forge {
    pub(crate) async fn project_id(&self, project: &str) -> Result<String, String> {
        if !is_project_path(project) {
            return Ok(project.to_owned());
        }
        let projects = self
            .projects
            .list()
            .await
            .map_err(|error| format!("Could not read the project: {error}"))?;
        projects
            .iter()
            .find(|held| held.workspace_root.as_str() == project)
            .map(|held| held.id.as_str().to_owned())
            .ok_or_else(|| format!("No project is registered at {project}."))
    }

    /// The newest issues by when they were opened. Closed ones too: an item can
    /// open and close between two looks.
    async fn issues(&self, trigger: &Trigger) -> Result<Listed, String> {
        let project = trigger.project.as_deref().unwrap_or_default();
        let mut input = Map::new();
        input.insert("projectId".into(), self.project_id(project).await?.into());
        input.insert("state".into(), "all".into());
        if let Some(labels) = &trigger.labels {
            input.insert("labels".into(), json!(labels));
        }
        if let Some(query) = &trigger.query {
            input.insert("query".into(), query.as_str().into());
        }
        input.insert("sort".into(), "created".into());
        input.insert("limit".into(), LOOK_AT_MOST.into());
        let result = self.issues.issues("list", Value::Object(input)).await;
        page(result.map_err(|error| error.to_string())?)
    }

    /// Pull request listings put the most recently updated first, so a new one
    /// can sit behind any number of older ones updated since. One is never
    /// updated before it was created. A page merges repositories each listed on
    /// its own, so this reads on until every repository on the page has a row
    /// last updated before the mark.
    async fn pull_requests_since(&self, trigger: &Trigger, since: i64) -> Result<Listed, String> {
        let project = trigger.project.as_deref().unwrap_or_default();
        let project = self.project_id(project).await?;
        let mut read = Listed {
            entries: Vec::new(),
            cursors: None,
            incomplete: false,
        };
        loop {
            let mut input = Map::new();
            input.insert("projectId".into(), project.as_str().into());
            input.insert("state".into(), "all".into());
            if let Some(query) = &trigger.query {
                input.insert("query".into(), query.as_str().into());
            }
            input.insert("limit".into(), LOOK_AT_MOST.into());
            if let Some(cursors) = read.cursors.take() {
                input.insert("cursors".into(), cursors);
            }
            let result = self
                .pull_requests
                .pull_requests("list", Value::Object(input))
                .await;
            let page = page(result.map_err(|error| error.to_string())?)?;
            let mut oldest: HashMap<(&str, &str), i64> = HashMap::new();
            for entry in &page.entries {
                let key = (
                    entry["host"].as_str().unwrap_or_default(),
                    entry["repository"].as_str().unwrap_or_default(),
                );
                let updated = millis_of(&entry["updatedAt"]).unwrap_or(i64::MAX);
                let held = oldest.entry(key).or_insert(updated);
                *held = (*held).min(updated);
            }
            let read_on = oldest.values().any(|oldest| *oldest >= since);
            read.incomplete |= page.incomplete;
            read.entries.extend(page.entries);
            read.cursors = page.cursors.filter(|_| read_on);
            if read.cursors.is_none() {
                return Ok(read);
            }
        }
    }
}

/// What a run is noted to have touched: the item that started it, as
/// `issueReference` and `pullRequestReferenceOf` name it.
fn reference_of(entry: &Value) -> Option<Seen> {
    let text = |name: &str| entry[name].as_str();
    let project = text("projectId")?;
    let title = cut(text("title").unwrap_or_default(), REFERENCE_TITLE_KEPT);
    let url = text("url").map(str::to_owned);
    if let Some(tracker) = text("tracker") {
        let (scope, key) = (text("scope")?, text("key")?);
        let host = text("host");
        let mut address = Map::new();
        address.insert("projectId".into(), project.into());
        address.insert("tracker".into(), tracker.into());
        if let Some(host) = host {
            address.insert("host".into(), host.into());
        }
        address.insert("scope".into(), scope.into());
        address.insert("key".into(), key.into());
        let named = json!([tracker, host.unwrap_or(""), scope.to_lowercase(), key]);
        return Some(Seen {
            kind: "issue",
            key: talia_json::stringify(&named),
            address: Value::Object(address),
            title,
            url,
            state: entry["state"]["category"].as_str().map(str::to_owned),
        });
    }
    let number = entry["number"].as_u64()?;
    let named = talia_fold::pull_request_key(
        text("host").unwrap_or_default(),
        text("repository")?,
        number,
        text("url"),
    );
    Some(Seen {
        kind: "pullRequest",
        key: talia_json::stringify(&json!([named.host, named.repository, number])),
        address: json!({
            "projectId": project,
            "host": named.host,
            "repository": named.repository,
            "number": number,
        }),
        title,
        url,
        state: text("state").map(str::to_owned),
    })
}

impl Engine {
    /// Starts a run for each issue or pull request opened since its trigger last
    /// looked.
    pub(crate) async fn fire_opened(self: &Arc<Self>) -> Result<(), RunError> {
        let Some(forge) = &self.forge else {
            return Ok(());
        };
        // Held across the whole look: two looks at once would each start the
        // same items.
        let mut looks = self.looks.lock().await;
        let now = self.now();
        let registered = self.registered();
        for (id, definition, trigger) in watched(&registered) {
            if trigger.kind != "issues" && trigger.kind != "pullRequests" {
                continue;
            }
            let Some(since) = self.next_of(&id).await? else {
                self.next_set(&id, now.format_iso()).await?;
                continue;
            };
            let at = now.millis();
            if looks
                .last
                .get(&id)
                .is_some_and(|last| at - last < LOOK_EVERY_MS)
            {
                continue;
            }
            looks.last.insert(id.clone(), at);
            let since = DateTimeUtc::parse(&since).map_or(at, DateTimeUtc::millis);
            let found = if trigger.kind == "issues" {
                forge.issues(trigger).await
            } else {
                forge.pull_requests_since(trigger, since).await
            };
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    tracing::warn!(
                        trigger = id,
                        error,
                        "a workflow could not look for new work"
                    );
                    continue;
                }
            };
            let read = found.entries.len();
            // From the mark on, not after it: two items can share a moment.
            let mut fresh: Vec<(i64, Value)> = found
                .entries
                .into_iter()
                .filter_map(|entry| {
                    let created = millis_of(&entry["createdAt"])?;
                    (created >= since).then_some((created, entry))
                })
                .collect();
            fresh.sort_by_key(|(created, _)| *created);
            if trigger.kind == "issues" && read >= LOOK_AT_MOST && fresh.len() == read {
                tracing::warn!(
                    trigger = id,
                    read,
                    "more new items than one look reads; older ones among them start no run"
                );
            }
            for (created, entry) in fresh {
                let url = entry["url"].as_str().unwrap_or_default().to_owned();
                let key = format!("trigger:{id}:{url}");
                if !looks.turned_down.contains(&key) && !self.seen(&definition.name, &key).await? {
                    let noted = reference_of(&entry);
                    match self.start(&definition.name, entry, &key).await {
                        Ok(run_id) => {
                            if let Some(noted) = noted
                                && let Err(error) =
                                    self.write(&run_id, move |run| run.seen(&noted)).await
                            {
                                tracing::warn!(run = run_id, %error, "what started a run was not kept");
                            }
                        }
                        // Passed over, so it does not hold back the ones after it.
                        Err(RunError::Input(error)) => {
                            tracing::warn!(
                                trigger = id,
                                item = url,
                                error,
                                "a workflow turned down an item it was started on"
                            );
                            looks.turned_down.insert(key);
                        }
                        // The mark stays before this item: the next look tries again.
                        Err(error) => {
                            tracing::warn!(trigger = id, item = url, %error, "a triggered workflow run did not start");
                            break;
                        }
                    }
                }
                if !found.incomplete
                    && let Some(mark) = DateTimeUtc::from_millis(created)
                {
                    self.next_set(&id, mark.format_iso()).await?;
                }
            }
        }
        Ok(())
    }
}
