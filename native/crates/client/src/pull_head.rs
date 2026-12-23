//! The header of a pull request's page (`PullRequestDetailCrumbs`): where its repository is on the
//! host, whether "Approve" is offered at its top (`resolvePullRequestViewerReview`), and whether
//! maintainers may be let push to its branch.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use crate::commits::pulls::Detail;
use crate::pullwork::{self, Finding, Unresolved};
use crate::starts::pull;
use crate::time::millis;
use crate::{lenient, pull_ask};

/// The address of the repository, from the request's own (`link.repositoryUrl`): each forge's
/// request is its repository's address with its own words and the number after it.
#[must_use]
pub fn repository_url(url: &str) -> Option<&str> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let url = url.split(['?', '#']).next()?.trim_end_matches('/');
    let (at, number) = url.rsplit_once('/')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (repository, word) = at.rsplit_once('/')?;
    if !matches!(
        word,
        "pull" | "pulls" | "pull-requests" | "pullrequest" | "merge_requests"
    ) {
        return None;
    }
    let repository = repository.strip_suffix("/-").unwrap_or(repository);
    Some(repository)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Login {
    login: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Comment {
    id: String,
    author: Option<Login>,
    created_at: String,
    review_state: Option<String>,
    kind: String,
    body: String,
    path: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Thread {
    id: String,
    path: String,
    line: Option<u64>,
    side: Option<String>,
    is_resolved: bool,
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Comment>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Commit {
    committed_date: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Activity {
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Comment>,
    #[serde(deserialize_with = "lenient::rows")]
    commits: Vec<Commit>,
    #[serde(deserialize_with = "lenient::rows")]
    review_threads: Vec<Thread>,
    comments_truncated: bool,
}

/// What `pullRequests.activity` says of the verdicts given on it.
#[derive(Debug, Default)]
pub struct Verdicts {
    /// By reviewer, the latest one: whether it approves what is there now.
    latest: Vec<(String, bool)>,
    /// Not all of it was read: an approval would read as missing, or an old one as current.
    truncated: bool,
}

/// `latestPullRequestReviewOutcomes`.
#[must_use]
pub fn verdicts(activity: &Value) -> Verdicts {
    let activity = Activity::deserialize(activity).unwrap_or_default();
    let newest = { activity.commits.iter() }
        .filter_map(|commit| millis(&commit.committed_date))
        .max();
    // By reviewer: when, and what.
    let mut latest: Vec<(String, Option<i64>, String)> = Vec::new();
    for comment in activity.comments {
        let state = comment.review_state.unwrap_or_default();
        let outcome = state.trim().to_lowercase().replace('_', "-");
        if !matches!(
            outcome.as_str(),
            "approved" | "changes-requested" | "dismissed"
        ) {
            continue;
        }
        let login = { comment.author.map(|author| author.login) }
            .unwrap_or_else(|| format!("ghost:{}", comment.id));
        let at = millis(&comment.created_at);
        match latest.iter_mut().find(|(one, ..)| *one == login) {
            // Hosts can return reviews out of order.
            Some(held) if held.1.zip(at).is_some_and(|(held, at)| held > at) => {}
            Some(held) => *held = (login, at, outcome),
            None => latest.push((login, at, outcome)),
        }
    }
    let approves = |at: Option<i64>, outcome: &str| {
        let stale = at.zip(newest).is_some_and(|(at, newest)| at < newest);
        outcome == "approved" && !stale
    };
    Verdicts {
        latest: { latest.into_iter() }
            .filter(|(.., outcome)| outcome != "dismissed")
            .map(|(login, at, outcome)| (login, approves(at, &outcome)))
            .collect(),
        truncated: activity.comments_truncated,
    }
}

fn login(author: Option<&Login>) -> &str {
    author.map_or("ghost", |author| author.login.as_str())
}

/// What an answer of `pullRequests.activity` leaves open, as `buildFixFindingsHandoff` takes it:
/// the unresolved threads with words a reader sees, and the review remarks that no thread holds.
#[must_use]
pub fn left_open(activity: &Value) -> Unresolved {
    let activity = Activity::deserialize(activity).unwrap_or_default();
    let threads = { activity.review_threads.iter() }
        .filter(|thread| !thread.is_resolved)
        .filter_map(|thread| {
            let said: Vec<String> = { thread.comments.iter() }
                .filter_map(|comment| {
                    let body = pull_ask::readable_body(&comment.body)?;
                    Some(format!("{}: {body}", login(comment.author.as_ref())))
                })
                .collect();
            let text = said.join("\n").trim().to_owned();
            (!text.is_empty()).then(|| Finding {
                id: thread.id.clone(),
                path: thread.path.clone(),
                line: thread.line,
                left: thread.side.as_deref() == Some("left"),
                text,
            })
        })
        .collect();
    let held: HashSet<&str> = { activity.review_threads.iter() }
        .flat_map(|thread| &thread.comments)
        .map(|comment| comment.id.as_str())
        .collect();
    let remarks = { activity.comments.iter() }
        .filter(|comment| matches!(comment.kind.as_str(), "review" | "review-comment"))
        .filter(|comment| !held.contains(comment.id.as_str()))
        .filter_map(|comment| {
            let body = pull_ask::readable_body(&comment.body)?;
            let on = comment.path.as_deref().map_or_else(String::new, |path| {
                format!(" on `{}`", pullwork::field(path))
            });
            let who = pullwork::field(login(comment.author.as_ref()));
            Some(format!("{who}{on}: {}", pullwork::field(&body)))
        })
        .collect();
    Unresolved {
        threads,
        remarks,
        truncated: activity.comments_truncated,
    }
}

/// What the forge of this address is called (`hostLabelForChangeRequestUrl`).
#[must_use]
pub fn host_label(url: &str) -> &'static str {
    pull::address(url).map_or("the host", |address| address.forge.name)
}

/// What the person's own review of it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    /// Nothing that approves what is there now: "Approve" is offered.
    Approve,
    Approved,
}

/// `resolvePullRequestViewerReview`; none where nothing is said of it.
#[must_use]
pub fn own_review(detail: &Detail, verdicts: &Verdicts) -> Option<Own> {
    let may = |said: &[String]| said.iter().any(|verdict| verdict == "approve");
    if verdicts.truncated
        // GitLab does not say who asked for what.
        || detail.provider == "gitlab"
        || detail.state != "open"
        || detail.is_draft
        || !may(&detail.capabilities.review.verdicts)
        || !may(&detail.viewer_permissions.verdicts)
    {
        return None;
    }
    let viewer = detail.viewer.as_deref()?.to_lowercase();
    if detail
        .author
        .as_ref()
        .is_some_and(|author| author.login.to_lowercase() == viewer)
    {
        return None;
    }
    let approved = { verdicts.latest.iter() }
        .find(|(login, _)| login.to_lowercase() == viewer)
        .is_some_and(|(_, approves)| *approves);
    Some(if approved {
        Own::Approved
    } else {
        Own::Approve
    })
}

/// `canEditPullRequestMaintainerEdits`.
#[must_use]
pub fn may_switch_maintainer_edits(detail: &Detail) -> bool {
    detail.state == "open"
        && detail
            .capabilities
            .edit
            .as_ref()
            .is_some_and(|edit| edit.maintainer_edits)
        && detail.viewer_permissions.maintainer_edits == Some(true)
        && detail.maintainer_can_modify.is_some()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{
        Own, host_label, left_open, may_switch_maintainer_edits, own_review, repository_url,
        verdicts,
    };
    use crate::commits::pulls::Check;
    use crate::pullwork::{self, Subject};

    #[test]
    fn who_may_approve_and_switch_is_as_the_web_app_says() {
        let recorded = include_str!("../tests/upstream/expected/pull_head.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("the recorded answers");
        for one in &cases {
            let detail = serde_json::from_value(one["detail"].clone()).expect("readable");
            let got = own_review(&detail, &verdicts(&one["activity"])).map(|own| match own {
                Own::Approve => "approve",
                Own::Approved => "approved",
            });
            assert_eq!(got, one["review"].as_str(), "{one}");
            assert_eq!(
                may_switch_maintainer_edits(&detail),
                one["switch"] == true,
                "{one}"
            );
        }
    }

    #[test]
    fn fix_findings_writes_and_attaches_what_the_web_app_does() {
        let recorded = include_str!("../tests/upstream/expected/pull_findings.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("the recorded answers");
        for one in &cases {
            let input = &one["input"];
            let text = |name: &str| input[name].as_str().expect("words");
            let checks: Vec<Check> =
                serde_json::from_value(input["checks"].clone()).expect("checks");
            let pull = Subject {
                number: 12,
                title: text("title"),
                url: text("url"),
                head: text("headBranch"),
                base: text("baseBranch"),
                draft: false,
                checks: &checks,
            };
            let here = one["inThisThread"] == true;
            let host = host_label(pull.url);
            let (prompt, records) = pullwork::fix_findings(&pull, &left_open(input), here, host);
            assert_eq!(prompt, one["prompt"].as_str().expect("a prompt"));
            let wanted = one["records"].as_array().expect("records");
            // The first of ours is the pull request's own chip.
            assert_eq!(records.len(), wanted.len() + 1, "{input}");
            for (record, wanted) in records[1..].iter().zip(wanted) {
                let id = wanted["id"].as_str().expect("an id");
                assert_eq!(record.context_id, pullwork::scoped_id(id));
                let record = serde_json::to_value(record).expect("a record");
                for name in [
                    "sectionId",
                    "sectionTitle",
                    "filePath",
                    "startIndex",
                    "endIndex",
                    "rangeLabel",
                    "text",
                    "diff",
                ] {
                    assert_eq!(record[name], wanted[name], "{name}");
                }
            }
        }
    }

    #[test]
    fn a_requests_repository_is_its_address_without_the_request() {
        for (url, repository) in [
            (
                "https://github.com/Harbour/Lighthouse/pull/44",
                "https://github.com/Harbour/Lighthouse",
            ),
            (
                "https://gitlab.com/a/b/c/-/merge_requests/7",
                "https://gitlab.com/a/b/c",
            ),
            (
                "https://codeberg.org/a/b/pulls/3/",
                "https://codeberg.org/a/b",
            ),
            (
                "https://bitbucket.org/a/b/pull-requests/12?w=1",
                "https://bitbucket.org/a/b",
            ),
            (
                "https://dev.azure.com/o/p/_git/r/pullrequest/9#x",
                "https://dev.azure.com/o/p/_git/r",
            ),
        ] {
            assert_eq!(repository_url(url), Some(repository), "{url}");
        }
        for url in [
            "",
            "javascript:alert(1)/pull/4",
            "https://github.com/a/b",
            "https://github.com/a/b/issues/4",
            "https://github.com/a/b/pull/four",
        ] {
            assert_eq!(repository_url(url), None, "{url}");
        }
    }
}
