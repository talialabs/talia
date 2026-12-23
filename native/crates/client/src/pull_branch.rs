//! A pull request behind its base, and one the host merges by itself: what the page offers of
//! both (`resolveBaseFreshness`, `resolvePullRequestPrimaryControl`).

use serde_json::Value;

use crate::commits::pulls::{Check, Detail};
use crate::pull_review;

/// What the notice says of a rebase the host refused without a reason worth showing.
pub const REBASE_HINT: &str = "The host refused it. A rebase stops at the first commit that does \
not apply cleanly; updating with a merge commit may still work.";

/// Upstream's words of a rebase (`PullRequestStackMenu`).
pub const REBASE_QUESTION: &str = "This rewrites branch history and may restart checks.";

/// What stands beside "Confirm auto-merge?": the host merges at once what nothing required holds.
#[must_use]
pub fn auto_merge_question(detail: &Detail) -> String {
    let count = |statuses: &[&str]| {
        { detail.checks.iter() }
            .filter(|check| statuses.contains(&check.status.as_str()))
            .count()
    };
    let failed = count(&["failure", "cancelled"]);
    let (count, what) = if failed > 0 {
        (failed, "failing")
    } else {
        (count(&["pending", "action-required"]), "running")
    };
    let mut words = "This may merge it immediately.".to_owned();
    if count > 0 {
        let all = detail.checks.len();
        words.push_str(&format!(" {count} of {all} checks {what}."));
    }
    words
}

/// How far behind its base an open one is, and the ways this person may bring it up.
#[derive(Debug, PartialEq, Eq)]
pub struct Behind<'a> {
    pub by: Option<u64>,
    pub methods: Vec<&'a str>,
}

/// `resolveBaseFreshness`.
#[must_use]
pub fn behind(detail: &Detail) -> Option<Behind<'_>> {
    if detail.state != "open"
        || detail.base_comparison.as_deref() != Some("behind")
        || detail.mergeability != "mergeable"
    {
        return None;
    }
    let methods = if pull_review::can_perform(detail, "update-branch") {
        pull_review::update_methods(detail)
    } else {
        Vec::new()
    };
    Some(Behind {
        by: detail.behind_by,
        methods,
    })
}

/// The line that says so.
#[must_use]
pub fn behind_words(by: Option<u64>, base: &str) -> String {
    match by {
        None => format!("Behind {base}"),
        Some(1) => format!("1 commit behind {base}"),
        Some(by) => format!("{} commits behind {base}", grouped(by)),
    }
}

/// `toLocaleString` of a whole number, as English writes it.
pub(crate) fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// The words of the button that brings it up this way.
#[must_use]
pub fn update_words(method: &str) -> &'static str {
    if method == "rebase" {
        "Update with rebase"
    } else {
        "Update branch"
    }
}

/// `pullRequestChecksState`.
#[must_use]
pub fn checks_state(checks: &[Check]) -> Option<&'static str> {
    let any = |statuses: &[&str]| {
        { checks.iter() }.any(|check| statuses.contains(&check.status.as_str()))
    };
    if any(&["failure", "cancelled"]) {
        Some("failing")
    } else if any(&["pending", "action-required"]) {
        Some("pending")
    } else {
        any(&["success"]).then_some("passing")
    }
}

/// Whether switching auto-merge on comes before merging: the checks are not through.
#[must_use]
pub fn auto_merge_first(detail: &Detail) -> bool {
    detail.auto_merge_enabled == Some(false)
        && !detail.is_draft
        && checks_state(&detail.checks).is_some_and(|state| state != "passing")
        && pull_review::can_perform(detail, "enable-auto-merge")
}

/// What `pullRequests.runAction` is sent, over the pull request's reference. `head`: the one a
/// merge applies to (`mergeHeadPin`), or whose workflow runs are approved.
#[must_use]
pub fn payload(
    mut reference: Value,
    action: &str,
    merge_method: Option<&str>,
    update_method: Option<&str>,
    head: Option<&str>,
) -> Value {
    reference["action"] = action.into();
    if let Some(method) = merge_method {
        reference["mergeMethod"] = method.into();
    }
    if let Some(method) = update_method {
        reference["updateMethod"] = method.into();
    }
    if let Some(head) =
        head.filter(|_| matches!(action, "merge" | "enable-auto-merge" | "approve-workflows"))
    {
        reference["expectedHeadSha"] = head.into();
    }
    reference
}

/// The command that checks it out in a clone, as each forge's client has it
/// (`pullRequestCheckoutCommand`); the directory of a Bitbucket clone alone is talia's own.
#[must_use]
pub fn checkout_command(detail: &Detail, number: u64) -> Option<String> {
    let simple = |words: &str| Some(format!("{words} {number}"));
    match detail.provider.as_str() {
        "github" => simple("gh pr checkout"),
        "gitlab" => simple("glab mr checkout"),
        "azure-devops" => simple("az repos pr checkout --id"),
        "cursor-origin" => simple("origin pr checkout"),
        "gitcafe" => simple("cafe pr checkout"),
        "tanstack-source" => simple("src pr checkout"),
        "bitbucket" => {
            let repository = detail.head_repository_name_with_owner.as_deref()?;
            let branch = detail.head_branch.as_str();
            // Both go into a shell unquoted.
            let plain = |words: &str, more: &str| {
                !words.is_empty() && { words.chars() }.all(|one| {
                    one.is_ascii_alphanumeric() || "._-".contains(one) || more.contains(one)
                })
            };
            let named = repository
                .split_once('/')
                .is_some_and(|(owner, name)| plain(owner, "") && plain(name, ""));
            (named && plain(branch, "/@+=,")).then(|| {
                format!(
                    "git clone --single-branch --branch {branch} \
                     https://bitbucket.org/{repository}.git talia-pr-{number}"
                )
            })
        }
        // `fj` does not check out by number, so the command is one any clone can run.
        "forgejo" => {
            let (repository, _) = detail.url.rsplit_once("/pulls/")?;
            let repository = repository.replace('\'', "'\\''");
            Some(format!(
                "git fetch '{repository}' refs/pull/{number}/head && git checkout -B \
                 pulls/{number} FETCH_HEAD"
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/pull_branch.json"))
            .expect("the recorded answers")
    }

    #[test]
    fn what_is_offered_of_a_branch_is_what_the_web_app_offers() {
        for one in expected()["details"].as_array().expect("cases") {
            let detail: Detail = serde_json::from_value(one["detail"].clone()).expect("readable");
            let got = behind(&detail)
                .map(|behind| json!({"behindBy": behind.by, "methods": behind.methods}));
            assert_eq!(got.unwrap_or(Value::Null), one["freshness"], "{one}");
            assert_eq!(json!(checks_state(&detail.checks)), one["checks"], "{one}");
            assert_eq!(
                auto_merge_first(&detail),
                one["primary"] == "enable-auto-merge",
                "{one}"
            );
        }
    }

    #[test]
    fn the_checkout_command_is_the_forge_clients() {
        let recorded = include_str!("../tests/upstream/expected/pull_checkout.json");
        let cases: Vec<Value> = serde_json::from_str(recorded).expect("the recorded answers");
        for one in &cases {
            let mut detail = Detail::default();
            let text = |name: &str| one[name].as_str().map(str::to_owned);
            detail.provider = text("provider").expect("a provider");
            detail.url = text("url").expect("an address");
            detail.head_branch = text("headBranch").expect("a branch");
            detail.head_repository_name_with_owner = text("headRepository");
            let number = one["number"].as_u64().expect("a number");
            let command = checkout_command(&detail, number);
            assert_eq!(command.as_deref(), one["command"].as_str(), "{one}");
        }
    }

    #[test]
    fn a_merge_and_an_approval_name_the_head() {
        for action in ["merge", "enable-auto-merge", "approve-workflows"] {
            let got = payload(json!({}), action, None, None, Some("abc"));
            assert_eq!(got["expectedHeadSha"], "abc", "{action}");
        }
    }

    #[test]
    fn a_merge_alone_names_the_head() {
        for one in expected()["pins"].as_array().expect("cases") {
            let action = one["action"].as_str().expect("an action");
            let got = payload(json!({}), action, None, None, one["head"].as_str());
            assert_eq!(
                got["expectedHeadSha"], one["pin"]["expectedHeadSha"],
                "{one}"
            );
        }
    }

    #[test]
    fn the_count_is_written_as_the_web_app_writes_it() {
        assert_eq!(
            behind_words(Some(1234567), "main"),
            "1,234,567 commits behind main"
        );
        assert_eq!(behind_words(Some(1), "main"), "1 commit behind main");
    }
}
