//! A copy of talia's source for the agent to read, one folder per commit under
//! the source cache (`TriageService.ts`). The folder appears only once the
//! clone is complete, and a clone goes on after the call that started it.
//!
//! Old clones that nobody wants are deleted when a session is sent to the
//! source ([`prune`]).

mod prune;

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_app::Want;
use talia_git::{Env, GitDriver, GitSettings, OutputMode, Spec};
use talia_kernel::{FolderInUse, TerminalActivity};
use talia_prims::{Clock, UuidSource};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// What became of the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Found {
        directory: PathBuf,
        commit: String,
        /// The commit the server was built from, else the newest.
        built: bool,
        /// Complete already, else still being cloned.
        cloned: bool,
    },
    Failed {
        reason: String,
    },
}

/// What would send git to another repository than the one it is run in.
const SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// Who else may have something to do with a clone. Without either, none is
/// deleted.
#[derive(Clone)]
pub(crate) struct Others {
    pub(crate) users: Want<dyn FolderInUse>,
    pub(crate) terminals: Want<dyn TerminalActivity>,
}

impl Default for Others {
    fn default() -> Self {
        Self {
            users: Want::absent(),
            terminals: Want::absent(),
        }
    }
}

/// Beside the cache, not in it: the playbook has agents prune the cache, and a
/// clone in progress must not look like a stale entry.
pub(crate) fn staging_of(source_dir: &Path) -> PathBuf {
    let mut name = source_dir.as_os_str().to_owned();
    name.push("-staging");
    PathBuf::from(name)
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The commit in the `VERSION` of a package: its `talia <commit>` line.
pub(crate) fn built_commit(version: &str) -> Option<String> {
    let commit = version
        .lines()
        .find_map(|line| line.strip_prefix("talia "))?
        .trim();
    (commit.len() >= 4 && commit.len() <= 40 && is_hex(commit)).then(|| commit.to_owned())
}

struct Git {
    environment: Env,
    stop: CancellationToken,
}

impl Git {
    /// The output of one `git` command, or what it said when it failed.
    async fn run(&self, cwd: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
        let first_bytes = (OutputMode::Truncate, 64 * 1024);
        self.run_within(cwd, args, limit, first_bytes).await
    }

    /// [`Self::run`] with this much output, and this done with more.
    async fn run_within(
        &self,
        cwd: &Path,
        args: &[&str],
        limit: Duration,
        (output_mode, max_output_bytes): (OutputMode, usize),
    ) -> Result<String, String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let output = talia_git::run(Spec {
            program: Path::new("git"),
            args: &args,
            env: &self.environment,
            cwd: Some(cwd),
            stdin: None,
            timeout: Some(limit),
            max_output_bytes,
            output_mode,
            truncated_marker: "",
            stop_at_limit: false,
            cancel: &self.stop,
            on_stdout: None,
            on_stderr: None,
            on_spawn: None,
        })
        .await
        .map_err(|error| format!("git could not be run: {error:?}"))?;
        if output.code == Some(0) {
            return Ok(output.stdout);
        }
        let said = output.stderr.trim();
        Err(if said.is_empty() {
            format!("git {} failed", args[0].to_string_lossy())
        } else {
            said.to_owned()
        })
    }
}

struct Inner {
    repository: String,
    git: Git,
    /// Ask what a clone has of its own. Neither fetches what a partial clone
    /// lacks: that would change the clone, and wait for the network.
    asking: Git,
    driver: GitDriver,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    others: Others,
    /// The commit the last session was sent to. Held while a session is sent
    /// to a clone and while one is taken away.
    selecting: tokio::sync::Mutex<String>,
    /// One pruning at a time.
    pruning: tokio::sync::Mutex<()>,
    /// Commits with a clone running, so sessions started meanwhile share it.
    cloning: Mutex<HashSet<String>>,
}

#[derive(Clone)]
pub(crate) struct Clones {
    inner: Arc<Inner>,
    running: TaskTracker,
}

impl Clones {
    pub(crate) fn new(
        repository: String,
        mut environment: Env,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
        others: Others,
        stop: CancellationToken,
    ) -> Self {
        for name in SELECTORS {
            environment.remove(OsStr::new(name));
        }
        // No terminal: a question for a password would hang until the time
        // limit. An empty askpass also skips core.askPass and SSH_ASKPASS.
        for (name, value) in [
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_ASKPASS", ""),
            ("LANGUAGE", "C"),
        ] {
            environment.insert(name.into(), value.into());
        }
        let mut questions = environment.clone();
        questions.insert("GIT_NO_LAZY_FETCH".into(), "1".into());
        let driver = GitDriver::new(GitSettings::new(questions.clone()), Arc::clone(&uuids))
            .with_clock(Arc::clone(&clock))
            .with_cancel(stop.clone())
            .without_hooks();
        Self {
            inner: Arc::new(Inner {
                repository,
                git: Git {
                    environment,
                    stop: stop.clone(),
                },
                asking: Git {
                    environment: questions,
                    stop,
                },
                driver,
                clock,
                uuids,
                others,
                selecting: tokio::sync::Mutex::default(),
                pruning: tokio::sync::Mutex::default(),
                cloning: Mutex::new(HashSet::new()),
            }),
            running: TaskTracker::new(),
        }
    }

    /// Waits for the clones that are running.
    pub(crate) async fn drain(&self) {
        self.running.close();
        self.running.wait().await;
        self.running.reopen();
    }

    /// Where the source is or is about to be. A clone is started when it is
    /// neither there nor on its way, and old ones are pruned once it is known.
    pub(crate) async fn locate(&self, source_dir: &Path, built: Option<&str>) -> Source {
        match self.try_locate(source_dir, built).await {
            Ok(source) => {
                let inner = Arc::clone(&self.inner);
                let source_dir = source_dir.to_owned();
                self.running
                    .spawn(async move { inner.prune(&source_dir).await });
                source
            }
            Err(reason) => Source::Failed { reason },
        }
    }

    async fn try_locate(&self, source_dir: &Path, built: Option<&str>) -> Result<Source, String> {
        let git = &self.inner.git;
        tokio::fs::create_dir_all(source_dir)
            .await
            .map_err(|error| error.to_string())?;
        let commit = match built {
            Some(commit) => commit.to_owned(),
            None => {
                let listed = git
                    .run(
                        source_dir,
                        &["ls-remote", "--", &self.inner.repository, "refs/heads/main"],
                        // Triage still starts without source; a dead network
                        // must not hold it up.
                        Duration::from_secs(5),
                    )
                    .await?;
                listed
                    .split_whitespace()
                    .next()
                    .filter(|commit| is_hex(commit))
                    .ok_or("the repository listed no main branch.")?
                    .to_owned()
            }
        };
        // From here on the clone is this session's: it is not taken away.
        let mut newest = self.inner.selecting.lock().await;
        newest.clone_from(&commit);
        let directory = source_dir.join(&commit);
        let found = |cloned| Source::Found {
            directory: directory.clone(),
            commit: commit.clone(),
            built: built.is_some(),
            cloned,
        };
        if tokio::fs::try_exists(&directory)
            .await
            .map_err(|error| error.to_string())?
        {
            // Our clones appear only when complete, but an agent may have
            // cloned here by hand and stopped partway. Without its own .git,
            // rev-parse would read a repository above.
            let own = tokio::fs::try_exists(directory.join(".git"))
                .await
                .unwrap_or(false);
            let head = match own {
                true => git
                    .run(&directory, &["rev-parse", "HEAD"], Duration::from_secs(10))
                    .await
                    .unwrap_or_default(),
                false => String::new(),
            };
            if head.trim().starts_with(&commit) {
                self.inner.hand_out(&directory, &commit).await;
                return Ok(found(true));
            }
            return Err(format!(
                "{} exists but is not a complete checkout of {commit}. Remove it first.",
                directory.display()
            ));
        }
        let new = self
            .inner
            .cloning
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(commit.clone());
        if new {
            let inner = Arc::clone(&self.inner);
            let (source_dir, directory, commit) =
                (source_dir.to_owned(), directory.clone(), commit.clone());
            self.running.spawn(async move {
                if let Err(error) = clone(&inner, &source_dir, &directory, &commit).await {
                    tracing::warn!(%commit, %error, "could not clone the source for triage");
                }
                inner
                    .cloning
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&commit);
            });
        }
        Ok(found(false))
    }
}

async fn clone(
    inner: &Inner,
    source_dir: &Path,
    directory: &Path,
    commit: &str,
) -> Result<(), String> {
    let staging_root = staging_of(source_dir);
    tokio::fs::create_dir_all(&staging_root)
        .await
        .map_err(|error| error.to_string())?;
    // A folder nobody else can have: it is removed when the clone fails.
    let staging = staging_root.join(format!("clone-{}", inner.uuids.v4()));
    let done = async {
        let target = staging.to_string_lossy().into_owned();
        let long = Duration::from_secs(600);
        inner
            .git
            .run(
                &staging_root,
                &[
                    "clone",
                    "--quiet",
                    "--filter=blob:none",
                    "--no-checkout",
                    "--",
                    &inner.repository,
                    &target,
                ],
                long,
            )
            .await?;
        inner
            .git
            .run(&staging, &["checkout", "--quiet", commit], long)
            .await?;
        // Before the rename: a clone is never there unmarked.
        if let Err(error) = prune::mark(&staging, commit, inner.clock.now_millis()).await {
            tracing::warn!(%commit, %error, "the source clone will not be pruned");
        }
        match tokio::fs::rename(&staging, directory).await {
            // Another server cloned the same commit first: theirs stays.
            Err(error) if !tokio::fs::try_exists(directory).await.unwrap_or(false) => {
                Err(error.to_string())
            }
            _ => Ok(()),
        }
    }
    .await;
    // Gone after a rename; otherwise a failed or losing clone.
    let _ = tokio::fs::remove_dir_all(&staging).await;
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commit_of_a_package_is_read_from_its_version() {
        assert_eq!(
            built_commit("talia abc1234\nweb app def5678\n").as_deref(),
            Some("abc1234")
        );
        assert_eq!(built_commit("web app def5678"), None);
        assert_eq!(built_commit("talia ../../etc"), None);
        assert_eq!(built_commit("talia -x"), None);
    }
}
