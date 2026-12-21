//! Whether a CLI still runs work behind a turn's back, which replacing the CLI
//! would end (`liveProcessRunsBackgroundWork`).

use std::collections::HashSet;

use serde_json::Value;
use talia_claude_cli::Message;

#[derive(Debug, Default)]
pub struct Background {
    /// Commands, from the CLI's own list.
    commands: HashSet<String>,
    agents: HashSet<String>,
}

impl Background {
    pub fn is_running(&self) -> bool {
        !self.commands.is_empty() || !self.agents.is_empty()
    }

    pub fn observe(&mut self, message: &Message) {
        let text = |value: &Value, key: &str| -> Option<String> {
            value.get(key).and_then(Value::as_str).map(str::to_owned)
        };
        let raw = &message.raw;
        if raw.get("type").and_then(Value::as_str) != Some("system") {
            return;
        }
        let task = text(raw, "task_id");
        let is_command = |value: &Value| text(value, "task_type").as_deref() == Some("local_bash");
        match (raw.get("subtype").and_then(Value::as_str), task) {
            (Some("background_tasks_changed"), _) => {
                let tasks = raw.get("tasks").and_then(Value::as_array);
                self.commands = tasks
                    .into_iter()
                    .flatten()
                    .filter(|task| is_command(task))
                    .filter_map(|task| text(task, "task_id"))
                    .collect();
            }
            (Some("task_started"), Some(task)) if !is_command(raw) => {
                self.agents.insert(task);
            }
            (Some("task_notification"), Some(task)) => {
                self.commands.remove(&task);
                self.agents.remove(&task);
            }
            (Some("task_updated"), Some(task)) => {
                let status = raw.get("patch").and_then(|patch| text(patch, "status"));
                let status = status.as_deref();
                if matches!(status, Some("completed" | "failed" | "killed")) {
                    self.commands.remove(&task);
                    self.agents.remove(&task);
                }
            }
            _ => {}
        }
    }
}
