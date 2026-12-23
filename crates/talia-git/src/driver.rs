//! Repository detection and the small reads of `vcs/GitVcsDriver.ts`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_prims::{Clock, SystemClock, UuidSource};
use tokio::sync::{OnceCell, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::checkpoints::PreparedIndex;
use crate::core::KeyedLocks;
use crate::error::{Error, GitCommandError, Result};
use crate::refs::RefsState;
use crate::review::ReviewState;
use crate::status::StatusState;
use crate::vcs::{Done, GitSettings, Invoke, VcsProcess, WORKSPACE_HARDENED_CONFIG};
use crate::version::GitVersion;
use crate::worktrees::IndexRefreshes;

const WORKSPACE_FILES_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const CHECK_IGNORE_MAX_STDIN_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub root_path: PathBuf,
    /// The common git directory, as git names it (often relative).
    pub metadata_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceFiles {
    pub paths: Vec<String>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
    pub push_url: Option<String>,
    pub is_primary: bool,
}

/// A hook Git's configuration defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredHook {
    pub name: String,
    pub command: String,
    /// The points of a push that start it, read so that a doubt counts as
    /// one: empty for none.
    pub push_events: Vec<&'static str>,
}

/// Git runs these around a push: `pre-push`, and `reference-transaction` as it
/// records the pushed ref.
pub(crate) const PUSH_HOOK_NAMES: [&str; 2] = ["pre-push", "reference-transaction"];

/// The hooks a `git config --null` listing of `hook.*` defines; `None` when it
/// cannot be read.
fn configured(listing: &str) -> Option<Vec<ConfiguredHook>> {
    #[derive(Default)]
    struct Section<'a> {
        name: &'a str,
        command: &'a str,
        events: Vec<&'a str>,
        off: bool,
    }
    let mut sections: Vec<Section<'_>> = Vec::new();
    // One `key\nvalue` per record, or the key alone for a valueless one.
    for record in listing.split('\0').filter(|record| !record.is_empty()) {
        let (key, value) = match record.split_once('\n') {
            Some((key, value)) => (key, Some(value)),
            None => (record, None),
        };
        let (name, what) = key.strip_prefix("hook.")?.rsplit_once('.')?;
        if name.is_empty() {
            return None;
        }
        let found = sections.iter().position(|section| section.name == name);
        let at = found.unwrap_or_else(|| {
            sections.push(Section {
                name,
                ..Section::default()
            });
            sections.len() - 1
        });
        let section = &mut sections[at];
        match what {
            "command" => section.command = value.unwrap_or_default(),
            // Only the values Git surely reads as false turn a hook off here.
            "enabled" => {
                let value = value.unwrap_or("true").to_ascii_lowercase();
                section.off = matches!(value.as_str(), "false" | "no" | "off" | "0" | "");
            }
            "event" => match value {
                // An empty value clears the events before it.
                Some("") => section.events.clear(),
                // One without a value is taken as any event.
                value => section.events.push(value.unwrap_or("pre-push")),
            },
            _ => return None,
        }
    }
    let hooks = sections
        .into_iter()
        // `hook.<event>.enabled` alone switches an event, not a hook.
        .filter(|section| !section.command.is_empty() || !section.events.is_empty())
        .map(|section| ConfiguredHook {
            name: section.name.to_owned(),
            command: section.command.to_owned(),
            push_events: PUSH_HOOK_NAMES
                .into_iter()
                .filter(|name| !section.off && section.events.contains(name))
                .collect(),
        });
    Some(hooks.collect())
}

/// Upstream's `VcsDriver` for git. Clones share the concurrency limit.
#[derive(Clone)]
pub struct GitDriver {
    pub(crate) vcs: VcsProcess,
    /// Names the scratch files and creation locks.
    pub(crate) ids: Arc<dyn UuidSource>,
    pub(crate) remerge: Arc<OnceCell<bool>>,
    /// The limit of the worktree and panel commands, apart from the driver's.
    pub(crate) permits: Arc<Semaphore>,
    pub(crate) config_locks: KeyedLocks,
    pub(crate) creation_locks: KeyedLocks,
    pub(crate) index_refreshes: Arc<IndexRefreshes>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) status: Arc<StatusState>,
    pub(crate) branch_list: Arc<RefsState>,
    pub(crate) review: Arc<ReviewState>,
    pub(crate) version: Arc<GitVersion>,
    /// The index of the next checkpoint of one folder, made ready ahead of it.
    pub(crate) prepared: PreparedIndex,
    /// The handle's own cancel token, for work that outlives one request.
    pub(crate) lifetime: CancellationToken,
    /// Counts, per repository, what may have moved its refs.
    refs: Arc<Mutex<HashMap<PathBuf, u64>>>,
    /// Set for a driver whose push may run approved hooks only.
    pub(crate) approval: Option<Arc<crate::actions::Approval>>,
}

impl std::fmt::Debug for GitDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitDriver")
            .field("settings", &self.vcs.settings)
            .finish_non_exhaustive()
    }
}

impl GitDriver {
    pub fn new(settings: GitSettings, ids: Arc<dyn UuidSource>) -> Self {
        let vcs = VcsProcess::new(settings);
        let lifetime = vcs.cancel.clone();
        Self {
            vcs,
            ids,
            remerge: Arc::default(),
            permits: Arc::new(Semaphore::new(crate::core::CONCURRENCY)),
            config_locks: KeyedLocks::default(),
            creation_locks: KeyedLocks::default(),
            index_refreshes: Arc::default(),
            clock: Arc::new(SystemClock::new()),
            status: Arc::default(),
            branch_list: Arc::default(),
            review: Arc::default(),
            version: Arc::default(),
            prepared: PreparedIndex::default(),
            refs: Arc::default(),
            lifetime,
            approval: None,
        }
    }

    /// Grows whenever this driver may have moved `common_dir`'s refs, so an
    /// open branch list knows to reload.
    pub fn refs_generation(&self, common_dir: &Path) -> u64 {
        let refs = self.refs.lock().unwrap_or_else(PoisonError::into_inner);
        refs.get(common_dir).copied().unwrap_or_default()
    }

    pub(crate) fn refs_changed(&self, common_dir: &Path) {
        let mut refs = self.refs.lock().unwrap_or_else(PoisonError::into_inner);
        *refs.entry(common_dir.to_owned()).or_default() += 1;
    }

    /// Where the driver reads time for what it remembers and how long it waits.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// A handle whose commands stop, process group and all, when `cancel` fires.
    pub fn with_cancel(&self, cancel: CancellationToken) -> Self {
        let mut driver = self.clone();
        driver.vcs.cancel = cancel;
        driver
    }

    /// What stops the commands of this handle, for other work that stops with them.
    pub fn cancel(&self) -> &CancellationToken {
        &self.vcs.cancel
    }

    /// The driver for work that may not run the repository's own code: git
    /// starts none of its hooks (upstream `RepositoryHooks` `none`).
    pub fn without_hooks(&self) -> Self {
        let mut driver = self.clone();
        driver.vcs = driver.vcs.without_hooks();
        driver
    }

    /// The hooks Git's configuration defines, from all of its files and
    /// whatever they include (upstream `readConfiguredHooks`). Git 2.54 runs
    /// them whatever `core.hooksPath` says.
    pub async fn configured_hooks(&self, cwd: &Path) -> Result<Vec<ConfiguredHook>> {
        self.hooks_in_configuration(cwd, None).await
    }

    /// `git_dir` names the repository, for one Git does not find from `cwd`.
    async fn hooks_in_configuration(
        &self,
        cwd: &Path,
        git_dir: Option<&Path>,
    ) -> Result<Vec<ConfiguredHook>> {
        const OPERATION: &str = "GitVcsDriver.configuredHooks";
        let named = git_dir.map(|dir| [OsStr::new("--git-dir"), dir.as_os_str()]);
        let args = named.into_iter().flatten().chain(
            [
                "config",
                "--null",
                "--get-regexp",
                "^hook\\..+\\.(command|event|enabled)$",
            ]
            .map(OsStr::new),
        );
        let mut invoke = Invoke::new(OPERATION, cwd, args);
        invoke.allow_non_zero_exit = true;
        // `git config` alone reads only the file `GIT_CONFIG` names, and a push
        // reads all of them.
        let mut driver = self.clone();
        driver.vcs = driver.vcs.without_variable("GIT_CONFIG");
        let listed = driver.vcs.run(invoke).await?;
        // Git exits 1 when no key matches.
        if listed.exit_code == 1 && listed.stdout.is_empty() {
            return Ok(Vec::new());
        }
        let unread = || {
            let detail = "Could not read the hooks in Git's configuration.";
            GitCommandError::new(OPERATION, "git config", cwd, detail)
        };
        if listed.exit_code != 0 || listed.stdout_truncated {
            return Err(unread().into());
        }
        Ok(configured(&listed.stdout).ok_or_else(unread)?)
    }

    /// [`Self::without_hooks`], with the hooks Git's configuration defines off
    /// too.
    pub async fn without_hooks_of(&self, cwd: &Path) -> Result<Self> {
        let hooks = self.configured_hooks(cwd).await?;
        Ok(self.without_hooks_and(&hooks))
    }

    /// [`Self::without_hooks_of`] the repository `git_dir`, which a bare one
    /// needs: `safe.bareRepository=explicit` hides its own configuration from
    /// a command that does not name it, without a word.
    pub(crate) async fn without_hooks_of_git_dir(
        &self,
        cwd: &Path,
        git_dir: &Path,
    ) -> Result<Self> {
        let hooks = self.hooks_in_configuration(cwd, Some(git_dir)).await?;
        Ok(self.without_hooks_and(&hooks))
    }

    fn without_hooks_and(&self, hooks: &[ConfiguredHook]) -> Self {
        let mut driver = self.without_hooks();
        let names = hooks.iter().map(|hook| hook.name.as_str());
        driver.vcs = driver.vcs.without_configured_hooks(names);
        driver
    }

    /// One git command as upstream's `VcsProcess.run` runs it, for a feature
    /// whose git use is its own.
    pub async fn run(&self, invoke: Invoke<'_>) -> Result<Done> {
        self.vcs.run(invoke).await
    }

    /// The repository `cwd` is a work tree of, or `None`.
    pub async fn detect_repository(&self, cwd: &Path) -> Result<Option<Repository>> {
        const OPERATION: &str = "GitVcsDriver.detectRepository";
        let Some(stdout) = self
            .probe_work_tree(
                OPERATION,
                cwd,
                &[
                    "rev-parse",
                    "--is-inside-work-tree",
                    "--show-toplevel",
                    "--git-common-dir",
                ],
                16_384,
            )
            .await?
        else {
            return Ok(None);
        };
        let lines: Vec<&str> = strip_newline(&stdout).split('\n').collect();
        if lines.first().map(|line| line.trim()) != Some("true") {
            let git_dir = self
                .vcs
                .run(Invoke::new(
                    OPERATION,
                    cwd,
                    ["rev-parse", "--absolute-git-dir"],
                ))
                .await?;
            let metadata = real_path(Path::new(strip_newline(&git_dir.stdout))).await;
            if real_path(cwd).await.starts_with(metadata) {
                return Ok(None);
            }
            return Err(Error::RepositoryDetection {
                operation: OPERATION,
                cwd: cwd.to_owned(),
                detail: "Git reports that this directory is outside its work tree. Check core.worktree and the GIT_WORK_TREE environment variable.".to_owned(),
            });
        }
        // A newline inside a path breaks the framing; ask for each on its own.
        if lines.len() != 3 {
            let root = self
                .vcs
                .run(Invoke::new(
                    OPERATION,
                    cwd,
                    ["rev-parse", "--show-toplevel"],
                ))
                .await?;
            let common = self
                .vcs
                .run(Invoke::new(
                    OPERATION,
                    cwd,
                    ["rev-parse", "--git-common-dir"],
                ))
                .await;
            let metadata_path = match common {
                Ok(done) => Some(strip_newline(&done.stdout).to_owned()),
                Err(error) if error.is_cancelled() => return Err(error),
                Err(_) => None,
            };
            return Ok(Some(Repository {
                root_path: PathBuf::from(strip_newline(&root.stdout)),
                metadata_path: metadata_path.filter(|p| !p.is_empty()),
            }));
        }
        Ok(Some(Repository {
            root_path: PathBuf::from(lines[1]),
            metadata_path: Some(lines[2]).filter(|p| !p.is_empty()).map(str::to_owned),
        }))
    }

    pub async fn is_inside_work_tree(&self, cwd: &Path) -> Result<bool> {
        Ok(self.detect_repository(cwd).await?.is_some())
    }

    /// Stdout of a probe, or `None` when there is no work tree (or no git).
    async fn probe_work_tree(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[&str],
        max_output_bytes: usize,
    ) -> Result<Option<String>> {
        let result = self
            .vcs
            .run(
                Invoke::new(operation, cwd, args)
                    .var("LC_ALL", "C")
                    .allow_failure()
                    .max_output(max_output_bytes),
            )
            .await;
        let done = match result {
            Ok(done) => done,
            Err(Error::Spawn { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if done.exit_code == 0 {
            return Ok(Some(done.stdout));
        }
        if done.stdout.starts_with("false")
            || has_stderr_line(
                &done.stderr,
                &[
                    "fatal: not a git repository",
                    "fatal: cannot use bare repository",
                ],
            )
            || !tokio::fs::try_exists(cwd).await.unwrap_or(true)
        {
            return Ok(None);
        }
        Err(Error::exit(
            "GitVcsDriver.probeWorkTree",
            "git rev-parse",
            cwd,
            done.exit_code,
            non_empty_or(done.stderr.trim(), "git rev-parse failed"),
        ))
    }

    /// The checked-out branch, or `None` outside a work tree or on a detached
    /// head (`GitWorkflowService.currentBranch`).
    pub async fn current_branch(&self, cwd: &Path) -> Result<Option<String>> {
        if !self.is_inside_work_tree(cwd).await? {
            return Ok(None);
        }
        let done = self
            .vcs
            .run(
                Invoke::new(
                    "GitWorkflowService.currentBranch",
                    cwd,
                    ["symbolic-ref", "--quiet", "HEAD"],
                )
                .allow_failure()
                .timeout(Duration::from_secs(5)),
            )
            .await?;
        if done.exit_code != 0 {
            return Ok(None);
        }
        let name = done.stdout.trim_ascii();
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        Ok((!name.is_empty()).then(|| name.to_owned()))
    }

    /// Whether `cwd` is in a repository without a commit. `false` as well when
    /// the repository is broken.
    pub async fn has_no_commits(&self, cwd: &Path) -> Result<bool> {
        let args = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
        let invoke = Invoke::new("WorkspaceFolders.list.hasCommits", cwd, args).allow_failure();
        Ok(self.vcs.run(invoke).await?.exit_code == 1)
    }

    pub async fn init_repository(&self, cwd: &Path) -> Result<()> {
        self.vcs
            .run(
                Invoke::new("GitVcsDriver.initRepository", cwd, ["init"])
                    .timeout(Duration::from_secs(10))
                    .max_output(64 * 1024),
            )
            .await?;
        Ok(())
    }

    pub async fn list_workspace_files(&self, cwd: &Path) -> Result<WorkspaceFiles> {
        const OPERATION: &str = "GitVcsDriver.listWorkspaceFiles";
        let mut args = WORKSPACE_HARDENED_CONFIG.to_vec();
        args.extend([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ]);
        let done = self
            .vcs
            .run(
                Invoke::new(OPERATION, cwd, args)
                    .allow_failure()
                    .timeout(Duration::from_secs(20))
                    .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES)
                    .mark_truncation(),
            )
            .await?;
        if done.exit_code != 0 {
            return Err(Error::exit(
                OPERATION,
                "git ls-files",
                cwd,
                done.exit_code,
                non_empty_or(done.stderr.trim(), "git ls-files failed"),
            ));
        }
        Ok(WorkspaceFiles {
            paths: split_nul(&done.stdout, done.stdout_truncated),
            truncated: done.stdout_truncated,
        })
    }

    pub async fn list_remotes(&self, cwd: &Path) -> Result<Vec<Remote>> {
        const OPERATION: &str = "GitVcsDriver.listRemotes";
        let done = self
            .vcs
            .run(
                Invoke::new(OPERATION, cwd, ["remote", "-v"])
                    .allow_failure()
                    .timeout(Duration::from_secs(5))
                    .max_output(64 * 1024),
            )
            .await?;
        if done.exit_code != 0 {
            return Err(Error::exit(
                OPERATION,
                "git remote -v",
                cwd,
                done.exit_code,
                non_empty_or(done.stderr.trim(), "git remote -v failed"),
            ));
        }
        Ok(parse_remotes(&done.stdout))
    }

    /// The paths of `relative_paths` that no ignore rule matches.
    pub async fn filter_ignored_paths(
        &self,
        cwd: &Path,
        relative_paths: &[String],
    ) -> Result<Vec<String>> {
        const OPERATION: &str = "GitVcsDriver.filterIgnoredPaths";
        let mut ignored = std::collections::HashSet::new();
        // `./` avoids leading `:` pathspec magic.
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        for path in relative_paths {
            let record = format!("./{path}\0").into_bytes();
            match chunks.last_mut() {
                Some(chunk)
                    if chunk.len() < CHECK_IGNORE_MAX_STDIN_BYTES
                        && chunk.len() + record.len() <= CHECK_IGNORE_MAX_STDIN_BYTES =>
                {
                    chunk.extend(record);
                }
                _ => chunks.push(record),
            }
        }
        for chunk in &chunks {
            let mut args = WORKSPACE_HARDENED_CONFIG.to_vec();
            args.extend(["check-ignore", "--no-index", "-z", "--stdin"]);
            let done = self
                .vcs
                .run(
                    Invoke::new(OPERATION, cwd, args)
                        .stdin(chunk)
                        .allow_failure()
                        .timeout(Duration::from_secs(20))
                        .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES)
                        .mark_truncation(),
                )
                .await?;
            if done.exit_code > 1 || done.exit_code < 0 {
                return Err(Error::exit(
                    OPERATION,
                    "git check-ignore",
                    cwd,
                    done.exit_code,
                    non_empty_or(done.stderr.trim(), "git check-ignore failed"),
                ));
            }
            for path in split_nul(&done.stdout, done.stdout_truncated) {
                ignored.insert(path.get(2..).unwrap_or_default().to_owned());
            }
        }
        Ok(relative_paths
            .iter()
            .filter(|path| !ignored.contains(*path))
            .cloned()
            .collect())
    }
}

/// Removes one trailing newline.
pub(crate) fn strip_newline(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
}

pub(crate) fn non_empty_or(text: &str, fallback: &str) -> String {
    if text.is_empty() { fallback } else { text }.to_owned()
}

/// NUL-separated records; a truncated listing loses its last, partial one.
pub(crate) fn split_nul(output: &str, truncated: bool) -> Vec<String> {
    let mut parts: Vec<&str> = output.split('\0').collect();
    if truncated && parts.last().is_some_and(|last| !last.is_empty()) {
        parts.pop();
    }
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn has_stderr_line(stderr: &str, prefixes: &[&str]) -> bool {
    stderr
        .split('\n')
        .any(|line| prefixes.iter().any(|p| line.starts_with(p)))
}

/// The physical path, or the path unchanged when it cannot be resolved.
pub(crate) async fn real_path(path: &Path) -> PathBuf {
    tokio::fs::canonicalize(path)
        .await
        .unwrap_or_else(|_| path.to_owned())
}

/// Joins and folds `.` and `..`, as Node's `path.resolve` does.
pub fn resolve_path(base: &Path, path: &str) -> PathBuf {
    let mut result = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

fn parse_remotes(output: &str) -> Vec<Remote> {
    let mut remotes: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    for line in output.lines() {
        // Partial clones append the filter, e.g. `(fetch) [blob:none]`.
        let line = match line.rsplit_once(' ') {
            Some((rest, filter)) if filter.starts_with('[') && filter.ends_with(']') => {
                rest.trim_end()
            }
            _ => line,
        };
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        let (url, fetch) = if let Some(url) = rest.strip_suffix(" (fetch)") {
            (url, true)
        } else if let Some(url) = rest.strip_suffix(" (push)") {
            (url, false)
        } else {
            continue;
        };
        if name.is_empty() || url.is_empty() {
            continue;
        }
        let index = match remotes.iter().position(|r| r.0 == name) {
            Some(index) => index,
            None => {
                remotes.push((name.to_owned(), None, None));
                remotes.len() - 1
            }
        };
        let remote = &mut remotes[index];
        if fetch {
            remote.1 = Some(url.to_owned());
        } else {
            remote.2 = Some(url.to_owned());
        }
    }
    remotes
        .into_iter()
        .filter_map(|(name, url, push_url)| {
            Some(Remote {
                is_primary: name == "origin",
                name,
                url: url?,
                push_url,
            })
        })
        .collect()
}
