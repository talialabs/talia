//! The submodules of a moved checkout, fetched again here (`HandoffGit.ts`).
//! Every address, name and path read in this file was sent by the other
//! machine: nothing is cloned before all of them are checked, no hook or
//! filter runs, and a link below full access reaches only addresses this
//! checkout already trusts.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use talia_git::SubmoduleMode;
use tokio_util::sync::CancellationToken;

use super::apply::ApplyRequest;
use super::filters::{self, Arrived, CheckedOut};
use super::lfs;
use super::modules::{self, Declarations, Gitlinks, under};
use super::run::Repo;
use crate::refusal::Refusal;

/// The most all of them together may take.
const TIME_LIMIT: Duration = Duration::from_secs(120);
const PROBE_BRANCH: &str = "t3-handoff-init";

/// One submodule to clone.
struct Planned {
    name: String,
    path: String,
    commit: String,
    url: String,
    /// The commit is the one this checkout already had, or the link is not
    /// limited.
    trusted_parent: bool,
}

#[derive(Default)]
pub(super) struct Plan {
    mode: SubmoduleMode,
    modules: Vec<Planned>,
    fenced: bool,
}

fn overlapping(one: &str, other: &str) -> bool {
    let (one, other) = (one.to_lowercase(), other.to_lowercase());
    one == other || one.starts_with(&format!("{other}/")) || other.starts_with(&format!("{one}/"))
}

fn require_apart(modules: &[Planned], prefix: &str) -> Result<(), Refusal> {
    for (at, left) in modules.iter().enumerate() {
        for right in modules.iter().skip(at + 1) {
            let both = || {
                let (one, other) = (under(prefix, &left.path), under(prefix, &right.path));
                format!("Submodules {one} and {other}")
            };
            if overlapping(&left.name, &right.name) {
                return Err(Refusal::refused(format!(
                    "{} have overlapping Git metadata names ({} and {}).",
                    both(),
                    left.name,
                    right.name
                )));
            }
            if overlapping(&left.path, &right.path) {
                let both = both();
                return Err(Refusal::refused(format!(
                    "{both} have overlapping checkout paths."
                )));
            }
        }
    }
    Ok(())
}

/// What this machine says about submodules: the setting, else the project file
/// of its own HEAD, so that what was sent cannot decide.
async fn destination_mode(repo: &Repo, root: &Path, saved: Option<SubmoduleMode>) -> SubmoduleMode {
    if let Some(saved) = saved {
        return saved;
    }
    let file = repo.answer(root, &["show", "HEAD:t3.json"]).await.ok();
    file.filter(|done| done.exit_code == 0 && !done.stdout_truncated)
        .and_then(|done| talia_git::project_submodules(&done.stdout))
        .unwrap_or_default()
}

/// A value this repository's own configuration gives.
async fn local(repo: &Repo, root: &Path, includes: bool, key: &str) -> Option<String> {
    let mut args = vec!["config", "--local"];
    if includes {
        args.push("--includes");
    }
    args.extend(["--get", "--", key]);
    let done = repo.answer(root, &args).await.ok()?;
    let value = done.stdout.trim();
    (done.exit_code == 0 && !value.is_empty()).then(|| value.to_owned())
}

/// What to clone for the snapshot, or why it cannot arrive here. Writes
/// nothing.
pub(super) async fn plan(
    repo: &Repo,
    root: &Path,
    request: &ApplyRequest<'_>,
) -> Result<Plan, Refusal> {
    let sent = request.bundle;
    let gitlinks = modules::tree_gitlinks(repo, root, &sent.snapshot).await?;
    if gitlinks.is_empty() {
        return Ok(Plan::default());
    }
    let tip = modules::tree_gitlinks(repo, root, &sent.tip).await?;
    let declared = modules::declarations(repo, root, &sent.snapshot).await?;
    let mode = destination_mode(repo, root, request.submodules).await;
    let fenced = request.fenced;
    let here = match modules::declarations(repo, root, "HEAD").await {
        Ok(declared) => declared,
        Err(error) if fenced => return Err(error),
        Err(_) => Declarations::new(),
    };
    let here_links = match fenced {
        true => modules::tree_gitlinks(repo, root, "HEAD").await?,
        false => Gitlinks::new(),
    };
    let own = repo.configured_remote(root, sent.branch.as_deref()).await;
    let base = match repo
        .first_remote(root, &[own.as_deref(), Some("origin")])
        .await
    {
        Some(name) => repo.remote_url(root, &name).await,
        None => None,
    };
    let base = base.as_deref();

    let mut skipped: Vec<&str> = Vec::new();
    let mut update_none: Vec<&str> = Vec::new();
    let mut planned = Vec::new();
    for (path, commit) in &gitlinks {
        let changed = tip.get(path) != Some(commit);
        let Some(declaration) = declared.get(path) else {
            if changed {
                return Err(Refusal::refused(format!(
                    "{path} is an embedded git repository without a .gitmodules entry and cannot be moved."
                )));
            }
            continue;
        };
        let raw = declaration.url(path)?;
        if mode == SubmoduleMode::None {
            if changed {
                skipped.push(path);
            }
            continue;
        }
        let trusted = here.get(path);
        let named = trusted.is_some_and(|it| it.name == declaration.name);
        let key = |field: &str| format!("submodule.{}.{field}", declaration.name);
        let set_update = match named {
            true => local(repo, root, true, &key("update")).await,
            false => None,
        };
        let skip = match set_update {
            Some(value) => value == "none",
            None => declaration.update_none,
        };
        if skip {
            if changed {
                update_none.push(path);
            }
            continue;
        }
        let asked = modules::declared_url(base, raw, path, root)?;
        let trusted_url = trusted
            .and_then(|it| it.written_url())
            .and_then(|url| modules::resolve_url(base, url, root));
        let set_url = match named {
            true => local(repo, root, false, &key("url")).await,
            false => None,
        };
        let as_here = trusted_url.as_ref() == Some(&asked);
        let as_set = set_url.as_ref() == Some(&asked);
        if fenced && !as_here && !as_set {
            return Err(Refusal::refused(format!(
                "Submodule {path} was added or its URL changed, which requires a full-access link."
            )));
        }
        let url = match set_url {
            // This checkout reaches the same repository its own way.
            Some(set) if as_here && modules::is_safe_url(&set) => set,
            _ => asked,
        };
        planned.push(Planned {
            name: declaration.name.clone(),
            path: path.clone(),
            commit: commit.clone(),
            url,
            trusted_parent: !fenced || here_links.get(path) == Some(commit),
        });
    }
    if !skipped.is_empty() {
        return Err(Refusal::refused(format!(
            "This move changes submodule {}, but worktree submodules are set to Skip here. Enable submodules in project settings, then move again.",
            skipped.join(", ")
        )));
    }
    if !update_none.is_empty() {
        return Err(Refusal::refused(format!(
            "This move changes submodule {}, which is configured with update = none. Commit the submodule change or override its update setting, then move again.",
            update_none.join(", ")
        )));
    }
    require_apart(&planned, "")?;
    Ok(Plan {
        mode,
        modules: planned,
        fenced,
    })
}

fn unreadable() -> Refusal {
    Refusal::refused("git submodule failed.")
}

fn entry(path: &Path) -> Result<Option<std::fs::Metadata>, Refusal> {
    match std::fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unreadable()),
    }
}

/// Whether `path`, with its links followed, is inside `folder`.
fn inside(path: &Path, folder: &Path) -> Result<bool, Refusal> {
    let path = std::fs::canonicalize(path).map_err(|_| unreadable())?;
    let folder = std::fs::canonicalize(folder).map_err(|_| unreadable())?;
    Ok(path != folder && path.starts_with(folder))
}

/// Git's own guards on where a submodule and its Git directory go: no link on
/// the way, nothing there yet, and not inside another's.
fn require_free(
    parent: &Path,
    git_dir: &Path,
    module: &Planned,
    display: &str,
) -> Result<(), Refusal> {
    let refuse = |why: &str| Err(Refusal::refused(format!("Submodule {display} {why}")));
    let mut checkout = parent.to_owned();
    let mut there = true;
    for segment in module.path.split('/') {
        checkout.push(segment);
        match entry(&checkout)? {
            None => {
                there = false;
                break;
            }
            Some(found) if !found.is_dir() => return refuse("has an unsafe checkout path."),
            Some(_) => {}
        }
    }
    if there {
        if !inside(&checkout, parent)? {
            return refuse("resolves outside the worktree.");
        }
        let mut held = std::fs::read_dir(&checkout).map_err(|_| unreadable())?;
        if held.next().is_some() {
            return refuse("checkout directory is not empty.");
        }
    }
    let segments: Vec<&str> = std::iter::once("modules")
        .chain(module.name.split('/'))
        .collect();
    let mut metadata = git_dir.to_owned();
    for (at, segment) in segments.iter().enumerate() {
        metadata.push(segment);
        let Some(found) = entry(&metadata)? else {
            break;
        };
        if !found.is_dir() {
            return refuse("has an unsafe Git metadata path.");
        }
        if at == segments.len() - 1 {
            return refuse("metadata path overlaps another submodule.");
        }
        let file = |name| Ok(entry(&metadata.join(name))?.is_some_and(|it| it.is_file()));
        let folder = |name| Ok(entry(&metadata.join(name))?.is_some_and(|it| it.is_dir()));
        if at > 0 && file("HEAD")? && (file("commondir")? || folder("objects")? && folder("refs")?)
        {
            return refuse("metadata path sits inside another submodule's Git directory.");
        }
        if !inside(&metadata, git_dir)? {
            return refuse("metadata path resolves outside the Git directory.");
        }
    }
    Ok(())
}

/// A folder made to read a configuration from, gone however that ends.
struct Probe(Option<PathBuf>);

impl Drop for Probe {
    fn drop(&mut self) {
        if let Some(folder) = self.0.take() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// `repo` with the hooks off that the configuration would name for the
/// submodule's Git directory and address, which a clone would already run.
async fn without_hooks_of_the_clone(
    repo: &Repo,
    parent: &Path,
    git_dir: &Path,
    module: &Planned,
) -> Result<Repo, Refusal> {
    let mut probe = git_dir.to_owned();
    let mut made = None;
    for segment in std::iter::once("modules").chain(module.name.split('/')) {
        probe.push(segment);
        if made.is_none() && !probe.try_exists().unwrap_or(true) {
            made = Some(probe.clone());
        }
    }
    let made = Probe(made);
    if made.0.is_some() {
        let written = std::fs::create_dir_all(probe.join("objects"))
            .and_then(|()| std::fs::create_dir_all(probe.join("refs")))
            .and_then(|()| {
                let head = format!("ref: refs/heads/{PROBE_BRANCH}\n");
                std::fs::write(probe.join("HEAD"), head)
            });
        written.map_err(|_| Refusal::refused("git config failed."))?;
    }
    let probe = probe.to_str().ok_or_else(unreadable)?;
    let url = format!("remote.origin.url={}", module.url);
    repo.clone()
        .without_hooks_seen(parent, &["--git-dir", probe, "-c", &url])
        .await
}

struct Cloning<'a> {
    mode: SubmoduleMode,
    fenced: bool,
    /// The submodule being cloned, for the message of a time limit.
    at: &'a Mutex<String>,
    /// Files under a filter, which did not run.
    as_stored: &'a Mutex<Vec<Arrived>>,
}

impl Cloning<'_> {
    async fn level(
        &self,
        repo: &Repo,
        parent: &Path,
        modules: &[Planned],
        prefix: &str,
        depth: usize,
    ) -> Result<(), Refusal> {
        if depth > modules::MAX_DEPTH {
            return Err(Refusal::refused(format!(
                "Submodule nesting at {prefix} is too deep to check out."
            )));
        }
        require_apart(modules, prefix)?;
        let git_dir = ["rev-parse", "--path-format=absolute", "--git-dir"];
        let git_dir = PathBuf::from(repo.path(parent, &git_dir).await?);
        for module in modules {
            let display = under(prefix, &module.path);
            display.clone_into(&mut *self.at.lock().unwrap_or_else(PoisonError::into_inner));
            let own = self
                .module(repo, parent, &git_dir, module, &display)
                .await?;
            if self.mode == SubmoduleMode::Recursive {
                let dir = parent.join(&module.path);
                let nested = self.nested(&own, &dir, module, &display).await?;
                if !nested.is_empty() {
                    Box::pin(self.level(&own, &dir, &nested, &display, depth + 1)).await?;
                }
            }
        }
        Ok(())
    }

    /// Clones one and checks it out. Answers a handle for what is inside it.
    async fn module(
        &self,
        repo: &Repo,
        parent: &Path,
        git_dir: &Path,
        module: &Planned,
        display: &str,
    ) -> Result<Repo, Refusal> {
        let commit = module.commit.as_str();
        let failed = || {
            let short = commit.get(..12).unwrap_or(commit);
            Refusal::refused(format!(
                "Submodule {display} at commit {short} could not be checked out here. Push the submodule commits and check repository access on this machine, then move again."
            ))
        };
        require_free(parent, git_dir, module, display)?;
        let dir = parent.join(&module.path);
        let metadata = git_dir.join("modules").join(&module.name);
        let repo = without_hooks_of_the_clone(repo, parent, git_dir, module)
            .await?
            .config("protocol.ext.allow=never")
            .config(format!("init.defaultBranch={PROBE_BRANCH}"))
            .config("init.templateDir=")
            .var("GIT_PROTOCOL_FROM_USER", "0");
        if let Some(folder) = metadata.parent() {
            std::fs::create_dir_all(folder).map_err(|_| failed())?;
        }
        let (Some(metadata), Some(checkout)) = (metadata.to_str(), dir.to_str()) else {
            return Err(failed());
        };
        // Into the worktree's own Git directory, so the shared configuration
        // stays as it is; nothing is checked out until it was looked at.
        let args = [
            "clone",
            "--quiet",
            "--no-checkout",
            "--template=",
            "--separate-git-dir",
            metadata,
            "--",
            &module.url,
            checkout,
        ];
        // From the Git directory, which holds nothing that was sent: a relative
        // program in this user's own configuration (`core.sshCommand`, a
        // credential helper) would else be looked for among the sent files.
        repo.run(git_dir, &args).await.map_err(|_| failed())?;
        if !dir.join(".git").exists() {
            return Err(failed());
        }
        let own = repo.without_hooks_of(&dir).await?;
        let own = own.without_filters_of(&dir).await?;
        let object = format!("{commit}^{{commit}}");
        let held = ["cat-file", "-e", &object];
        if !own.ok(&dir, &held).await {
            let args = ["fetch", "--quiet", "--no-tags", "origin", commit];
            own.run(&dir, &args).await.map_err(|_| failed())?;
            if !own.ok(&dir, &held).await {
                return Err(failed());
            }
        }
        // A pointer stops it before anything could contact the address a sent
        // `.lfsconfig` names.
        lfs::require_none(&own, &dir, commit).await?;
        let args = ["checkout", "--quiet", "--detach", "--force", commit];
        own.run(&dir, &args).await.map_err(|_| failed())?;
        let head = own.out(&dir, &["rev-parse", "--verify", "HEAD"]).await;
        if head.map_err(|_| failed())? != commit {
            return Err(failed());
        }
        let index = own.path(&dir, &["rev-parse", "--git-path", "index"]).await;
        let index = index.map_err(|_| failed())?;
        if index.is_empty() || !dir.join(index).exists() {
            return Err(failed());
        }
        let args = [
            "--no-optional-locks",
            "-c",
            "status.showStash=false",
            "status",
            "--porcelain=v2",
            "-z",
            "--ignore-submodules=all",
            "--untracked-files=no",
        ];
        let status = own.var("GIT_OPTIONAL_LOCKS", "0").run(&dir, &args).await;
        let status = status.map_err(|_| failed())?;
        if !status.stdout.is_empty() || status.stdout_truncated {
            return Err(failed());
        }
        let made = CheckedOut {
            tree: commit,
            tip: commit,
            staged: None,
            prefix: display,
        };
        let found = filters::settle(&own, &dir, &made).await?;
        let mut as_stored = self
            .as_stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        as_stored.extend(found);
        drop(as_stored);
        Ok(own)
    }

    /// The submodules of a submodule just checked out.
    async fn nested(
        &self,
        own: &Repo,
        dir: &Path,
        module: &Planned,
        display: &str,
    ) -> Result<Vec<Planned>, Refusal> {
        let gitlinks = modules::tree_gitlinks(own, dir, "HEAD").await?;
        if gitlinks.is_empty() {
            return Ok(Vec::new());
        }
        let declared = modules::declarations(own, dir, "HEAD").await?;
        let mut planned = Vec::new();
        for (path, commit) in gitlinks {
            let Some(declaration) = declared.get(&path) else {
                continue;
            };
            let display = under(display, &path);
            let raw = declaration.url(&display)?;
            if declaration.update_none {
                continue;
            }
            if self.fenced && !module.trusted_parent {
                return Err(Refusal::refused(format!(
                    "Submodule {display} comes from a changed submodule commit, which requires a full-access link."
                )));
            }
            planned.push(Planned {
                name: declaration.name.clone(),
                url: modules::declared_url(Some(&module.url), raw, &display, dir)?,
                path,
                commit,
                trusted_parent: module.trusted_parent,
            });
        }
        Ok(planned)
    }
}

/// Clones what the plan holds into the worktree at `folder`.
pub(super) async fn check_out(
    repo: &Repo,
    folder: &Path,
    plan: &Plan,
    stop: &CancellationToken,
) -> Result<Vec<Arrived>, Refusal> {
    if plan.mode == SubmoduleMode::None || plan.modules.is_empty() {
        return Ok(Vec::new());
    }
    let limit = stop.child_token();
    let repo = repo.stopped_by(&limit);
    let at = Mutex::new(String::new());
    let as_stored = Mutex::new(Vec::new());
    let cloning = Cloning {
        mode: plan.mode,
        fenced: plan.fenced,
        at: &at,
        as_stored: &as_stored,
    };
    let mut work = std::pin::pin!(cloning.level(&repo, folder, &plan.modules, "", 0));
    // The limit first: once it has passed, it is why the work ends.
    tokio::select! {
        biased;
        () = tokio::time::sleep(TIME_LIMIT) => {
            // Its git commands end with their process groups.
            limit.cancel();
            let _ = work.await;
            let at = at.lock().unwrap_or_else(PoisonError::into_inner);
            Err(Refusal::refused(format!(
                "Checking out submodule {at} took too long. Check network speed or repository access on this machine, then move again."
            )))
        }
        done = &mut work => done.map(|()| {
            std::mem::take(&mut *as_stored.lock().unwrap_or_else(PoisonError::into_inner))
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    fn module(name: &str, path: &str) -> Planned {
        Planned {
            name: name.to_owned(),
            path: path.to_owned(),
            commit: "0".repeat(40),
            url: "https://example.invalid/lib.git".to_owned(),
            trusted_parent: true,
        }
    }

    /// A worktree and its Git directory, with one part of each prepared.
    fn guard(prepare: impl FnOnce(&Path, &Path), name: &str, path: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let [tree, git_dir] = ["tree", "git"].map(|it| dir.path().join(it));
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir_all(&git_dir).unwrap();
        prepare(&tree, &git_dir);
        let found = require_free(&tree, &git_dir, &module(name, path), "lib");
        found.err().map(|refusal| refusal.message)
    }

    #[test]
    fn a_submodule_goes_only_where_nothing_is() {
        let why = |prepare: fn(&Path, &Path), name, path| {
            guard(prepare, name, path).map(|message| message["Submodule lib ".len()..].to_owned())
        };
        let nothing = |_: &Path, _: &Path| {};
        assert_eq!(why(nothing, "a", "a"), None);
        let empty = |tree: &Path, _: &Path| fs::create_dir_all(tree.join("a")).unwrap();
        assert_eq!(why(empty, "a", "a"), None);

        let linked = |tree: &Path, git: &Path| symlink(git, tree.join("a")).unwrap();
        let unsafe_path = Some("has an unsafe checkout path.".to_owned());
        assert_eq!(why(linked, "a", "a/b"), unsafe_path);
        assert_eq!(why(linked, "a", "a"), unsafe_path);

        let used = |tree: &Path, _: &Path| {
            fs::create_dir_all(tree.join("a")).unwrap();
            fs::write(tree.join("a/file"), "").unwrap();
        };
        let full = Some("checkout directory is not empty.".to_owned());
        assert_eq!(why(used, "a", "a"), full);

        let outside = |tree: &Path, git: &Path| {
            fs::create_dir_all(git.join("modules")).unwrap();
            symlink(tree, git.join("modules/a")).unwrap();
        };
        let unsafe_metadata = Some("has an unsafe Git metadata path.".to_owned());
        assert_eq!(why(outside, "a", "a"), unsafe_metadata);

        let taken = |_: &Path, git: &Path| fs::create_dir_all(git.join("modules/a")).unwrap();
        let overlaps = Some("metadata path overlaps another submodule.".to_owned());
        assert_eq!(why(taken, "a", "a"), overlaps);

        let repository = |_: &Path, git: &Path| {
            let held = git.join("modules/a");
            fs::create_dir_all(held.join("objects")).unwrap();
            fs::create_dir_all(held.join("refs")).unwrap();
            fs::write(held.join("HEAD"), "").unwrap();
        };
        let within =
            Some("metadata path sits inside another submodule's Git directory.".to_owned());
        assert_eq!(why(repository, "a/b", "b"), within);
        // A folder of names, such as `deps/objects`, is no repository.
        let sibling =
            |_: &Path, git: &Path| fs::create_dir_all(git.join("modules/deps/objects")).unwrap();
        assert_eq!(why(sibling, "deps/library", "library"), None);
    }
}
