//! What the web app's lines at the end of a thread and over its message field offer to do: force
//! stop an agent that ignores Stop (`presentRunStop`), resume or clear a goal (`goalNowItem`), put
//! the thread's branch back (`resolveLocalCheckoutBranchMismatch`), and what to do about a usage
//! limit (`UsageLimitRecoveryBanner.tsx`).

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::time::{Millis, millis};
use crate::wire::Run;

// Stop.

/// A Stop the provider has not finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunStop {
    pub run: String,
    /// The provider did not confirm it in time, so Force stop is offered.
    pub unresponsive: bool,
    pub requested: Option<Millis>,
    /// The turn is over already: the Stop was for what it left running.
    pub background: bool,
}

/// What of an item says how a Stop goes.
#[derive(Clone, Copy, Debug)]
pub struct Interrupt<'a> {
    pub kind: &'a str,
    pub status: &'a str,
    pub run: Option<&'a str>,
    /// When a `run_interrupt_request` was asked, and whether it went unanswered.
    pub asked: Option<Millis>,
    pub unresponsive: bool,
}

/// The Stop that the thread's running turn, or else its latest one, still waits on.
#[must_use]
pub fn run_stop<'a>(runs: &[Run], items: impl Iterator<Item = Interrupt<'a>>) -> Option<RunStop> {
    let newest = |of: fn(&Run) -> bool| {
        let found = runs.iter().filter(|run| of(run));
        found.max_by_key(|run| run.ordinal)
    };
    let active = newest(|run| matches!(run.status.as_str(), "preparing" | "starting" | "running"));
    let run = active.or_else(|| newest(|run| run.status != "queued"))?;
    let mut request = None;
    for item in items {
        if item.run != Some(run.id.as_str()) || item.status == "cancelled" {
            continue;
        }
        match item.kind {
            "run_interrupt_result" => return None,
            "run_interrupt_request" => request = Some(item),
            _ => {}
        }
    }
    let request = request?;
    if active.is_none() && !request.unresponsive {
        return None;
    }
    Some(RunStop {
        run: run.id.clone(),
        unresponsive: request.unresponsive,
        requested: request.asked,
        background: active.is_none(),
    })
}

/// The request of Force stop, which names the run that ignored Stop so that it cannot hit a newer
/// one. Never sent twice.
pub const FORCE_STOP: &str = "orchestration.forceStopThread";

#[must_use]
pub fn force_stop(thread: &str, run: &str) -> Value {
    json!({"threadId": thread, "runId": run})
}

/// What the web app says of a Force stop that did not simply kill the agent: a title, and for one
/// that is shared more under it.
#[must_use]
pub fn forced(answer: &Value) -> Option<(&'static str, Option<String>)> {
    match answer["outcome"].as_str()? {
        "releasing" => Some(("Turn stopped; the agent is still shutting down", None)),
        "shared" => {
            let others = answer["sharedWithThreadIds"].as_array();
            let shared = match others.map_or(0, Vec::len) {
                0 => "It is shared with other working threads. Stop those to free it.".to_owned(),
                1 => "It is shared with 1 working thread. Stop that thread to free it.".to_owned(),
                others => {
                    format!("It is shared with {others} working threads. Stop those to free it.")
                }
            };
            Some(("Turn stopped; the agent process kept running", Some(shared)))
        }
        _ => None,
    }
}

// Goals.

/// The goal the agent works towards (`OrchestrationV2ProviderGoal`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Goal {
    pub objective: String,
    pub status: String,
    pub tokens_used: Option<u64>,
    pub token_budget: Option<u64>,
    pub time_used_seconds: Option<u64>,
    pub checks: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalLine {
    pub title: String,
    pub usage: Option<String>,
    pub resume: bool,
    pub clear: bool,
}

pub const RESUME_GOAL: &str = "/goal resume";
pub const CLEAR_GOAL: &str = "/goal clear";

/// `driver` is the thread's provider's: the server refuses every goal control of Antigravity, and
/// to resume one of Claude's.
#[must_use]
pub fn goal_line(goal: &Goal, driver: &str, working: bool) -> GoalLine {
    let title = match goal.status.as_str() {
        "active" if !working => "Goal set",
        "paused" => "Goal paused",
        "blocked" => "Goal blocked",
        "usage_limited" => "Goal hit a usage limit",
        "budget_limited" => "Goal reached its token budget",
        "complete" => "Goal complete",
        _ => "Pursuing goal",
    };
    let mut usage = Vec::new();
    if let Some(used) = goal.tokens_used.filter(|used| *used > 0) {
        usage.push(match goal.token_budget {
            None => format!("{} tokens", goal_tokens(used)),
            Some(budget) => {
                format!("{} / {} tokens", goal_tokens(used), goal_tokens(budget))
            }
        });
    }
    if let Some(seconds) = goal.time_used_seconds.filter(|seconds| *seconds >= 60) {
        let length = Millis::try_from(seconds.saturating_mul(1_000)).unwrap_or(Millis::MAX);
        usage.push(crate::time::duration(length));
    }
    match goal.checks {
        Some(0) | None => {}
        Some(1) => usage.push("1 check".to_owned()),
        Some(checks) => usage.push(format!("{checks} checks")),
    }
    let clear = driver != "antigravity";
    GoalLine {
        title: title.to_owned(),
        usage: (!usage.is_empty()).then(|| usage.join(" · ")),
        resume: clear
            && driver != "claudeAgent"
            && !working
            && !matches!(goal.status.as_str(), "active" | "complete"),
        clear,
    }
}

fn goal_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let thousands = (tokens + 500) / 1_000;
    if thousands < 1_000 {
        return format!("{thousands}k");
    }
    let tenths = (tokens + 50_000) / 100_000;
    match tenths % 10 {
        0 => format!("{}m", tenths / 10),
        tenth => format!("{}.{tenth}m", tenths / 10),
    }
}

// The branch.

/// `(the thread's, the checked out one)` where a thread in the project's own folder last ran on
/// another branch than is checked out now.
#[must_use]
pub fn branch_mismatch<'a>(
    thread: Option<&'a str>,
    current: Option<&'a str>,
    worktree: bool,
) -> Option<(&'a str, &'a str)> {
    let (thread, current) = (thread?, current?);
    (!worktree && !thread.is_empty() && !current.is_empty() && thread != current)
        .then_some((thread, current))
}

// Usage limits.

/// What was chosen about a limit (`OrchestrationV2LimitRecovery`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Recovery {
    pub run_id: String,
    pub reset_at: String,
    pub auto_resume: bool,
    pub snooze: Option<bool>,
}

/// A thread whose latest run a usage limit ended, as the list says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limited {
    pub run: String,
    /// The provider's reset, as it wrote it.
    pub reset_at: Option<String>,
    pub stopped: Millis,
    pub recovery: Option<Recovery>,
    pub snoozed_until: Option<Millis>,
    /// The provider's code of the failure.
    pub code: Option<String>,
    pub settled: bool,
}

const CHATGPT: &str = "subscription_sharing_usage_limit_exceeded";
const CHATGPT_WORKSPACE: &str = "subscription_sharing_workplace_individual_usage_limit_exceeded";
/// What a member of a workspace sends its admin (`CHATGPT_WORKSPACE_ADMIN_REQUEST`), as the web
/// app words it, with this app's name.
const ADMIN_REQUEST: &str = "I've reached the limit for using my ChatGPT plan in talia. Could you \
    increase our workspace's usage limits so I can continue?\n\nGo to admin.openai.com \u{2192} \
    Workspace \u{2192} Usage limits. Thank you!";

/// One thing the notice offers to change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: &'static str,
    pub value: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitLine {
    pub run: String,
    /// The reset the choices are about.
    pub reset_at: Option<String>,
    pub title: String,
    pub detail: String,
    /// Snooze until the reset, or wake now.
    pub snooze: Option<Choice>,
    /// Resume at the reset, resume now, or cancel that.
    pub resume: Option<Choice>,
    /// The words to copy for the workspace's admin, where the workspace set the limit.
    pub request: Option<&'static str>,
}

impl Limited {
    /// The reset the notice offers: the provider's when it is after the run ended, else the one a
    /// recovery that is still armed carries (`usageLimitNoticeResetAt`).
    fn offered(&self, now: Millis) -> Option<&str> {
        let reset = self.reset_at.as_deref();
        if reset.and_then(millis).is_some_and(|at| at > self.stopped) {
            return reset;
        }
        let Some(recovery) = self.recovery.as_ref().filter(|one| one.run_id == self.run) else {
            return reset;
        };
        let retry = millis(&recovery.reset_at);
        let armed = recovery.auto_resume
            || (recovery.snooze == Some(true)
                && self.snoozed_until == retry
                && retry.is_some_and(|retry| retry > now));
        if armed && retry.is_some_and(|retry| retry > self.stopped) {
            Some(&recovery.reset_at)
        } else {
            reset
        }
    }

    /// The notice. `asks` while a request waits for the user: the server refuses changes then.
    #[must_use]
    pub fn line(&self, asks: bool, now: Millis) -> LimitLine {
        self.line_in(asks, now, &TimeZone::system())
    }

    fn line_in(&self, asks: bool, now: Millis, zone: &TimeZone) -> LimitLine {
        let reset = self.offered(now);
        let reset_at = reset.and_then(millis);
        let can = !self.settled && !asks && reset_at.is_some_and(|at| at > self.stopped);
        let recovery = self.recovery.as_ref().filter(|recovery| {
            recovery.run_id == self.run && Some(recovery.reset_at.as_str()) == reset
        });
        let resumes = can && recovery.is_some_and(|recovery| recovery.auto_resume);
        // A later snooze is when it resumes.
        let display = match (reset_at, self.snoozed_until) {
            (Some(at), Some(until)) if resumes && until > at => Some(until),
            _ => reset_at,
        };
        let passed = reset_at.is_some_and(|at| at <= now);
        let display_passed = display.is_some_and(|at| at <= now);
        let upcoming_resume = resumes && !display_passed;
        let shown = if upcoming_resume { display } else { reset_at };
        let retry = reset != self.reset_at.as_deref();
        let detail = match (shown, display) {
            _ if retry && display_passed => "Waiting to retry".to_owned(),
            (_, Some(display)) if upcoming_resume => countdown(display - now),
            (Some(shown), _) if passed => format!("Reset {}", upcoming(shown, now, zone)),
            (Some(shown), _) => format!("Resets {}", upcoming(shown, now, zone)),
            _ => "Reset time unavailable; retry manually".to_owned(),
        };
        let workspace = self.code.as_deref() == Some(CHATGPT_WORKSPACE);
        let chatgpt = workspace || self.code.as_deref() == Some(CHATGPT);
        let title = match display {
            _ if chatgpt => "ChatGPT usage limit reached".to_owned(),
            Some(display) if upcoming_resume => {
                format!("Resumes {}", upcoming(display, now, zone))
            }
            _ => "Usage limit reached".to_owned(),
        };
        let detail = if workspace {
            "You've reached your workspace's limit for using your ChatGPT plan in other apps."
                .to_owned()
        } else {
            detail
        };
        let owns_snooze = recovery.is_some_and(|recovery| {
            recovery.snooze == Some(true) && self.snoozed_until == reset_at
        });
        let snoozed = owns_snooze && !passed;
        let scheduled = recovery.is_some_and(|recovery| recovery.auto_resume);
        let snooze = can.then_some(Choice {
            label: if snoozed {
                "Wake now"
            } else {
                "Snooze until reset"
            },
            value: !snoozed,
            disabled: !snoozed && passed,
        });
        let resume = can.then_some(Choice {
            label: match (scheduled, passed) {
                (true, _) => "Cancel auto-resume",
                (false, true) => "Resume now",
                (false, false) => "Resume at reset",
            },
            value: !scheduled,
            disabled: false,
        });
        LimitLine {
            run: self.run.clone(),
            reset_at: reset.map(str::to_owned),
            title,
            detail,
            request: workspace.then_some(ADMIN_REQUEST),
            snooze,
            resume,
        }
    }
}

/// `in 2h 5m`, `in 5m`, `now`.
fn countdown(left: Millis) -> String {
    if left <= 0 {
        return "now".to_owned();
    }
    let minutes = ((left + 59_999) / 60_000).max(1);
    match minutes / 60 {
        0 => format!("in {minutes}m"),
        hours => format!("in {hours}h {}m", minutes % 60),
    }
}

/// A time that is to come, as `formatUpcomingTimestamp` writes it with the clock of `en-US`.
pub(crate) fn upcoming(then: Millis, now: Millis, zone: &TimeZone) -> String {
    let at = |millis| -> Option<ZonedDateTime> {
        let time = Timestamp::from_millisecond(millis).ok()?;
        Some(time.to_zoned_datetime(zone.clone()))
    };
    let (Some(then), Some(now)) = (at(then), at(now)) else {
        return String::new();
    };
    let time = crate::time::of_day(&then);
    let (day, today) = (then.date(), now.date());
    if day == today {
        time
    } else if today.yesterday().is_ok_and(|yesterday| day == yesterday) {
        format!("yesterday at {time}")
    } else if today.tomorrow().is_ok_and(|tomorrow| day == tomorrow) {
        format!("tomorrow at {time}")
    } else if day.year() == today.year() {
        format!("{} {time}", then.strftime("%-m/%-d"))
    } else {
        format!("{} {time}", then.strftime("%-m/%-d/%Y"))
    }
}

/// Changes one choice about a limit; exactly one of the two is given.
#[must_use]
pub fn recover(
    command: &str,
    thread: &str,
    run: &str,
    reset_at: &str,
    snooze: Option<bool>,
    resume: Option<bool>,
) -> Value {
    let mut recovery = json!({"runId": run, "resetAt": reset_at});
    if let Some(snooze) = snooze {
        recovery["snooze"] = json!(snooze);
    }
    if let Some(resume) = resume {
        recovery["autoResume"] = json!(resume);
    }
    json!({
        "type": "thread.metadata.update",
        "commandId": command,
        "threadId": thread,
        "limitRecovery": recovery,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::from_value;
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    fn run(id: &str, ordinal: i64, status: &str) -> Run {
        Run {
            id: id.into(),
            ordinal,
            status: status.into(),
            ..Run::default()
        }
    }

    fn item<'a>(kind: &'a str, run: &'a str, unresponsive: bool) -> Interrupt<'a> {
        Interrupt {
            kind,
            status: "completed",
            run: Some(run),
            asked: millis("2026-12-23T10:00:00.000Z"),
            unresponsive,
        }
    }

    #[test]
    fn a_stop_shows_until_it_is_done_and_can_be_forced_once_unanswered() {
        let runs = [run("a", 1, "completed"), run("b", 2, "running")];
        let asked = [item("run_interrupt_request", "b", false)];
        let stop = run_stop(&runs, asked.into_iter()).unwrap();
        assert_eq!((stop.unresponsive, stop.background), (false, false));
        assert_eq!(stop.requested, millis("2026-12-23T10:00:00.000Z"));

        let silent = [item("run_interrupt_request", "b", true)];
        assert!(run_stop(&runs, silent.into_iter()).unwrap().unresponsive);

        let done = [
            item("run_interrupt_request", "b", true),
            item("run_interrupt_result", "b", false),
        ];
        assert_eq!(run_stop(&runs, done.into_iter()), None);

        // A turn that is over shows only a Stop of its leftovers that went unanswered.
        let over = [run("b", 2, "interrupted"), run("c", 3, "queued")];
        assert_eq!(run_stop(&over, asked.into_iter()), None);
        assert!(run_stop(&over, silent.into_iter()).unwrap().background);
    }

    #[test]
    fn a_goal_is_titled_counted_and_controlled_as_the_web_app_does() {
        let goal = Goal {
            objective: "Ship it".into(),
            status: "paused".into(),
            tokens_used: Some(12_400),
            token_budget: Some(2_000_000),
            time_used_seconds: Some(125),
            checks: Some(2),
        };
        let line = goal_line(&goal, "codex", false);
        assert_eq!(line.title, "Goal paused");
        assert_eq!(
            line.usage.as_deref(),
            Some("12k / 2m tokens · 2m 5s · 2 checks")
        );
        assert_eq!((line.resume, line.clear), (true, true));
        assert!(!goal_line(&goal, "claudeAgent", false).resume);
        assert!(!goal_line(&goal, "codex", true).resume);
        assert!(!goal_line(&goal, "antigravity", false).clear);
        let active = Goal {
            status: "active".into(),
            ..Goal::default()
        };
        assert_eq!(goal_line(&active, "codex", false).title, "Goal set");
        assert_eq!(goal_line(&active, "codex", true).title, "Pursuing goal");
    }

    #[test]
    fn only_a_thread_in_the_projects_folder_can_have_left_its_branch() {
        assert_eq!(
            branch_mismatch(Some("feat/a"), Some("main"), false),
            Some(("feat/a", "main"))
        );
        assert_eq!(branch_mismatch(Some("main"), Some("main"), false), None);
        assert_eq!(branch_mismatch(Some("feat/a"), Some("main"), true), None);
        assert_eq!(branch_mismatch(None, Some("main"), false), None);
    }

    #[test]
    fn a_limit_offers_to_snooze_and_resume() {
        let at = |text| millis(text).unwrap();
        let now = at("2026-12-23T10:00:00.000Z");
        let zone = TimeZone::UTC;
        let reset = "2026-12-23T12:05:00.000Z";
        let mut limited = Limited {
            run: "r".into(),
            reset_at: Some(reset.into()),
            stopped: now - 60_000,
            ..Limited::default()
        };
        let line = limited.line_in(false, now, &zone);
        assert_eq!(line.title, "Usage limit reached");
        assert_eq!(line.detail, "Resets 12:05 PM");
        assert_eq!(line.snooze.unwrap().label, "Snooze until reset");
        assert_eq!(line.resume.unwrap().label, "Resume at reset");
        assert_eq!(limited.line_in(true, now, &zone).resume, None);

        limited.recovery = Some(Recovery {
            run_id: "r".into(),
            reset_at: reset.into(),
            auto_resume: true,
            snooze: None,
        });
        let line = limited.line_in(false, now, &zone);
        assert_eq!(line.title, "Resumes 12:05 PM");
        assert_eq!(line.detail, "in 2h 5m");
        assert_eq!(line.resume.unwrap().label, "Cancel auto-resume");
        // The thread can sleep until then all the same, and be woken again.
        let snooze = line.snooze.unwrap();
        assert_eq!((snooze.label, snooze.value), ("Snooze until reset", true));
        limited.recovery.as_mut().unwrap().snooze = Some(true);
        limited.snoozed_until = millis(reset);
        let line = limited.line_in(false, now, &zone);
        assert_eq!(line.title, "Resumes 12:05 PM");
        assert_eq!(line.snooze.unwrap().label, "Wake now");
        assert_eq!(line.resume.unwrap().label, "Cancel auto-resume");

        limited.recovery = Some(Recovery {
            run_id: "r".into(),
            reset_at: reset.into(),
            auto_resume: false,
            snooze: Some(true),
        });
        limited.snoozed_until = millis(reset);
        let line = limited.line_in(false, now, &zone);
        assert_eq!(line.snooze.unwrap().label, "Wake now");
        let later = limited.line_in(false, at("2026-12-23T13:00:00.000Z"), &zone);
        assert_eq!(later.detail, "Reset 12:05 PM");
        assert_eq!(later.resume.unwrap().label, "Resume now");
    }

    #[test]
    fn a_workspace_limit_gives_the_words_for_the_admin() {
        let now = millis("2026-12-23T10:00:00.000Z").unwrap();
        let mut limited = Limited {
            run: "r".into(),
            code: Some(CHATGPT.to_owned()),
            stopped: now - 60_000,
            ..Limited::default()
        };
        assert_eq!(limited.line_in(false, now, &TimeZone::UTC).request, None);
        limited.code = Some(CHATGPT_WORKSPACE.to_owned());
        let request = limited.line_in(false, now, &TimeZone::UTC).request.unwrap();
        assert!(
            request.contains("so I can continue?\n\nGo to admin.openai.com \u{2192} Workspace")
        );
    }

    #[test]
    fn the_contract_reads_the_commands() {
        let change = recover(
            "command:1",
            "thread",
            "run",
            "2026-12-23T12:05:00.000Z",
            Some(true),
            None,
        );
        let read: Command = from_value(change).unwrap();
        assert!(matches!(read, Command::ThreadMetadataUpdate(_)), "{read:?}");
    }
}
