//! The issue, pull request or thread a run links to, shown in the app's own view in the place of
//! the run or the question (`LinkedViewer`). It belongs to the picked row: moving on shows the
//! next row's subject, or closes it.

use talia_native_client::workflows::list::{self, Links};
use talia_native_client::workflows::{Question, Reference};

use crate::app::Main;
use crate::app::pages::Page;

#[derive(Default)]
pub struct State {
    /// The run it belongs to, and what is shown.
    shown: Option<(String, Reference)>,
}

impl Main {
    /// What stands beside the picked row, if anything does.
    #[must_use]
    pub fn workflow_beside(&self) -> Option<&Reference> {
        let (run, reference) = self.workflows.beside.shown.as_ref()?;
        let picked = self.workflows.picked.as_ref();
        (self.page() == Some(Page::Workflows) && picked.is_some_and(|(_, id)| id == run))
            .then_some(reference)
    }

    pub(crate) fn workflow_beside_thread(&self) -> Option<&str> {
        self.workflow_beside()?.thread()
    }

    /// The links of the picked row's run, with those of the question if it asks one.
    #[must_use]
    pub fn workflow_links(&self, question: Option<&Question>) -> Links<'_> {
        let picked = self.workflows.picked.as_ref();
        let run = picked.and_then(|(_, id)| self.workflows()?.run(id));
        let subject = run.and_then(|run| run.subject.as_ref());
        let detail = self.workflow_detail();
        let references = detail.into_iter().flat_map(|detail| &detail.references);
        let asked = question.map(|question| list::asked(question).links);
        list::links(subject, references, &asked.unwrap_or_default())
    }

    /// Shows it beside the run; what is shown already is closed.
    pub fn toggle_workflow_beside(&mut self, reference: Reference) {
        if self
            .workflow_beside()
            .is_some_and(|shown| shown.same(&reference))
        {
            self.close_workflow_beside();
            return;
        }
        let Some((_, run)) = self.workflows.picked.clone() else {
            return;
        };
        self.show_beside(run, reference);
    }

    /// L: the subject, or else the first linked item; again, closed.
    pub fn toggle_first_workflow_link(&mut self) {
        if self.workflow_beside().is_some() {
            self.close_workflow_beside();
            return;
        }
        let first = self.workflow_links(None).in_app.first().copied().cloned();
        if let Some(first) = first {
            self.show_workflows_detail(true);
            self.toggle_workflow_beside(first);
        }
    }

    fn show_beside(&mut self, run: String, reference: Reference) {
        self.disarm_pulls();
        self.close_issue_menu();
        self.stop_writing();
        if let Some(issue) = reference.issue() {
            let url = reference.url.clone().unwrap_or_default();
            self.read_named_issue(issue, url);
        }
        self.workflows.beside.shown = Some((run, reference));
        self.load_shown_pull();
        self.refold_side();
    }

    pub fn close_workflow_beside(&mut self) {
        if self.workflows.beside.shown.take().is_none() {
            return;
        }
        self.disarm_pulls();
        self.close_issue_menu();
        self.stop_writing();
        self.refold_side();
    }

    /// The pick is another run's: what was beside the last one gives way to the subject of this
    /// one, if the app has a view of it.
    pub(super) fn follow_beside(&mut self) {
        let Some((of, _)) = &self.workflows.beside.shown else {
            return;
        };
        let picked = self.workflows.picked.as_ref().map(|(_, run)| run.clone());
        if picked.as_ref() == Some(of) {
            return;
        }
        let subject = picked.as_ref().and_then(|run| {
            let run = self.workflows()?.run(run)?;
            run.subject.clone().filter(Reference::opens_in_app)
        });
        match picked.zip(subject) {
            Some((run, subject)) => self.show_beside(run, subject),
            None => self.close_workflow_beside(),
        }
    }

    /// The thing's own page, where it has the whole window.
    pub fn open_workflow_beside_page(&mut self) {
        let Some(reference) = self.workflow_beside().cloned() else {
            return;
        };
        if let Some(issue) = reference.issue() {
            self.show_issue_page(issue, reference.url.unwrap_or_default());
        } else if let Some(pull) = reference.pull() {
            self.show_pull_page(pull);
        } else if let Some(thread) = reference.thread() {
            self.open_thread(thread);
        }
    }
}
