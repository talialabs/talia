//! What TanStack Source answers, and what the pages are told of it
//! (`tanStackSourceJson.ts`). Its times are milliseconds since the epoch.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use crate::remote::encode_component;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Open,
    Closed,
    Merged,
}

impl State {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// A row of the list.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
    pub number: u64,
    pub title: String,
    pub state: State,
    pub draft: bool,
    pub author: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub head: String,
    pub created_at: f64,
    pub visibility: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Rows {
    pub items: Vec<Row>,
    pub next: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AutoMerge {
    pub method: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Label {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}

/// A pull request read by itself.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pull {
    #[serde(flatten)]
    pub row: Row,
    pub body: Option<String>,
    pub base: String,
    pub head_repo: Option<String>,
    pub head_sha: Option<String>,
    pub merge_commit_sha: Option<String>,
    pub merged_at: Option<f64>,
    pub merged_by: Option<String>,
    pub mergeable: Option<bool>,
    pub changed_files: Option<u64>,
    #[serde(default)]
    pub review_requests: Vec<String>,
    pub auto_merge: Option<AutoMerge>,
    pub locked: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Required {
    pub name: String,
}

/// The required checks of the base branch, and whether it may merge.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergeChecks {
    pub checks: Vec<Required>,
    pub up_to_date: Option<bool>,
    pub may_merge: bool,
}

/// A job of TanStack Source's CI (with a job id), or a check synced from
/// GitHub (with a url).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckRun {
    pub job_id: Option<String>,
    pub name: String,
    pub view: Option<String>,
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<f64>,
    pub completed_at: Option<f64>,
    pub summary: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CiRun {
    pub id: String,
    pub workflow: String,
    pub head_sha: String,
    pub html_url: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CiRuns {
    pub items: Vec<CiRun>,
    pub next: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CiRunJob {
    pub key: String,
    pub job_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CiRunDetail {
    pub jobs: Vec<CiRunJob>,
}

/// The job of a run a check came from, which its log and re-run are addressed
/// by.
#[derive(Debug)]
pub(crate) struct CiJob {
    pub workflow: String,
    pub key: String,
    pub run_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    pub id: u64,
    pub comment: Option<String>,
    pub author: Option<String>,
    pub at: f64,
    pub updated_at: Option<f64>,
    pub moderation: Option<String>,
    pub review: Option<String>,
    pub path: Option<String>,
}

/// A comment, or an event such as `head_updated`, which has no id.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum TimelineItem {
    Entry(Box<Entry>),
    Event {
        #[serde(rename = "event")]
        _event: String,
    },
}

#[derive(Debug, Deserialize)]
pub(crate) struct Timeline {
    pub timeline: Vec<TimelineItem>,
    pub next: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ThreadComment {
    pub id: u64,
    pub comment: Option<String>,
    pub author: Option<String>,
    pub at: f64,
    pub updated_at: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Side {
    Old,
    New,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Thread {
    pub id: u64,
    pub path: String,
    pub side: Side,
    pub line: Option<i64>,
    pub outdated: bool,
    pub resolved: bool,
    pub comments: Vec<ThreadComment>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CommitAuthor {
    pub timestamp: f64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Commit {
    pub sha: String,
    pub title: String,
    pub author: CommitAuthor,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Commits {
    pub commits: Option<Vec<Commit>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct File {
    pub path: String,
    pub old_path: Option<String>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Files {
    pub head_sha: Option<String>,
    pub merge_base_sha: Option<String>,
    pub files: Option<Vec<File>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Diff {
    pub available: bool,
    pub truncated: Option<bool>,
    pub patch: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Contents {
    pub binary: bool,
    pub truncated: bool,
    pub content: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Member {
    pub number: u64,
    pub title: String,
    pub head_ref: String,
    pub base_ref: String,
    pub draft: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Stack {
    pub members: Vec<Member>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct User {
    pub username: String,
}

/// An answer of the shape `T`, or `None` for one that cannot be read.
pub(crate) fn read<T: DeserializeOwned>(body: &str) -> Option<T> {
    serde_json::from_str(body).ok()
}

/// A time as the pages are told it. `Date` drops the part of a millisecond.
pub(crate) fn iso(millis: f64) -> String {
    let instant = DateTimeUtc::from_millis(millis.trunc() as i64);
    instant.unwrap_or_default().format_iso()
}

/// The address of a pull request's page. `repository` is `owner/name`; a
/// private pull request is on the public repository's pages.
pub(crate) fn pull_url(host: &str, repository: &str, number: u64) -> String {
    let repository = without_owner_mark(repository);
    let repository = repository.strip_suffix(".private").unwrap_or(&repository);
    format!("https://{host}/@{repository}/pull/{number}")
}

/// A repository's name without the `@` TanStack Source writes before the owner.
pub(crate) fn without_owner_mark(path: &str) -> String {
    match path.strip_prefix('@') {
        Some(rest) => rest.to_owned(),
        None => match path.get(..3) {
            Some(mark) if mark.eq_ignore_ascii_case("%40") => path[3..].to_owned(),
            _ => path.to_owned(),
        },
    }
}

/// A fork's synced pull request names its head by its pull ref and a private
/// one as `owner:branch`. A branch name holds no colon.
pub(crate) fn head_branch(head: &str) -> &str {
    let head = head.strip_prefix("refs/heads/").unwrap_or(head);
    match head.split_once(':') {
        Some((owner, branch)) if !owner.is_empty() && !owner.contains('/') => branch,
        _ => head,
    }
}

pub(crate) fn actor(login: Option<&str>, host: &str) -> Option<Value> {
    let login = login.filter(|login| !talia_prims::js::trim(login).is_empty())?;
    let mut actor = json!({
        "login": login,
        "name": null,
        "avatarUrl": format!("https://{host}/avatars/{}", encode_component(login)),
    });
    if login.ends_with("[bot]") {
        actor["isBot"] = json!(true);
    }
    Some(actor)
}

pub(crate) fn labels(names: &[String]) -> Value {
    let label = |name: &String| json!({ "name": name, "color": null });
    Value::Array(names.iter().map(label).collect())
}

/// `private` or `public`, or nothing when TanStack Source names neither.
pub(crate) fn visibility(row: &Row) -> Option<&str> {
    row.visibility
        .as_deref()
        .filter(|visibility| matches!(*visibility, "private" | "public"))
}

/// Whether it may merge as it stands, as far as TanStack Source says.
pub(crate) fn mergeability(mergeable: Option<bool>) -> &'static str {
    match mergeable {
        Some(true) => "mergeable",
        Some(false) => "conflicting",
        None => "unknown",
    }
}

fn check_status(run: &CheckRun) -> &'static str {
    if run.status != "completed" {
        return match run.status.as_str() {
            "waiting" => "action-required",
            _ => "pending",
        };
    }
    match run.conclusion.as_deref() {
        Some("success") => "success",
        Some("neutral" | "stale") => "neutral",
        Some("skipped") => "skipped",
        Some("cancelled") => "cancelled",
        Some("action_required") => "action-required",
        _ => "failure",
    }
}

/// The first line of a summary, without the marks of a heading.
fn first_line(summary: &str) -> Option<&str> {
    let line = summary.split('\n').next().unwrap_or_default();
    let line = match line.starts_with('#') {
        true => talia_prims::js::trim_start(line.trim_start_matches('#')),
        false => line,
    };
    (!line.is_empty()).then_some(line)
}

/// TanStack Source lists every run of a commit's checks: the newest run of a
/// name is the check's state. What failed or was stopped comes first.
pub(crate) fn checks(
    runs: &[CheckRun],
    jobs: &HashMap<String, CiJob>,
    required: &HashSet<String>,
) -> Vec<Value> {
    let job_of = |run: &CheckRun| run.job_id.as_deref().and_then(|id| jobs.get(id));
    let mut newest: IndexMap<String, (&CheckRun, f64)> = IndexMap::new();
    for run in runs {
        if run.view.as_deref() == Some("superseded") {
            continue;
        }
        let name = match job_of(run) {
            Some(job) => format!("{}/{}", job.workflow, run.name),
            None => run.name.clone(),
        };
        let at = run.started_at.or(run.completed_at).unwrap_or_default();
        match newest.get_mut(&name) {
            Some(held) if at > held.1 => *held = (run, at),
            Some(_) => {}
            None => {
                newest.insert(name, (run, at));
            }
        }
    }
    let mut checks: Vec<Value> = newest
        .iter()
        .map(|(name, (run, _))| {
            let url = match job_of(run) {
                Some(job) => Some(job_url(job)),
                None => run.url.clone(),
            };
            let mut check = json!({
                "name": name,
                "status": check_status(run),
                "description": run.summary.as_deref().and_then(first_line),
                "url": url,
            });
            if required.contains(name) {
                check["required"] = json!(true);
            }
            check
        })
        .collect();
    checks.sort_by_key(|check| !matches!(check["status"].as_str(), Some("failure" | "cancelled")));
    checks
}

/// A CI job's page: its run, scrolled to the job. Also how its log is found
/// again.
fn job_url(job: &CiJob) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("job", &job.key);
    format!("{}?{}", job.run_url, query.finish())
}

pub(crate) fn checks_state(checks: &[Value]) -> Option<&'static str> {
    let any = |wanted: &[&str]| {
        checks
            .iter()
            .any(|check| wanted.iter().any(|status| check["status"] == *status))
    };
    if any(&["failure", "cancelled"]) {
        Some("failing")
    } else if any(&["pending", "action-required"]) {
        Some("pending")
    } else {
        any(&["success"]).then_some("passing")
    }
}

/// When a comment was changed, for one changed after it was written.
fn edited(comment: &mut Value, at: f64, updated: Option<f64>) {
    if let Some(updated) = updated.filter(|updated| *updated > at) {
        comment["editedAt"] = json!(iso(updated));
    }
}

/// The conversation of a pull request (`toActivity`).
pub(crate) fn activity(
    timeline: &Timeline,
    threads: &[Thread],
    commits: &Commits,
    host: &str,
    repository: &str,
    number: u64,
) -> Value {
    let page = pull_url(host, repository, number);
    let entries = timeline.timeline.iter().filter_map(|item| match item {
        TimelineItem::Entry(entry) => Some(entry),
        TimelineItem::Event { .. } => None,
    });
    let visible = entries.filter(|entry| {
        entry
            .moderation
            .as_deref()
            .is_none_or(|state| state == "visible")
    });
    let comments: Vec<Value> = visible
        .map(|entry| {
            let kind = match (&entry.review, &entry.path) {
                (Some(_), _) => "review",
                (None, Some(_)) => "review-comment",
                (None, None) => "issue-comment",
            };
            let mut comment = json!({
                "id": entry.id.to_string(),
                "kind": kind,
                "author": actor(entry.author.as_deref(), host),
                "body": entry.comment.as_deref().unwrap_or_default(),
                "createdAt": iso(entry.at),
                "url": format!("{page}#comment-{}", entry.id),
                "path": entry.path,
                "reviewState": entry.review,
            });
            edited(&mut comment, entry.at, entry.updated_at);
            comment
        })
        .collect();
    let threads: Vec<Value> = threads
        .iter()
        .filter(|thread| !thread.path.is_empty() && !thread.comments.is_empty())
        .map(|thread| {
            let comments: Vec<Value> = thread
                .comments
                .iter()
                .map(|said| {
                    let mut comment = json!({
                        "id": said.id.to_string(),
                        "author": actor(said.author.as_deref(), host),
                        "body": said.comment.as_deref().unwrap_or_default(),
                        "createdAt": iso(said.at),
                        "url": format!("{page}#comment-{}", said.id),
                    });
                    edited(&mut comment, said.at, said.updated_at);
                    comment
                })
                .collect();
            json!({
                "id": thread.id.to_string(),
                "path": thread.path,
                "line": thread.line.filter(|line| *line > 0),
                "side": match thread.side {
                    Side::Old => "left",
                    Side::New => "right",
                },
                "isResolved": thread.resolved,
                "isOutdated": thread.outdated,
                "comments": comments,
            })
        })
        .collect();
    let commits: Vec<Value> = commits
        .commits
        .iter()
        .flatten()
        .map(|commit| {
            json!({
                "oid": commit.sha,
                "messageHeadline": commit.title,
                "committedDate": iso(commit.author.timestamp * 1_000.0),
            })
        })
        .collect();
    let count = comments.len();
    json!({
        "comments": comments,
        "commentCount": count,
        "commentsTruncated": timeline.next.is_some(),
        "reviewThreads": threads,
        "commits": commits,
    })
}

/// The stack as the page draws it, bottom first; `None` for a pull request
/// that is alone. The stack names no states, and a merged layer leaves it.
pub(crate) fn stack(stack: &Stack, host: &str, repository: &str) -> Option<Value> {
    let bottom = stack.members.first().filter(|_| stack.members.len() > 1)?;
    let layers: Vec<Value> = stack
        .members
        .iter()
        .map(|member| {
            json!({
                "number": member.number,
                "title": member.title,
                "headBranch": head_branch(&member.head_ref),
                "state": "open",
                "isDraft": member.draft,
            })
        })
        .collect();
    Some(json!({
        "id": format!("{repository}#{}", bottom.number),
        "number": bottom.number,
        "url": pull_url(host, repository, bottom.number),
        "base": bottom.base_ref,
        "layers": layers,
    }))
}

/// The sections of a unified patch, by the path each one changes.
pub(crate) fn patch_sections(patch: &str) -> IndexMap<String, String> {
    // The path after the last ` b/` of a section's first line.
    let header = |line: &str| {
        let paths = line.strip_prefix("diff --git a/")?;
        let paths = paths.strip_suffix('\r').unwrap_or(paths);
        paths.rsplit_once(" b/").map(|(_, path)| path.to_owned())
    };
    let mut starts = Vec::new();
    let mut at = 0;
    for line in patch.split_inclusive('\n') {
        if let Some(path) = header(line.strip_suffix('\n').unwrap_or(line)) {
            starts.push((at, path));
        }
        at += line.len();
    }
    let ends = starts
        .iter()
        .skip(1)
        .map(|(at, _)| *at)
        .chain([patch.len()]);
    let ends: Vec<usize> = ends.collect();
    starts
        .into_iter()
        .zip(ends)
        .map(|((from, path), to)| {
            let mut section = patch[from..to].to_owned();
            if !section.ends_with('\n') {
                section.push('\n');
            }
            (path, section)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_is_named_without_its_ref_and_owner() {
        for (head, branch) in [
            ("refs/heads/feature/1", "feature/1"),
            ("fork-owner:feature/3", "feature/3"),
            ("refs/pull/7/head", "refs/pull/7/head"),
            ("refs/heads/octo:main", "main"),
            (":main", ":main"),
        ] {
            assert_eq!(head_branch(head), branch, "{head}");
        }
    }

    #[test]
    fn a_patch_is_cut_at_each_file() {
        let patch = "diff --git a/x b/y b/y\n+1\ndiff --git a/src/a b#.ts b/src/a b#.ts\n+2";
        let sections = patch_sections(patch);
        let paths: Vec<&str> = sections.keys().map(String::as_str).collect();
        assert_eq!(paths, ["y", "src/a b#.ts"]);
        assert_eq!(
            sections["src/a b#.ts"],
            "diff --git a/src/a b#.ts b/src/a b#.ts\n+2\n"
        );
    }
}
