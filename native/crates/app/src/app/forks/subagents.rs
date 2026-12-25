//! The rows of the panel "Subagents" and what their Stop does (`ThreadSubagentsPanel`).

use std::collections::{HashMap, HashSet};

use talia_native_client::connection::State as Connection;
use talia_native_client::thread::RunStatus;
use talia_native_client::thread::agent::Remote;
use talia_native_client::thread::panel::{self, Child, Elsewhere, Line, Target};
use talia_native_client::time::{Millis, age_changes_in};

use crate::app::right::Surface;
use crate::app::{App, Main};

/// What is open and closed under the workflows of the panel, by thread and row.
#[derive(Default)]
pub struct Shown {
    /// A workflow's row, which starts as busy as it was when first seen.
    rows: HashMap<(String, String), bool>,
    /// The phases a person opened or closed.
    phases: HashMap<(String, String, u64), bool>,
}

impl App {
    /// The rows of `main`'s panel, with what paired machines say of the tasks sent to them.
    #[must_use]
    pub fn subagent_lines(&self, main: &Main) -> Vec<Line> {
        main.subagent_lines_with(&|remote| self.thread_elsewhere(remote))
    }

    /// What a paired machine says of the thread a task was sent to.
    pub(super) fn thread_elsewhere(&self, remote: &Remote) -> Option<Elsewhere> {
        let there = self.server_screen(&remote.environment_id)?;
        let row = there.view.shell.thread(&remote.thread_id)?;
        let connected = matches!(there.view.connection, Connection::Connected { .. });
        Some(Elsewhere {
            title: Some(row.title.clone()),
            working: connected && row.is_running() && !row.facts.blocked_on_wait(),
        })
    }
}

impl Main {
    /// Every subagent the open thread has started, the working ones first.
    #[must_use]
    pub fn subagent_lines(&self) -> Vec<Line> {
        self.subagent_lines_with(&|_| None)
    }

    pub(super) fn subagent_lines_with(
        &self,
        elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>,
    ) -> Vec<Line> {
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
        panel::overview(id, records, &rolled_back, workflows, &children, elsewhere)
    }

    /// The thread has a tab beside the open one.
    #[must_use]
    pub fn subagent_is_beside(&self, thread: &str) -> bool {
        let side = Surface::Side(thread.to_owned());
        (self.thread_id()).is_some_and(|open| self.surfaces_of(open).contains(&side))
    }

    /// The thread's tab beside the open one is on the screen.
    pub(crate) fn subagent_is_shown(&self, thread: &str) -> bool {
        self.shows_beside(|surface| matches!(surface, Surface::Side(side) if side == thread))
    }

    /// The thread has one to show in the panel.
    #[must_use]
    pub fn has_subagents(&self) -> bool {
        !self.subagent_lines().is_empty()
    }

    fn of_row(&self, row: &str) -> (String, String) {
        let thread = self.thread_id().unwrap_or_default();
        (thread.to_owned(), row.to_owned())
    }

    /// Whether a workflow's row is open. `busy` says it for one not yet seen.
    #[must_use]
    pub fn workflow_row_open(&self, row: &str, busy: bool) -> bool {
        let chosen = &self.forks.panel.rows;
        *chosen.get(&self.of_row(row)).unwrap_or(&busy)
    }

    pub fn set_workflow_row_open(&mut self, row: &str, open: bool) {
        let at = self.of_row(row);
        self.forks.panel.rows.insert(at, open);
    }

    /// A phase with agents at work is open until a person closes it.
    #[must_use]
    pub fn panel_phase_open(&self, row: &str, phase: u64, running: bool) -> bool {
        let (thread, row) = self.of_row(row);
        let chosen = &self.forks.panel.phases;
        *chosen.get(&(thread, row, phase)).unwrap_or(&running)
    }

    pub fn set_panel_phase_open(&mut self, row: &str, phase: u64, open: bool) {
        let (thread, row) = self.of_row(row);
        self.forks.panel.phases.insert((thread, row, phase), open);
    }

    /// A workflow's row keeps how it was when it first appeared in the panel: it does not close by
    /// itself when its last agent is done.
    pub(crate) fn see_workflow_rows(&mut self) {
        if self.surface() != Some(&Surface::Subagents) {
            return;
        }
        let lines = self.subagent_lines();
        for line in panel::every(&lines) {
            let Some(plan) = &line.plan else {
                continue;
            };
            let at = self.of_row(&line.key);
            self.forks.panel.rows.entry(at).or_insert(plan.busy);
        }
    }

    /// When the panel next reads differently by itself: a length counts, or an age grows.
    pub(crate) fn subagents_change_at(&self, now: Millis) -> Option<Millis> {
        if self.surface() != Some(&Surface::Subagents) {
            return None;
        }
        let lines = self.subagent_lines();
        let change = |line: &Line| {
            if line.active {
                line.started.map(|_| now - now % 1_000 + 1_000)
            } else {
                line.updated.map(|then| now + age_changes_in(then, now))
            }
        };
        panel::every(&lines).into_iter().filter_map(change).min()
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
