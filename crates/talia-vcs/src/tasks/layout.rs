//! The commands a project lays its task folders out with (`worktreeLayout` in
//! its `t3.json`). Only the exact text a person approved is run.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_contracts_rpc::WorktreeLayoutCommandKind as Kind;
use talia_git::{Invoke, RunError};
use talia_model::ThreadId;
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;

use super::create::common_dir;
use super::remove::{ELSEWHERE, checkouts, is_gone, lies_in};
use super::repositories::project_file;
use super::{Folder, Operation, TaskError, approvals};
use crate::feature::Services;
use crate::restore_tasks::is_empty_folder;

/// `LAYOUT_COMMAND_TIMEOUT_MS`.
const TIMEOUT: Duration = Duration::from_secs(600);
/// What a failure tells of the command's last words.
const TAIL: usize = 2_000;

/// The most git may say a commit holds.
const LISTING: usize = 64 * 1024 * 1024;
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
    /// Where a create command may check out what, with the repository first.
    pub checkouts: &'a [(String, String)],
    /// One of those folders that this call made and that is still empty: it
    /// counts as one with nothing at it.
    pub new_folder: Option<&'a str>,
    pub cancel: &'a CancellationToken,
}

/// Why a run did not do what it was for.
#[derive(Debug, thiserror::Error)]
pub(super) enum LayoutError {
    #[error(transparent)]
    Failed(TaskError),
    /// Also, a checkout that git did not finish is still there.
    #[error(transparent)]
    Unfinished(TaskError),
}

impl From<LayoutError> for TaskError {
    fn from(error: LayoutError) -> Self {
        let (LayoutError::Failed(error) | LayoutError::Unfinished(error)) = error;
        error
    }
}

/// Makes the folder, with its parents. True when it was not there.
async fn make_folder(folder: &Path) -> std::io::Result<bool> {
    if let Some(parent) = folder.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    match tokio::fs::create_dir(folder).await {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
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

impl Asker {
    /// The thread the request is for, none for a client's.
    pub(crate) fn thread(&self) -> Option<&str> {
        match self {
            Self::Thread { thread, .. } => Some(thread.as_str()),
            Self::Request(_) => None,
        }
    }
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
    ) -> Result<(), String> {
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
        let root = Path::new(&folder.root);
        // Made before the wait, as upstream does.
        let made = make_folder(root).await;
        let mut is_ours = made.map_err(|error| error.to_string())?;
        let ran = async {
            let Some(turn) = self.layout_turn(&folder.project_root, cancel).await else {
                return Ok(false);
            };
            let cleared = self.still_cleared(folder, Kind::Create, &asker, &command);
            if let Err(reason) = cleared.await {
                left_out(reason);
                return Ok(false);
            }
            // Whoever had the turn before may have taken theirs away.
            let made = make_folder(root).await;
            is_ours |= made.map_err(|error| error.to_string())?;
            // Stricter than upstream: a command that begins with an empty
            // folder would take the work of what is still there. A new one that
            // is still empty holds nobody's.
            let is_new = is_ours && is_empty_folder(root).await;
            if !is_new && !self.all_saved(folder).await {
                left_out("the folder holds work that is nowhere else.");
                return Ok(false);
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
                checkouts: &checkouts(folder),
                new_folder: is_new.then_some(folder.root.as_str()),
                cancel,
            };
            match self.run_layout(&turn, run).await {
                Ok(()) => Ok(true),
                Err(LayoutError::Failed(error)) => {
                    tracing::warn!(%error, root = folder.root, "the layout command failed at a restore");
                    Ok(false)
                }
                // What git did not finish would count as whole.
                Err(LayoutError::Unfinished(error)) => Err(error.detail),
            }
        }
        .await;
        // Where the folder is a checkout itself, one that stayed empty would
        // pass for a person's at the next restore and keep the command from
        // running. Only an empty folder goes.
        let is_checkout = checkouts(folder).iter().any(|(_, it)| *it == folder.root);
        if is_ours && is_checkout && !matches!(ran, Ok(true)) {
            let _ = tokio::fs::remove_dir(root).await;
        }
        ran.map(drop)
    }

    /// Runs the approved text in the project folder.
    pub(super) async fn run_layout(
        &self,
        _turn: &Turn,
        run: LayoutRun<'_>,
    ) -> Result<(), LayoutError> {
        let LayoutRun {
            operation,
            command,
            folder,
            branch,
            base_branch,
            repositories,
            checkouts,
            new_folder,
            cancel,
        } = run;
        let failed = |detail: String| {
            TaskError::new(
                operation,
                format!("The project's worktree layout command failed: {detail}"),
            )
        };
        let empty = self.empty_places(checkouts, new_folder).await;
        let inherited = self.environment.iter();
        let mut env: talia_git::Env = inherited
            .filter(|(name, _)| !REPOSITORY_SELECTORS.iter().any(|it| name == it))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        for (name, value) in [
            ("T3_PROJECT_ROOT", folder.project_root.as_str()),
            ("T3_WORKTREE_ROOT", &folder.root),
            ("T3_WORKTREE_PROJECT_PATH", &folder.project_path),
            ("T3_WORKTREE_BRANCH", branch),
            ("T3_WORKTREE_BASE", base_branch.unwrap_or("")),
            ("T3_WORKTREE_REPOSITORIES", &repositories.join("\n")),
        ] {
            env.insert(name.into(), value.into());
        }
        let mut tail = Vec::new();
        let mut keep_tail = |chunk: &[u8]| {
            tail.extend_from_slice(chunk);
            let over = tail.len().saturating_sub(TAIL);
            tail.drain(..over);
        };
        // The time limit is a stop too: the run comes back once all it started
        // has ended.
        let stop = cancel.child_token();
        let args = ["-c".into(), command.into()];
        let run = talia_git::run_with_all_it_starts(talia_git::Spec {
            program: Path::new("sh"),
            args: &args,
            env: &env,
            cwd: Some(Path::new(&folder.project_root)),
            stdin: None,
            timeout: None,
            max_output_bytes: 0,
            output_mode: talia_git::OutputMode::Truncate,
            truncated_marker: "",
            stop_at_limit: false,
            cancel: &stop,
            on_stdout: None,
            on_stderr: Some(&mut keep_tail),
            on_spawn: None,
        });
        let limit = async {
            self.env.clock.sleep(TIMEOUT).await;
            stop.cancel();
            std::future::pending().await
        };
        let ran = tokio::select! {
            ran = run => ran,
            never = limit => never,
        };
        let code = ran.as_ref().ok().and_then(|output| output.code);
        // A shell tells with these that a signal ended what it ran.
        if code.is_none_or(|code| code > 128) {
            for place in empty {
                let taken_back = self.take_back_unfinished(folder, place).await;
                taken_back.map_err(|why| LayoutError::Unfinished(failed(why)))?;
            }
        }
        let ended = match (ran, code) {
            (Ok(_), Some(0)) => Ok(()),
            (Ok(_), code) => {
                let code = code.map_or("none".to_owned(), |code| code.to_string());
                let said = String::from_utf8_lossy(&tail);
                let said = format!("exit code {code}. {}", said.trim());
                Err(failed(said.trim().to_owned()))
            }
            (
                Err(
                    RunError::Spawn(error)
                    | RunError::Stdin { source: error, .. }
                    | RunError::Read { source: error, .. },
                ),
                _,
            ) => Err(failed(error.to_string())),
            (Err(_), _) => Err(failed("it did not end in time".to_owned())),
        };
        ended.map_err(LayoutError::Failed)
    }

    /// The places among `checkouts` that a run would fill: nothing is there, or
    /// it is `new_folder`, and nobody locked git's record of what was.
    async fn empty_places(
        &self,
        checkouts: &[(String, String)],
        new_folder: Option<&str>,
    ) -> Vec<Place> {
        let mut empty = Vec::new();
        for (repository, worktree) in checkouts {
            let is_new = new_folder == Some(worktree.as_str());
            let common = common_dir(&self.workflow.git, repository).await;
            let place = Place {
                repository: repository.into(),
                common,
                worktree: worktree.into(),
            };
            let looked = tokio::task::spawn_blocking(move || {
                let is_locked = place.record().is_some_and(|record| has_lock(&record));
                ((is_new || is_gone(&place.worktree)) && !is_locked).then_some(place)
            });
            empty.extend(looked.await.ok().flatten());
        }
        empty
    }

    /// A checkout that git did not finish has its `.git` and would count as
    /// whole, with most of its files missing. So after a run that did not end
    /// by itself, one in `place` goes, with git's record of it. It came with
    /// that run. A folder that git has no such record of stays as it is.
    async fn take_back_unfinished(&self, folder: &Folder, place: Place) -> Result<(), String> {
        let looked = tokio::task::spawn_blocking(move || (place.unfinished(), place));
        let (unfinished, place) = looked.await.map_err(|error| error.to_string())?;
        let Some(record) = unfinished else {
            return Ok(());
        };
        let worktree = place.worktree.display();
        tracing::warn!(%worktree, "taking back what an ended layout command left of a checkout");
        let left = |why: String| {
            format!("it was ended while it made {worktree}, which could not be taken back: {why}")
        };
        if !is_gone(&place.worktree) {
            if !lies_in(folder, &worktree.to_string()) {
                return Err(left(ELSEWHERE.to_owned()));
            }
            self.remove_unfinished(&place, &record)
                .await
                .map_err(left)?;
        }
        let git = &self.workflow.git;
        let forgotten = git.forget_worktree(&place.repository, &place.worktree);
        forgotten.await.map_err(|error| left(error.to_string()))
    }

    /// Removes the files of a half checkout one by one, so that nothing goes
    /// that a checkout of its commit would not have put there.
    async fn remove_unfinished(&self, place: &Place, record: &Path) -> Result<(), String> {
        let mut git_dir = OsString::from("--git-dir=");
        git_dir.push(record);
        let args = ["ls-tree", "-r", "-t", "-z", "--full-tree", "HEAD"].map(OsString::from);
        let args = std::iter::once(git_dir).chain(args);
        let mut list = Invoke::new("WorktreeLayout.unfinished", &place.repository, args);
        list.max_output_bytes = LISTING;
        let listed = self.workflow.git.run(list).await;
        let listed = listed.map_err(|error| error.to_string())?;
        if listed.stdout_truncated {
            return Err("its commit holds too many files to list".to_owned());
        }
        let worktree = place.worktree.clone();
        let removed = tokio::task::spawn_blocking(move || remove_listed(&worktree, &listed.stdout));
        removed.await.map_err(|error| error.to_string())?
    }
}

/// `listed` is `git ls-tree -r -t -z`. Nothing goes unless all that is there is
/// in it. What arrives meanwhile stays, and so does its folder.
fn remove_listed(worktree: &Path, listed: &str) -> Result<(), String> {
    let mut files = HashSet::new();
    let mut folders = HashSet::new();
    for entry in listed.split_terminator('\0') {
        let Some((about, path)) = entry.split_once('\t') else {
            continue;
        };
        // What is neither a file nor a folder here is a submodule's folder.
        match about.split(' ').nth(1) {
            Some("blob") => files.insert(Path::new(path)),
            _ => folders.insert(Path::new(path)),
        };
    }
    let failed = |error: std::io::Error| error.to_string();
    let own = worktree.join(".git");
    let mut found_files = Vec::new();
    let mut found_folders = Vec::new();
    let mut unread = vec![worktree.to_owned()];
    while let Some(folder) = unread.pop() {
        for entry in std::fs::read_dir(folder).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let path = entry.path();
            let is_folder = entry.file_type().map_err(failed)?.is_dir();
            if path == own && !is_folder {
                continue;
            }
            let name = path.strip_prefix(worktree).unwrap_or(&path);
            let expected = if is_folder { &folders } else { &files };
            if !expected.contains(name) {
                let name = name.display();
                return Err(format!("it holds {name}, which git did not put there"));
            }
            if is_folder {
                unread.push(path.clone());
                found_folders.push(path);
            } else {
                found_files.push(path);
            }
        }
    }
    for file in found_files {
        std::fs::remove_file(file).map_err(failed)?;
    }
    // Each folder was found after the one that holds it.
    for folder in found_folders.iter().rev() {
        std::fs::remove_dir(folder).map_err(failed)?;
    }
    if !is_gone(&own) {
        std::fs::remove_file(own).map_err(failed)?;
    }
    std::fs::remove_dir(worktree).map_err(failed)
}

/// Where a layout command may check out what.
struct Place {
    repository: PathBuf,
    /// The git folder that holds the repository's records of its checkouts.
    common: Option<PathBuf>,
    worktree: PathBuf,
}

/// What git has beside its record while it fills a checkout: the lock on the
/// index, or one on the worktree with the reason that git or this server gives
/// while making it. A person's lock says something else.
fn has_lock(record: &Path) -> bool {
    let making =
        |reason: String| reason.trim_end() == "initializing" || reason.starts_with("t3-create-");
    !is_gone(record.join("index.lock"))
        || std::fs::read_to_string(record.join("locked")).is_ok_and(making)
}

/// git writes the index of a new worktree once all its files are there, and
/// takes its lock off the record after that. So a lock without an index is what
/// a git leaves that was killed, or one that is still at work. A locked checkout
/// with an index is whole.
pub(crate) fn is_unfinished(record: &Path) -> bool {
    is_gone(record.join("index")) && has_lock(record)
}

impl Place {
    /// git's record of a checkout here.
    fn record(&self) -> Option<PathBuf> {
        let real = |path: &Path| {
            let parent = path.parent().map(std::fs::canonicalize);
            match (parent, path.file_name()) {
                (Some(Ok(parent)), Some(name)) => parent.join(name),
                _ => path.to_owned(),
            }
        };
        let wanted = real(&self.worktree);
        let records = std::fs::read_dir(self.common.as_ref()?.join("worktrees"));
        let mut records = records.ok()?.flatten().map(|record| record.path());
        records.find(|record| {
            let file = std::fs::read_to_string(record.join("gitdir"));
            file.is_ok_and(|file| {
                let file = record.join(file.trim_end_matches(['\r', '\n']));
                file.parent().is_some_and(|it| real(it) == wanted)
            })
        })
    }

    /// git's record of a checkout here that it did not finish. What is here
    /// without one is not git's to take back.
    fn unfinished(&self) -> Option<PathBuf> {
        self.record().filter(|record| is_unfinished(record))
    }
}
