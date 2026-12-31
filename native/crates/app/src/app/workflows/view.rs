//! How the runs page is laid out and what its list is narrowed to (`WorkflowInbox.tsx`): a narrow
//! window shows the list or the picked row, never both; the list can be narrowed to a workflow or
//! a kind of question, and the questions put newest first.

use std::cell::Cell;

use talia_native_client::workflows::list::{self, Row};

use super::{Deciding, Scope};
use crate::app::Main;

/// Below this width of the page the list and the detail take turns.
const SPLITS: f32 = 720.0;

/// A picker above the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    Workflow,
    Kind,
    Order,
    /// Whose runs are shown.
    Server,
}

#[derive(Default)]
pub struct State {
    /// The page's width as last laid out; none before it is.
    width: Option<f32>,
    /// On a narrow page: the picked row is shown in the list's place.
    detail: bool,
    /// All runs: only those of this workflow.
    workflow: Option<String>,
    /// Needs you: only questions of this kind; an empty one is those with none.
    kind: Option<String>,
    newest: bool,
    choosing: Option<Picker>,
    /// How wide the list's column of states has got.
    states: Cell<f32>,
}

impl State {
    pub(super) fn show_detail(&mut self, shown: bool) {
        self.detail = shown;
    }

    /// Another list, or the page is left.
    pub(super) fn forget_states(&mut self) {
        self.states.set(0.0);
    }
}

impl Main {
    pub fn set_workflows_width(&mut self, width: f32) {
        self.workflows.view.width = Some(width);
    }

    /// None before the page has been laid out.
    pub(crate) fn workflows_width(&self) -> f32 {
        self.workflows.view.width.unwrap_or_default()
    }

    /// The column of states of the list. It only grows while the list is shown: the names would jump
    /// with each step that a run goes on to.
    pub(crate) fn state_column(&self, wide: f32) -> f32 {
        let states = &self.workflows.view.states;
        states.set(states.get().max(wide));
        states.get()
    }

    /// The page has room for the list or the detail, not for both.
    #[must_use]
    pub fn workflows_narrow(&self) -> bool {
        (self.workflows.view.width).is_some_and(|width| width < SPLITS)
    }

    /// On a narrow page, the picked row is in the list's place.
    #[must_use]
    pub fn workflows_detail_open(&self) -> bool {
        self.workflows.view.detail && self.picked_workflow_row().is_some()
    }

    /// Shows the picked row, or the list again, on a narrow page.
    pub fn show_workflows_detail(&mut self, shown: bool) {
        self.workflows.view.show_detail(shown);
    }

    #[must_use]
    pub fn workflows_picker(&self) -> Option<Picker> {
        self.workflows.view.choosing
    }

    pub fn toggle_workflows_picker(&mut self, picker: Picker) {
        let open = &mut self.workflows.view.choosing;
        *open = (*open != Some(picker)).then_some(picker);
    }

    pub fn close_workflows_picker(&mut self) {
        self.workflows.view.choosing = None;
    }

    /// The workflows that have run, which "All runs" can be narrowed to.
    #[must_use]
    pub fn workflow_names(&self) -> Vec<String> {
        let Some(snapshot) = self.workflows() else {
            return Vec::new();
        };
        (snapshot.workflows.iter())
            .filter(|one| snapshot.runs.iter().any(|run| run.workflow == one.name))
            .map(|one| one.name.clone())
            .collect()
    }

    /// The workflow "All runs" is narrowed to; one that is gone narrows nothing.
    #[must_use]
    pub fn workflow_filter(&self) -> Option<&str> {
        let picked = self.workflows.view.workflow.as_deref()?;
        (self.workflow_names().iter())
            .any(|name| name == picked)
            .then_some(picked)
    }

    pub fn filter_workflow(&mut self, workflow: Option<&str>) {
        self.workflows.view.workflow = workflow.map(str::to_owned);
    }

    #[must_use]
    pub fn kind_filter(&self) -> Option<&str> {
        self.workflows.view.kind.as_deref()
    }

    pub fn filter_kind(&mut self, kind: Option<&str>) {
        self.workflows.view.kind = kind.map(str::to_owned);
    }

    /// "Needs you" is narrowed to what nothing in its queue matches, a kind picked before among
    /// it: then no question is in front of the user.
    #[must_use]
    pub fn kind_hides_all(&self) -> bool {
        self.workflows_scope() == Scope::NeedsYou
            && self.kind_filter().is_some()
            && self.workflow_rows().0.is_empty()
    }

    /// The questions that wait and that the words and the kind leave out (`hiddenWaiting`), for
    /// when they leave out all of them.
    #[must_use]
    pub fn hidden_waiting(&self) -> usize {
        let open = self.workflows().into_iter().flat_map(|all| &all.questions);
        open.filter(|question| !matches!(self.deciding(&question.key()), Deciding::Answered(_)))
            .count()
    }

    /// "Show all": the words and the kind go, the order stays.
    pub fn show_every_question(&mut self) {
        self.workflows.filter.replace_text(String::new());
        self.filter_kind(None);
    }

    #[must_use]
    pub fn newest_first(&self) -> bool {
        self.workflows.view.newest
    }

    pub fn order_questions(&mut self, newest: bool) {
        self.workflows.view.newest = newest;
    }

    /// The kinds of the open questions, each with how many are of it.
    #[must_use]
    pub fn question_kinds(&self) -> Vec<(String, usize)> {
        let mut kinds: Vec<(String, usize)> = Vec::new();
        let questions = self.workflows().into_iter().flat_map(|all| &all.questions);
        for question in questions {
            let kind = question.kind.clone().unwrap_or_default();
            match kinds.iter_mut().find(|(one, _)| *one == kind) {
                Some((_, count)) => *count += 1,
                None => kinds.push((kind, 1)),
            }
        }
        kinds
    }

    /// Leaves out of the shown list what the pickers leave out.
    pub(super) fn narrow_rows(&self, rows: &mut Vec<Row>) {
        match self.workflows_scope() {
            Scope::NeedsYou => {
                if let Some(kind) = self.kind_filter() {
                    rows.retain(|row| {
                        (row.ask.as_ref())
                            .is_some_and(|ask| ask.kind.as_deref().unwrap_or_default() == kind)
                    });
                }
            }
            Scope::All => {
                let (Some(name), Some(snapshot)) = (self.workflow_filter(), self.workflows())
                else {
                    return;
                };
                let nodes = list::nodes(&snapshot.runs, &snapshot.questions);
                rows.retain(|row| {
                    (nodes.iter())
                        .find_map(|node| node.find(&row.run_id))
                        .is_some_and(|node| node.involves(name))
                });
            }
        }
    }
}
