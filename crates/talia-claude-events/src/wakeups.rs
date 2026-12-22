//! What Claude scheduled itself: the wakeup of `ScheduleWakeup`, and the jobs
//! of `CronCreate` and `/loop`. They live only in the CLI, which reports no
//! background task for either, so the thread lists them from what is followed
//! here and the process is kept while there is one.

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_claude_cli::Message;

use crate::background::Task;
use crate::frames::{self, is_system};
use crate::output::tool_results;
use crate::session::ClaudeEvents;
use crate::tools::tool_uses;

/// `CLAUDE_SCHEDULED_WAKEUP_EARLY_FIRE_MARGIN_MS`: Claude Code fires a wakeup
/// up to a minute early, and reports its time rounded to a minute.
const EARLY_MS: i64 = 120_000;

#[derive(Default)]
pub(crate) struct Scheduled {
    calls: HashSet<String>,
    /// When the pending wakeup is due, in ms.
    wakeup: Option<i64>,
    crons: Vec<Task>,
    /// Claude started a turn by itself shortly before the wakeup was due.
    early: bool,
}

impl Scheduled {
    pub fn is_empty(&self) -> bool {
        self.wakeup.is_none() && self.crons.is_empty()
    }

    /// `trackClaudeScheduledWakeup`. Whether the line starts a turn that the
    /// pending wakeup may have caused.
    pub fn follow(&mut self, message: &Message, now: i64, idle: bool) -> bool {
        if is_system(message, "init") {
            let Some(due) = self.wakeup else {
                return false;
            };
            let near = now >= due - EARLY_MS;
            if now >= due {
                self.wakeup = None;
            } else if idle && near {
                self.early = true;
            }
            return near;
        }
        // A task's end starts a turn by itself too.
        if message.kind() == "result" {
            if std::mem::take(&mut self.early) && !frames::is_task_notification_result(message) {
                self.wakeup = None;
            }
            return false;
        }
        for (id, name, _) in tool_uses(message) {
            if name == "ScheduleWakeup" {
                self.calls.insert(id.to_owned());
            }
        }
        if message.kind() != "user" {
            return false;
        }
        let returned = tool_results(message)
            .iter()
            .filter(|result| self.calls.remove(result.tool_use_id))
            .count();
        if returned == 0 {
            return false;
        }
        // `stop: true` says 0. A call that failed clears too: a wakeup that is
        // forgotten early costs less than a process held for one that is gone.
        let result = message.raw.get("tool_use_result");
        let due = result.and_then(|result| result.get("scheduledFor")?.as_f64());
        self.early = false;
        #[allow(clippy::cast_possible_truncation)]
        let due = due
            .filter(|due| returned == 1 && *due > 0.0)
            .map(|due| due as i64);
        self.wakeup = due;
        false
    }

    /// The whole list, as the `Stop` hook of a turn has it.
    pub fn set_crons(&mut self, crons: &[Value]) {
        self.crons = crons
            .iter()
            .filter_map(|cron| {
                let id = cron.get("id")?.as_str()?;
                let schedule = cron.get("schedule")?.as_str()?;
                // A command, so that the thread does not count as working
                // between two runs of the job.
                Some(task(
                    &format!("claude-session-cron:{id}"),
                    "command",
                    &format!("Scheduled job ({schedule})"),
                ))
            })
            .collect();
    }

    pub fn published(&self) -> impl Iterator<Item = Task> + '_ {
        let wakeup = self.wakeup.map(|_| {
            let id = "claude-scheduled-wakeup";
            task(id, "background_task", "Scheduled wakeup")
        });
        wakeup.into_iter().chain(self.crons.iter().cloned())
    }
}

fn task(id: &str, kind: &str, description: &str) -> Task {
    let mut task = Task::new();
    task.insert("taskId".to_owned(), json!(id));
    task.insert("kind".to_owned(), json!(kind));
    task.insert("description".to_owned(), json!(description));
    task
}

impl ClaudeEvents {
    /// The scheduled jobs of the live CLI, from its `Stop` hook. The thread
    /// shows them with its next update, which the end of the turn is.
    pub fn session_crons(&mut self, crons: &[Value]) {
        if let Some(process) = &self.process {
            let native = process.native_thread_id.clone();
            self.work(&native).scheduled.set_crons(crons);
        }
    }

    /// Whether Claude has a wakeup or a job of its own on the live process.
    pub(crate) fn has_scheduled(&self) -> bool {
        self.process.as_ref().is_some_and(|process| {
            self.work_of(&process.native_thread_id)
                .is_some_and(|work| !work.scheduled.is_empty())
        })
    }
}
