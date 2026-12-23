//! The workflows the open thread's agent runs itself: which are unfolded, and stopping one.

use std::collections::{HashMap, HashSet};

use talia_native_client::Call;
use talia_native_client::workflows::tool;

use super::{UNANSWERED, unanswered};
use crate::app::Main;
use crate::app::notices::Notice;

#[derive(Default)]
pub struct State {
    /// The workflows whose plan is shown.
    open: HashSet<String>,
    /// The phases a person opened or closed, by workflow and phase.
    phases: HashMap<(String, u64), bool>,
    stopping: Option<String>,
    /// The rows of the panel "Subagents" a person opened or closed, by workflow.
    rows: HashMap<String, bool>,
}

impl Main {
    #[must_use]
    pub fn workflow_unfolded(&self, workflow: &str) -> bool {
        self.workflows.in_thread.open.contains(workflow)
    }

    pub fn toggle_workflow(&mut self, workflow: &str) {
        let open = &mut self.workflows.in_thread.open;
        if !open.remove(workflow) {
            open.insert(workflow.to_owned());
        }
    }

    /// In the panel "Subagents" a workflow at work shows its agents until a person closes it.
    #[must_use]
    pub fn workflow_row_unfolded(&self, workflow: &str, busy: bool) -> bool {
        *(self.workflows.in_thread.rows.get(workflow)).unwrap_or(&busy)
    }

    pub fn toggle_workflow_row(&mut self, workflow: &str, busy: bool) {
        let open = self.workflow_row_unfolded(workflow, busy);
        (self.workflows.in_thread.rows).insert(workflow.to_owned(), !open);
    }

    /// A phase with agents still at work is open until a person closes it.
    #[must_use]
    pub fn phase_unfolded(&self, workflow: &str, phase: u64, running: bool) -> bool {
        let chosen = &self.workflows.in_thread.phases;
        *chosen
            .get(&(workflow.to_owned(), phase))
            .unwrap_or(&running)
    }

    pub fn toggle_phase(&mut self, workflow: &str, phase: u64, running: bool) {
        let open = self.phase_unfolded(workflow, phase, running);
        (self.workflows.in_thread.phases).insert((workflow.to_owned(), phase), !open);
    }

    #[must_use]
    pub fn stopping_workflow(&self) -> Option<&str> {
        self.workflows.in_thread.stopping.as_deref()
    }

    /// Stops a whole workflow of the open thread, one at a time.
    pub fn stop_thread_workflow(&mut self, workflow: &str) {
        if self.workflows.in_thread.stopping.is_some() {
            return;
        }
        let Some(thread) = self.thread().map(|thread| thread.id.clone()) else {
            return;
        };
        self.workflows.in_thread.stopping = Some(workflow.to_owned());
        let call = Call::change(tool::STOP, tool::stop(&thread, workflow));
        let name = workflow.to_owned();
        self.call(call, move |main, answer| {
            main.workflows.in_thread.stopping = None;
            if let Err(refusal) = answer {
                let (title, why) = if unanswered(&refusal) {
                    (format!("No answer about {name}"), UNANSWERED.to_owned())
                } else {
                    ("Could not stop workflow".to_owned(), refusal.text)
                };
                main.notify(Notice::error(title).text(why));
            }
        });
    }
}
