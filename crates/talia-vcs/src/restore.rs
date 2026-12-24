//! Brings back a thread's worktree that is gone
//! (`workspace/restoreMissingWorktree.ts`). The folder of a task in several
//! repositories gets back each checkout it lost (`restore_tasks.rs`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use talia_git::{
    GitDriver, NewWorktree, WorktreeEvent, WorktreeProgress, resolve_path, worktrees_directory,
};
use talia_kernel::{
    Cause, FolderLease, KeptByUndos, MissingWorktree, ReplacedFolder, UndoAttempt, WorktreeLocked,
    WorktreeRestore, cause,
};
use talia_model::{CommandId, Thread};
use tokio_util::sync::CancellationToken;

use crate::broadcaster::real_folder;
use crate::feature::{Services, Shared};
use crate::launches::{SetupOf, commands_for_link};
use crate::records;
use crate::scripts;

/// `git worktree remove` skips some folders on Windows and leaves these behind.
const LEFTOVERS: [&str; 2] = ["node_modules", ".next"];

/// In the worktree's git folder while its submodules are not all there: it
/// outlasts a restart and leaves with the worktree.
const SUBMODULES_PENDING: &str = "t3-submodules-pending";

#[derive(Debug, thiserror::Error)]
pub(crate) enum RestoreError {
    #[error("Could not recreate the worktree for branch '{branch}' at {path}.")]
    Failed {
        branch: String,
        path: String,
        source: Cause,
    },
    /// Says why: it goes on only once a person has done something about it.
    #[error("Could not recreate the worktree for branch '{branch}' at {path}: {source}")]
    NotSaved {
        branch: String,
        path: String,
        source: Cause,
    },
    #[error(
        "Could not recreate branch '{branch}' at {path}: the project workspace has no commit to start it from."
    )]
    NoBase { branch: String, path: String },
    /// A checkout of a task folder that is not the thread's.
    #[error(
        "{} holds a separate checkout instead of the thread's worktree. Move it away and try again.",
        blocked(.folder)
    )]
    Blocked { folder: String },
    /// git did not finish the worktree: the sentence says what a person does.
    #[error("{0}")]
    Unfinished(String),
}

/// The folder as the user knows it: relative to the thread's own, empty for
/// that one.
fn blocked(folder: &str) -> String {
    match folder {
        "" => "The thread's folder".to_owned(),
        folder => format!("The {folder} folder"),
    }
}

/// The setups that restored worktrees still need. The marks lie on disk by
/// checkout and go only once a setup worked, so one that failed, was stopped or
/// cut off by a restart runs again with the next turn.
pub(crate) struct Restores {
    marks: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    running: HashSet<PathBuf>,
    /// Marks that could not be written.
    unwritten: HashSet<PathBuf>,
}

/// Ends the claim on a setup when dropped.
struct Claim<'a>(&'a Restores, PathBuf);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.state().running.remove(&self.1);
    }
}

impl Restores {
    pub fn new(marks: PathBuf) -> Self {
        Self {
            marks,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark(&self, worktree: &Path) -> PathBuf {
        let digest = Sha256::digest(worktree.as_os_str().as_encoded_bytes());
        let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        self.marks.join(name)
    }

    pub(crate) async fn mark_pending(&self, worktree: &Path) {
        let written = async {
            tokio::fs::create_dir_all(&self.marks).await?;
            tokio::fs::write(self.mark(worktree), "").await
        };
        if let Err(error) = written.await {
            tracing::warn!(%error, worktree = %worktree.display(), "could not note that a worktree needs its setup");
            self.state().unwritten.insert(worktree.to_owned());
        }
    }

    async fn is_pending(&self, worktree: &Path) -> bool {
        self.state().unwritten.contains(worktree) || exists_or(&self.mark(worktree), false).await
    }

    async fn done(&self, worktree: &Path) -> std::io::Result<()> {
        use std::io::ErrorKind::{NotADirectory, NotFound};
        match tokio::fs::remove_file(self.mark(worktree)).await {
            Err(error) if ![NotFound, NotADirectory].contains(&error.kind()) => return Err(error),
            _ => {}
        }
        self.state().unwritten.remove(worktree);
        Ok(())
    }

    fn is_running(&self, worktree: &Path) -> bool {
        self.state().running.contains(worktree)
    }

    /// `None` while another thread sets the same checkout up.
    fn claim(&self, worktree: &Path) -> Option<Claim<'_>> {
        let is_first = self.state().running.insert(worktree.to_owned());
        is_first.then(|| Claim(self, worktree.to_owned()))
    }
}

pub(crate) async fn exists_or(path: &Path, unknown: bool) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(unknown)
}

/// The folder has no checkout and nothing but folders that a removal leaves, so
/// nothing of the user's.
pub(crate) async fn holds_only_leftovers(worktree: &Path) -> bool {
    let look = async {
        if tokio::fs::try_exists(worktree.join(".git")).await? {
            return Ok::<_, std::io::Error>(false);
        }
        let mut entries = tokio::fs::read_dir(worktree).await?;
        while let Some(entry) = entries.next_entry().await? {
            let is_known = LEFTOVERS.iter().any(|name| entry.file_name() == *name);
            if !is_known || !tokio::fs::metadata(entry.path()).await?.is_dir() {
                return Ok(false);
            }
        }
        Ok(true)
    };
    look.await.unwrap_or(false)
}

/// Removes what a removal leaves. Keeps the folder itself, which git accepts
/// when it is empty. Only by name: something else may have come just now.
async fn clear(worktree: &Path) -> std::io::Result<()> {
    for name in LEFTOVERS {
        let entry = worktree.join(name);
        match tokio::fs::symlink_metadata(&entry).await {
            Ok(found) if found.is_symlink() => tokio::fs::remove_file(&entry).await?,
            Ok(found) if found.is_dir() => tokio::fs::remove_dir_all(&entry).await?,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Where the worktree's git folder says that submodules are missing.
pub(crate) fn submodules_mark(worktree: &Path) -> Option<PathBuf> {
    let file = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let target = file
        .strip_prefix("gitdir: ")?
        .trim_end_matches(['\r', '\n']);
    (!target.is_empty()).then(|| resolve_path(worktree, target).join(SUBMODULES_PENDING))
}

fn note_pending_submodules(worktree: &Path) {
    if let Some(mark) = submodules_mark(worktree)
        && let Err(error) = std::fs::write(&mark, "")
    {
        tracing::warn!(%error, mark = %mark.display(), "could not note that submodules are missing");
    }
}

pub(crate) async fn forget(mark: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_file(mark).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The path with the links of its nearest existing ancestor followed, as git
/// does.
pub(crate) async fn real_location(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = tokio::fs::canonicalize(at).await {
            return missing
                .iter()
                .rev()
                .fold(real, |path, name| path.join(name));
        }
        let (Some(parent), Some(name)) = (at.parent(), at.file_name()) else {
            return path.to_owned();
        };
        missing.push(name);
        at = parent;
    }
}

impl Services {
    /// Whether the path is `<worktrees>/<repository>/<branch>`
    /// (`isManagedWorktreePath`): clients name worktrees freely, and only
    /// folders this server could have made are made again. An imported thread
    /// keeps the worktree the other server made.
    pub(crate) async fn is_managed_worktree(&self, worktree: &str) -> bool {
        let path = Path::new(worktree);
        if !path.is_absolute() || resolve_path(path, "").as_os_str() != worktree {
            return false;
        }
        let mut settings = self.worktree_settings("").await;
        let earlier = self
            .settings
            .current()
            .previous_worktrees_directories
            .clone();
        let mut roots = vec![self.worktrees.clone()];
        roots.extend(self.imported_home().map(|home| home.join("worktrees")));
        roots.extend(worktrees_directory(&settings));
        for setting in earlier {
            settings.directory = setting.to_string();
            roots.extend(worktrees_directory(&settings));
        }
        let path = real_location(path).await;
        for root in roots {
            let root = real_location(&root).await;
            let below = path.strip_prefix(&root);
            if root.parent().is_some() && below.is_ok_and(|it| it.components().count() == 2) {
                return true;
            }
        }
        false
    }

    /// Has the providers read a worktree again that something was written into.
    pub(crate) fn rescan_worktree(&self, worktree: &str) {
        if let Some(providers) = self.providers.get() {
            providers.rescan_workspace(worktree);
        }
    }

    pub(crate) fn imported_home(&self) -> Option<PathBuf> {
        self.imported.as_ref()?.home()
    }

    /// A thread without a project gets an empty folder again, straight below
    /// that project's own root (`recreateScratchFolder`), or below that of the
    /// server it was imported from: the project has moved since, its threads
    /// have not. What fails is left to the start, which finds the folder missing.
    async fn restore_scratch_folder(&self, thread: &Thread, folder: &str) {
        let folder = Path::new(folder);
        if resolve_path(folder, "") != folder || exists_or(folder, true).await {
            return;
        }
        let Some(project) = self.project(&thread.project_id).await else {
            return;
        };
        let Some(parent) = folder.parent() else {
            return;
        };
        let own = self.worktrees.parent().map(Path::to_owned);
        let mut roots = Vec::new();
        for home in own.into_iter().chain(self.imported_home()) {
            let root = home.join("scratch");
            roots.extend(tokio::fs::canonicalize(&root).await);
            roots.push(root);
        }
        let is_scratch = |folder: &Path| roots.iter().any(|root| root == folder);
        if !is_scratch(parent) || !is_scratch(&resolve_path(Path::new(&project.workspace_root), ""))
        {
            return;
        }
        tracing::warn!(thread = %thread.id, folder = %folder.display(), "recreating a missing scratch folder");
        if let Err(error) = tokio::fs::create_dir_all(folder).await {
            tracing::warn!(%error, "could not recreate a scratch folder");
        }
    }

    pub(crate) async fn is_task_folder(&self, worktree: &str) -> bool {
        let real = real_folder(worktree).await;
        for path in [worktree, &real] {
            match records::is_task_folder(&self.store, path).await {
                Ok(false) => {}
                Ok(true) => return true,
                Err(error) => tracing::warn!(%error, "could not read the folders of tasks"),
            }
        }
        false
    }

    async fn recreate(
        &self,
        repository: &str,
        worktree: &Path,
        request: &NewWorktree,
        git: &GitDriver,
    ) -> Result<(), Cause> {
        let settings = self.worktree_settings(repository).await;
        let claimed = Arc::new(Mutex::new(false));
        let progress: WorktreeProgress = Arc::new({
            let claimed = Arc::clone(&claimed);
            move |event| {
                if let WorktreeEvent::Claimed(path) = event {
                    note_pending_submodules(Path::new(path));
                    *claimed.lock().unwrap_or_else(PoisonError::into_inner) = true;
                }
            }
        });
        let made = crate::worktree_base::create_worktree(git, request, &settings, Some(&progress));
        if let Err(error) = made.await {
            // A hook that fails leaves the worktree, without its submodules.
            if !*claimed.lock().unwrap_or_else(PoisonError::into_inner) {
                note_pending_submodules(worktree);
            }
            return Err(cause(error));
        }
        match submodules_mark(worktree) {
            Some(mark) => forget(&mark).await.map_err(cause),
            None => Ok(()),
        }
    }

    /// Checks the branch out again. False when nothing was missing.
    async fn restore_missing(
        &self,
        thread: &Thread,
        git: &GitDriver,
    ) -> Result<bool, RestoreError> {
        let Some(path) = &thread.worktree_path else {
            return Ok(false);
        };
        // A task folder says of each of its checkouts.
        let folder = self.task_over(path.as_str()).await;
        if folder.is_none()
            && let Some(why) = self.unfinished_in(Path::new(path.as_str())).await
        {
            return Err(RestoreError::Unfinished(why));
        }
        let Some(branch) = &thread.branch else {
            self.restore_scratch_folder(thread, path.as_str()).await;
            return Ok(false);
        };
        let (path, branch) = (path.to_string(), branch.to_string());
        if let Some(folder) = folder {
            let commands = commands_for_link(thread);
            let restored = self.restore_task(&folder, &path, &branch, commands, git);
            return restored.await;
        }
        let worktree = Path::new(&path);
        let there = exists_or(worktree, true).await;
        let leftovers = there && holds_only_leftovers(worktree).await;
        let mut unfinished = None;
        let mut without_git = false;
        if there && !leftovers {
            let mark = submodules_mark(worktree);
            match mark {
                Some(mark) if exists_or(&mark, false).await => unfinished = Some(mark),
                _ if exists_or(&worktree.join(".git"), true).await => return Ok(false),
                _ => without_git = true,
            }
        }
        if self.is_task_folder(&path).await || !self.is_managed_worktree(&path).await {
            return Ok(false);
        }
        let Some(project) = self.project(&thread.project_id).await else {
            return Ok(false);
        };
        // A git that is killed while it removes an unfinished worktree can have
        // unlinked `.git` and left the files and its record.
        if without_git {
            let cwd = Path::new(&project.workspace_root);
            let why = self.unfinished_gone(cwd, worktree).await;
            return why.map_or(Ok(false), |why| Err(RestoreError::Unfinished(why)));
        }
        let failed = |source: Cause| RestoreError::Failed {
            branch: branch.clone(),
            path: path.clone(),
            source,
        };
        tracing::warn!(thread = %thread.id, worktree = path, branch, "recreating a missing worktree");
        if let Some(mark) = unfinished {
            let settings = self.worktree_settings(&project.workspace_root).await;
            let filled = git.update_worktree_submodules(worktree, &settings).await;
            filled.map_err(|error| failed(cause(error)))?;
            forget(&mark).await.map_err(|error| failed(cause(error)))?;
            return Ok(true);
        }
        let cwd = Path::new(&project.workspace_root);
        // An undo that the server was killed in can have left one.
        let saved = self.detach_changed(cwd, worktree).await;
        saved.map_err(|source| RestoreError::NotSaved {
            branch: branch.clone(),
            path: path.clone(),
            source,
        })?;
        let recreated = self.check_out_again(cwd, worktree, &branch, git).await;
        if recreated.is_err() && exists_or(&worktree.join(".git"), false).await {
            // A failed hook leaves a checkout that can be used once it is set up.
            self.restores.mark_pending(worktree).await;
        }
        recreated.map(|()| true)
    }

    /// Checks `branch` of the repository at `cwd` out at `worktree`, which is
    /// gone or holds only what a removal leaves.
    pub(crate) async fn check_out_again(
        &self,
        cwd: &Path,
        worktree: &Path,
        branch: &str,
        git: &GitDriver,
    ) -> Result<(), RestoreError> {
        let path = worktree.to_string_lossy();
        let failed = |source: Cause| RestoreError::Failed {
            branch: branch.to_owned(),
            path: path.to_string(),
            source,
        };
        if let Some(why) = self.unfinished_gone(cwd, worktree).await {
            return Err(RestoreError::Unfinished(why));
        }
        // The prune drops each registration of the repository whose folder is
        // out of reach, with what is staged there, so it runs only when git can
        // then add this one. A disk that is away has no parent to make.
        if let Some(parent) = worktree.parent() {
            let made = tokio::fs::create_dir_all(parent).await;
            made.map_err(|error| failed(cause(error)))?;
        }
        match tokio::fs::symlink_metadata(worktree).await {
            // Never through a link: emptying it would empty what it leads to.
            // With files in it, `git worktree repair` can still bring it back.
            Ok(found) if !found.is_dir() || !holds_only_leftovers(worktree).await => {
                return Err(failed(cause("something else is in its place")));
            }
            Ok(_) => clear(worktree)
                .await
                .map_err(|error| failed(cause(error)))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(cause(error))),
        }
        let pruned = git.prune_worktrees(cwd).await;
        pruned.map_err(|error| failed(cause(error)))?;
        let request = git.recreated_worktree(cwd, branch, &path).await;
        let request = request.map_err(|error| failed(cause(error)))?;
        let request = request.ok_or_else(|| RestoreError::NoBase {
            branch: branch.to_owned(),
            path: path.to_string(),
        })?;
        let repository = cwd.to_string_lossy();
        let made = self.recreate(&repository, worktree, &request, git).await;
        let Err(error) = made else {
            return Ok(());
        };
        let source = self.why_not_made(cwd, worktree, error).await;
        if source.is::<WorktreeLocked>() {
            return Err(RestoreError::NotSaved {
                branch: branch.to_owned(),
                path: path.to_string(),
                source,
            });
        }
        Err(failed(source))
    }
}

impl Shared {
    /// `lease` when the caller has the folder already; it is kept until git is
    /// done, also when the caller goes away.
    async fn restore_with(
        &self,
        thread: &Thread,
        lease: Option<Arc<FolderLease>>,
    ) -> Result<(), Cause> {
        let Some(path) = &thread.worktree_path else {
            return Ok(());
        };
        let key = resolve_path(Path::new(path.as_str()), "");
        let (services, thread) = (self.clone(), thread.clone());
        let path = path.to_string();
        // A stop drops this call. It ends git, and the hooks git runs, while the
        // task goes on to note what git did not finish.
        let stop = CancellationToken::new();
        let _stopping = stop.clone().drop_guard();
        let restored = tokio::spawn(async move {
            let services = services.get();
            let restores = &services.restores;
            let _lease = match lease {
                Some(lease) => lease,
                None => {
                    // A task folder is added to, renamed and removed as a whole,
                    // under its project folder. It is read again once that is held.
                    let folder = services.task_over(&path).await;
                    let held = folder.map_or_else(|| key.clone(), |it| it.project_path.into());
                    Arc::new(services.leases.folder(&held).await)
                }
            };
            if stop.is_cancelled() {
                return Ok(());
            }
            let git = services.workflow.git.with_cancel(stop);
            if services.restore_missing(&thread, &git).await? {
                restores.mark_pending(&key).await;
            }
            Ok::<_, RestoreError>(())
        });
        restored.await.map_err(cause)?.map_err(|error| match error {
            // As a type the callers know: its message is all a person needs.
            RestoreError::Unfinished(why) => cause(WorktreeLocked(why)),
            error => cause(error),
        })
    }
}

impl Services {
    /// The project's own folder, for a worktree of a thread that is gone.
    async fn project_of_gone(&self, cwd: &str) -> Option<String> {
        if exists_or(Path::new(cwd), true).await || !self.is_managed_worktree(cwd).await {
            return None;
        }
        let read = async {
            let project = records::project_of_worktree(&self.store, cwd).await?;
            match project {
                Some(project) => records::folder_of_project(&self.store, &project).await,
                None => Ok(None),
            }
        };
        let found: talia_store::Result<Option<String>> = read.await;
        found.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the project of a worktree");
            None
        })
    }
}

#[async_trait]
impl WorktreeRestore for Shared {
    async fn scan_directory(&self, cwd: &str) -> String {
        let project = self.get().project_of_gone(cwd).await;
        project.unwrap_or_else(|| cwd.to_owned())
    }

    async fn removed(&self, thread: &Thread) -> Option<String> {
        let (Some(path), Some(_)) = (&thread.worktree_path, &thread.branch) else {
            return None;
        };
        if let Some(folder) = self.get().task_over(path.as_str()).await {
            return self.get().removed_of_task(&folder).await;
        }
        let worktree = Path::new(path.as_str());
        let removed = !exists_or(worktree, true).await || holds_only_leftovers(worktree).await;
        (removed && !self.get().is_task_folder(path.as_str()).await).then(|| path.to_string())
    }

    async fn restore(&self, thread: &Thread) -> Result<(), Cause> {
        self.restore_with(thread, None).await
    }

    async fn restore_held(&self, thread: &Thread, lease: Arc<FolderLease>) -> Result<(), Cause> {
        self.restore_with(thread, Some(lease)).await
    }

    async fn kept_by_undos(
        &self,
        thread: &Thread,
        request_id: &CommandId,
        only_new: bool,
        most: usize,
    ) -> KeptByUndos {
        let services = self.get();
        let kept = services.kept_by_undos(thread, request_id, only_new, most);
        kept.await
    }

    async fn missing_for_undo(
        &self,
        thread: &Thread,
        restores_files: bool,
    ) -> Option<MissingWorktree> {
        let services = self.get();
        services.missing_for_undo(thread, restores_files).await
    }

    async fn make_again_for_undo(
        &self,
        thread: &Thread,
        missing: MissingWorktree,
        lease: Option<Arc<FolderLease>>,
        attempt: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        self.make_again(thread, missing, lease, attempt).await
    }

    async fn unfinished(&self, folder: &Path) -> Option<String> {
        self.get().unfinished_in(folder).await
    }

    async fn needs_set_up(&self, thread: &Thread) -> bool {
        let services = self.get();
        let Some(path) = &thread.worktree_path else {
            return false;
        };
        let key = resolve_path(Path::new(path.as_str()), "");
        !services.restores.is_running(&key)
            && services.restores.is_pending(&key).await
            // Without the project the mark stays for the next turn.
            && services.project(&thread.project_id).await.is_some()
    }

    async fn set_up(&self, thread: &Thread) -> Result<bool, Cause> {
        let services = self.get();
        let restores = &services.restores;
        let Some(path) = &thread.worktree_path else {
            return Ok(false);
        };
        let key = resolve_path(Path::new(path.as_str()), "");
        let Some(_claim) = restores.claim(&key) else {
            return Ok(false);
        };
        // Without the project the mark stays for the next turn.
        if !restores.is_pending(&key).await || services.project(&thread.project_id).await.is_none()
        {
            return Ok(false);
        }
        let setup = SetupOf {
            services: self,
            thread: &thread.id,
            project: &thread.project_id,
            worktree: path.as_str(),
            asked_by: None,
            terminal: &Mutex::default(),
        };
        let started = setup.start(Some(Arc::new(|_: &str| {}))).await;
        if let Some((script, Some(completion))) = started.map_err(cause)? {
            // A composer may have read the worktree before the script linked
            // its skills.
            if scripts::is_async(&script) {
                let (shared, path) = (self.clone(), path.to_string());
                tokio::spawn(async move {
                    completion.end().await;
                    shared.get().rescan_worktree(&path);
                });
            } else {
                let end = completion.end().await;
                services.rescan_worktree(path.as_str());
                if end.exit_code != Some(0) {
                    let code = end.exit_code.map(|code| code.to_string());
                    let code = code.unwrap_or_else(|| "no exit code".to_owned());
                    return Err(cause(format!(
                        "Setup script exited with {code} in '{path}'."
                    )));
                }
            }
        }
        restores.done(&key).await.map_err(cause)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_what_a_removal_leaves_is_cleared() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        std::fs::create_dir_all(at("node_modules/dependency")).unwrap();
        std::fs::create_dir(at(".next")).unwrap();
        // It came after the folder was looked at.
        std::fs::write(at("work"), "mine").unwrap();
        clear(folder.path()).await.unwrap();
        assert!(!at("node_modules").exists() && !at(".next").exists());
        assert_eq!(std::fs::read_to_string(at("work")).unwrap(), "mine");
    }
}
