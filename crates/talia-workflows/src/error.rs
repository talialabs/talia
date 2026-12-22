//! What a call is refused with (`WorkflowRequestError`).

/// Said while the switch is off.
pub(crate) const OFF: &str = "Workflows are off on this server. Turn them on in its Settings → Labs → Workflows, or without a desktop, set \"workflowsEnabled\": true in userdata/settings.json in its T3 home (~/.t3 by default).";

/// Said while no file defines anything and no run is kept.
pub(crate) const NO_WORKFLOWS: &str =
    "This server defines no workflows yet. Add a file to the workflows folder of its T3 home.";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{OFF}")]
    Off,
    #[error("{NO_WORKFLOWS}")]
    NoWorkflows,
    #[error("Workflow run {0} was not found.")]
    RunNotFound(String),
    #[error(transparent)]
    Run(#[from] crate::engine::RunError),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
}
