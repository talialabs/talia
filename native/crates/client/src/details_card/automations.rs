//! The thread's automations on the card (`ThreadAutomationsPanel.tsx`): the scheduled tasks whose
//! runs go to it, by what acts next.

use crate::scheduled::{self, Run, Schedule, Task};
use crate::time::Millis;

/// The tasks of `thread`: the one that runs, then by their next time, then those with none, then
/// the paused.
#[must_use]
pub fn bound<'a>(tasks: &'a [Task], thread: &str) -> Vec<&'a Task> {
    let mut bound: Vec<&Task> = { tasks.iter() }
        .filter(|task| task.raw["threadId"] == thread)
        .collect();
    bound.sort_by_key(|task| {
        let rank = match task.next_run {
            _ if task.run == Run::Running => 0,
            _ if !task.enabled => 3,
            None => 2,
            Some(_) => 1,
        };
        (rank, task.next_run.filter(|_| rank == 1))
    });
    bound
}

/// What stands beside the section's name: how many, and when the next one runs.
#[must_use]
pub fn summary(bound: &[&Task], now: Millis) -> String {
    if bound.is_empty() {
        return String::new();
    }
    let enabled = bound.iter().filter(|task| task.enabled);
    match enabled.filter_map(|task| task.next_run).min() {
        Some(next) => format!("{}, next {}", bound.len(), scheduled::relative(next, now)),
        None => bound.len().to_string(),
    }
}

/// The second line of a task's row.
#[must_use]
pub fn subtitle(task: &Task, zone: Option<&str>, now: Millis) -> String {
    if let Some(blocked) = &task.blocked {
        blocked.clone()
    } else if !task.enabled {
        "Paused".to_owned()
    } else if task.run == Run::Running {
        "Running".to_owned()
    } else {
        scheduled::schedule_label(task, zone, now)
    }
}

/// A person can start it now: it has a time of its own, not an address that is called.
#[must_use]
pub fn runs_by_hand(task: &Task) -> bool {
    task.schedule != Schedule::Webhook
}

/// Its last run has not ended.
#[must_use]
pub fn under_way(task: &Task) -> bool {
    task.raw["lastRunStatus"] == "running"
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::scheduled::List;

    const NOW: Millis = 1_800_000_000_000;

    fn task(id: &str, thread: &str, next: Option<&str>) -> Value {
        json!({"id": id, "title": id, "prompt": "p", "enabled": true,
            "schedule": {"type": "interval", "everyMs": 3_600_000}, "projectId": "p1",
            "threadId": thread, "nextRunAt": next, "lastRunStatus": "never"})
    }

    #[test]
    fn a_threads_automations_stand_by_what_acts_next() {
        let mut paused = task("paused", "t1", Some("2027-01-15T08:00:00Z"));
        paused["enabled"] = false.into();
        let mut running = task("running", "t1", Some("2027-01-17T00:00:00Z"));
        running["lastRunStatus"] = "running".into();
        let listed = List::read(&json!({"tasks": [
            paused,
            task("unscheduled", "t1", None),
            task("later", "t1", Some("2027-01-16T00:00:00Z")),
            task("another", "t2", Some("2027-01-15T08:00:00Z")),
            task("sooner", "t1", Some("2027-01-15T10:00:00Z")),
            running,
        ]}));
        let bound = bound(&listed.tasks, "t1");
        let ids: Vec<&str> = bound.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, ["running", "sooner", "later", "unscheduled", "paused"]);
        // 2027-01-15T08:00:00Z is NOW: the paused one does not count.
        assert_eq!(summary(&bound, NOW), "5, next in 2h");
        assert_eq!(summary(&bound[3..], NOW), "2");
        assert_eq!(subtitle(bound[0], None, NOW), "Running");
        assert_eq!(subtitle(bound[4], None, NOW), "Paused");
        assert!(under_way(bound[0]) && !under_way(bound[1]));
        assert!(runs_by_hand(bound[0]));
    }
}
