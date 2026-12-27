//! A thread's pull request: which one the card shows, what its page reads and what merging it
//! sends (`ThreadDetailsPrRows`, `pullRequestDetail.logic`, `pullRequestActions`).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::lenient;
use crate::time::{Millis, millis};

pub const DETAIL: &str = "pullRequests.detail";
pub const ACTIVITY: &str = "pullRequests.activity";
pub const RUN_ACTION: &str = "pullRequests.runAction";
pub const INVALIDATE: &str = "pullRequests.invalidate";
pub const STACK: &str = "pullRequests.stack";

/// `linkedPullRequest` and `branchPullRequest` of a thread's row.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Linked {
    pub repository: String,
    pub number: u64,
    pub url: String,
}

/// One of a thread's `pullRequests`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    pub host: Option<String>,
    pub repository: String,
    pub number: u64,
    pub url: String,
    pub source: String,
    pub linked_at: String,
    pub snapshot: Option<Snapshot>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub title: String,
    pub state: String,
    pub is_draft: bool,
    pub updated_at: Option<String>,
}

/// The pull request a thread's card names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullRef {
    pub repository: String,
    pub number: u64,
    pub url: String,
    pub host: Option<String>,
    pub title: Option<String>,
    /// `open`, `closed` or `merged`, where the thread's row says it.
    pub state: Option<String>,
}

impl PullRef {
    /// `#12: Title`.
    #[must_use]
    pub fn label(&self) -> String {
        match self.title.as_deref().map(str::trim) {
            Some(title) if !title.is_empty() => format!("#{}: {title}", self.number),
            _ => format!("#{}", self.number),
        }
    }
}

/// The current one of the thread's links, else the one linked by hand, else the branch's.
///
/// Of several open links the web app takes the top of a stack; here the newest link wins.
#[must_use]
pub fn of_thread(
    links: &[Link],
    linked: Option<&Linked>,
    branch: Option<&Linked>,
) -> Option<PullRef> {
    let visible = || links.iter().filter(|link| link.source != "stack-dismissed");
    let open = |link: &&Link| {
        link.snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.state == "open")
    };
    let newest_open = visible()
        .filter(open)
        .max_by_key(|link| millis(&link.linked_at));
    let current = newest_open.or_else(|| {
        visible().max_by_key(|link| {
            let updated = link.snapshot.as_ref().and_then(|s| s.updated_at.as_ref());
            millis(updated.unwrap_or(&link.linked_at))
        })
    });
    if let Some(link) = current {
        let snapshot = link.snapshot.as_ref();
        return Some(PullRef {
            repository: link.repository.clone(),
            number: link.number,
            url: link.url.clone(),
            host: link.host.clone(),
            title: snapshot.map(|snapshot| snapshot.title.clone()),
            state: snapshot.map(|snapshot| snapshot.state.clone()),
        });
    }
    linked.or(branch).map(|found| PullRef {
        repository: found.repository.clone(),
        number: found.number,
        url: found.url.clone(),
        ..PullRef::default()
    })
}

/// The branch's change request as the git status names it. Its repository is in its address:
/// GitHub's and Forgejo's `…/pull(s)/n`, GitLab's `…/-/merge_requests/n` and Bitbucket's
/// `…/pull-requests/n`.
#[must_use]
pub fn of_branch(number: u64, url: &str, title: String, state: String) -> Option<PullRef> {
    let address = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = address.split_once('/')?;
    let repository = ["/pull/", "/pulls/", "/-/merge_requests/", "/pull-requests/"]
        .iter()
        .find_map(|mark| path.split_once(mark))
        .map(|(repository, _)| repository)?;
    Some(PullRef {
        repository: repository.to_owned(),
        number,
        url: url.to_owned(),
        host: Some(host.to_owned()),
        title: Some(title),
        state: Some(state),
    })
}

/// The payload of `pullRequests.detail` and `pullRequests.activity`.
#[must_use]
pub fn reference(project: &str, repository: &str, number: u64, host: Option<&str>) -> Value {
    let mut payload = json!({
        "projectId": project, "repository": repository, "number": number,
    });
    if let Some(host) = host {
        payload["host"] = host.into();
    }
    payload
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Actor {
    pub login: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Check {
    pub name: String,
    pub status: String,
    pub description: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "startedAt")]
    pub started_at: Option<String>,
    #[serde(rename = "completedAt")]
    pub completed_at: Option<String>,
}

impl Check {
    /// What a list says of it (`pullRequestCheckStatusLabel`).
    #[must_use]
    pub fn status_words(&self) -> &'static str {
        match self.status.as_str() {
            "pending" => "Running",
            "action-required" if self.waits_for_approval() => "Awaiting approval",
            "action-required" => "Awaiting action",
            "success" => "Passed",
            "failure" => "Failed",
            "cancelled" => "Cancelled",
            "skipped" => "Skipped",
            _ => "Neutral",
        }
    }

    /// Whether it needs a person, runs, or is over: 0, 1 and 2 (`groupPullRequestChecks`).
    #[must_use]
    pub fn stage(&self) -> u8 {
        match self.status.as_str() {
            "failure" | "cancelled" | "action-required" => 0,
            "pending" => 1,
            _ => 2,
        }
    }

    /// A run of a workflow that waits to be let run.
    pub(crate) fn waits_for_approval(&self) -> bool {
        self.status == "action-required"
            && self.url.as_deref().is_some_and(|url| {
                url.split_once("/actions/runs/").is_some_and(|(_, rest)| {
                    let id = rest.split('/').next().unwrap_or_default();
                    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Abilities {
    pub actions: Vec<String>,
    pub merge_methods: Vec<String>,
    #[serde(deserialize_with = "lenient::rows")]
    pub update_methods: Vec<String>,
    pub delete_branch: Option<bool>,
    /// The host has a page of what was built for it.
    pub artifacts: Option<bool>,
    /// The host has stacks of pull requests, and merges them.
    #[serde(deserialize_with = "lenient::or_default")]
    pub stacks: bool,
    #[serde(deserialize_with = "lenient::or_default")]
    pub stack_actions: bool,
    /// The host arms auto-merge for a layer and all below it.
    #[serde(deserialize_with = "lenient::or_default")]
    pub stack_auto_merge: bool,
    /// The person may rebase the stack.
    #[serde(deserialize_with = "lenient::or_default")]
    pub stack_rebase: bool,
    pub comment: bool,
    /// The person may resolve threads; for the host's own abilities see `review`.
    pub resolve: bool,
    /// The reviews the person may give; the host's are in `review`.
    pub verdicts: Vec<String>,
    pub review: ReviewAbilities,
    pub reactions: Option<bool>,
    /// The person's approval is kept and not counted.
    pub approval_advisory: Option<bool>,
    /// There is a diff to read.
    pub diff: bool,
    /// Where marks of viewed files are kept, `host` or `environment`; none where they cannot be.
    pub viewed_files: Option<String>,
    /// The host has labels; of the person, that they may change them.
    pub labels: Option<bool>,
    /// Who the host can be asked to have review it.
    pub reviewers: ReviewerAbilities,
    /// The person may ask for a review.
    pub request_reviewers: bool,
    /// What the host lets be rewritten.
    pub edit: Option<EditAbilities>,
    pub edit_change_request: Option<bool>,
    /// The person may switch whether maintainers may push to the branch.
    pub maintainer_edits: Option<bool>,
    /// What a markdown field completes: logins after `@`, and after which other signs.
    pub mentions: Option<bool>,
    #[serde(deserialize_with = "lenient::rows")]
    pub reference_sigils: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewerAbilities {
    pub request: bool,
    pub list_candidates: bool,
    pub search_candidates: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct EditAbilities {
    pub change_request: bool,
    pub comment: bool,
    #[serde(deserialize_with = "lenient::or_default")]
    pub maintainer_edits: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ReviewAbilities {
    pub reply: bool,
    pub resolve: bool,
    pub verdicts: Vec<String>,
    /// A comment can be left on a line of the diff, and on a range of them.
    #[serde(rename = "inlineComment")]
    pub inline_comment: bool,
    #[serde(rename = "rangeComment")]
    #[serde(deserialize_with = "lenient::or_default")]
    pub range_comment: bool,
}

/// Where the host's merge queue has it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Queued {
    pub state: String,
    pub position: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MergeCapabilities {
    pub merge: bool,
    pub squash: bool,
    pub rebase: bool,
    #[serde(rename = "fast-forward")]
    #[serde(deserialize_with = "lenient::or_default")]
    pub fast_forward: bool,
}

/// What `pullRequests.detail` answers, as far as the page shows it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Detail {
    /// `github`, `gitlab` and so on.
    pub provider: String,
    pub title: String,
    pub body: String,
    pub url: String,
    /// The folder of the repository on the server.
    pub workspace_root: String,
    /// `owner/name` on the host.
    pub repository: String,
    pub author: Option<Actor>,
    pub state: String,
    pub is_draft: bool,
    pub mergeability: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub head_branch: String,
    pub head_sha: Option<String>,
    /// Where the source branch lives: another repository than this one for a fork.
    pub head_repository_name_with_owner: Option<String>,
    pub base_branch: String,
    pub updated_at: Option<String>,
    pub created_at: String,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    pub checks: Vec<Check>,
    pub capabilities: Abilities,
    pub viewer_permissions: Abilities,
    pub merge_capabilities: MergeCapabilities,
    /// The host merges it by itself once its conditions are met.
    pub auto_merge_enabled: Option<bool>,
    pub auto_merge_method: Option<String>,
    pub merge_queue: Option<Queued>,
    /// `behind`, `up-to-date`, where the host compared it with its base.
    pub base_comparison: Option<String>,
    pub behind_by: Option<u64>,
    pub workflow_approvals_required: Option<u64>,
    /// When the server saw it so.
    pub observed_at: Option<Millis>,
    /// Who is signed in on the host.
    pub viewer: Option<String>,
    /// `private`, where the host has private requests and names it.
    pub visibility: Option<String>,
    /// Whether maintainers may push to the branch of this request.
    pub maintainer_can_modify: Option<bool>,
    #[serde(deserialize_with = "lenient::rows")]
    pub labels: Vec<crate::issues::Label>,
    #[serde(deserialize_with = "lenient::rows")]
    pub reviewers: Vec<Actor>,
    /// `approved`, `review-required`, where the host has rules that decide it.
    pub review_decision: Option<String>,
}

impl Detail {
    /// The ways this one may be merged now; empty where the button is not shown.
    #[must_use]
    pub fn merge_methods(&self) -> Vec<&str> {
        let may = |who: &Abilities| who.actions.iter().any(|action| action == "merge");
        if self.state != "open"
            // One the host merges by itself may still be merged now; a queued one not.
            || self.merge_queue.is_some()
            || self.is_draft
            || self.mergeability == "conflicting"
            || !may(&self.capabilities)
            || !may(&self.viewer_permissions)
        {
            return Vec::new();
        }
        let allowed = &self.merge_capabilities;
        self.capabilities
            .merge_methods
            .iter()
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

    /// The host is already going to merge it: what stands where the button would
    /// (`armedAutoMergeLabel`).
    #[must_use]
    pub fn waiting_words(&self) -> Option<String> {
        if self.state != "open" {
            return None;
        }
        if let Some(queue) = &self.merge_queue {
            let state = match queue.state.as_str() {
                "queued" => "waiting",
                "mergeable" => "ready to merge",
                "unmergeable" => "cannot merge",
                "locked" => "locked",
                _ => "awaiting checks",
            };
            return Some(format!("Queued (#{}, {state})", queue.position));
        }
        if self.auto_merge_enabled != Some(true) {
            return None;
        }
        let words = match self.auto_merge_method.as_deref() {
            Some("merge") => "Auto-merge (merge)",
            Some("squash") => "Auto-merge (squash and merge)",
            Some("rebase") => "Auto-merge (rebase and merge)",
            Some("fast-forward") => "Auto-merge (fast-forward merge)",
            _ => "Auto-merge",
        };
        Some(words.to_owned())
    }

    /// Whether a stack it is in would be what gets merged, which only the host can say.
    #[must_use]
    pub fn may_be_stacked(&self) -> bool {
        self.capabilities.stacks && self.capabilities.stack_actions
    }

    /// What the second press answers, which names checks that have not passed.
    #[must_use]
    pub fn merge_question(&self) -> String {
        let unpassed = self
            .checks
            .iter()
            .any(|check| matches!(check.status.as_str(), "failure" | "cancelled" | "pending"));
        if !unpassed {
            return "Confirm merge?".to_owned();
        }
        let failed = self
            .checks
            .iter()
            .filter(|check| matches!(check.status.as_str(), "failure" | "cancelled"))
            .count();
        let (count, what) = if failed > 0 {
            (failed, "failing")
        } else {
            let running = self.checks.iter().filter(|c| c.status == "pending").count();
            (running, "running")
        };
        format!("Merge with {count} of {} {what}?", self.checks.len())
    }

    /// `Draft`, `Open`, `Merged` or `Closed`.
    #[must_use]
    pub fn state_words(&self) -> &'static str {
        match self.state.as_str() {
            "merged" => "Merged",
            "closed" => "Closed",
            _ if self.is_draft => "Draft",
            _ => "Open",
        }
    }

    /// Whether the branches can be put together.
    #[must_use]
    pub fn conflicts_words(&self) -> String {
        let base = &self.base_branch;
        match self.mergeability.as_str() {
            "conflicting" => format!("Conflicts with {base}"),
            "unknown" => format!("Checking for conflicts with {base}"),
            _ => format!("No conflicts with {base}"),
        }
    }
}

/// `PULL_REQUEST_MERGE_METHOD_LABELS`.
#[must_use]
pub fn method_words(method: &str) -> &'static str {
    match method {
        "squash" => "Squash and merge",
        "rebase" => "Rebase and merge",
        "fast-forward" => "Fast-forward merge",
        _ => "Merge",
    }
}

/// The way merging is preselected (`resolvePullRequestMergeMethod`): the one chosen on this
/// page, else the project's default, else the one chosen last, else the first allowed.
#[must_use]
pub fn preselected<'a>(allowed: &[&'a str], wanted: [Option<&str>; 3]) -> Option<&'a str> {
    { wanted.into_iter().flatten() }
        .find_map(|wanted| allowed.iter().find(|allowed| **allowed == wanted))
        .or_else(|| allowed.first())
        .copied()
}

/// The project's `pullRequestMergeMethod` in the answer of `server.getConfig`.
#[must_use]
pub fn default_method<'a>(config: &'a Value, project: &str) -> Option<&'a str> {
    let server = &config["settings"];
    match &server["projectSettingsOverrides"][project]["pullRequestMergeMethod"] {
        Value::Null => server["pullRequestMergeMethod"].as_str(),
        own => own.as_str(),
    }
}

/// The payload that merges, only while the head is still the one that was read.
#[must_use]
pub fn merge_payload(mut reference: Value, method: &str, head: Option<&str>) -> Value {
    reference["action"] = "merge".into();
    reference["mergeMethod"] = method.into();
    if let Some(head) = head {
        reference["expectedHeadSha"] = head.into();
    }
    reference
}

/// `summarizePullRequestChecks`.
#[must_use]
pub fn checks_words(checks: &[Check]) -> String {
    let total = checks.len();
    if total == 0 {
        return "No checks reported".to_owned();
    }
    let count = |statuses: &[&str]| {
        checks
            .iter()
            .filter(|check| statuses.contains(&check.status.as_str()))
            .count()
    };
    let failed = count(&["failure", "cancelled"]);
    if failed > 0 {
        return format!("{failed} of {total} failing");
    }
    let workflows = checks.iter().filter(|c| c.waits_for_approval()).count();
    let others = count(&["action-required"]) - workflows;
    let plural = |count: usize, word: &str| {
        let ending = if count == 1 { "" } else { "s" };
        format!("{count} {word}{ending}")
    };
    match (workflows, others) {
        (0, 0) => {}
        (0, others) => return format!("{} awaiting action", plural(others, "check")),
        (workflows, 0) => return format!("{} awaiting approval", plural(workflows, "workflow")),
        (workflows, others) => {
            return format!(
                "{} and {} awaiting action",
                plural(workflows, "workflow"),
                plural(others, "check")
            );
        }
    }
    let pending = count(&["pending"]);
    if pending > 0 {
        return format!("{pending} of {total} running");
    }
    // Skipped and neutral runs count as passed here, as they do in the readiness card.
    let passed = count(&["success", "skipped", "neutral"]);
    if passed == total {
        "All checks passed".to_owned()
    } else {
        format!("{passed} of {total} passing")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(number: u64, linked_at: &str, state: &str) -> Link {
        Link {
            repository: "keeper/lamp".to_owned(),
            number,
            linked_at: linked_at.to_owned(),
            source: "agent".to_owned(),
            snapshot: (!state.is_empty()).then(|| Snapshot {
                title: format!("Number {number}"),
                state: state.to_owned(),
                ..Snapshot::default()
            }),
            ..Link::default()
        }
    }

    #[test]
    fn the_card_names_the_newest_open_link_before_the_others() {
        let links = [
            link(1, "2026-01-01T00:00:00Z", "open"),
            link(2, "2026-01-03T00:00:00Z", "merged"),
            link(3, "2026-01-02T00:00:00Z", "open"),
        ];
        let found = of_thread(&links, None, None).expect("one of them");
        assert_eq!(found.label(), "#3: Number 3");
        let merged = of_thread(&links[1..2], None, None).expect("the merged one");
        assert_eq!(merged.state.as_deref(), Some("merged"));
        let branch = Linked {
            repository: "keeper/lamp".to_owned(),
            number: 9,
            url: "https://example.invalid/9".to_owned(),
        };
        let mut dismissed = link(4, "2026-01-01T00:00:00Z", "open");
        dismissed.source = "stack-dismissed".to_owned();
        let found = of_thread(&[dismissed], None, Some(&branch)).expect("the branch's");
        assert_eq!(found.label(), "#9");
    }

    #[test]
    fn the_address_of_a_branchs_request_says_its_repository() {
        for (url, repository) in [
            ("https://github.com/keeper/lamp/pull/3", "keeper/lamp"),
            (
                "https://git.example.invalid/a/b/c/-/merge_requests/3",
                "a/b/c",
            ),
            (
                "https://bitbucket.org/keeper/lamp/pull-requests/3",
                "keeper/lamp",
            ),
        ] {
            let found = of_branch(3, url, "T".to_owned(), "open".to_owned()).expect("read");
            assert_eq!(found.repository, repository);
        }
        assert_eq!(of_branch(3, "nowhere", String::new(), String::new()), None);
    }

    fn check(status: &str, url: Option<&str>) -> Check {
        Check {
            status: status.to_owned(),
            url: url.map(str::to_owned),
            ..Check::default()
        }
    }

    #[test]
    fn the_checks_are_summed_up_by_what_matters_most() {
        assert_eq!(checks_words(&[]), "No checks reported");
        let passed = [check("success", None), check("skipped", None)];
        assert_eq!(checks_words(&passed), "All checks passed");
        let failing = [check("failure", None), check("pending", None)];
        assert_eq!(checks_words(&failing), "1 of 2 failing");
        let running = [check("success", None), check("pending", None)];
        assert_eq!(checks_words(&running), "1 of 2 running");
        let run = "https://example.invalid/o/r/actions/runs/12/job/3";
        let waiting = [
            check("action-required", Some(run)),
            check("action-required", None),
        ];
        assert_eq!(
            checks_words(&waiting),
            "1 workflow and 1 check awaiting action"
        );
    }

    #[test]
    fn merging_is_offered_only_where_it_can_happen() {
        let detail: Detail = serde_json::from_value(json!({
            "state": "open", "isDraft": false, "mergeability": "mergeable",
            "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash", "rebase"]},
            "viewerPermissions": {"actions": ["merge"]},
            "mergeCapabilities": {"merge": false, "squash": true, "rebase": true},
        }))
        .expect("a detail");
        assert_eq!(detail.merge_methods(), ["squash", "rebase"]);
        let mut draft = detail.clone();
        draft.is_draft = true;
        assert!(draft.merge_methods().is_empty());
        let reference = reference("p1", "keeper/lamp", 3, None);
        assert_eq!(
            merge_payload(reference, "squash", Some("abc")),
            json!({"projectId": "p1", "repository": "keeper/lamp", "number": 3,
                "action": "merge", "mergeMethod": "squash", "expectedHeadSha": "abc"})
        );
    }

    fn mergeable(extra: Value) -> Detail {
        let mut detail = json!({
            "state": "open", "mergeability": "mergeable",
            "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash"]},
            "viewerPermissions": {"actions": ["merge"]},
            "mergeCapabilities": {"merge": true, "squash": true},
        });
        for (key, value) in extra.as_object().expect("an object") {
            detail[key] = value.clone();
        }
        serde_json::from_value(detail).expect("a detail")
    }

    #[test]
    fn one_that_the_host_is_going_to_merge_offers_no_merge() {
        assert_eq!(mergeable(json!({})).merge_methods(), ["merge", "squash"]);
        assert_eq!(mergeable(json!({})).waiting_words(), None);
        let queued = mergeable(json!({"mergeQueue": {"state": "awaiting-checks", "position": 2}}));
        assert_eq!(queued.merge_methods(), Vec::<&str>::new());
        assert_eq!(
            queued.waiting_words().as_deref(),
            Some("Queued (#2, awaiting checks)")
        );
        let armed = mergeable(json!({"autoMergeEnabled": true, "autoMergeMethod": "squash"}));
        assert_eq!(armed.merge_methods(), ["merge", "squash"]);
        assert_eq!(
            armed.waiting_words().as_deref(),
            Some("Auto-merge (squash and merge)")
        );
    }

    #[test]
    fn the_question_names_the_checks_that_have_not_passed() {
        let checks = |statuses: &[&str]| {
            let checks: Vec<Value> = statuses
                .iter()
                .map(|status| json!({"name": "c", "status": status}))
                .collect();
            mergeable(json!({ "checks": checks })).merge_question()
        };
        assert_eq!(checks(&["success", "skipped"]), "Confirm merge?");
        assert_eq!(
            checks(&["success", "pending"]),
            "Merge with 1 of 2 running?"
        );
        assert_eq!(
            checks(&["failure", "pending", "cancelled"]),
            "Merge with 2 of 3 failing?"
        );
    }

    #[test]
    fn the_projects_method_comes_before_the_one_chosen_last() {
        let allowed = ["merge", "squash", "rebase"];
        let found = |wanted| preselected(&allowed, wanted);
        assert_eq!(found([None, None, None]), Some("merge"));
        assert_eq!(
            found([None, Some("squash"), Some("rebase")]),
            Some("squash")
        );
        assert_eq!(
            found([Some("rebase"), Some("squash"), None]),
            Some("rebase")
        );
        assert_eq!(
            found([None, Some("fast-forward"), Some("rebase")]),
            Some("rebase")
        );
        let config = json!({"settings": {"pullRequestMergeMethod": "squash",
            "projectSettingsOverrides": {"p": {"pullRequestMergeMethod": "rebase"}}}});
        assert_eq!(default_method(&config, "p"), Some("rebase"));
        assert_eq!(default_method(&config, "q"), Some("squash"));
    }
}
