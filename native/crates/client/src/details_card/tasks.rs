//! The agent's latest task list, for the details card (`findLatestTaskList`, `session-logic.ts`).

use serde::Deserialize;

/// A plan of a thread, as far as the card reads it: only a `todo_list` has steps.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Plan {
    pub id: String,
    pub run_id: Option<String>,
    pub kind: String,
    pub status: String,
    pub steps: Vec<Step>,
    /// The run that sent the latest update; a later turn can update a list another run wrote.
    pub reported_by_run_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Step {
    pub id: String,
    pub text: String,
    pub status: Progress,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Progress {
    #[default]
    Pending,
    Running,
    Completed,
}

impl Progress {
    /// What a reader of the screen is told before the step's words.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Completed => "Completed",
        }
    }
}

/// A run, as far as the list asks about it.
#[derive(Clone, Copy, Debug)]
pub struct Run<'a> {
    pub id: &'a str,
    pub ordinal: i64,
    pub status: &'a str,
}

fn is_live(run: &Run) -> bool {
    matches!(
        run.status,
        "preparing" | "queued" | "starting" | "running" | "waiting"
    )
}

/// The steps of the newest list, by the ordinal of the run that wrote it: a snapshot does not
/// hold plans in the order of the runs. The server never closes a list when its run ends, so a
/// step of an ended run that was still running reads as not started. Lists of older servers do
/// not name the run that last updated them, and count as live while any run is.
#[must_use]
pub fn latest(plans: &[Plan], runs: &[Run]) -> Option<Vec<Step>> {
    let ordinal = |id: Option<&str>| {
        let run = id.and_then(|id| runs.iter().rfind(|run| run.id == id));
        run.map_or(-1, |run| run.ordinal)
    };
    let mut latest: Option<&Plan> = None;
    for plan in plans {
        if plan.kind != "todo_list" || plan.status == "superseded" {
            continue;
        }
        if latest
            .is_none_or(|old| ordinal(plan.run_id.as_deref()) >= ordinal(old.run_id.as_deref()))
        {
            latest = Some(plan);
        }
    }
    let latest = latest.filter(|plan| !plan.steps.is_empty())?;
    let reporter = latest
        .reported_by_run_id
        .as_ref()
        .or(latest.run_id.as_ref())
        .and_then(|id| runs.iter().find(|run| run.id == id));
    let as_told = match reporter {
        None => true,
        Some(run) => {
            is_live(run) || latest.reported_by_run_id.is_none() && runs.iter().any(is_live)
        }
    };
    let mut steps = latest.steps.clone();
    if !as_told {
        for step in &mut steps {
            if step.status == Progress::Running {
                step.status = Progress::Pending;
            }
        }
    }
    Some(steps)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_list_is_found_as_upstream_finds_it() {
        let cases: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/tasks.json"))
                .expect("json");
        let cases = cases.as_array().expect("cases");
        assert!(cases.len() > 8);
        for case in cases {
            let plans: Vec<Plan> = serde_json::from_value(case["plans"].clone()).expect("plans");
            let runs = case["runs"].as_array().expect("runs");
            let runs: Vec<Run> = runs
                .iter()
                .map(|run| Run {
                    id: run["id"].as_str().expect("an id"),
                    ordinal: run["ordinal"].as_i64().expect("an ordinal"),
                    status: run["status"].as_str().expect("a status"),
                })
                .collect();
            let wanted: Option<Vec<Step>> =
                serde_json::from_value(case["steps"].clone()).expect("steps");
            assert_eq!(latest(&plans, &runs), wanted, "{}", case["name"]);
        }
    }
}
