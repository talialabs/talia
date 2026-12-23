//! `MilestoneFilter` and `milestoneMatches`.

use crate::event::Milestone;

/// Which milestones somebody asks for. Each given list must contain the
/// milestone's value; a milestone without one is then not asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub types: Option<Vec<String>>,
    pub project_ids: Option<Vec<String>>,
    pub thread_ids: Option<Vec<String>>,
    /// Workflow names: given, only workflow milestones match.
    pub workflows: Option<Vec<String>>,
    /// Workflow runs, with the threads that are their agent steps.
    pub workflow_run_ids: Option<Vec<String>>,
    /// Subagent threads and invoked runs churn and are rarely news.
    pub include_subagent_children: bool,
}

fn among(wanted: Option<&Vec<String>>, value: Option<&str>) -> bool {
    wanted.is_none_or(|wanted| value.is_some_and(|value| wanted.iter().any(|it| it == value)))
}

impl Filter {
    pub fn matches(&self, event: &Milestone) -> bool {
        (self.include_subagent_children || !event.is_subagent_child())
            && among(self.types.as_ref(), Some(event.kind()))
            && among(self.project_ids.as_ref(), event.project_id())
            && among(self.thread_ids.as_ref(), event.thread_id())
            && among(self.workflows.as_ref(), event.workflow_name())
            && among(self.workflow_run_ids.as_ref(), event.workflow_run_id())
    }
}
