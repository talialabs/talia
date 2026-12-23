//! The header of a pull request's page (`PullRequestDetailCrumbs`): where its repository is on the
//! host, whether "Approve" is offered at its top (`resolvePullRequestViewerReview`), and whether
//! maintainers may be let push to its branch.

use serde::Deserialize;
use serde_json::Value;

use crate::commits::pulls::Detail;
use crate::lenient;
use crate::time::millis;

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

    use super::{Own, may_switch_maintainer_edits, own_review, repository_url, verdicts};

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
