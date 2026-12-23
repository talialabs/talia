//! The line of the agent's task list over the message field: which turn's list it shows and when
//! (the web app's `ChatView`: `composerTasks` and `shouldShowComposerTasks`).

use std::sync::Arc;

use crate::details_card::tasks::{Progress, Step};
use crate::time::millis;
use crate::wire::Run;

/// What the line shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskLine {
    /// The list's plan: another one is another line, which starts closed.
    pub plan: String,
    pub steps: Arc<[Step]>,
    /// The turn is over: a message that is on its way takes the line away then.
    pub settled: bool,
}

/// A task list as an item of a turn holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    pub plan: String,
    pub steps: Arc<[Step]>,
}

/// The line, if there is one. `limited` says that a usage limit ended a run; `list` is the last
/// task list among the items of a run.
pub fn of<'a>(
    runs: &[Run],
    limited: impl Fn(&Run) -> bool,
    list: impl FnOnce(&str) -> Option<&'a List>,
) -> Option<TaskLine> {
    let run = shown(runs, limited)?;
    let list = list(&run.id)?;
    let settled = !(at_work(run) || run.status == "queued");
    let done = list
        .steps
        .iter()
        .all(|step| step.status == Progress::Completed);
    // `done` also holds for an empty list, which is no line either.
    if list.steps.is_empty() || settled && done {
        return None;
    }
    Some(TaskLine {
        plan: list.plan.clone(),
        steps: Arc::clone(&list.steps),
        settled,
    })
}

fn at_work(run: &Run) -> bool {
    matches!(
        run.status.as_str(),
        "preparing" | "starting" | "running" | "waiting"
    )
}

/// The run the line is about (`deriveThreadActivityRun`): the newest one at work, else the one the
/// thread presents as its latest.
fn shown(runs: &[Run], limited: impl Fn(&Run) -> bool) -> Option<&Run> {
    newest(runs.iter().filter(|run| at_work(run))).or_else(|| {
        // A limited run stays the latest when those after it never started.
        let executed = latest_executed(runs).filter(|run| {
            run.status == "failed"
                && limited(run)
                && runs.iter().any(|other| other.ordinal > run.ordinal)
        });
        executed.or_else(|| {
            newest(runs.iter().filter(|run| {
                !(run.status == "queued" && run.queue_held == Some(true)) && !outlived(run, runs)
            }))
        })
    })
}

fn newest<'a>(runs: impl Iterator<Item = &'a Run>) -> Option<&'a Run> {
    runs.fold(None, |newest, run| match newest {
        Some(newest) if newest.ordinal >= run.ordinal => Some(newest),
        _ => Some(run),
    })
}

/// `latestExecutedRun`: held queues can run out of the order of their ordinals.
fn latest_executed(runs: &[Run]) -> Option<&Run> {
    let end = |run: &Run| {
        let at = run.completed_at.as_deref().and_then(millis);
        (at.unwrap_or(i64::MAX), run.ordinal)
    };
    let ran = runs.iter().filter(|run| {
        run.status != "queued" && !(run.status == "cancelled" && run.started_at.is_none())
    });
    ran.max_by_key(|run| end(run))
}

/// Steering a queued message cancels its run before it starts and gives the message to the earlier
/// run, which outlives the cancellation and then presents as the latest.
fn outlived(run: &Run, runs: &[Run]) -> bool {
    let cancelled = run.completed_at.as_deref().and_then(millis);
    let Some(cancelled) = cancelled else {
        return false;
    };
    run.status == "cancelled"
        && run.started_at.is_none()
        && runs.iter().any(|earlier| {
            earlier.ordinal < run.ordinal
                && earlier.status != "queued"
                && (earlier.completed_at.as_deref().and_then(millis))
                    .is_none_or(|done| done >= cancelled)
        })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// `expected/composer_tasks.json` is what the web app's own code says of made-up turns.
    #[test]
    fn the_line_is_there_when_the_web_app_has_it() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/composer_tasks.json"
        ))
        .expect("json");
        let cases = cases.as_array().expect("cases");
        assert!(cases.len() > 20);
        for case in cases {
            let runs: Vec<Run> = serde_json::from_value(case["runs"].clone()).expect("runs");
            let limited = case["limited"].as_str();
            let items = case["items"].as_array().expect("items");
            let lists: Vec<(&str, List)> = items
                .iter()
                .map(|item| {
                    let steps: Vec<Step> =
                        serde_json::from_value(item["steps"].clone()).expect("steps");
                    let list = List {
                        plan: item["planId"].as_str().expect("a plan").to_owned(),
                        steps: steps.into(),
                    };
                    (item["runId"].as_str().expect("a run"), list)
                })
                .collect();
            let line = of(
                &runs,
                |run| limited == Some(run.id.as_str()),
                |run| {
                    let of_run = lists.iter().rfind(|(id, _)| *id == run);
                    of_run.map(|(_, list)| list)
                },
            );
            // A send that is on its way is the app's to know.
            let sending = case["sending"].as_bool().expect("sending");
            let line = line.filter(|line| !(line.settled && sending));
            assert_eq!(
                line.as_ref().map(|line| line.plan.as_str()),
                case["shown"].as_str(),
                "{}",
                case["name"]
            );
        }
    }
}
