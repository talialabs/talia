//! A checkout as a bundle: its commits, its staged version and its working
//! tree, without writing anything into it that stays.

use std::fs;
use std::path::{Path, PathBuf};

use talia_contracts::ProjectTrackedFolder;
use talia_git::is_private_name;
use talia_model::{ProjectId, Thread};

use super::modules::{self, Gitlinks, Level};
use super::run::Repo;
use super::{Extra, MAX_BUNDLE_BYTES, PRIVATE_REFS, UNNAMED_PRIVATE, lfs, temporary_ref};
use crate::conversation::Carried;
use crate::refusal::Refusal;
use crate::service::Moves;

const MAX_SUBAGENT_BRANCHES: usize = 500;
const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "T3 Code"),
    ("GIT_AUTHOR_EMAIL", "t3code@users.noreply.github.com"),
    ("GIT_COMMITTER_NAME", "T3 Code"),
    ("GIT_COMMITTER_EMAIL", "t3code@users.noreply.github.com"),
];

pub(crate) struct PackRequest<'a> {
    pub thread: &'a Thread,
    pub cwd: &'a str,
    pub handoff_id: &'a str,
    /// An earlier attempt sent an import, having found the other repositories
    /// clean.
    pub confirming: bool,
    pub extras: Vec<Extra>,
}

pub(crate) struct Package {
    pub bytes: Vec<u8>,
    pub branch: Option<String>,
    pub tip: String,
    pub snapshot: String,
    pub extras: Vec<Carried>,
    pub lfs: bool,
}

struct Snapshot {
    /// The working tree as a commit.
    commit: String,
    /// The staged version, where it is its own.
    staged: Option<String>,
    uncommitted: bool,
    tip_tree: String,
    index_tree: String,
    tree: String,
}

/// Files of a private index, removed however the packing ends.
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = fs::remove_file(file);
        }
    }
}

fn index_failed() -> Refusal {
    Refusal::refused("git index failed.")
}

fn carried(extra: Extra) -> Carried {
    Carried {
        cwd: extra.cwd,
        branch: extra.branch,
        commit: None,
        uncommitted: false,
        lfs: false,
        separate_index: false,
        pushed_commit: None,
        left: None,
    }
}

fn left(mut carried: Carried, why: &str) -> Carried {
    carried.commit = None;
    carried.uncommitted = false;
    carried.lfs = false;
    carried.left = Some(why.to_owned());
    carried
}

/// The submodules of the working tree can be fetched again elsewhere, and
/// nothing staged in them is lost.
async fn require_submodules(
    repo: &Repo,
    top: &Path,
    tip: &str,
    tree: &str,
    staged: &Gitlinks,
) -> Result<(), Refusal> {
    let gitlinks = modules::tree_gitlinks(repo, top, tree).await?;
    let before = match gitlinks.is_empty() && staged.is_empty() {
        true => Gitlinks::new(),
        false => modules::tree_gitlinks(repo, top, tip).await?,
    };
    modules::require_staged_in_tree(&before, staged, &gitlinks)?;
    if gitlinks.is_empty() {
        return Ok(());
    }
    let declared = modules::declarations(repo, top, tree).await?;
    let root = Level {
        dir: top,
        prefix: "",
        depth: 0,
    };
    modules::verify_gitlinks(repo, root, &gitlinks, &declared, Some(&before)).await
}

/// `top`'s working tree as a commit on `tip`, made in a private index so the
/// user's staging is untouched. Ignored files stay unless the index has them.
async fn snapshot(
    plain: &Repo,
    top: &Path,
    tip: &str,
    index: &Path,
    message: &str,
    extra: bool,
) -> Result<Snapshot, Refusal> {
    let lock = PathBuf::from(format!("{}.lock", index.display()));
    let forced = PathBuf::from(format!("{}-force-added", index.display()));
    let _scratch = Scratch(vec![index.to_owned(), lock, forced.clone()]);
    let index_name = index.to_str().ok_or_else(index_failed)?;
    // Asked before the private index is named, or git would answer with that.
    let own = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    let users = plain.path(top, &own).await?;
    let mut repo = plain.var("GIT_INDEX_FILE", index_name);
    for (name, value) in IDENTITY {
        repo = repo.var(name, value);
    }
    let tip_tree = repo
        .out(top, &["rev-parse", &format!("{tip}^{{tree}}")])
        .await?;
    let mut index_tree = tip_tree.clone();
    let stat = match fs::metadata(&users) {
        Ok(stat) => Some(stat),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(index_failed()),
    };
    // Again for where no restores are: with no index, as above.
    if stat.is_none()
        && let Some(why) = talia_vcs::unfinished_worktree(top).await
    {
        return Err(Refusal::refused(why));
    }
    match &stat {
        Some(_) => fs::copy(&users, index).map(|_| ()),
        None => match fs::remove_file(index) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
    .map_err(|_| index_failed())?;
    let index_holds = modules::indexed(&repo, top).await?;
    let joined = |paths: &std::collections::BTreeSet<String>| {
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        paths.join(", ")
    };
    if !index_holds.unmerged.is_empty() {
        return Err(Refusal::refused(format!(
            "Submodule {} has merge conflicts. Resolve them, then move again.",
            joined(&index_holds.unmerged)
        )));
    }
    if !index_holds.unmerged_files.is_empty() {
        return Err(Refusal::refused(format!(
            "Resolve the merge conflicts in {}, then move again.",
            joined(&index_holds.unmerged_files)
        )));
    }
    let ignored = [
        "ls-files",
        "-z",
        "--cached",
        "--ignored",
        "--exclude-standard",
        "--full-name",
    ];
    let force_added = repo.records(top, &ignored, 0).await?;
    if stat.is_some() {
        let written = repo.answer(top, &["write-tree"]).await?;
        if written.exit_code == 0 {
            index_tree = written.stdout.trim().to_owned();
        } else if extra {
            return Err(Refusal::refused("Its staged changes could not be read."));
        }
    }
    match stat.and_then(|stat| stat.modified().ok()) {
        Some(modified) if !index_holds.flagged => {
            // Unchanged entries keep their stat cache, so `add` need not clean
            // every large file again; the time keeps Git's racy-file check.
            repo.run(top, &["read-tree", "--reset", tip]).await?;
            let before = modified.checked_sub(std::time::Duration::from_millis(1));
            let file = fs::File::options().write(true).open(index);
            let file = file.map_err(|_| index_failed())?;
            file.set_modified(before.unwrap_or(modified))
                .map_err(|_| index_failed())?;
        }
        _ => {
            repo.run(top, &["read-tree", tip]).await?;
        }
    }
    // What an earlier move brought may not go through its filter once more.
    let as_stored = repo.as_stored(top, &force_added).await?;
    if as_stored.is_empty() {
        // `:/` is the whole working tree, wherever in it the thread's folder sits.
        repo.run(top, &["add", "--all", "--", ":/"]).await?;
    } else {
        let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let args = [&["add", "--all"][..], &from].concat();
        let others = talia_git::all_but(&as_stored);
        repo.bytes(top, &args, Some(&others)).await?;
    }
    // `add --all` skips ignored paths that HEAD lacks, even force-added ones. A
    // folder now at such a path would pull in every ignored file under it.
    let mut list = String::new();
    let is_as_stored = |entry: &str| as_stored.iter().any(|it| it.path == Path::new(entry));
    for entry in force_added.iter().filter(|entry| !is_as_stored(entry)) {
        if fs::metadata(top.join(entry)).is_ok_and(|it| !it.is_dir()) {
            list.push_str(entry);
            list.push('\0');
        }
    }
    if !list.is_empty() {
        fs::write(&forced, list).map_err(|_| Refusal::refused("git add failed."))?;
        let from = format!("--pathspec-from-file={}", forced.display());
        repo.var("GIT_LITERAL_PATHSPECS", "1")
            .run(top, &["add", "--force", &from, "--pathspec-file-nul"])
            .await?;
    }
    repo.index_as_stored(top, &as_stored).await?;
    let tree = repo.out(top, &["write-tree"]).await?;
    // Without the private index: submodules are repositories of their own.
    require_submodules(plain, top, tip, &tree, &index_holds.staged).await?;
    // The staged version, where it differs from both: the commit just before
    // the working tree.
    let separate = !(index_tree == tip_tree || (extra && index_tree == tree));
    let staged = if separate {
        let message = "T3 Code handoff index";
        let args = ["commit-tree", &index_tree, "-p", tip, "-m", message];
        Some(repo.out(top, &args).await?)
    } else {
        None
    };
    let uncommitted = tree != tip_tree || staged.is_some();
    let commit = if extra && !uncommitted {
        tip.to_owned()
    } else {
        let parent = staged.as_deref().filter(|_| extra).unwrap_or(tip);
        let args = ["commit-tree", &tree, "-p", parent, "-m", message];
        repo.out(top, &args).await?
    };
    Ok(Snapshot {
        commit,
        staged,
        uncommitted,
        tip_tree,
        index_tree,
        tree,
    })
}

/// The checkout being packed, as the extras need it.
struct Main<'a> {
    top: &'a Path,
    repository: &'a str,
    snapshot: &'a str,
    remote: Option<&'a str>,
    branch: Option<&'a str>,
}

/// The path and name of each listed folder.
fn named(listed: &[serde_json::Value], path: &str) -> Vec<(String, String)> {
    let folders = listed.iter().filter_map(|folder| {
        let path = folder[path].as_str()?;
        let name = folder["name"].as_str().unwrap_or(path);
        Some((path.to_owned(), name.to_owned()))
    });
    folders.collect()
}

/// A repository besides the packed one, whose uncommitted work would stay.
async fn require_clean(
    repo: &Repo,
    folder: &Path,
    name: &str,
    packed: &str,
) -> Result<(), Refusal> {
    let unread = || {
        Refusal::refused(format!(
            "Git could not read the tracked repository {name}, so it is not known whether a move would leave uncommitted changes behind. Run git status there, or leave it out with ignoreRepositories in t3.json, then move again."
        ))
    };
    if !folder.try_exists().map_err(|_| unread())? {
        return Ok(());
    }
    let top = repo
        .answer(folder, &["rev-parse", "--show-toplevel"])
        .await?;
    if top.exit_code != 0 {
        if !folder.join(".git").try_exists().map_err(|_| unread())? {
            return Ok(());
        }
        // Worktrees often lie beside a bare repository, which has no files.
        let bare = ["rev-parse", "--is-bare-repository"];
        let bare = repo.answer(folder, &bare).await?;
        if bare.exit_code == 0 && bare.stdout.trim() == "true" {
            return Ok(());
        }
        // Upstream passes over it. Git refuses a repository of another user,
        // for example, and that one can have changes.
        return Err(unread());
    }
    if top.stdout.trim_end_matches(['\r', '\n']) == packed {
        return Ok(());
    }
    let args = [
        "--no-optional-locks",
        "-c",
        // A stash header is not a change in the working tree.
        "status.showStash=false",
        "status",
        "--porcelain=v2",
        "-z",
        "--ignore-submodules=none",
        "--untracked-files=normal",
    ];
    let status = repo
        .var("GIT_OPTIONAL_LOCKS", "0")
        .run(folder, &args)
        .await
        .map_err(|_| {
            Refusal::refused(format!(
                "git status failed in the tracked repository {name}. Run it there to see why, then move again."
            ))
        })?;
    if !status.stdout.is_empty() || status.stdout_truncated {
        return Err(Refusal::refused(format!(
            "Tracked repository {name} has uncommitted changes that a move would leave behind. Commit and push them there, then move again."
        )));
    }
    Ok(())
}

/// Refuses when a further repository of the project at `root` has uncommitted
/// work, or when it is not known which there are.
pub(super) async fn require_clean_project(
    repo: &Repo,
    root: &str,
    stored: Vec<ProjectTrackedFolder>,
    packed: &str,
) -> Result<(), Refusal> {
    let folders = talia_vcs::every_project_folder(root, stored).await;
    let folders = folders.map_err(|error| {
        Refusal::refused(format!(
            "{error} A move could leave uncommitted changes behind there. Make it readable or name it under ignoreRepositories in t3.json, then move again."
        ))
    })?;
    for (path, name) in folders {
        require_clean(repo, &path, &name, packed).await?;
    }
    Ok(())
}

/// What another checkout adds to the bundle: nothing when the remote or the
/// thread has it.
async fn pack_extra(
    repo: &Repo,
    main: &Main<'_>,
    extra: &Carried,
    index_name: &str,
) -> Result<Carried, Refusal> {
    let mut out = extra.clone();
    let Some(cwd) = &extra.cwd else {
        let name = format!("refs/heads/{}", extra.branch);
        let args = ["rev-parse", "--verify", "--quiet", &name];
        let found = repo.answer(main.top, &args).await?;
        if found.exit_code != 0 {
            return Ok(left(out, "The branch no longer exists here."));
        }
        let commit = found.stdout.trim().to_owned();
        let trees = [commit.as_str()];
        out.lfs =
            lfs::require_on_remote(repo, main.top, &commit, main.remote, &trees, None).await?;
        out.commit = Some(commit);
        return Ok(out);
    };
    let cwd = Path::new(cwd);
    if !cwd.exists() || !repo.ok(cwd, &["rev-parse", "--verify", "HEAD"]).await {
        return Ok(left(out, "The checkout is no longer available."));
    }
    let top = repo.path(cwd, &["rev-parse", "--show-toplevel"]).await?;
    let top = Path::new(&top);
    if top == main.top {
        return Ok(out);
    }
    let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    if repo.path(top, &common).await? != main.repository {
        return Ok(left(out, "It is a checkout of another repository."));
    }
    let tip = repo.out(top, &["rev-parse", "HEAD"]).await?;
    let git_dir = ["rev-parse", "--path-format=absolute", "--git-dir"];
    let git_dir = repo.path(top, &git_dir).await?;
    let index = Path::new(&git_dir).join(format!("t3-handoff-index-{index_name}"));
    let repo = repo.clone().without_hooks_of(top).await?;
    let message = "Uncommitted work when its thread moved";
    let taken = snapshot(&repo, top, &tip, &index, message, true).await?;
    if !taken.uncommitted {
        let args = ["merge-base", "--is-ancestor", &taken.commit, main.snapshot];
        if repo.ok(main.top, &args).await {
            return Ok(out);
        }
        if let Some(remote) = main.remote {
            let remotes = format!("--remotes={remote}");
            let args = ["rev-list", "-n", "1", &taken.commit, "--not", &remotes];
            if repo.out(main.top, &args).await?.is_empty() {
                out.pushed_commit = Some(taken.commit);
                return Ok(out);
            }
        }
    }
    let trees = [
        taken.tip_tree.as_str(),
        taken.index_tree.as_str(),
        taken.tree.as_str(),
    ];
    out.lfs = lfs::require_on_remote(&repo, top, &tip, main.remote, &trees, None).await?;
    out.uncommitted = taken.uncommitted;
    out.separate_index = taken.staged.is_some();
    out.commit = Some(taken.commit);
    Ok(out)
}

impl Moves {
    /// The folders of the thread's task folder, which hold other repositories;
    /// `None` outside a task folder.
    async fn task_repositories(
        &self,
        path: &str,
    ) -> Result<Option<Vec<(String, String)>>, Refusal> {
        let path = path.to_owned();
        let store = self.services.store.get();
        let found = store
            .read(move |conn| {
                let mut statement = conn.prepare(
                    "SELECT repositories_json FROM task_folders
                     WHERE ?1 IN (root, real_root, project_path)
                        OR substr(?1, 1, length(root) + 1) = root || '/'
                        OR substr(?1, 1, length(real_root) + 1) = real_root || '/'
                     ORDER BY length(root) DESC LIMIT 1",
                )?;
                let mut rows = statement.query_map([path], |row| row.get::<_, String>(0))?;
                Ok::<_, talia_store::Error>(rows.next().transpose()?)
            })
            .await
            .map_err(|error| Refusal::refused(error.to_string()))?;
        let Some(json) = found else {
            return Ok(None);
        };
        let listed: Vec<serde_json::Value> = serde_json::from_str(&json)
            .map_err(|_| Refusal::refused("The task folder could not be read."))?;
        Ok(Some(named(&listed, "worktreePath")))
    }

    /// The folders someone added to a project, when its own folder is `cwd`.
    async fn stored_folders(
        &self,
        project: &ProjectId,
        cwd: &str,
    ) -> Result<Option<Vec<ProjectTrackedFolder>>, Refusal> {
        let (project, cwd) = (project.to_string(), cwd.to_owned());
        let store = self.services.store.get();
        let folders = store
            .read(move |conn| {
                let mut statement = conn.prepare(
                    "SELECT tracked_folders_json FROM projection_projects
                     WHERE project_id = ?1 AND workspace_root = ?2",
                )?;
                let mut rows =
                    statement.query_map([project, cwd], |row| row.get::<_, Option<String>>(0))?;
                Ok::<_, talia_store::Error>(rows.next().transpose()?)
            })
            .await
            .map_err(|error| Refusal::refused(error.to_string()))?;
        match folders {
            None => Ok(None),
            Some(None) => Ok(Some(Vec::new())),
            Some(Some(json)) => serde_json::from_str(&json)
                .map(Some)
                .map_err(|_| Refusal::refused("The project's folders could not be read.")),
        }
    }

    pub async fn pack(&self, request: PackRequest<'_>) -> Result<Package, Refusal> {
        let cwd = Path::new(request.cwd);
        if !self.can_pack(request.cwd).await {
            return Err(Refusal::refused(format!(
                "{} is not a git checkout with a commit.",
                request.cwd
            )));
        }
        let repo = self.repo();
        // The root first, so every check of the whole tree covers its siblings.
        let top_name = repo.path(cwd, &["rev-parse", "--show-toplevel"]).await?;
        let top = Path::new(&top_name);
        // With no index each file that git did not write yet would travel as
        // deleted. Asked of the restores, which wait while they make the
        // worktree and name no command for one that they are still making.
        if let Some(restores) = self.services.restores.get()
            && let Some(why) = restores.unfinished(top).await
        {
            return Err(Refusal::refused(why));
        }
        let tip = repo.out(top, &["rev-parse", "HEAD"]).await?;
        // A retry confirming an import skips them: the attempt that sent it
        // already found them clean.
        if !request.confirming {
            let tasks = match &request.thread.worktree_path {
                Some(worktree) => self.task_repositories(worktree.as_str()).await?,
                None => None,
            };
            let project = &request.thread.project_id;
            if let Some(folders) = tasks {
                for (path, name) in folders {
                    require_clean(&repo, Path::new(&path), &name, &top_name).await?;
                }
            } else if let Some(stored) = self.stored_folders(project, request.cwd).await? {
                require_clean_project(&repo, request.cwd, stored, &top_name).await?;
            }
        }
        pack_from(&repo, top, &tip, request).await
    }
}

/// The bundle of the checkout at `top`, whose HEAD is `tip`.
pub(super) async fn pack_from(
    plain: &Repo,
    top: &Path,
    tip: &str,
    request: PackRequest<'_>,
) -> Result<Package, Refusal> {
    let repo = plain.clone();
    let head = repo
        .answer(top, &["symbolic-ref", "--quiet", "HEAD"])
        .await?;
    let branch = (head.exit_code == 0).then(|| {
        let name = head.stdout.trim();
        name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
    });
    let git_dir = ["rev-parse", "--path-format=absolute", "--git-dir"];
    let git_dir = repo.path(top, &git_dir).await?;
    let repo = repo.clone().without_hooks_of(top).await?;
    let index = Path::new(&git_dir).join(format!("t3-handoff-index-{}", request.handoff_id));
    let message = format!("T3 Code handoff {}", request.handoff_id);
    let taken = snapshot(&repo, top, tip, &index, &message, false).await?;
    // `origin` first: the other machine most likely has it. The branch's own
    // remote covers a clone without one.
    let own = repo.configured_remote(top, branch.as_deref()).await;
    let remote = repo
        .first_remote(top, &[Some("origin"), own.as_deref()])
        .await;
    let trees = [
        taken.tip_tree.as_str(),
        taken.index_tree.as_str(),
        taken.tree.as_str(),
    ];
    let staged_and_working = Some((taken.index_tree.as_str(), taken.tree.as_str()));
    let has_lfs = lfs::require_on_remote(
        &repo,
        top,
        tip,
        remote.as_deref(),
        &trees,
        staged_and_working,
    )
    .await?;
    let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let repository = repo.path(top, &common).await?;
    let main = Main {
        top,
        repository: &repository,
        snapshot: &taken.commit,
        remote: remote.as_deref(),
        branch: branch.as_deref(),
    };
    // One that cannot travel stays behind with its reason; the thread moves.
    let mut extras: Vec<Carried> = Vec::new();
    let mut count = 0;
    for extra in request.extras {
        let extra = carried(extra);
        if count >= MAX_SUBAGENT_BRANCHES {
            let why = format!("A move carries at most {MAX_SUBAGENT_BRANCHES} subagent branches.");
            extras.push(left(extra, &why));
            continue;
        }
        let name = format!("{}-{}", request.handoff_id, extras.len());
        let packed = match pack_extra(plain, &main, &extra, &name).await {
            Ok(packed) => packed,
            Err(error) => left(extra, &talia_prims::js::slice(&error.message, 0, Some(512))),
        };
        count += usize::from(packed.commit.is_some());
        extras.push(packed);
    }
    let private = private_branches(plain, &main, &extras).await?;
    let id = request.handoff_id;
    let mut bytes = bundle(&repo, id, &main, &taken, &extras, &private).await?;
    // The thread's own work moves even when the subagents' does not fit.
    if bytes.is_none() && extras.iter().any(|extra| extra.commit.is_some()) {
        extras = extras
            .into_iter()
            .map(|extra| match extra.commit {
                None => extra,
                Some(_) => left(
                    extra,
                    "It did not fit in the move beside the thread's own work.",
                ),
            })
            .collect();
        bytes = bundle(&repo, id, &main, &taken, &extras, &private).await?;
    }
    let bytes = bytes.ok_or_else(|| {
        Refusal::refused(format!(
            "The unpushed work is over the {} MiB a handoff carries. Push the branch, then hand off again.",
            MAX_BUNDLE_BYTES / 1024 / 1024
        ))
    })?;
    Ok(Package {
        bytes,
        branch,
        tip: tip.to_owned(),
        snapshot: taken.commit,
        extras,
        lfs: has_lfs,
    })
}

/// The branches of the move that hold private work, each under the name it
/// arrives as, with whose it is.
async fn private_branches(
    repo: &Repo,
    main: &Main<'_>,
    extras: &[Carried],
) -> Result<Vec<(String, String)>, Refusal> {
    let top = main.top;
    let mut found = Vec::new();
    if let Some(branch) = main.branch {
        let source = format!("refs/heads/{branch}");
        let asked = repo.private_repository_of(top, &source, Some(branch), main.remote);
        found.extend(asked.await?.map(|whose| (branch.to_owned(), whose)));
    }
    for extra in extras.iter().filter(|extra| extra.commit.is_some()) {
        // A checkout is asked about what it is on, which need not be a branch.
        let (folder, own) = match &extra.cwd {
            None => (top, Some(extra.branch.clone())),
            Some(cwd) => {
                let head = ["symbolic-ref", "--quiet", "HEAD"];
                let done = repo.answer(Path::new(cwd), &head).await?;
                let own = done.stdout.trim().strip_prefix("refs/heads/");
                (Path::new(cwd), own.map(str::to_owned))
            }
        };
        let source = own.as_ref().map(|own| format!("refs/heads/{own}"));
        let source = source.as_deref().unwrap_or("HEAD");
        let asked = repo.private_repository_of(folder, source, own.as_deref(), main.remote);
        found.extend(asked.await?.map(|whose| (extra.branch.clone(), whose)));
    }
    Ok(found)
}

/// The bundle of what the other machine's remote may lack. `None` when it is
/// over the limit.
async fn bundle(
    repo: &Repo,
    handoff_id: &str,
    main: &Main<'_>,
    taken: &Snapshot,
    extras: &[Carried],
    private: &[(String, String)],
) -> Result<Option<Vec<u8>>, Refusal> {
    let unwritten = || Refusal::refused("The bundle was not written.");
    let folder = tempfile::Builder::new()
        .prefix("t3-handoff-")
        .tempdir()
        .map_err(|_| Refusal::refused("No temp space for the move."))?;
    let file = folder.path().join("move.bundle");
    let file_name = file.to_str().ok_or_else(unwritten)?;
    let top = main.top;
    let mut refs = vec![(temporary_ref(handoff_id, "snapshot"), taken.commit.clone())];
    if let Some(staged) = &taken.staged {
        refs.push((temporary_ref(handoff_id, "index"), staged.clone()));
    }
    for (branch, whose) in private {
        // Only of what is in this bundle: an extra may stay behind.
        let travels = |extra: &Carried| extra.commit.is_some() && extra.branch == *branch;
        if main.branch != Some(branch.as_str()) && !extras.iter().any(travels) {
            continue;
        }
        let whose = match is_private_name(whose) {
            true => whose,
            false => UNNAMED_PRIVATE,
        };
        let name = format!("{PRIVATE_REFS}{whose}/{branch}");
        let name = temporary_ref(handoff_id, &name);
        // On the snapshot, which no remote has, so that the bundle keeps it.
        if !refs.iter().any(|(it, _)| *it == name) {
            refs.push((name, taken.commit.clone()));
        }
    }
    // One commit keeps every branch tip reachable, pushed ones included, which
    // `git bundle` would leave out.
    let mut parents: Vec<&str> = Vec::new();
    for commit in extras.iter().filter_map(|extra| extra.commit.as_deref()) {
        if !parents.contains(&commit) {
            parents.push(commit);
        }
    }
    if !parents.is_empty() {
        let mut args = vec!["commit-tree", taken.tree.as_str()];
        args.extend(parents.iter().flat_map(|id| ["-p", id]));
        let message = format!("T3 Code handoff branches {handoff_id}");
        args.extend(["-m", &message]);
        let mut held = repo.clone();
        for (name, value) in IDENTITY {
            held = held.var(name, value);
        }
        let commit = held.out(top, &args).await?;
        refs.push((temporary_ref(handoff_id, "branches"), commit));
    }
    let made = async {
        for (name, commit) in &refs {
            repo.run(top, &["update-ref", name, commit]).await?;
        }
        let not = main.remote.map(|remote| format!("--remotes={remote}"));
        let mut args = vec!["bundle", "create", file_name];
        args.extend(refs.iter().map(|(name, _)| name.as_str()));
        if let Some(not) = &not {
            args.extend(["--not", not]);
        }
        repo.run(top, &args).await.map(|_| ())
    }
    .await;
    for (name, _) in &refs {
        let _ = repo.run(top, &["update-ref", "-d", name]).await;
    }
    made?;
    let size = fs::metadata(&file).map_err(|_| unwritten())?.len();
    if size > MAX_BUNDLE_BYTES {
        return Ok(None);
    }
    Ok(Some(fs::read(&file).map_err(|_| unwritten())?))
}
