//! The rows of the panel "Subagents" and what their Stop does (`ThreadSubagentsPanel`).

use std::collections::HashSet;

use talia_native_client::thread::RunStatus;
use talia_native_client::thread::panel::{self, Child, Line, Target};

use crate::app::Main;
use crate::app::right::Surface;

impl Main {
    /// Every subagent the open thread has started, the working ones first.
    #[must_use]
    pub fn subagent_lines(&self) -> Vec<Line> {
        let Some(id) = self.thread_id() else {
            return Vec::new();
        };
        let children: Vec<Child> = (self.view.shell.threads.iter())
            .filter(|row| row.kin.agent && !row.kin.side_chat)
            .filter_map(|row| {
                Some(Child {
                    id: &row.id,
                    parent: row.kin.parent.as_deref()?,
                    title: &row.title,
                    status: &row.kin.status,
                    created: row.kin.created,
                    updated: Some(row.at),
                    since: row.since,
                    run: row.run,
                    said: row.said.as_deref(),
                    provider: row.runs_under.is_some(),
                })
            })
            .collect();
        let open = self.thread();
        let runs = open.map(|open| &*open.runs).unwrap_or_default();
        let rolled_back: HashSet<&str> = (runs.iter())
            .filter(|run| run.status == RunStatus::RolledBack)
            .map(|run| run.id.as_str())
            .collect();
        let records = open.map(|open| &*open.subagents).unwrap_or_default();
        let workflows = open.map(|open| &*open.workflows).unwrap_or_default();
        panel::overview(id, records, &rolled_back, workflows, &children)
    }

    /// The thread has a tab beside the open one.
    #[must_use]
    pub fn subagent_is_beside(&self, thread: &str) -> bool {
        let side = Surface::Side(thread.to_owned());
        (self.thread_id()).is_some_and(|open| self.surfaces_of(open).contains(&side))
    }

    /// The thread has one to show in the panel.
    #[must_use]
    pub fn has_subagents(&self) -> bool {
        !self.subagent_lines().is_empty()
    }

    /// The Stop of a row of the panel.
    pub fn stop_line(&mut self, target: &Target) {
        match target {
            Target::Workflow { id } => self.stop_thread_workflow(id),
            Target::Run { id, stop } => {
                // Only a run of the server's own has a thread to stop with it.
                let thread = (self.subagent_lines().into_iter())
                    .find(|line| line.stop.as_ref() == Some(target))
                    .and_then(|line| line.thread);
                self.stop_subagent(&thread.unwrap_or_default(), id, stop);
            }
            Target::Thread { thread } => self.stop_side(thread),
        }
    }
}
