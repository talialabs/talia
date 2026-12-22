//! The commands a project lays its task folders out with (`worktreeLayout` in
//! its `t3.json`). Only the exact text a person approved is run.

use std::path::Path;
use std::time::Duration;

use talia_contracts_rpc::WorktreeLayoutCommandKind as Kind;
use talia_model::ThreadId;
use tokio::io::AsyncReadExt as _;
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;

use super::repositories::project_file;
use super::{Folder, Operation, TaskError, approvals};
use crate::feature::Services;

/// `LAYOUT_COMMAND_TIMEOUT_MS`.
const TIMEOUT: Duration = Duration::from_secs(600);
/// What a failure tells of the command's last words.
const TAIL: usize = 2_000;
/// Would point the command's git at another repository.
const REPOSITORY_SELECTORS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// One run of a layout command, and what it is told about the folder.
pub(super) struct LayoutRun<'a> {
    pub operation: Operation,
    pub command: &'a str,
    pub folder: &'a Folder,
    pub branch: &'a str,
    pub base_branch: Option<&'a str>,
    pub repositories: &'a [String],
    pub cancel: &'a CancellationToken,
}

/// A project's turn to run a layout command.
pub(super) struct Turn(#[expect(dead_code, reason = "held until dropped")] OwnedMutexGuard<()>);

/// Whether the project's own commands may run for whoever asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Commands {
    Permitted,
    RequestNotPermitted,
    AgentBelowFullAccess,
}

/// Whose request a command of the project would run for. Looked at each time
/// it would run: a thread's access can change while it waits.
#[derive(Clone, Debug)]
pub(crate) enum Asker {
    /// A client's request; what its session may do does not change.
    Request(Commands),
    /// A launch of `thread`, asked for by the agent of `asked_by`, if one did.
    Thread {
        thread: ThreadId,
        asked_by: Option<ThreadId>,
    },
}

/// The project's command: cleared to run, or why it stays unrun, worded to
/// end a sentence about the command.
pub(crate) enum Cleared {
    Run(String),
    Refused(&'static str),
}

pub(crate) fn refused_detail(refusal: &str) -> String {
    format!(
        "This project lays out its worktrees with its own command (worktreeLayout in t3.json), {refusal}"
    )
}

pub(super) fn text(project_root: &str, kind: Kind) -> Option<String> {
    let file = project_file(Path::new(project_root))?;
    match kind {
        Kind::Create => file.create,
        Kind::Remove => file.remove,
    }
}

impl Services {
    /// What may run for this asker now.
    async fn commands_of(&self, asker: &Asker) -> Commands {
        let (thread, asked_by) = match asker {
            Asker::Request(commands) => return *commands,
            Asker::Thread { thread, asked_by } => (thread, asked_by.as_ref()),
        };
        match self.may_run_project_commands(thread, asked_by).await {
            Ok(true) => Commands::Permitted,
            _ if asked_by.is_some() => Commands::AgentBelowFullAccess,
            _ => Commands::RequestNotPermitted,
        }
    }

    /// `None` when the project declares none.
    pub(super) async fn layout_command(
        &self,
        folder: &Folder,
        kind: Kind,
        asker: &Asker,
    ) -> Option<Cleared> {
        let command = text(&folder.project_root, kind)?;
        Some(match self.commands_of(asker).await {
            Commands::RequestNotPermitted => {
                Cleared::Refused("which this request is not permitted to run.")
            }
            Commands::AgentBelowFullAccess => Cleared::Refused(
                "which an agent can only have run from a thread in Full access. Switch the calling thread to Full access, or start the worktree thread yourself.",
            ),
            Commands::Permitted => {
                let approved = approvals::is_approved(
                    &self.store,
                    &folder.project_id,
                    kind.as_str(),
                    &command,
                );
                // An approval that cannot be read is not one.
                let approved = approved.await.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not read an approval");
                    false
                });
                if approved {
                    Cleared::Run(command)
                } else {
                    Cleared::Refused(
                        "which nobody has approved as it is written now. Review and approve it in the web or desktop app, under Worktree layout in the project's settings or when starting a worktree thread there.",
                    )
                }
            }
        })
    }

    /// Waits until no other layout command of the project runs, as they share
    /// its folder. `None` when cancelled.
    pub(super) async fn layout_turn(
        &self,
        project_root: &str,
        cancel: &CancellationToken,
    ) -> Option<Turn> {
        let key = project_root.to_owned();
        let turn = self.layouts.lock(&key);
        tokio::select! {
            turn = turn => Some(Turn(turn)),
            () = cancel.cancelled() => None,
        }
    }

    /// The command, its approval and who asks, looked at again once the turn
    /// has come. An error ends a sentence about the command, as
    /// [`Cleared::Refused`].
    pub(super) async fn still_cleared(
        &self,
        folder: &Folder,
        kind: Kind,
        asker: &Asker,
        command: &str,
    ) -> Result<(), &'static str> {
        match self.layout_command(folder, kind, asker).await {
            Some(Cleared::Run(now)) if now == command => Ok(()),
            Some(Cleared::Refused(reason)) => Err(reason),
            _ => Err("which changed while this request waited for its turn. Try again."),
        }
    }

    /// Runs the project's command for a folder of which something is gone
    /// (`TaskFolders.restore`). It may rebuild what no plain checkout has. If it may
    /// not run, or fails, the caller goes on without it.
    pub(crate) async fn lay_out_again(
        &self,
        folder: &Folder,
        branch: &str,
        commands: Commands,
        cancel: &CancellationToken,
    ) -> std::io::Result<()> {
        let left_out = |reason: &str| {
            tracing::info!(
                root = folder.root,
                reason,
                "plain checkouts come back in place of the project's worktree layout"
            );
        };
        let asker = Asker::Request(commands);
        let command = match self.layout_command(folder, Kind::Create, &asker).await {
            None => return Ok(()),
            Some(Cleared::Refused(reason)) => {
                left_out(reason);
                return Ok(());
            }
            Some(Cleared::Run(command)) => command,
        };
        tokio::fs::create_dir_all(&folder.root).await?;
        let Some(turn) = self.layout_turn(&folder.project_root, cancel).await else {
            return Ok(());
        };
        let cleared = self.still_cleared(folder, Kind::Create, &asker, &command);
        if let Err(reason) = cleared.await {
            left_out(reason);
            return Ok(());
        }
        let repositories = folder.repositories.iter();
        let repositories: Vec<_> = repositories.map(|it| it.repository_path.clone()).collect();
        let run = LayoutRun {
            operation: Operation::Create,
            command: &command,
            folder,
            branch,
            base_branch: None,
            repositories: &repositories,
            cancel,
        };
        if let Err(error) = self.run_layout(&turn, run).await {
            tracing::warn!(%error, root = folder.root, "the layout command failed at a restore");
        }
        Ok(())
    }

    /// Runs the approved text in the project folder.
    pub(super) async fn run_layout(
        &self,
        _turn: &Turn,
        run: LayoutRun<'_>,
    ) -> Result<(), TaskError> {
        let LayoutRun {
            operation,
            command,
            folder,
            branch,
            base_branch,
            repositories,
            cancel,
        } = run;
        let failed = |detail: String| {
            TaskError::new(
                operation,
                format!("The project's worktree layout command failed: {detail}"),
            )
        };
        let mut shell = tokio::process::Command::new("sh");
        shell
            .arg("-c")
            .arg(command)
            .current_dir(&folder.project_root)
            .env_clear()
            .envs(
                self.environment
                    .iter()
                    .filter(|(name, _)| !REPOSITORY_SELECTORS.iter().any(|it| name == it))
                    .map(|(name, value)| (name, value)),
            )
            .env("T3_PROJECT_ROOT", &folder.project_root)
            .env("T3_WORKTREE_ROOT", &folder.root)
            .env("T3_WORKTREE_PROJECT_PATH", &folder.project_path)
            .env("T3_WORKTREE_BRANCH", branch)
            .env("T3_WORKTREE_BASE", base_branch.unwrap_or(""))
            .env("T3_WORKTREE_REPOSITORIES", repositories.join("\n"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        let mut child = shell.spawn().map_err(|error| failed(error.to_string()))?;
        let group = child.id();
        let stderr = child.stderr.take();
        let run = async {
            let mut tail = Vec::new();
            if let Some(mut stderr) = stderr {
                let mut chunk = [0; 4096];
                while let Ok(read @ 1..) = stderr.read(&mut chunk).await {
                    tail.extend_from_slice(&chunk[..read]);
                    let over = tail.len().saturating_sub(TAIL);
                    tail.drain(..over);
                }
            }
            (child.wait().await, tail)
        };
        let ended = tokio::select! {
            ended = run => Some(ended),
            () = self.env.clock.sleep(TIMEOUT) => None,
            () = cancel.cancelled() => None,
        };
        let Some((status, tail)) = ended else {
            // Also what the command started.
            if let Some(group) = group.and_then(|id| i32::try_from(id).ok()) {
                let group = rustix::process::Pid::from_raw(group);
                if let Some(group) = group {
                    let _ =
                        rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                }
            }
            return Err(failed("it did not end in time".to_owned()));
        };
        let status = status.map_err(|error| failed(error.to_string()))?;
        if status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&tail).trim().to_owned();
        let code = status
            .code()
            .map_or("none".to_owned(), |code| code.to_string());
        Err(failed(
            format!("exit code {code}. {said}").trim().to_owned(),
        ))
    }
}
