//! The script that says whether a timed run happens at all (`checkGate`).

use std::process::Stdio;
use std::time::Duration;

use talia_contracts_rpc::{
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy, ScheduledTask,
};
use tokio::process::{Child, Command};

use crate::service::Schedules;

const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) enum Gate {
    Passed,
    /// The script said no, which is not an error.
    Skipped,
    Failed(String),
}

impl Schedules {
    pub(crate) async fn check_gate(&self, task: &ScheduledTask, script: &str) -> Gate {
        // A bound run works in its thread's folder, whatever the task saved.
        let thread = match &task.thread_id {
            None => None,
            Some(thread_id) => match self.ports().reads.get().find_thread(thread_id).await {
                Ok(Some(thread)) => Some(thread),
                _ => return Gate::Failed("Could not find the thread for the gate script.".into()),
            },
        };
        let project_id = thread
            .as_ref()
            .map_or(&task.project_id, |thread| &thread.project_id);
        let root = match self.ports().projects.get() {
            Some(projects) => projects.workspace_root(project_id).await.ok().flatten(),
            None => None,
        };
        let worktree = match (&thread, &task.workspace_strategy) {
            (Some(thread), _) => thread.worktree_path.as_ref().map(|path| path.to_string()),
            (None, WorkspaceStrategy::ExistingWorktree(strategy)) => {
                Some(strategy.worktree_path.to_string())
            }
            (None, _) => None,
        };
        let Some(folder) = worktree.or_else(|| root.clone()) else {
            return Gate::Failed("Could not find the project folder for the gate script.".into());
        };
        let spawned = match spawn(script, &folder) {
            // Storage cleanup removes a thread's worktree and keeps its path;
            // only a run makes it again.
            Err(error) => match root.filter(|root| thread.is_some() && *root != folder) {
                Some(root) => spawn(script, &root),
                None => Err(error),
            },
            spawned => spawned,
        };
        let mut running = match spawned {
            Ok(child) => Running(child),
            Err(error) => return Gate::Failed(format!("Gate script could not run: {error}")),
        };
        let timeout = self.ports().env.get().clock.sleep(TIMEOUT);
        tokio::select! {
            biased;
            status = running.0.wait() => match status {
                Ok(status) if status.success() => Gate::Passed,
                Ok(_) => Gate::Skipped,
                Err(error) => Gate::Failed(format!("Gate script could not run: {error}")),
            },
            () = timeout => Gate::Failed("Gate script timed out after 60 seconds.".into()),
        }
    }
}

fn spawn(script: &str, folder: &str) -> std::io::Result<Child> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", script])
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // A group of its own, so that what the script starts ends with it.
        .process_group(0)
        .kill_on_drop(true);
    let child = command.spawn()?;
    talia_prims::descriptors::give_back(child.id());
    Ok(child)
}

/// A script under way. Dropping it unfinished ends its whole process group.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // `id` is none once the child has been waited for.
        let group = self
            .0
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw);
        if let Some(group) = group
            && let Err(error) =
                rustix::process::kill_process_group(group, rustix::process::Signal::KILL)
        {
            tracing::warn!(%error, "could not stop a gate script");
        }
    }
}
