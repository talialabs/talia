//! What one read of a watched pull request is news of, and the watch from then
//! on (`evaluatePullRequestWatch`, `pullRequestWatch.ts`).

use serde::Deserialize;
use talia_contracts::{
    ThreadPullRequestWatch as Watch, ThreadPullRequestWatchAwaitingBaseline as Baseline,
    TrimmedNonEmptyString,
};
use talia_prims::{DateTimeUtc, js};

/// Bounds consecutive comment-only wakes to stop bot reply loops; check,
/// conflict or push news resets it.
pub(crate) const WAKE_LIMIT: u64 = 10;
/// How long a head may go without any check before the agent is told none
/// reported, or without one its branch requires.
pub(crate) const NO_CHECKS_MS: i64 = talia_kernel::MISSING_CHECK_MS;
/// Stands in `checksAwaitedSince` once a head's thread was told that a required
/// check never reported, and stays until a push starts anew. It is before 1970,
/// which no wait begins at: a test's clock may stand at 0.
pub(crate) const MISSING_TOLD: &str = "1969-12-31T23:59:59.999Z";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Capabilities {
    #[serde(default)]
    pub checks_always_report: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Check {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub required: Option<bool>,
    #[serde(default)]
    pub placeholder: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Author {
    pub login: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Removal {
    pub id: String,
    pub removed_at: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// What the watch reads of a pull request's detail.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Detail {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub mergeability: String,
    #[serde(default)]
    pub viewer: Option<String>,
    #[serde(default)]
    pub author: Option<Author>,
    #[serde(default)]
    pub rebase_required: Option<bool>,
    #[serde(default)]
    pub merge_queue_removal: Option<Removal>,
    #[serde(default)]
    pub base_branch: String,
    #[serde(default)]
    pub merge_commit_sha: Option<String>,
    #[serde(default)]
    pub merged_by: Option<Author>,
    /// Checks the base branch requires that the head does not list yet. Only
    /// the watch's read of GitHub says this.
    #[serde(default)]
    pub missing_required_checks: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Remark {
    pub id: String,
    #[serde(default)]
    pub author: Option<Author>,
    #[serde(default)]
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub edited_at: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub review_state: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

impl Remark {
    pub(crate) fn active_at(&self) -> &str {
        self.edited_at.as_deref().unwrap_or(&self.created_at)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Change {
    ChecksFailed(Vec<Check>),
    ChecksPassed { count: usize, required: bool },
    ChecksFinished { passed: usize, failing: Vec<Check> },
    ChecksAwaitingApproval(Vec<Check>),
    Remarks(Vec<Remark>),
    NoChecks { minutes: i64 },
    RequiredMissing { names: Vec<String>, minutes: i64 },
    Conflicting,
    NeedsRebase,
    MergeQueueRemoved { reason: Option<String> },
}

impl Change {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::ChecksFailed(_) => "checks-failed",
            Self::ChecksPassed { .. } => "checks-passed",
            Self::ChecksFinished { .. } => "checks-finished",
            Self::ChecksAwaitingApproval(_) => "checks-awaiting-approval",
            Self::Remarks(_) => "remarks",
            Self::NoChecks { .. } => "no-checks",
            Self::RequiredMissing { .. } => "checks-missing",
            Self::Conflicting => "conflicting",
            Self::NeedsRebase => "needs-rebase",
            Self::MergeQueueRemoved { .. } => "merge-queue-removed",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Report {
    pub changes: Vec<Change>,
    pub next: Watch,
    /// Comments alone woke the thread too often; the watch ends.
    pub exhausted: bool,
}

pub(crate) fn failed(check: &Check) -> bool {
    matches!(check.status.as_str(), "failure" | "cancelled")
}

/// A GitHub Actions job's URL extends its workflow run's URL; their names need
/// not match.
fn workflow_run_of(url: Option<&str>) -> Option<&str> {
    let url = url?;
    // `^.*\/actions\/runs\/\d+`, the greedy `.*` taking the last match.
    let marker = "/actions/runs/";
    let mut upto = url.len();
    while let Some(at) = url[..upto].rfind(marker) {
        let digits = url[at + marker.len()..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if digits > 0 && !url[..at].contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return Some(&url[..at + marker.len() + digits]);
        }
        upto = at + marker.len() - 1;
    }
    None
}

fn approval_key(check: &Check) -> String {
    workflow_run_of(check.url.as_deref())
        .unwrap_or(&check.name)
        .to_owned()
}

/// CodeRabbit answering that it was asked to review says nothing to act on.
fn is_review_acknowledgement(remark: &Remark) -> bool {
    static SAID: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"<!-- This is an auto-generated reply by CodeRabbit -->[\s\S]*?<summary>[^\p{L}<]*Actions? performed</summary>\s*(?:<dl>\s*<dd>\s*<br>\s*)?(?:Full review|Review) triggered\.",
        )
        .ok()
    });
    let Some(author) = &remark.author else {
        return false;
    };
    let login = js::to_lower_case(&author.login);
    login.strip_suffix("[bot]").unwrap_or(&login) == "coderabbitai"
        && SAID
            .as_ref()
            .is_some_and(|said| said.is_match(&js::slice(&remark.body, 0, Some(1_000))))
}

fn millis(text: &str) -> Option<i64> {
    DateTimeUtc::parse(text).map(DateTimeUtc::millis)
}

fn at(millis: i64) -> Option<String> {
    DateTimeUtc::from_millis(millis).map(|at| at.to_string())
}

/// To the nearest whole one.
fn minutes(millis: i64) -> i64 {
    (millis + 30_000).div_euclid(60_000)
}

fn texts(list: &[TrimmedNonEmptyString]) -> Vec<String> {
    list.iter().map(|text| text.as_str().to_owned()).collect()
}

/// As the stored form has them; a blank name is no name.
fn stored(list: &[String]) -> Vec<TrimmedNonEmptyString> {
    list.iter()
        .filter_map(|text| TrimmedNonEmptyString::new(text.clone()).ok())
        .collect()
}

fn flat<T: Clone>(field: &Option<Option<T>>) -> Option<T> {
    field.clone().flatten()
}

pub(crate) fn evaluate(
    watch: &Watch,
    detail: &Detail,
    remarks: Option<&[Remark]>,
    now: i64,
) -> Report {
    let mut changes = Vec::new();
    let watched_head = watch.head_sha.as_ref().map(TrimmedNonEmptyString::as_str);
    // A read without a head says nothing about pushes, so it keeps the last
    // known one.
    let head_sha = detail.head_sha.as_deref().or(watched_head);
    let head_moved = watched_head.is_some() && head_sha != watched_head;
    let baseline = flat(&watch.awaiting_baseline);
    let checks_baseline = baseline.is_some() && !head_moved;
    let watched_pending = flat(&watch.checks_pending);
    // A host lists a check only once its job exists, so a required one that is
    // not listed is still to come.
    let missing = &detail.missing_required_checks;

    // Hosts can return no checks on read failure; preserve prior state.
    let carried = |list: Vec<String>| if head_moved { Vec::new() } else { list };
    let mut failed_checks = carried(texts(&watch.failed_checks));
    let mut passed = !head_moved && watch.passed;
    let mut passed_checks = carried(texts(&watch.passed_checks));
    let mut owed_checks = carried(texts(&flat(&watch.owed_checks).unwrap_or_default()));
    let owed_before = owed_checks.clone();
    let mut awaiting_approval = carried(texts(&flat(&watch.awaiting_approval).unwrap_or_default()));
    let mut approval_announced = !head_moved && flat(&watch.approval_announced).unwrap_or(false);
    // A watch with no answer (saved before the field, or since a push) waits
    // only while the clock below runs.
    let mut checks_pending = !head_moved
        && watched_pending.unwrap_or_else(|| flat(&watch.checks_awaited_since).is_some());
    // An unavailable approval read cannot establish success or that no checks
    // exist.
    let unread = detail.checks.iter().any(|c| c.placeholder == Some(true));
    let checks: Vec<&Check> = detail
        .checks
        .iter()
        .filter(|c| c.placeholder != Some(true))
        .collect();
    let failing: Vec<&Check> = checks.iter().copied().filter(|c| failed(c)).collect();
    let awaiting: Vec<&Check> = checks
        .iter()
        .copied()
        .filter(|c| c.status == "action-required")
        .collect();
    let failed_before = failed_checks.clone();
    let newly_failed: Vec<&Check> = failing
        .iter()
        .copied()
        .filter(|c| !failed_before.contains(&c.name))
        .collect();
    let mut told_failed = false;
    if !checks.is_empty() {
        // A run awaiting approval waits on a person, like a review, so only
        // running checks count. An unfinished baseline read keeps the seed
        // below for the next one.
        checks_pending = checks.iter().any(|c| c.status == "pending")
            || (checks_baseline && unread && watched_pending == Some(true));
        // The baseline hides failures from before the watch, but CI running at
        // the start can fail before the first read.
        told_failed =
            !newly_failed.is_empty() && (!checks_baseline || watched_pending == Some(true));
        if told_failed {
            let list = newly_failed.iter().map(|c| (*c).clone()).collect();
            changes.push(Change::ChecksFailed(list));
        }
        if !approval_announced && !awaiting.is_empty() {
            if !checks_baseline {
                let list = awaiting.iter().map(|c| (*c).clone()).collect();
                changes.push(Change::ChecksAwaitingApproval(list));
            }
            approval_announced = true;
        }
        failed_checks = failing.iter().map(|c| c.name.clone()).collect();

        // Approval reads can omit gated runs. Keep each hold until its jobs
        // finish.
        let mut awaiting_now: Vec<String> = Vec::new();
        for key in awaiting.iter().map(|c| approval_key(c)) {
            if !awaiting_now.contains(&key) {
                awaiting_now.push(key);
            }
        }
        let name_unfinished = |name: &str| {
            let mut matching = checks.iter().filter(|c| c.name == name).peekable();
            matching.peek().is_none()
                || matching.any(|c| matches!(c.status.as_str(), "pending" | "action-required"))
        };
        // GitHub deduplicates jobs across runs, so a visible pending job may
        // hide one in an awaited run. A pending check without a URL could be
        // such a job; one with another host's URL cannot.
        let jobs_pending = checks.iter().any(|c| {
            c.status == "pending"
                && (c.url.is_none() || workflow_run_of(c.url.as_deref()).is_some())
        });
        let finished: Vec<&str> = checks
            .iter()
            .filter(|_| !jobs_pending)
            .filter(|c| !matches!(c.status.as_str(), "action-required" | "pending"))
            .filter_map(|c| workflow_run_of(c.url.as_deref()))
            .collect();
        let held: Vec<String> = awaiting_approval
            .iter()
            .filter(|key| !awaiting_now.contains(key))
            .filter(|key| {
                if workflow_run_of(Some(key)) == Some(key.as_str()) {
                    !finished.contains(&key.as_str())
                } else {
                    name_unfinished(key)
                }
            })
            .cloned()
            .collect();
        awaiting_approval = awaiting_now;
        awaiting_approval.extend(held);
    }
    let required: Vec<&Check> = checks
        .iter()
        .copied()
        .filter(|c| c.required == Some(true))
        .collect();
    let gate = if required.is_empty() && missing.is_empty() {
        &checks
    } else {
        &required
    };
    let passed_now = awaiting_approval.is_empty()
        && missing.is_empty()
        && gate.iter().all(|c| c.status != "pending" && !failed(c));
    if !checks.is_empty() && !(unread && passed_now) {
        let gate_names: Vec<String> = gate.iter().map(|c| c.name.clone()).collect();
        // A pass told on this head stays told through reruns until a gate check
        // fails.
        let told = if passed && passed_checks.is_empty() {
            gate_names.clone()
        } else {
            passed_checks.clone()
        };
        let gate_failed = gate.iter().any(|c| failed(c));
        // Checks can start and finish between sweeps; a new name in the gate is
        // news.
        let gate_grew = gate_names.iter().any(|name| !told.contains(name));
        // Other checks still pending when required ones passed are owed one
        // wake when all settle. Only those are owed, so later advisory churn
        // never wakes. One turned required is gate news.
        let owed: Vec<String> = if !gate_failed && !told.is_empty() {
            checks
                .iter()
                .filter(|c| c.required != Some(true) && owed_checks.contains(&c.name))
                .map(|c| c.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        let settled = failing.is_empty()
            && awaiting_approval.is_empty()
            && missing.is_empty()
            && checks.iter().all(|c| c.status != "pending");
        owed_checks = owed.clone();
        if passed_now && (told.is_empty() || gate_grew) {
            // CI running at the start that has since settled green is news. The
            // start rollup can be pending only on optional checks, so a passed
            // gate alone is not.
            if !checks_baseline || (watched_pending == Some(true) && settled) {
                changes.push(Change::ChecksPassed {
                    count: gate.len(),
                    required: !required.is_empty(),
                });
            }
            owed_checks = if required.is_empty() {
                Vec::new()
            } else {
                checks
                    .iter()
                    .filter(|c| c.required != Some(true) && c.status == "pending")
                    .map(|c| c.name.clone())
                    .collect()
            };
        } else if settled && !owed.is_empty() {
            changes.push(Change::ChecksPassed {
                count: checks.len(),
                required: false,
            });
            owed_checks = Vec::new();
        } else if gate_failed {
            // A failed gate never sends the passed wake. A failure seen while
            // other checks run, or a rerun, owes one wake once all have
            // finished; one first told after the others finished gets it now.
            // When every check failed, the failed wake lists all of CI. Only
            // emptiness of the owed list matters, and the failed checks are
            // never empty.
            let rerun = failed_before
                .iter()
                .any(|name| !failed_checks.contains(name));
            let running = unread
                || !missing.is_empty()
                || !awaiting_approval.is_empty()
                || checks
                    .iter()
                    .any(|c| matches!(c.status.as_str(), "pending" | "action-required"));
            if running {
                if !owed_before.is_empty() || rerun || !newly_failed.is_empty() {
                    owed_checks = failed_checks.clone();
                }
            } else if !owed_before.is_empty()
                || rerun
                || (told_failed && failing.len() < checks.len())
            {
                changes.push(Change::ChecksFinished {
                    passed: checks.iter().filter(|c| c.status == "success").count(),
                    failing: failing.iter().map(|c| (*c).clone()).collect(),
                });
            }
        }
        passed = passed_now;
        // Without required checks, told names add up, so a varying check list
        // cannot wake twice.
        passed_checks = if gate_failed {
            Vec::new()
        } else if !passed_now {
            told
        } else if !required.is_empty() {
            gate_names
        } else {
            let mut all = told;
            for name in gate_names {
                if !all.contains(&name) {
                    all.push(name);
                }
            }
            all
        };
    }

    // Only a head never read with checks waits for them; a legacy watch's clock
    // starts at its next push. CI can register late on any host, so every host
    // waits, but running out of time is news only where a host always reports
    // checks: elsewhere an empty list can mean there are none.
    let awaited_before = if head_moved || baseline == Some(Baseline::All) {
        at(now)
    } else {
        flat(&watch.checks_awaited_since)
    };
    let checks_awaited_since = if missing.is_empty() {
        let mut since = awaited_before.filter(|since| checks.is_empty() && since != MISSING_TOLD);
        let awaited_ms = since
            .as_deref()
            .and_then(millis)
            .map_or(0, |since| now - since);
        if !unread && awaited_ms >= NO_CHECKS_MS {
            if detail.capabilities.checks_always_report == Some(true) {
                changes.push(Change::NoChecks {
                    minutes: minutes(awaited_ms),
                });
            }
            since = None;
            checks_pending = false;
        } else if since.is_some() {
            checks_pending = true;
        }
        since
    } else {
        // Nothing runs that a missing check could be waiting for. A run that
        // waits for approval may well be what it waits for.
        let quiet = !unread
            && awaiting_approval.is_empty()
            && checks
                .iter()
                .all(|c| !matches!(c.status.as_str(), "pending" | "action-required"));
        if awaited_before.as_deref() == Some(MISSING_TOLD) {
            checks_pending &= !quiet;
            awaited_before
        } else if !quiet {
            // The wait for it starts when the last of the others has finished.
            None
        } else {
            let since = awaited_before.or_else(|| at(now));
            let awaited_ms = since
                .as_deref()
                .and_then(millis)
                .map_or(0, |since| now - since);
            if awaited_ms >= NO_CHECKS_MS {
                changes.push(Change::RequiredMissing {
                    names: missing.clone(),
                    minutes: minutes(awaited_ms),
                });
                checks_pending = false;
                Some(MISSING_TOLD.to_owned())
            } else {
                checks_pending = true;
                since
            }
        }
    };

    let own = detail
        .viewer
        .as_deref()
        .or(detail.author.as_ref().map(|a| a.login.as_str()))
        .map(js::to_lower_case);
    let through = millis(&watch.remarks_through);
    let seen: Vec<&str> = watch.remark_ids.iter().map(|id| id.as_str()).collect();
    // Hosts can stamp remarks to the second, so remarks at the boundary time
    // are told apart by ID.
    let fresh: Vec<&Remark> = remarks
        .unwrap_or_default()
        .iter()
        .filter(|remark| {
            let (Some(at), Some(through)) = (millis(remark.active_at()), through) else {
                return false;
            };
            (at > through || (at == through && !seen.contains(&remark.id.as_str())))
                && remark.author.as_ref().map(|a| js::to_lower_case(&a.login)) != own
        })
        .collect();
    let actionable: Vec<Remark> = fresh
        .iter()
        .filter(|remark| !is_review_acknowledgement(remark))
        .map(|remark| (*remark).clone())
        .collect();
    if !actionable.is_empty() {
        changes.push(Change::Remarks(actionable));
    }
    let latest = fresh
        .iter()
        .filter_map(|remark| millis(remark.active_at()))
        .chain(through)
        .max();
    let at_latest: Vec<&Remark> = fresh
        .iter()
        .copied()
        .filter(|remark| millis(remark.active_at()) == latest)
        .collect();
    let remarks_through = match at_latest.first() {
        Some(first) if latest != through => first.active_at().to_owned(),
        _ => watch.remarks_through.clone(),
    };
    let mut remark_ids = if latest == through {
        watch.remark_ids.clone()
    } else {
        Vec::new()
    };
    remark_ids.extend(
        at_latest
            .iter()
            .filter_map(|remark| TrimmedNonEmptyString::new(remark.id.clone()).ok()),
    );

    // Like a failed check, a conflict or rebase a push did not resolve is news
    // for the new head.
    let told_conflict = !head_moved && watch.conflicting;
    let first_read = baseline == Some(Baseline::All);
    if !first_read && detail.mergeability == "conflicting" && !told_conflict {
        changes.push(Change::Conflicting);
    }
    let told_rebase = !head_moved && flat(&watch.rebase_required) == Some(true);
    if !first_read && detail.rebase_required == Some(true) && !told_rebase {
        changes.push(Change::NeedsRebase);
    }
    let rebase_required = detail.rebase_required.or_else(|| {
        (!head_moved)
            .then(|| flat(&watch.rebase_required))
            .flatten()
    });
    // "unknown" is a host still computing after a push; only a clean answer
    // clears a conflict.
    let conflicting = if detail.mergeability == "unknown" {
        told_conflict
    } else {
        detail.mergeability == "conflicting"
    };

    // The queue's checks run on a commit of its own, so its head can stay green
    // after the queue drops it. After the first read, IDs avoid comparing the
    // server clock with the host clock. The initial read uses whole seconds to
    // exclude historical removals.
    let removal = detail.merge_queue_removal.as_ref();
    let known_removal = flat(&watch.merge_queue_removal_id);
    if let Some(removal) = removal
        // Merging also records a removal, up to a second before the pull request
        // reads as merged.
        && removal.reason.as_deref() != Some("merged")
        && known_removal.as_ref().map(TrimmedNonEmptyString::as_str) != Some(&removal.id)
        && (watch.merge_queue_removal_id.is_some()
            || matches!(
                (millis(&removal.removed_at), millis(&watch.started_at)),
                (Some(removed), Some(started)) if removed >= started.div_euclid(1000) * 1000
            ))
    {
        changes.push(Change::MergeQueueRemoved {
            reason: removal.reason.clone(),
        });
    }
    // Null records an empty baseline; historical IDs are saved without waking
    // the watch.
    let removal_id = removal
        .and_then(|removal| TrimmedNonEmptyString::new(removal.id.clone()).ok())
        .or(known_removal);

    let comments_only =
        !changes.is_empty() && changes.iter().all(|c| matches!(c, Change::Remarks(_)));
    let progress = head_moved || (!changes.is_empty() && !comments_only);
    let wakes = if progress { 0 } else { watch.wakes } + u64::from(comments_only);
    let keeps_baseline =
        checks_baseline && (unread || (detail.head_sha.is_none() && checks.is_empty()));
    let next = Watch {
        started_at: watch.started_at.clone(),
        head_sha: head_sha.and_then(|sha| TrimmedNonEmptyString::new(sha.to_owned()).ok()),
        failed_checks: stored(&failed_checks),
        passed,
        passed_checks: stored(&passed_checks),
        owed_checks: Some(Some(stored(&owed_checks))),
        awaiting_approval: Some(Some(stored(&awaiting_approval))),
        approval_announced: Some(Some(approval_announced)),
        remarks_through,
        remark_ids,
        conflicting,
        rebase_required: rebase_required.map(Some),
        merge_queue_removal_id: Some(removal_id),
        wakes,
        // Only a read that cannot be trusted to show the checks leaves the
        // baseline to the next one.
        awaiting_baseline: keeps_baseline.then_some(Some(Baseline::Checks)),
        checks_awaited_since: Some(checks_awaited_since),
        checks_pending: Some(Some(checks_pending)),
        pushed_at: None,
        until: watch.until,
        stopped_at: None,
    };
    Report {
        changes,
        next,
        exhausted: comments_only && wakes >= WAKE_LIMIT,
    }
}
