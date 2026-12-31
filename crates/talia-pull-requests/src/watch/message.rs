//! What a thread is told of its watched pull requests
//! (`pullRequestWatchMessage`, `pullRequestWatch.ts`). The strings are
//! upstream's, "T3 Code" among them.

use talia_contracts::{
    OrchestrationV2NotificationSourceMonitorPullRequestSection as Section,
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    TrimmedNonEmptyString,
};
use talia_prims::js;
use talia_rules::PULL_REQUEST_WATCHING_CLOSING;

use super::markup::snippet;
use super::rules::{Change, Check, Detail, Remark, Report, WAKE_LIMIT};

const LISTED_ITEMS: usize = 10;

fn listed<T>(items: &[T], line: impl Fn(&T) -> String) -> Vec<String> {
    let mut lines: Vec<String> = items.iter().take(LISTED_ITEMS).map(line).collect();
    if items.len() > LISTED_ITEMS {
        lines.push(format!("  - and {} more", items.len() - LISTED_ITEMS));
    }
    lines
}

fn link(url: Option<&str>) -> String {
    match url {
        Some(url) if !url.is_empty() => format!(" {url}"),
        _ => String::new(),
    }
}

fn failed_line(check: &Check) -> String {
    let status = match check.status.as_str() {
        "failure" => String::new(),
        other => format!(" ({other})"),
    };
    format!("  - {}{status}{}", check.name, link(check.url.as_deref()))
}

fn remark_line(remark: &Remark) -> String {
    let at = match &remark.path {
        Some(path) => format!(" on {path}"),
        None => String::new(),
    };
    let body = snippet(&remark.body);
    let said = if body.is_empty() {
        remark
            .review_state
            .clone()
            .unwrap_or_else(|| "reviewed".to_owned())
    } else {
        format!("\"{body}\"")
    };
    let who = remark.author.as_ref().map_or("someone", |a| &a.login);
    format!("  - {who}{at}: {said}{}", link(remark.url.as_deref()))
}

fn change_lines(change: &Change, base: &str, commit: &str) -> Vec<String> {
    let headed = |head: String, lines: Vec<String>| {
        let mut all = vec![head];
        all.extend(lines);
        all
    };
    match change {
        Change::ChecksFailed(failed) => headed(
            format!("- Checks failed{commit}:"),
            listed(failed, failed_line),
        ),
        Change::ChecksFinished { passed, failing } => headed(
            format!(
                "- Every check has finished{commit}: {passed} passed, {} still failing:",
                failing.len()
            ),
            listed(failing, failed_line),
        ),
        Change::ChecksAwaitingApproval(checks) => headed(
            format!("- Checks are waiting for approval or action from a maintainer{commit}:"),
            listed(checks, |check| {
                format!("  - {}{}", check.name, link(check.url.as_deref()))
            }),
        ),
        Change::ChecksPassed { count, required } => {
            let required = if *required { "required " } else { "" };
            let noun = if *count == 1 { "check" } else { "checks" };
            vec![format!("- All {count} {required}{noun} passed{commit}.")]
        }
        Change::Remarks(remarks) => {
            let noun = if remarks.len() == 1 {
                "comment"
            } else {
                "comments"
            };
            headed(
                format!("- {} new {noun}:", remarks.len()),
                listed(remarks, remark_line),
            )
        }
        Change::NoChecks { minutes } => vec![format!(
            "- No checks have reported{commit} after {minutes} minutes. None may be configured to run on this change."
        )],
        Change::RequiredMissing { names, minutes } => {
            let has = if names.len() == 1 {
                "check has"
            } else {
                "checks have"
            };
            headed(
                format!(
                    "- Required {has} not reported{commit}, and no check has been running for {minutes} minutes. A check may have been renamed, or its workflow skipped:"
                ),
                listed(names, |name| format!("  - {name}")),
            )
        }
        Change::NeedsRebase => vec![format!("- The branch requires a rebase onto {base}.")],
        Change::Conflicting => vec![format!("- The branch now conflicts with {base}.")],
        Change::MergeQueueRemoved { reason } => {
            let why = reason
                .as_ref()
                .map(|reason| format!(": {reason}"))
                .unwrap_or_default();
            vec![format!(
                "- It was removed from the merge queue without merging{why}."
            )]
        }
    }
}

fn summed(kind: &str) -> &'static str {
    match kind {
        "checks-failed" => "checks failed",
        "checks-passed" => "checks passed",
        "checks-finished" => "checks finished",
        "checks-awaiting-approval" => "checks await approval",
        "remarks" => "new comments",
        "no-checks" => "no checks reported",
        "checks-missing" => "required check missing",
        "conflicting" => "merge conflict",
        "needs-rebase" => "rebase required",
        _ => "removed from merge queue",
    }
}

/// The wake and its line in the timeline. `None` only if its summary were
/// blank, which it never is.
pub(crate) fn section(text: String, outcome: Outcome, summary: String) -> Option<Section> {
    Some(Section {
        text,
        outcome,
        summary: TrimmedNonEmptyString::new(summary).ok()?,
    })
}

/// News of a pull request that is still watched, or of one whose watch ran out
/// of comment-only wakes.
pub(crate) fn update(
    number: u64,
    url: &str,
    base: &str,
    head_sha: Option<&str>,
    report: &Report,
) -> Option<Section> {
    let commit = head_sha
        .map(|sha| format!(" on {}", js::slice(sha, 0, Some(7))))
        .unwrap_or_default();
    let mut lines = vec![format!(
        "Update on pull request #{number} ({url}), which talia is watching for you:"
    )];
    for change in &report.changes {
        lines.extend(change_lines(change, base, &commit));
    }
    lines.push(String::new());
    lines.push(if report.exhausted {
        format!(
            "talia stopped watching after {WAKE_LIMIT} comment-only updates in a row. Call watch_pull_request to watch it again."
        )
    } else {
        PULL_REQUEST_WATCHING_CLOSING.to_owned()
    });
    let failed = report.changes.iter().any(|change| {
        matches!(
            change.kind(),
            "checks-failed"
                | "checks-finished"
                | "conflicting"
                | "needs-rebase"
                | "merge-queue-removed"
        )
    });
    let passed = report
        .changes
        .iter()
        .all(|change| change.kind() == "checks-passed");
    let outcome = match () {
        () if failed => Outcome::Failed,
        () if passed => Outcome::Completed,
        () => Outcome::Updated,
    };
    let mut summary: Vec<&str> = report.changes.iter().map(|c| summed(c.kind())).collect();
    if report.exhausted {
        summary.push("stopped watching");
    }
    section(
        lines.join("\n"),
        outcome,
        format!("#{number}: {}", summary.join(", ")),
    )
}

/// The pull request was merged or closed, which ends its watch.
pub(crate) fn end(number: u64, url: &str, detail: &Detail) -> Option<Section> {
    let merged = detail.state == "merged";
    let how = if merged {
        let by = detail
            .merged_by
            .as_ref()
            .map(|by| format!(" by {}", by.login))
            .unwrap_or_default();
        let commit = detail
            .merge_commit_sha
            .as_deref()
            .filter(|sha| !sha.is_empty())
            .map(|sha| format!(" as {}", js::slice(sha, 0, Some(7))))
            .unwrap_or_default();
        format!("was merged into {}{by}{commit}", detail.base_branch)
    } else {
        "was closed without merging".to_owned()
    };
    let again = if merged {
        ""
    } else {
        " If it is reopened, call watch_pull_request to watch it again."
    };
    let (outcome, state) = if merged {
        (Outcome::Completed, "merged")
    } else {
        (Outcome::Updated, "closed")
    };
    section(
        format!("Pull request #{number} ({url}) {how}, so talia stopped watching it.{again}"),
        outcome,
        format!("#{number}: {state}, stopped watching"),
    )
}
