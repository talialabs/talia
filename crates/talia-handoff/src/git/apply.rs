//! A bundle of the other machine put into a new worktree. Everything is checked
//! before a branch or folder is touched, and what was done is taken back when a
//! later step fails. Branches here only move forward.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use talia_git::{SubmoduleMode, WorktreeSettings, is_private_name, worktrees_directory};
use talia_kernel::KeyedLocks;
use tokio_util::sync::CancellationToken;

use super::filters::{self, Arrived, CheckedOut};
use super::run::Repo;
use super::{MOVED_BRANCH_PREFIX, PRIVATE_REFS, UNNAMED_PRIVATE, checkout_modules, temporary_ref};
use crate::receive::{Bundle, SubagentBranch};
use crate::refusal::Refusal;
use crate::service::Moves;

const MISSING_BASE: &str = "This checkout lacks the commits the handoff builds on, even after fetching. Push the branch where it came from, then hand off again.";
const NO_SNAPSHOT: &str = "The bundle does not hold the snapshot it was sent with.";
const NO_BRANCHES: &str = "The bundle does not hold the subagent work it was sent with.";
const STOPPED: &str = "This environment is stopping.";
/// The lock on a worktree that is being filled, in the form that `talia-vcs`
/// takes for this server's.
const FILLING: &str = "t3-create-handoff";
/// The key, beside those of the repositories, that is held while a worktree's
/// folder is chosen and added. No path.
const FOLDERS: &str = "arrival folders";

pub(crate) struct ApplyRequest<'a> {
    pub repo_root: &'a str,
    pub handoff_id: &'a str,
    pub bundle_path: &'a Path,
    pub bundle: &'a Bundle,
    pub extras: &'a [SubagentBranch],
    /// The `worktreeSubmodules` setting here, which overrides `t3.json`.
    pub submodules: Option<SubmoduleMode>,
    /// The call came over a link below full access.
    pub fenced: bool,
    /// The server is stopping: what was done is taken back.
    pub stop: &'a CancellationToken,
}

/// What an apply did, to take it back.
enum Step {
    /// Temporary refs.
    Refs(Vec<String>),
    Branch {
        name: String,
        previous: Option<String>,
        commit: String,
    },
    Worktree(String),
    /// Our lock on it. A step of its own, so that no other lock is taken off:
    /// git removes no locked worktree.
    Locked(String),
    /// The private note of a branch that was to hold `commit`.
    Note {
        name: String,
        commit: String,
        previous: Option<String>,
    },
}

struct Undo {
    repo: Repo,
    root: PathBuf,
    steps: Vec<Step>,
}

pub(crate) struct Applied {
    pub worktree_path: String,
    pub branch: Option<String>,
    /// Files under a filter, which did not run.
    pub as_stored: Vec<Arrived>,
    /// The bundle holds private work, of a repository it did not name.
    pub unnamed_private: bool,
    common_dir: String,
    undo: Undo,
}

fn refused(message: &str) -> Refusal {
    Refusal::refused(message)
}

/// A commit's full name, never an option or a revision expression.
fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A branch name git takes, and no option or `HEAD`.
async fn is_branch_name(repo: &Repo, root: &Path, name: &str) -> bool {
    !name.starts_with('-')
        && name != "HEAD"
        && repo
            .ok(root, &["check-ref-format", &format!("refs/heads/{name}")])
            .await
}

/// Whether no checkout of the repository is on `branch`.
async fn available(repo: &Repo, root: &Path, branch: &str) -> Result<bool, Refusal> {
    let args = ["worktree", "list", "--porcelain", "-z"];
    let fields = repo.records(root, &args, 0).await?;
    let taken = format!("branch refs/heads/{branch}");
    Ok(!fields.contains(&taken))
}

impl Undo {
    async fn run(mut self) {
        while let Some(step) = self.steps.pop() {
            let done = match step {
                Step::Refs(names) => {
                    for name in names {
                        let _ = self
                            .repo
                            .run(&self.root, &["update-ref", "-d", &name])
                            .await;
                    }
                    Ok(())
                }
                Step::Branch {
                    name,
                    previous,
                    commit,
                } => {
                    // A checkout may have claimed it since; then it stays.
                    if available(&self.repo, &self.root, &name).await != Ok(true) {
                        continue;
                    }
                    let full = format!("refs/heads/{name}");
                    // Compare-and-swap: a later change wins.
                    let args = match &previous {
                        None => vec!["update-ref", "-d", &full, &commit],
                        Some(previous) => vec!["update-ref", &full, previous, &commit],
                    };
                    self.repo.run(&self.root, &args).await.map(|_| ())
                }
                Step::Locked(path) => {
                    // Fails where a stop came before the lock did.
                    let unlock = ["worktree", "unlock", &path];
                    let _ = self.repo.run(&self.root, &unlock).await;
                    Ok(())
                }
                Step::Note {
                    name,
                    commit,
                    previous,
                } => {
                    let full = format!("refs/heads/{name}");
                    let args = ["rev-parse", "--verify", "--quiet", &full];
                    let held = self.repo.answer(&self.root, &args).await;
                    // Where the branch could not be taken back, its note stays.
                    if held.is_ok_and(|held| held.stdout.trim() == commit) {
                        continue;
                    }
                    let key = format!("branch.{name}.talia-private");
                    let args = match &previous {
                        None => vec!["config", "--unset", &key],
                        Some(previous) => vec!["config", &key, previous],
                    };
                    self.repo.run(&self.root, &args).await.map(|_| ())
                }
                Step::Worktree(path) => {
                    let args = ["worktree", "remove", "--force", &path];
                    self.repo.run(&self.root, &args).await.map(|_| ())
                }
            };
            if let Err(error) = done {
                tracing::warn!(%error, "a step of a failed move was not taken back");
            }
        }
    }
}

impl PartialEq for Refusal {
    fn eq(&self, other: &Self) -> bool {
        self.message == other.message
    }
}

/// The folder below `parent` that the worktree of a move goes to: named after
/// the branch, and after the move too where that one is taken. It says so only
/// about now: ask it under the lock that the worktree is added under.
pub(super) fn folder_below(parent: &Path, root: &Path, request: &ApplyRequest<'_>) -> PathBuf {
    // Stored worktree paths are trimmed, so the folder must not end in space
    // the branch keeps.
    let branch = request.bundle.branch.as_deref().unwrap_or_default();
    let trimmed = branch.replace('/', "-");
    let trimmed = talia_prims::js::trim(&trimmed);
    let name = match trimmed {
        "" | "." | ".." => format!("handoff-{}", request.handoff_id),
        name => name.to_owned(),
    };
    let repository = root.file_name().unwrap_or_default();
    let preferred = parent.join(repository).join(&name);
    // An earlier move of the branch may still have its checkout there.
    if preferred.symlink_metadata().is_err() {
        return preferred;
    }
    let short = request.handoff_id.get(..8).unwrap_or(request.handoff_id);
    parent.join(repository).join(format!("{name}-{short}"))
}

impl Moves {
    /// The folder the worktree of a move goes to, or a refusal.
    fn checkout_folder(&self, root: &Path, request: &ApplyRequest<'_>) -> Result<PathBuf, Refusal> {
        let settings = self.services.settings.get();
        let settings = settings.ok_or_else(|| {
            refused("Could not read server settings for this project. Try moving again.")
        })?;
        let settings = settings.current();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let parent = worktrees_directory(&WorktreeSettings {
            default_directory: self.services.options.get().base_dir.join("worktrees"),
            directory: settings.worktrees_directory.clone(),
            home: home.unwrap_or_default(),
            submodules: None,
            refresh_index_before_returning: false,
            checkout_cache: None,
        });
        let parent = parent.ok_or_else(|| {
            refused(
                "This environment's worktree location is not usable. Fix it in Settings → Storage.",
            )
        })?;
        Ok(folder_below(&parent, root, request))
    }

    pub async fn apply(&self, request: ApplyRequest<'_>) -> Result<Applied, Refusal> {
        let folder_in = |root: &Path| self.checkout_folder(root, &request);
        apply_in(&self.repo(), &self.repositories, &request, folder_in).await
    }

    /// Takes back a checkout made for a thread that was not written.
    pub async fn unapply(&self, applied: Applied) {
        let _held = self.repositories.lock(applied.common_dir).await;
        applied.undo.run().await;
    }
}

/// Fetches what the bundle builds on from the remotes, if it is missing.
async fn fetch_base(
    repo: &Repo,
    root: &Path,
    bundle: &str,
    branch: Option<&str>,
) -> Result<(), Refusal> {
    let verify = ["bundle", "verify", bundle];
    if repo.ok(root, &verify).await {
        return Ok(());
    }
    let remotes = repo.out(root, &["remote"]).await?;
    let remotes: Vec<&str> = remotes.lines().filter(|it| !it.is_empty()).collect();
    // This checkout may not track the branch yet: the others are tried too.
    let own = repo.configured_remote(root, branch).await;
    let preferred = [own.as_deref(), Some("origin")];
    let mut candidates: Vec<&str> = Vec::new();
    for name in preferred
        .into_iter()
        .flatten()
        .chain(remotes.iter().copied())
    {
        if remotes.contains(&name) && !candidates.contains(&name) && !name.starts_with('-') {
            candidates.push(name);
        }
    }
    for name in candidates {
        // One that stops answering must not keep the others from a try.
        let args = ["fetch", "--quiet", "--no-recurse-submodules", name];
        let _ = repo.answer(root, &args).await;
        if repo.ok(root, &verify).await {
            return Ok(());
        }
    }
    Err(refused(MISSING_BASE))
}

/// Fetches the bundle's commits and checks they are what was announced.
/// The staged commit, if one was sent.
async fn fetch_bundle(
    repo: &Repo,
    root: &Path,
    bundle: &str,
    request: &ApplyRequest<'_>,
) -> Result<Option<String>, Refusal> {
    let sent = request.bundle;
    let fetched = temporary_ref(request.handoff_id, "snapshot");
    let staged_ref = temporary_ref(request.handoff_id, "index");
    let branches = temporary_ref(request.handoff_id, "branches");
    let heads = ["bundle", "list-heads", bundle, &staged_ref];
    let has_staged = !repo.answer(root, &heads).await?.stdout.trim().is_empty();
    let extras = !request.extras.is_empty();
    let mut specs = vec![format!("+{fetched}:{fetched}")];
    if has_staged {
        specs.push(format!("+{staged_ref}:{staged_ref}"));
    }
    if extras {
        specs.push(format!("+{branches}:{branches}"));
    }
    // Forced: a try cut off by a crash leaves these refs behind.
    let mut args = vec![
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-recurse-submodules",
        bundle,
    ];
    args.extend(specs.iter().map(String::as_str));
    repo.run(root, &args).await?;
    if repo.out(root, &["rev-parse", &fetched]).await? != sent.snapshot {
        return Err(refused(NO_SNAPSHOT));
    }
    let lineage = async |of: &str| {
        let args = ["rev-list", "--parents", "-n", "1", of];
        repo.out(root, &args).await
    };
    // The snapshot is the working tree on the tip, and on nothing else.
    if lineage(&fetched).await? != format!("{} {}", sent.snapshot, sent.tip) {
        return Err(refused(
            "The snapshot was not made on the commit it was sent with.",
        ));
    }
    let staged = match has_staged {
        true => Some(repo.out(root, &["rev-parse", &staged_ref]).await?),
        false => None,
    };
    if let Some(staged) = &staged
        && lineage(staged).await? != format!("{staged} {}", sent.tip)
    {
        return Err(refused(
            "The staged changes were not made on the commit they were sent with.",
        ));
    }
    if extras {
        let parents = lineage(&branches).await?;
        let held: Vec<&str> = parents.split(' ').skip(1).collect();
        for extra in request.extras {
            if !held.contains(&extra.commit.as_str())
                || !extra.branch.starts_with(MOVED_BRANCH_PREFIX)
                || !is_branch_name(repo, root, &extra.branch).await
            {
                return Err(refused(NO_BRANCHES));
            }
        }
    }
    Ok(staged)
}

/// What the sender said of private work: the repository of each branch of the
/// move that holds some.
#[derive(Default)]
struct Private<'a> {
    noted: HashMap<&'a str, String>,
    /// Something was said that names no repository, or no branch of the move.
    unnamed: bool,
}

/// Reads the refs below [`PRIVATE_REFS`]. A branch is only ever one the move
/// was asked to make; what names none is put on the thread's own.
async fn sent_private<'a>(
    repo: &Repo,
    root: &Path,
    bundle: &str,
    request: &ApplyRequest<'a>,
) -> Result<Private<'a>, Refusal> {
    let heads = repo.out(root, &["bundle", "list-heads", bundle]).await?;
    let prefix = temporary_ref(request.handoff_id, PRIVATE_REFS);
    let own = request.bundle.branch.as_deref();
    let extras = request.extras.iter().map(|extra| extra.branch.as_str());
    let arriving: Vec<&'a str> = own.into_iter().chain(extras).collect();
    let mut private = Private::default();
    let said = heads
        .lines()
        .filter_map(|head| head.split_once(' ')?.1.strip_prefix(&prefix));
    for said in said {
        let mut parts = said.splitn(3, '/');
        let (owner, name, branch) = (parts.next(), parts.next(), parts.next());
        let whose = owner.zip(name);
        let whose = whose.map(|(owner, name)| format!("{owner}/{name}"));
        let whose = whose.filter(|whose| is_private_name(whose) && whose != UNNAMED_PRIVATE);
        let branch = branch.and_then(|branch| arriving.iter().find(|it| **it == branch));
        match (branch, whose) {
            (Some(branch), Some(whose)) => {
                private.noted.insert(branch, whose);
            }
            (branch, _) => {
                private.unnamed = true;
                if let Some(branch) = branch.copied().or(own) {
                    let unnamed = || UNNAMED_PRIVATE.to_owned();
                    private.noted.entry(branch).or_insert_with(unnamed);
                }
            }
        }
    }
    Ok(private)
}

/// Notes on `branch`, which holds or is to hold `commit`, that it is private.
/// A note it has stays. `taken_back` says whether undoing moves the branch.
async fn note(
    undo: &mut Undo,
    repo: &Repo,
    branch: &str,
    commit: &str,
    repository: &str,
    taken_back: bool,
) -> Result<(), Refusal> {
    let key = format!("branch.{branch}.talia-private");
    let held = repo.answer(&undo.root, &["config", "--get", &key]).await?;
    let held = Some(held.stdout.trim().to_owned()).filter(|it| !it.is_empty());
    if held.as_deref().is_some_and(|held| held != UNNAMED_PRIVATE) {
        return Ok(());
    }
    if taken_back {
        undo.steps.push(Step::Note {
            name: branch.to_owned(),
            commit: commit.to_owned(),
            previous: held,
        });
    }
    repo.write_private_note(&undo.root, branch, repository)
        .await
}

/// Points the branches at the moved commits and adds the worktree, not yet
/// checked out. Answers the branch it is on.
async fn add_worktree(
    undo: &mut Undo,
    repo: &Repo,
    request: &ApplyRequest<'_>,
    folder: &str,
    was_there: bool,
    private: &Private<'_>,
) -> Result<Option<String>, Refusal> {
    let root = undo.root.clone();
    let sent = request.bundle;
    // A branch another checkout has stays with it, and the moved work
    // arrives detached.
    let mut target = sent.branch.clone();
    let mut branches: Vec<(&str, &str)> = request
        .extras
        .iter()
        .map(|extra| (extra.branch.as_str(), extra.commit.as_str()))
        .collect();
    if let Some(branch) = &sent.branch {
        branches.push((branch, &sent.tip));
    }
    for (name, commit) in branches {
        let full = format!("refs/heads/{name}");
        let args = ["rev-parse", "--verify", "--quiet", &full];
        let existing = repo.answer(&root, &args).await?;
        let previous = (existing.exit_code == 0).then(|| existing.stdout.trim().to_owned());
        let same = previous.as_deref() == Some(commit);
        let private = private.noted.get(name).map(String::as_str);
        if !available(repo, &root, name).await? {
            // A branch that is as sent holds the private commits where it is.
            if same && let Some(private) = private {
                note(undo, repo, name, commit, private, false).await?;
            }
            if target.as_deref() == Some(name) {
                target = None;
                continue;
            }
            if same {
                continue;
            }
            return Err(Refusal::refused(format!(
                "{name} is checked out in another worktree here and differs. Switch that checkout off it, then hand off again."
            )));
        }
        if same {
            if let Some(private) = private {
                note(undo, repo, name, commit, private, false).await?;
            }
            continue;
        }
        if let Some(previous) = &previous {
            let args = ["merge-base", "--is-ancestor", previous, commit];
            if !repo.ok(&root, &args).await {
                return Err(Refusal::refused(format!(
                    "{name} here has commits the handed-off work lacks. Reconcile the branches, then hand off again."
                )));
            }
        }
        // Before the branch has the commits, so that it is never without.
        if let Some(private) = private {
            note(undo, repo, name, commit, private, true).await?;
        }
        // First: a stop can fall between the write and its answer. Taking back
        // compares the branch with `commit`, so a write that never was is left.
        undo.steps.push(Step::Branch {
            name: name.to_owned(),
            previous: previous.clone(),
            commit: commit.to_owned(),
        });
        let old = previous.as_deref().unwrap_or_default();
        repo.run(&root, &["update-ref", &full, commit, old]).await?;
    }
    // The removal when undoing is forced, so it must never meet a checkout
    // that was there before.
    if Path::new(folder).symlink_metadata().is_ok() {
        const SITS: &str = "A checkout already sits where this one would go.";
        // What came to be there since the folder was chosen is no arrival that
        // was cut off: a restore of a worktree at that path is making it.
        if !was_there {
            return Err(refused(SITS));
        }
        // Arrivals that a kill cut off can have left one that git did not
        // finish. Upstream's sentence does not say which folder it means.
        let at = Path::new(folder);
        if let Some(why) = talia_vcs::unfinished_worktree(at).await {
            return Err(Refusal::refused(format!(
                "{SITS} {why} Then hand off again."
            )));
        }
        // Cut off after git had written the index: our lock is still on it,
        // and no plain removal takes it.
        return Err(match talia_vcs::locked_worktree(at, FILLING).await {
            Some(command) => Refusal::refused(format!(
                "{SITS} An earlier arrival was cut off while it filled that one. Move what \
                 is yours out of it, then {command} removes it. If git is still at work there, \
                 wait for it. Then hand off again."
            )),
            None => refused(SITS),
        });
    }
    // First: a failing checkout leaves the worktree behind.
    undo.steps.push(Step::Worktree(folder.to_owned()));
    let args = match &target {
        None => vec![
            "worktree",
            "add",
            "--no-checkout",
            "--detach",
            folder,
            &sent.tip,
        ],
        Some(branch) => vec!["worktree", "add", "--no-checkout", folder, branch],
    };
    repo.run(&root, &args).await?;
    // Until it is filled, so that what a kill leaves is known to be unfinished.
    // First, as above: a stop can fall between the lock and its answer.
    undo.steps.push(Step::Locked(folder.to_owned()));
    let lock = ["worktree", "lock", "--reason", FILLING, folder];
    if let Err(error) = repo.run(&root, &lock).await {
        // Refused, so a lock that is there is not ours.
        if !request.stop.is_cancelled() {
            undo.steps.pop();
        }
        return Err(error);
    }
    let head = repo.out(Path::new(folder), &["rev-parse", "HEAD"]).await?;
    if head != sent.tip {
        return Err(refused(
            "The branch moved while the handed-off work was being checked out.",
        ));
    }
    Ok(target)
}

/// The working tree as it was, untracked files included, then submodules, then
/// the index as it was staged, so the changes show as uncommitted.
async fn check_out(
    base: &Repo,
    folder: &Path,
    request: &ApplyRequest<'_>,
    modules: &checkout_modules::Plan,
    staged: Option<&str>,
) -> Result<Vec<Arrived>, Refusal> {
    // Read again here: a configuration may apply to worktrees only. No filter
    // runs, so LFS files land as pointers and nothing is downloaded from an
    // address a sent `.lfsconfig` names.
    let repo = base.clone().without_hooks_of(folder).await?;
    let mut repo = repo.without_filters_of(folder).await?;
    let sent = request.bundle;
    let listed = ["ls-tree", "-z", "--name-only", &sent.snapshot];
    let has_files = !repo.run(folder, &listed).await?.stdout.is_empty();
    if has_files {
        let args = [
            "checkout",
            "--no-overlay",
            // A sparse checkout would leave handed-off files out.
            "--ignore-skip-worktree-bits",
            &sent.snapshot,
            "--",
            ".",
        ];
        repo.run(folder, &args).await?;
    } else {
        repo = repo.config("core.sparseCheckout=false");
    }
    let in_modules = checkout_modules::check_out(&repo, folder, modules, request.stop).await?;
    // By path, so no branch that someone moved since is written.
    let index = staged.unwrap_or(&sent.tip);
    repo.run(folder, &["reset", "--quiet", index, "--", "."])
        .await?;
    let made = CheckedOut {
        tree: &sent.snapshot,
        tip: &sent.tip,
        staged,
        prefix: "",
    };
    let mut as_stored = filters::settle(&repo, folder, &made).await?;
    as_stored.extend(in_modules);
    Ok(as_stored)
}

/// Puts the bundle into a new worktree of the project's repository, in the
/// folder `folder_in` names for it.
pub(super) async fn apply_in(
    base: &Repo,
    repositories: &KeyedLocks<String>,
    request: &ApplyRequest<'_>,
    folder_in: impl FnOnce(&Path) -> Result<PathBuf, Refusal>,
) -> Result<Applied, Refusal> {
    let sent = request.bundle;
    if !is_object_id(&sent.tip) || !is_object_id(&sent.snapshot) {
        return Err(refused(NO_SNAPSHOT));
    }
    if !request.extras.iter().all(|it| is_object_id(&it.commit)) {
        return Err(refused(NO_BRANCHES));
    }
    let project = Path::new(request.repo_root);
    let root = base
        .path(project, &["rev-parse", "--show-toplevel"])
        .await?;
    let root = PathBuf::from(root);
    let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common_dir = base.path(&root, &common).await?;
    // Taking back goes on when a stop ends the rest.
    let kept = base.clone().without_hooks_of(&root).await?;
    let repo = kept.stopped_by(request.stop);
    if let Some(branch) = &sent.branch
        && !is_branch_name(&repo, &root, branch).await
    {
        return Err(refused("git check-ref-format failed."));
    }
    let bundle = request.bundle_path.to_str();
    let bundle = bundle.ok_or_else(|| refused(NO_SNAPSHOT))?;
    fetch_base(&repo, &root, bundle, sent.branch.as_deref()).await?;
    let temporary =
        ["snapshot", "index", "branches"].map(|name| temporary_ref(request.handoff_id, name));
    let mut undo = Undo {
        repo: kept,
        root: root.clone(),
        // Before the fetch: a failing one can leave refs behind.
        steps: vec![Step::Refs(temporary.to_vec())],
    };
    let done = async {
        let staged = fetch_bundle(&repo, &root, bundle, request).await?;
        // Also before any branch is touched.
        let modules = checkout_modules::plan(&repo, &root, request).await?;
        let private = sent_private(&repo, &root, bundle, request).await?;
        // The folder is chosen under the lock that it is added under: two of one
        // branch would choose the same, and the second would take the first one's
        // half checkout for one that was cut off. Repositories of one name share
        // their folders, so theirs is not enough.
        let choosing = repositories.lock(FOLDERS.to_owned()).await;
        let held = repositories.lock(common_dir.clone()).await;
        let folder = folder_in(&root)?;
        let folder_name = folder.to_str();
        let folder_name = folder_name.ok_or_else(|| refused("git worktree failed."))?;
        let folder_name = folder_name.to_owned();
        let was_there = folder.symlink_metadata().is_ok();
        let branch =
            add_worktree(&mut undo, &repo, request, &folder_name, was_there, &private).await?;
        drop((held, choosing));
        let folder = Path::new(&folder_name);
        let as_stored = check_out(&repo, folder, request, &modules, staged.as_deref()).await?;
        Ok((folder_name, branch, as_stored, private.unnamed))
    }
    .await;
    match done {
        Ok((folder_name, branch, as_stored, unnamed_private)) => {
            let unlock = ["worktree", "unlock", &folder_name];
            if let Err(error) = undo.repo.run(&root, &unlock).await {
                tracing::warn!(%error, "an arrived worktree stays locked");
            }
            for name in &temporary {
                let _ = undo.repo.run(&root, &["update-ref", "-d", name]).await;
            }
            Ok(Applied {
                worktree_path: folder_name,
                branch,
                as_stored,
                unnamed_private,
                common_dir,
                undo,
            })
        }
        Err(error) => {
            let _held = repositories.lock(common_dir).await;
            undo.run().await;
            match request.stop.is_cancelled() {
                true => Err(refused(STOPPED)),
                false => Err(error),
            }
        }
    }
}
