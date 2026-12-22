//! A copy of talia's source for the agent to read, one folder per commit under
//! the source cache (`TriageService.ts`). The folder appears only once the
//! clone is complete, and a clone goes on after the call that started it.
//!
//! Old clones are left alone: the playbook has the agent prune them.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_git::{Env, OutputMode, Spec};
use talia_prims::UuidSource;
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
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let output = talia_git::run(Spec {
            program: Path::new("git"),
            args: &args,
            env: &self.environment,
            cwd: Some(cwd),
            stdin: None,
            timeout: Some(limit),
            max_output_bytes: 64 * 1024,
            output_mode: OutputMode::Truncate,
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
    uuids: Arc<dyn UuidSource>,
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
        uuids: Arc<dyn UuidSource>,
        stop: CancellationToken,
    ) -> Self {
        // No terminal: a question for a password would hang until the time
        // limit. An empty askpass also skips core.askPass and SSH_ASKPASS.
        for (name, value) in [
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_ASKPASS", ""),
            ("LANGUAGE", "C"),
        ] {
            environment.insert(name.into(), value.into());
        }
        Self {
            inner: Arc::new(Inner {
                repository,
                git: Git { environment, stop },
                uuids,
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
    /// neither there nor on its way.
    pub(crate) async fn locate(&self, source_dir: &Path, built: Option<&str>) -> Source {
        match self.try_locate(source_dir, built).await {
            Ok(source) => source,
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
