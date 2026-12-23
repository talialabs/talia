//! The fetch behind the panel's ahead and behind counts
//! (`refreshStatusUpstreamIfStale`, `fetchRemoteForStatus`): at most every 15
//! seconds per remote, backing off after failures, waited for five seconds.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Semaphore, watch};

use super::refresh::fetch_cooldown;
use super::remote::git_dir_args;
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;
use crate::text::ascii_trim;

const INTERVAL: Duration = Duration::from_secs(15);
/// How long a status read waits for the fetch, which goes on without it.
const WAIT: Duration = Duration::from_secs(5);
const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Asking the remote for its `HEAD` is one more round trip.
const REMOTE_HEAD_INTERVAL: Duration = Duration::from_secs(5 * 60);
const CAPACITY: usize = 2_048;

type Key = (PathBuf, String);

#[derive(Debug, Default)]
struct Remote {
    /// Not asked again before this.
    fresh_until: Duration,
    failures: u32,
    retry_at: Duration,
    /// Closed when the running fetch is over.
    running: Option<watch::Receiver<()>>,
    head_asked: Option<Duration>,
}

#[derive(Debug)]
pub(crate) struct Fetches {
    remotes: Mutex<HashMap<Key, Remote>>,
    processes: Semaphore,
}

impl Default for Fetches {
    fn default() -> Self {
        Self {
            remotes: Mutex::default(),
            processes: Semaphore::new(4),
        }
    }
}

impl Fetches {
    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Remote>> {
        self.remotes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl GitDriver {
    /// Fetches the remote of the branch `head_ref` (or of `HEAD`) when it is
    /// due. Returns the branch's remote name when there is nothing to fetch
    /// (empty without an upstream, `.` for a local one), or after waiting out
    /// the whole fetch with `wait_for_fetch`.
    pub(crate) async fn refresh_upstream_if_stale(
        &self,
        cwd: &Path,
        head_ref: Option<&str>,
        wait_for_fetch: bool,
    ) -> Result<Option<String>> {
        let head_ref = match head_ref {
            Some(head_ref) => head_ref.to_owned(),
            None => {
                let exec = Exec::new(
                    "GitVcsDriver.refreshStatusUpstreamIfStale.headRef",
                    cwd,
                    ["symbolic-ref", "--quiet", "HEAD"],
                )
                .allow_failure();
                ascii_trim(&self.stdout(exec).await?).to_owned()
            }
        };
        if head_ref.is_empty() {
            return Ok(None);
        }
        let exec = Exec::new(
            "GitVcsDriver.refreshStatusUpstreamIfStale.upstreamRemote",
            cwd,
            ["for-each-ref", "--format=%(upstream:remotename)", &head_ref],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        if ran.exit_code != 0 {
            return Ok(None);
        }
        let remote = ascii_trim(&ran.stdout).to_owned();
        if remote.is_empty() || remote == "." {
            return Ok(Some(remote));
        }
        let Some(paths) = self.repository_paths(cwd).await? else {
            return Err(GitCommandError::new(
                "GitVcsDriver.resolveGitCommonDir",
                "git",
                cwd,
                "Cannot resolve a Git common directory outside a repository.",
            )
            .into());
        };
        let key = (paths.common_dir, remote.clone());
        if let Some(mut running) = self.start_fetch(&key) {
            tokio::select! {
                () = self.vcs.cancel.cancelled() => return Err(Error::Cancelled),
                _ = running.changed() => {}
                () = self.clock.sleep(WAIT) => {}
            }
        }
        if !wait_for_fetch {
            return Ok(None);
        }
        let running = self
            .status
            .fetches
            .lock()
            .get(&key)
            .and_then(|r| r.running.clone());
        if let Some(mut running) = running {
            tokio::select! {
                () = self.vcs.cancel.cancelled() => return Err(Error::Cancelled),
                _ = running.changed() => {}
            }
        }
        Ok(Some(remote))
    }

    /// Whether the last fetch by a status read of the upstream of `HEAD`
    /// failed, so that its remote-tracking branch is from before.
    pub async fn status_fetch_failed(&self, cwd: &Path) -> Result<bool> {
        const OPERATION: &str = "GitDriver.statusFetchFailed";
        let exec = Exec::new(OPERATION, cwd, ["symbolic-ref", "--quiet", "HEAD"]).allow_failure();
        let head_ref = ascii_trim(&self.stdout(exec).await?).to_owned();
        if head_ref.is_empty() {
            return Ok(false);
        }
        let format = "--format=%(upstream:remotename)";
        let exec = Exec::new(OPERATION, cwd, ["for-each-ref", format, &head_ref]);
        let remote = ascii_trim(&self.stdout(exec).await?).to_owned();
        let Some(common) = self.common_dir(cwd).await? else {
            return Ok(false);
        };
        let remotes = self.status.fetches.lock();
        let state = remotes.get(&(common, remote));
        Ok(state.is_some_and(|state| state.failures > 0))
    }

    /// Waits for a running fetch of `remote`, which holds locks on its refs.
    pub(crate) async fn finish_status_fetch(&self, cwd: &Path, remote: &str) -> Result<()> {
        let Some(common) = self.common_dir(cwd).await? else {
            return Ok(());
        };
        let running = self
            .status
            .fetches
            .lock()
            .get(&(common, remote.to_owned()))
            .and_then(|remote| remote.running.clone());
        if let Some(mut running) = running {
            tokio::select! {
                () = self.vcs.cancel.cancelled() => return Err(Error::Cancelled),
                _ = running.changed() => {}
            }
        }
        Ok(())
    }

    /// The fetch to wait for, started unless one runs or none is due.
    fn start_fetch(&self, key: &Key) -> Option<watch::Receiver<()>> {
        let now = self.clock.monotonic();
        let mut remotes = self.status.fetches.lock();
        if remotes.len() >= CAPACITY && !remotes.contains_key(key) {
            remotes.retain(|_, remote| remote.running.is_some());
        }
        let remote = remotes.entry(key.clone()).or_default();
        if let Some(running) = &remote.running {
            return Some(running.clone());
        }
        if now < remote.fresh_until || now < remote.retry_at {
            return None;
        }
        // Set now, so reads that stop waiting do not start it over.
        remote.fresh_until = now + INTERVAL;
        let (done, running) = watch::channel(());
        remote.running = Some(running.clone());
        // Not the reader's cancel: others wait for the same fetch.
        let driver = self.with_cancel(self.lifetime.clone());
        let key = key.clone();
        tokio::spawn(async move {
            driver.run_fetch(&key).await;
            drop(done);
        });
        Some(running)
    }

    async fn run_fetch(&self, key: &Key) {
        let (common_dir, remote) = key;
        let fetched = match self.status.fetches.processes.acquire().await {
            Ok(_permit) => match self.fetch_for_status(common_dir, remote).await {
                Ok(ssh) => {
                    if let Err(error) = self.refresh_remote_head(key, &ssh).await {
                        tracing::debug!(%error, "could not follow the remote's HEAD");
                    }
                    self.schedule_repack(common_dir);
                    true
                }
                Err(error) => {
                    tracing::warn!(%error, "background Git fetch failed");
                    false
                }
            },
            Err(_) => false,
        };
        let now = self.clock.monotonic();
        let mut remotes = self.status.fetches.lock();
        let state = remotes.entry(key.clone()).or_default();
        state.running = None;
        if fetched {
            state.failures = 0;
            state.fresh_until = now + INTERVAL;
        } else {
            state.failures = state.failures.saturating_add(1);
            state.retry_at = now + fetch_cooldown(state.failures);
            state.fresh_until = state.retry_at;
        }
    }

    /// The server's way to the remote, pinned in the environment so that the
    /// repository's own config cannot name a command for a background fetch.
    async fn fetch_ssh_env(&self, cwd: &Path, common_dir: &Path) -> Result<Env> {
        const OPERATION: &str = "GitVcsDriver.statusFetchSshEnv";
        let mut args = git_dir_args(Some(common_dir));
        args.extend(
            [
                "config",
                "--includes",
                "--null",
                "--show-scope",
                "--get-regexp",
                "^(core\\.sshcommand|ssh\\.variant)$",
            ]
            .map(OsString::from),
        );
        let mut exec = Exec::new(OPERATION, cwd, args).allow_failure();
        exec.unset.push("GIT_CONFIG");
        let ran = self.run_git(exec).await?;
        let unreadable = || -> Error {
            GitCommandError {
                exit_code: Some(ran.exit_code),
                ..GitCommandError::new(
                    OPERATION,
                    "git",
                    cwd,
                    "Could not read SSH settings for background Git fetch.",
                )
            }
            .into()
        };
        let mut settings: HashMap<&str, Option<&str>> = HashMap::new();
        // git exits 1 when neither key is set, even if tracing wrote output.
        if ran.exit_code != 1 || !ran.stdout.is_empty() {
            let Some(listed) = ran.stdout.strip_suffix('\0') else {
                return Err(unreadable());
            };
            let records: Vec<&str> = listed.split('\0').collect();
            if ran.exit_code != 0 || !records.len().is_multiple_of(2) {
                return Err(unreadable());
            }
            for pair in records.chunks(2) {
                if matches!(pair[0], "system" | "global" | "command") {
                    match pair[1].split_once('\n') {
                        Some((key, value)) => settings.insert(key, Some(value)),
                        None => settings.insert(pair[1], None),
                    };
                }
            }
        }

        let host = &self.vcs.settings.env;
        let inherited = |name: &str| host.get(OsStr::new(name)).cloned();
        let configured = |key: &str| match settings.get(key) {
            Some(None) => Err(unreadable()),
            Some(Some(value)) => Ok(Some(OsString::from(value))),
            None => Ok(None),
        };
        let command = match inherited("GIT_SSH_COMMAND") {
            Some(command) => Some(command),
            None => configured("core.sshcommand")?,
        };
        let command = command.unwrap_or_else(|| {
            let program = inherited("GIT_SSH")
                .map_or_else(|| "ssh".to_owned(), |v| v.to_string_lossy().into_owned());
            let plain = program
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_./:+-".contains(c));
            if plain && !program.is_empty() {
                program.into()
            } else {
                format!("'{}'", program.replace('\'', "'\\''")).into()
            }
        });
        let variant = match inherited("GIT_SSH_VARIANT") {
            Some(variant) => variant,
            None => configured("ssh.variant")?.unwrap_or_else(|| "auto".into()),
        };
        Ok(Env::from([
            ("GIT_SSH_COMMAND".into(), command),
            ("GIT_SSH_VARIANT".into(), variant),
        ]))
    }

    async fn fetch_for_status(&self, common_dir: &Path, remote: &str) -> Result<Env> {
        let cwd = Self::folder_of(common_dir);
        let ssh = self.fetch_ssh_env(cwd, common_dir).await?;
        // A background poll must not start the repository's hooks: no hook file
        // and none that Git's configuration defines. Upstream reads those
        // before the fetch too, but without naming the repository, so it misses
        // a bare one's own.
        let quiet = self.without_hooks_of_git_dir(cwd, common_dir).await?;
        let mut args = git_dir_args(Some(common_dir));
        args.extend(
            [
                "fetch",
                "--quiet",
                "--no-tags",
                // Written without a lock: overlapping a `git pull` fails it.
                "--no-write-fetch-head",
                "--",
                remote,
            ]
            .map(OsString::from),
        );
        let exec = Exec::new("GitVcsDriver.fetchRemoteForStatus", cwd, args)
            .env(&self.fetch_environment().0)
            .env(&ssh)
            .timeout(FETCH_TIMEOUT)
            .fallback("Background Git fetch exited with a non-zero status.");
        let fetched = quiet.run_git(exec).await;
        // A fetch may have moved some refs before it failed.
        self.refs_changed(common_dir);
        fetched.map(|_| ssh)
    }

    /// Fetch never moves an existing `<remote>/HEAD`, so a remote that changed
    /// its default branch would keep the old one here.
    async fn refresh_remote_head(&self, key: &Key, ssh: &Env) -> Result<()> {
        const OPERATION: &str = "GitVcsDriver.refreshRemoteHead";
        let (common_dir, remote) = key;
        let now = self.clock.monotonic();
        {
            let mut remotes = self.status.fetches.lock();
            let state = remotes.entry(key.clone()).or_default();
            if state
                .head_asked
                .is_some_and(|at| now.saturating_sub(at) < REMOTE_HEAD_INTERVAL)
            {
                return Ok(());
            }
            state.head_asked = Some(now);
        }
        let cwd = Self::folder_of(common_dir);
        let git = |rest: &[&str]| {
            let mut args = git_dir_args(Some(common_dir));
            args.extend(rest.iter().map(OsString::from));
            Exec::new(OPERATION, cwd, args).allow_failure()
        };
        let setting = format!("remote.{remote}.followRemoteHEAD");
        let follow = self.stdout(git(&["config", "--get", &setting])).await?;
        let follow = ascii_trim(&follow);
        // git's own opt-outs from moving it.
        if follow == "never" || follow == "warn" || follow.starts_with("warn-if-not-") {
            return Ok(());
        }
        let before = self
            .default_branch_of(cwd, remote, Some(common_dir))
            .await?;
        let asked = git(&["ls-remote", "--symref", "--", remote, "HEAD"])
            .env(&self.fetch_environment().0)
            .env(ssh)
            .timeout(WAIT);
        let head = self.run_git(asked).await?;
        if head.exit_code != 0 {
            return Ok(());
        }
        let named = head.stdout.lines().find_map(|line| {
            line.strip_prefix("ref: refs/heads/")?
                .strip_suffix("\tHEAD")
                .filter(|name| !name.is_empty())
        });
        if named == before.as_deref() {
            return Ok(());
        }
        if let Some(named) = named {
            // Fails without writing when the branch is not fetched yet.
            self.run_git(git(&["remote", "set-head", "--", remote, named]))
                .await?;
        } else {
            // Without a symref, `set-head --auto` guesses from object ids.
            let Some(id) = head
                .stdout
                .lines()
                .find_map(|line| line.strip_suffix("\tHEAD"))
                .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
            else {
                return Ok(());
            };
            if before.is_some() {
                let full = format!("refs/remotes/{remote}/HEAD");
                let local = self
                    .run_git(git(&["rev-parse", "--verify", "--quiet", &full]))
                    .await?;
                if local.exit_code == 0 && ascii_trim(&local.stdout) == id {
                    return Ok(());
                }
            }
            let auto = git(&["remote", "set-head", "--auto", "--", remote])
                .env(&self.fetch_environment().0)
                .env(ssh)
                .timeout(WAIT);
            self.run_git(auto).await?;
        }
        if self
            .default_branch_of(cwd, remote, Some(common_dir))
            .await?
            != before
        {
            self.refs_changed(common_dir);
            self.status.forget_default_branch(common_dir);
        }
        Ok(())
    }
}
