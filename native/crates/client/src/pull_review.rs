//! What the pull requests page offers to do with one, and what it says of it: the web app's
//! `pullRequestList.logic`, `canPerformPullRequestAction` and `usePullRequestActions`.

use serde_json::Value;

use crate::commits::pulls::Detail;
use crate::commits::refusal_words;
use crate::pull_list::Provider;
use crate::{NOT_REACHED, Refusal};

/// The actions a row may offer, by its state and what its forge can do
/// (`pullRequestQuickActions`).
#[must_use]
pub fn quick_actions(state: &str, is_draft: bool, actions: &[String]) -> Vec<&'static str> {
    let by_state: &[&str] = match state {
        "merged" => &[],
        "closed" => &["reopen"],
        _ if is_draft => &["close", "ready"],
        _ => &["close", "merge"],
    };
    { by_state.iter() }
        .copied()
        .filter(|action| actions.iter().any(|one| one == action))
        .collect()
}

/// What the forge of a row can do (`pullRequestHostActions`): what it reported, else what its
/// kind of forge always could.
#[must_use]
pub fn host_actions(providers: &[Provider], host: &str, kind: &str) -> Vec<String> {
    let reported = providers
        .iter()
        .rev()
        .filter(|one| one.host.eq_ignore_ascii_case(host))
        .find_map(|one| one.actions.clone());
    reported.unwrap_or_else(|| {
        let unreported: &[&str] = match kind {
            "github" => &["close", "merge", "ready", "reopen"],
            _ => &[],
        };
        unreported.iter().map(|one| (*one).to_owned()).collect()
    })
}

/// The name of a kind of forge that is known.
#[must_use]
pub fn host_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "github" => "GitHub",
        "gitlab" => "GitLab",
        "forgejo" => "Forgejo",
        "azure-devops" => "Azure DevOps",
        "bitbucket" => "Bitbucket",
        _ => return None,
    })
}

fn kind_label(kind: &str) -> &'static str {
    host_name(kind).unwrap_or("source control")
}

/// How a forge is named in the list of them: by its kind, unless two share it
/// (`pullRequestHostLabel`).
#[must_use]
pub fn host_label(providers: &[Provider], host: &str, kind: &str) -> String {
    let sharing = providers.iter().filter(|one| one.kind == kind).count();
    if sharing > 1 {
        host.to_owned()
    } else {
        kind_label(kind).to_owned()
    }
}

/// What a forge calls what is asked to be merged.
#[must_use]
pub fn term(kind: &str) -> &'static str {
    match kind {
        "gitlab" => "merge request",
        "github" | "forgejo" | "azure-devops" | "bitbucket" => "pull request",
        _ => "change request",
    }
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    format!("{}{}", first.unwrap_or_default(), letters.as_str())
}

/// Whether the forge has the action, the person may run it, and the state allows it
/// (`canPerformPullRequestAction`).
#[must_use]
pub fn can_perform(detail: &Detail, action: &str) -> bool {
    let has = |actions: &[String]| actions.iter().any(|one| one == action);
    if !has(&detail.capabilities.actions) || !has(&detail.viewer_permissions.actions) {
        return false;
    }
    match action {
        "reopen" => return detail.state == "closed",
        "revert" => return detail.state == "merged",
        "delete-branch" => {
            return detail.state != "open" && detail.capabilities.delete_branch == Some(true);
        }
        _ if detail.state != "open" => return false,
        _ => {}
    }
    match action {
        "update-branch" => {
            detail.base_comparison.as_deref() == Some("behind")
                && detail.mergeability == "mergeable"
                && !update_methods(detail).is_empty()
        }
        "approve-workflows" => detail.workflow_approvals_required.unwrap_or(0) > 0,
        "ready" => detail.is_draft,
        "draft" => !detail.is_draft,
        "merge" => {
            !detail.is_draft
                && detail.mergeability != "conflicting"
                && !merge_methods(detail).is_empty()
        }
        "enable-auto-merge" => {
            !detail.is_draft
                && detail.auto_merge_enabled == Some(false)
                && detail.mergeability != "conflicting"
                && !merge_methods(detail).is_empty()
        }
        "disable-auto-merge" => detail.auto_merge_enabled == Some(true),
        _ => true,
    }
}

/// `allowedPullRequestMergeMethods`.
#[must_use]
pub fn merge_methods(detail: &Detail) -> Vec<&str> {
    let allowed = &detail.merge_capabilities;
    { detail.capabilities.merge_methods.iter() }
        .map(String::as_str)
        .filter(|method| match *method {
            "merge" => allowed.merge,
            "squash" => allowed.squash,
            "rebase" => allowed.rebase,
            "fast-forward" => allowed.fast_forward,
            _ => false,
        })
        .collect()
}

/// `allowedPullRequestUpdateMethods`.
#[must_use]
pub fn update_methods(detail: &Detail) -> Vec<&str> {
    { detail.capabilities.update_methods.iter() }
        .filter(|method| detail.viewer_permissions.update_methods.contains(method))
        .map(String::as_str)
        .collect()
}

/// What is said once the forge has done it.
#[must_use]
pub fn done_words(action: &str, kind: &str) -> String {
    let term = term(kind);
    let named = capital(term);
    match action {
        "merge" => "Merge requested".to_owned(),
        "ready" => "Marked ready for review".to_owned(),
        "draft" => "Converted to draft".to_owned(),
        "close" => format!("{named} closed"),
        "reopen" => format!("{named} reopened"),
        "update-branch" => "Branch updated with the base branch".to_owned(),
        "enable-auto-merge" => "Auto-merge enabled".to_owned(),
        "disable-auto-merge" => "Auto-merge disabled".to_owned(),
        "revert" => format!("Revert {term} opened"),
        "delete-branch" => "Branch deleted".to_owned(),
        "approve-workflows" => "Workflows approved".to_owned(),
        _ => "Done".to_owned(),
    }
}

/// The title of the notice of a refusal.
#[must_use]
pub fn failed_words(action: &str, kind: &str) -> String {
    let term = term(kind);
    match action {
        "merge" => format!("Could not merge this {term}"),
        "ready" => "Could not mark this ready for review".to_owned(),
        "draft" => "Could not convert this to a draft".to_owned(),
        "close" => format!("Could not close this {term}"),
        "reopen" => format!("Could not reopen this {term}"),
        "update-branch" => "Could not update this branch".to_owned(),
        "enable-auto-merge" => "Could not enable auto-merge".to_owned(),
        "disable-auto-merge" => "Could not disable auto-merge".to_owned(),
        "revert" => format!("Could not open a revert {term}"),
        "delete-branch" => "Could not delete this branch".to_owned(),
        "approve-workflows" => "Could not approve workflows".to_owned(),
        _ => "Could not do that".to_owned(),
    }
}

/// What the notice says where the forge gave no reason worth showing.
#[must_use]
pub fn hint_words(action: &str, kind: &str) -> String {
    let words = match action {
        "merge" => {
            "The host refused the merge. Check that you have write access, that the checks it \
             requires have passed, and that the branch is not conflicting."
        }
        "ready" | "draft" | "disable-auto-merge" => {
            "The host refused it. Check that you have write access to this repository."
        }
        "close" => "The host refused it. Check that you have write access, or that you opened it.",
        "reopen" => {
            "The host refused it. Check that you have write access, and that the branch still exists."
        }
        "update-branch" => {
            "The host refused it. Check that you have write access, and that the base branch has \
             not diverged in a way the host cannot merge."
        }
        "enable-auto-merge" => {
            "The host refused it. Check that auto-merge is enabled for this repository and that \
             you have write access."
        }
        "revert" => {
            return format!(
                "The host refused it. Check that you have write access and that this {} was \
                 merged on the host.",
                term(kind)
            );
        }
        "delete-branch" => {
            "The host refused it. Check that you have write access to the source repository and \
             that the branch has not moved since this page loaded."
        }
        "approve-workflows" => {
            "The host refused it. Check that you have Actions write access and that these \
             workflow runs are still awaiting approval."
        }
        _ => "The host refused it.",
    };
    words.to_owned()
}

const DETAIL_AT_MOST: usize = 320;

/// The reason as the forge gave it, else the hint (`readableFailure`).
#[must_use]
pub fn readable_failure(raw: &str, hint: &str) -> String {
    let detail = without_operation(raw).trim();
    if detail.is_empty() || is_noise(detail) {
        return hint.to_owned();
    }
    let units: Vec<u16> = detail.encode_utf16().collect();
    if units.len() <= DETAIL_AT_MOST {
        return detail.to_owned();
    }
    let mut end = DETAIL_AT_MOST - 1;
    if (0xd800..=0xdbff).contains(&units[end - 1]) {
        end -= 1;
    }
    let cut = String::from_utf16_lossy(&units[..end]);
    format!("{}…", cut.trim_end())
}

/// The rest of `words` where it starts with `start`, whatever the letters' case.
fn after<'a>(words: &'a str, start: &str) -> Option<&'a str> {
    let head = words.get(..start.len())?;
    head.eq_ignore_ascii_case(start)
        .then(|| &words[start.len()..])
}

/// Without `Pull request operation <name> failed:` before it.
fn without_operation(raw: &str) -> &str {
    ["Pull request operation ", "Issue operation "]
        .iter()
        .find_map(|start| {
            let rest = after(raw, start)?;
            let name = rest
                .find(|one: char| !(one.is_ascii_alphanumeric() || one == '_'))
                .filter(|end| *end > 0)?;
            after(&rest[name..], " failed:").map(str::trim_start)
        })
        .unwrap_or(raw)
}

/// Words of a tool that say nothing a person could act on.
fn is_noise(detail: &str) -> bool {
    let lower = detail.to_lowercase();
    let body = lower.strip_suffix('.').unwrap_or(&lower);
    if body == "unknown error" {
        return true;
    }
    let status = [
        "exite with code ",
        "exite with status ",
        "exited with code ",
        "exited with status ",
    ]
    .iter()
    .find_map(|start| body.strip_prefix(start));
    if status.is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
    {
        return true;
    }
    // `<forge> cli|api command failed`, each part may be missing.
    let labels = [
        "azure devops",
        "bitbucket",
        "forgejo",
        "github",
        "gitlab",
        "",
    ];
    labels.iter().any(|label| {
        let Some(rest) = body.strip_prefix(label) else {
            return false;
        };
        let rest = rest.trim_start();
        let rest = { ["cli", "api"].iter() }
            .find_map(|word| rest.strip_prefix(word))
            .unwrap_or(rest)
            .trim_start();
        let rest = rest.strip_prefix("command").map_or(rest, str::trim_start);
        rest == "failed"
    })
}

/// A field of an error's JSON by which whoever rewords it says that it may have been done: judged
/// from the words as they came, which the new ones may hide.
pub const MAYBE_DONE: &str = "maybeDone";

/// Whether a refusal leaves open if it was done: nothing came back, or what a server or a host
/// says after the write may have reached it.
#[must_use]
pub fn unsure(refusal: &Refusal) -> bool {
    if refusal.never_sent() {
        return false;
    }
    let words = refusal_words(refusal);
    // "HTTP 502", "HTTP 408".
    let server_side = words.split("HTTP ").skip(1).any(|rest| {
        let status: String = rest.chars().take_while(char::is_ascii_digit).collect();
        status
            .parse()
            .is_ok_and(|status: u16| status == 408 || (500..600).contains(&status))
    });
    let marked =
        serde_json::from_str::<Value>(&refusal.text).is_ok_and(|error| error[MAYBE_DONE] == true);
    marked
        || refusal.tag == NOT_REACHED
        || server_side
        || words.starts_with("Could not reach")
        || words.contains("timed out")
        || words.contains("interrupted the request")
}

/// Whether this session may change anything on a forge: it needs `source-control:write`
/// (`sessionGrantsScope`).
#[must_use]
pub fn may_write(session: &Value) -> bool {
    const SCOPE: &str = "source-control:write";
    let holds = |key: &str, scope: &str| {
        let list = session[key].as_array();
        list.is_some_and(|list| list.iter().any(|one| one == scope))
    };
    if session["authenticated"] != true {
        return false;
    }
    if session["permissions"].is_array() {
        return holds("permissions", SCOPE);
    }
    // A server without `permissions` gave it with the right to operate.
    holds("scopes", SCOPE) || holds("scopes", "orchestration:operate")
}

/// Whether this session may have an agent work: `orchestration:operate`.
#[must_use]
pub fn may_operate(session: &Value) -> bool {
    crate::handoff::holds(session, "orchestration:operate")
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_may_have_been_done_is_told_from_what_was_not() {
        let said = |tag: &str, text: &str| {
            unsure(&Refusal {
                tag: tag.to_owned(),
                text: text.to_owned(),
            })
        };
        assert!(said("X", "GitHub returned HTTP 502."));
        assert!(said("X", "GitHub returned HTTP 408."));
        assert!(said("", "The server interrupted the request."));
        assert!(said("X", "Could not reach GitHub at github.com."));
        assert!(said("X", "Forgejo API request timed out."));
        assert!(!said("X", "GitHub returned HTTP 422."));
        assert!(!said("X", "The head branch was modified."));
        // Reworded, with another machine's name in front: the mark says what the words no longer do.
        let reworded = r#"{"detail":"Tower: Could not reach GitHub.","maybeDone":true}"#;
        assert!(said("X", reworded));
        assert!(!said(
            "X",
            r#"{"detail":"Tower: The head branch was modified."}"#
        ));
    }

    use serde_json::Value;

    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/pull_review.json"))
            .expect("the recorded answers")
    }

    fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).expect("readable")
    }

    fn strings(value: &Value) -> Vec<String> {
        read(value)
    }

    #[test]
    fn a_row_offers_what_the_web_app_offers() {
        for one in expected()["quick"].as_array().expect("cases") {
            let providers: Vec<Provider> = read(&one["providers"]);
            let host = one["host"].as_str().expect("a host");
            let kind = one["kind"].as_str().expect("a kind");
            let actions = host_actions(&providers, host, kind);
            let got = quick_actions(
                one["state"].as_str().expect("a state"),
                one["isDraft"] == true,
                &actions,
            );
            assert_eq!(got, strings(&one["offered"]), "{one}");
        }
    }

    #[test]
    fn forges_are_named_as_the_web_app_names_them() {
        for one in expected()["labels"].as_array().expect("cases") {
            let providers: Vec<Provider> = read(&one["providers"]);
            let got: Vec<String> = providers
                .iter()
                .map(|p| host_label(&providers, &p.host, &p.kind))
                .collect();
            assert_eq!(got, strings(&one["names"]), "{one}");
        }
    }

    #[test]
    fn an_action_is_allowed_where_the_web_app_allows_it() {
        for one in expected()["allowed"].as_array().expect("cases") {
            let detail: Detail = read(&one["detail"]);
            let got: Vec<&str> = ACTIONS
                .iter()
                .copied()
                .filter(|action| can_perform(&detail, action))
                .collect();
            assert_eq!(got, strings(&one["may"]), "{}", one["detail"]);
        }
    }

    #[test]
    fn a_reason_is_shown_as_the_web_app_shows_it() {
        for one in expected()["failures"].as_array().expect("cases") {
            let raw = one["raw"].as_str().expect("words");
            assert_eq!(
                readable_failure(raw, "hint"),
                one["said"].as_str().expect("words"),
                "{raw}"
            );
        }
    }

    const ACTIONS: [&str; 11] = [
        "merge",
        "ready",
        "draft",
        "close",
        "reopen",
        "update-branch",
        "enable-auto-merge",
        "disable-auto-merge",
        "revert",
        "delete-branch",
        "approve-workflows",
    ];

    #[test]
    fn the_notices_name_what_the_forge_calls_it() {
        assert_eq!(done_words("close", "gitlab"), "Merge request closed");
        assert_eq!(
            failed_words("merge", "github"),
            "Could not merge this pull request"
        );
        assert!(hint_words("revert", "gitlab").contains("this merge request was"));
    }
}
