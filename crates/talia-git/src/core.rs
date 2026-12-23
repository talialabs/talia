//! The `git` command as upstream's `vcs/GitVcsDriverCore.ts` runs it, for
//! worktrees and the git panel. Unlike `vcs`, it runs git in `cwd` without
//! `-C`, never takes optional locks and reports `GitCommandError`.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use regex::Regex;
use talia_prims::meter;
use tokio::sync::OwnedMutexGuard;

use crate::driver::{GitDriver, real_path, resolve_path, strip_newline};
use crate::error::{Error, GitCommandError, GitFailureReason, Result};
use crate::process::{self, ChunkSink, Env, OutputMode, OutputStream, RunError};
use crate::vcs::{
    DEFAULT_MAX_OUTPUT_BYTES, DEFAULT_TIMEOUT, OUTPUT_TRUNCATED_MARKER, REPOSITORY_SELECTORS,
    SERVER_GIT_CONFIG, git_config_entries,
};

pub(crate) const CONCURRENCY: usize = 8;

/// One lock per name, shared by the clones of a driver.
#[derive(Clone, Debug, Default)]
pub(crate) struct KeyedLocks(Arc<Mutex<HashMap<OsString, Arc<tokio::sync::Mutex<()>>>>>);

impl KeyedLocks {
    pub async fn lock(&self, key: &OsStr) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(locks.entry(key.to_owned()).or_default())
        };
        lock.lock_owned().await
    }
}

/// One command of the core path: `git <args>` in `cwd`.
pub(crate) struct Exec<'a> {
    pub operation: &'static str,
    pub cwd: &'a Path,
    pub args: Vec<OsString>,
    pub stdin: Option<&'a [u8]>,
    pub env: Env,
    /// Variables the server has that this command must not see.
    pub unset: Vec<&'static str>,
    pub allow_non_zero_exit: bool,
    /// `None` runs without a time limit and outside the concurrency limit.
    pub timeout: Option<Duration>,
    pub max_output_bytes: usize,
    /// Truncate and mark, where the default is to fail over the limit.
    pub truncate: bool,
    /// With `truncate`: end git at the limit and call that success.
    pub stop_at_limit: bool,
    /// With `truncate`: say in the output that it was cut.
    pub marker: bool,
    pub fallback_detail: Option<String>,
    pub on_stdout: Option<ChunkSink<'a>>,
    pub on_stderr: Option<ChunkSink<'a>>,
    pub writes_shared_config: bool,
}

impl<'a> Exec<'a> {
    pub fn new<I, S>(operation: &'static str, cwd: &'a Path, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self {
            operation,
            cwd,
            args: args.into_iter().map(|a| a.as_ref().to_owned()).collect(),
            stdin: None,
            env: Env::new(),
            unset: Vec::new(),
            allow_non_zero_exit: false,
            timeout: Some(DEFAULT_TIMEOUT),
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            truncate: false,
            stop_at_limit: false,
            marker: true,
            fallback_detail: None,
            on_stdout: None,
            on_stderr: None,
            writes_shared_config: false,
        }
    }

    pub fn var(mut self, key: &str, value: impl Into<OsString>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    pub fn env(mut self, env: &Env) -> Self {
        self.env.extend(env.clone());
        self
    }

    /// Untranslated messages, for output upstream matches.
    pub fn stable(self) -> Self {
        self.var("LANGUAGE", "C")
    }

    pub fn allow_failure(mut self) -> Self {
        self.allow_non_zero_exit = true;
        self
    }

    pub fn stdin(mut self, input: &'a [u8]) -> Self {
        self.stdin = Some(input);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn no_timeout(mut self) -> Self {
        self.timeout = None;
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output_bytes = bytes;
        self
    }

    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }

    pub fn stop_at_limit(mut self) -> Self {
        self.truncate = true;
        self.stop_at_limit = true;
        self
    }

    /// Truncate over the limit, adding nothing to what git said.
    pub fn cut(mut self) -> Self {
        self.truncate = true;
        self.marker = false;
        self
    }

    pub fn fallback(mut self, detail: impl Into<String>) -> Self {
        self.fallback_detail = Some(detail.into());
        self
    }

    pub fn writes_shared_config(mut self) -> Self {
        self.writes_shared_config = true;
        self
    }

    /// The same command with these hearing its output, which may live shorter
    /// than what the command borrows.
    pub fn hearing<'b>(self, stdout: ChunkSink<'b>, stderr: ChunkSink<'b>) -> Exec<'b>
    where
        'a: 'b,
    {
        Exec {
            operation: self.operation,
            cwd: self.cwd,
            args: self.args,
            stdin: self.stdin,
            env: self.env,
            unset: self.unset,
            allow_non_zero_exit: self.allow_non_zero_exit,
            timeout: self.timeout,
            max_output_bytes: self.max_output_bytes,
            truncate: self.truncate,
            stop_at_limit: self.stop_at_limit,
            marker: self.marker,
            fallback_detail: self.fallback_detail,
            on_stdout: Some(stdout),
            on_stderr: Some(stderr),
            writes_shared_config: self.writes_shared_config,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Ran {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
}

impl Ran {
    /// The error for a result that was allowed to fail and did.
    pub fn failure(
        &self,
        operation: &'static str,
        cwd: &Path,
        argument_count: usize,
        detail: impl Into<String>,
    ) -> GitCommandError {
        GitCommandError {
            argument_count: Some(argument_count),
            exit_code: Some(self.exit_code),
            stdout_length: Some(self.stdout.encode_utf16().count()),
            stderr_length: Some(self.stderr.encode_utf16().count()),
            ..GitCommandError::new(operation, "git", cwd, detail)
        }
    }
}

impl GitDriver {
    pub(crate) fn core_environment(&self, own: &Env) -> Env {
        let mut env = self.vcs.settings.env.clone();
        for name in REPOSITORY_SELECTORS {
            env.remove(OsStr::new(name));
        }
        env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
        env.extend(own.clone());
        let entries = SERVER_GIT_CONFIG.map(|(k, v)| (k, OsString::from(v)));
        for (key, value) in git_config_entries(&env, &entries) {
            env.insert(key.into(), value);
        }
        env
    }

    pub(crate) async fn run_git(&self, exec: Exec<'_>) -> Result<Ran> {
        let _config = if exec.writes_shared_config {
            match self.common_dir(exec.cwd).await {
                Ok(Some(common)) => Some(self.config_locks.lock(common.as_os_str()).await),
                Err(error) if error.is_cancelled() => return Err(error),
                _ => None,
            }
        } else {
            None
        };
        let _permit = if exec.timeout.is_some_and(|t| t <= DEFAULT_TIMEOUT) {
            Some(tokio::select! {
                () = self.vcs.cancel.cancelled() => return Err(Error::Cancelled),
                permit = self.permits.acquire() => permit.map_err(|_| Error::Cancelled)?,
            })
        } else {
            None
        };
        // `GitVcsDriverCore.execute` labels a command by its own operation.
        let labels = vec![("operation", exec.operation.to_owned())];
        let timer = Some(&meter::GIT_DURATION);
        meter::measured(&meter::GIT_COMMANDS, timer, labels, self.run_core(exec)).await
    }

    async fn run_core(&self, mut exec: Exec<'_>) -> Result<Ran> {
        let argument_count = exec.args.len();
        let (operation, cwd) = (exec.operation, exec.cwd);
        let error = |detail: String| {
            Error::from(GitCommandError {
                argument_count: Some(argument_count),
                ..GitCommandError::new(operation, "git", cwd, detail)
            })
        };
        let mut env = self.core_environment(&exec.env);
        for name in &exec.unset {
            env.remove(OsStr::new(name));
        }
        let args: Vec<OsString> = self
            .vcs
            .overrides()
            .chain(std::mem::take(&mut exec.args))
            .collect();
        let spec = process::Spec {
            program: &self.vcs.settings.program,
            args: &args,
            env: &env,
            cwd: Some(cwd),
            stdin: exec.stdin,
            timeout: exec.timeout,
            max_output_bytes: exec.max_output_bytes,
            output_mode: if exec.truncate {
                OutputMode::Truncate
            } else {
                OutputMode::Error
            },
            truncated_marker: if exec.truncate && exec.marker {
                OUTPUT_TRUNCATED_MARKER
            } else {
                ""
            },
            stop_at_limit: exec.stop_at_limit,
            cancel: &self.vcs.cancel,
            on_stdout: match exec.on_stdout.as_mut() {
                Some(sink) => Some(&mut **sink),
                None => None,
            },
            on_stderr: match exec.on_stderr.as_mut() {
                Some(sink) => Some(&mut **sink),
                None => None,
            },
            on_spawn: None,
        };
        let output = process::run(spec).await.map_err(|failure| match failure {
            RunError::Spawn(_) => error("Failed to spawn Git process.".into()),
            RunError::Stdin { .. } => error("Failed to write Git process input.".into()),
            RunError::Read { stream: None, .. } => {
                error("Failed to read Git process exit code.".into())
            }
            RunError::Read {
                stream: Some(OutputStream::Stdout | OutputStream::Stderr),
                ..
            } => error("Failed to read Git process output.".into()),
            RunError::OutputLimit { max_bytes, .. } => error(format!(
                "Git output exceeded {max_bytes} bytes and was truncated."
            )),
            RunError::Timeout(_) => error("Git command timed out.".into()),
            RunError::Cancelled => Error::Cancelled,
        })?;
        let Some(exit_code) = output.code else {
            return Err(error("Failed to read Git process exit code.".into()));
        };
        let ran = Ran {
            exit_code,
            stdout: output.stdout,
            stderr: output.stderr,
            stdout_truncated: output.stdout_truncated,
        };
        if exit_code != 0 && !exec.allow_non_zero_exit {
            let reason = classify_git_failure(&ran.stderr);
            let detail = exec
                .fallback_detail
                .unwrap_or_else(|| failure_detail(reason).to_owned());
            return Err(Error::from(GitCommandError {
                reason,
                ..ran.failure(operation, cwd, argument_count, detail)
            }));
        }
        Ok(ran)
    }

    /// The real path of the repository's shared git directory, or `None`
    /// outside a repository.
    pub(crate) async fn common_dir(&self, cwd: &Path) -> Result<Option<PathBuf>> {
        const OPERATION: &str = "GitVcsDriver.resolveRepositoryPaths.commonDir";
        const ARGS: [&str; 2] = ["rev-parse", "--git-common-dir"];
        // Not `git`: a shared-config write resolves this before it takes its lock.
        let mut exec = Exec::new(OPERATION, cwd, ARGS).stable().allow_failure();
        exec.timeout = Some(DEFAULT_TIMEOUT);
        let ran = self.run_core(exec).await?;
        if ran.exit_code != 0 {
            if is_non_repository(ran.stderr.trim()) {
                return Ok(None);
            }
            return Err(ran
                .failure(
                    OPERATION,
                    cwd,
                    ARGS.len(),
                    "Failed to resolve the Git common directory.",
                )
                .into());
        }
        let physical = real_path(cwd).await;
        let resolved = resolve_path(&physical, strip_newline(&ran.stdout));
        Ok(Some(real_path(&resolved).await))
    }
}

pub(crate) fn is_non_repository(stderr: &str) -> bool {
    let text = stderr.to_lowercase();
    text.contains("not a git repository")
        || text.contains("gitfile does not point to a valid repository")
}

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

static COLOR: LazyLock<Regex> = LazyLock::new(|| pattern(r"\x1b\[[0-9;]*m"));
static DIAGNOSTIC: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:fatal|error):|^!\s|^\s+!\s"));
static SSH_REFUSAL: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)Permission denied \((?:publickey|password|keyboard-interactive)|Permission denied, please try again|Host key verification failed",
    )
});
static NOT_A_COMMIT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?im)^error: .+(?:, not a commit|expected commit type)"));

/// In order: the first pattern that matches names the failure.
static REASONS: LazyLock<Vec<(Regex, GitFailureReason)>> = LazyLock::new(|| {
    use GitFailureReason as R;
    [
        (r"(?i)would clobber existing tag", R::TagWouldBeClobbered),
        (
            r"(?i)is already (?:used by worktree at|checked out at)",
            R::BranchCheckedOutInWorktree,
        ),
        (
            r"(?i)a branch named .+ already exists",
            R::BranchAlreadyExists,
        ),
        (
            r"(?i)'refs/[^'\n]+' exists; cannot create 'refs/",
            R::RefNameConflict,
        ),
        (
            r"(?i)could not lock config file .+: File exists",
            R::ConfigLocked,
        ),
        (
            r"(?i)(?:authentication failed|could not read Username|could not read Password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again)",
            R::AuthenticationFailed,
        ),
        (r"(?i)host key verification failed", R::HostKeyUnverified),
        (
            r"(?i)(?:could not read from remote repository|does not appear to be a git repository|repository .+ not found)",
            R::RemoteUnreachable,
        ),
        (
            r"(?i)fatal: '[^']+' already exists|destination path .+ already exists",
            R::PathAlreadyExists,
        ),
        (
            r"(?im)^fatal: (?:invalid reference: |not a valid object name|needed a single revision|bad revision |'.+' is not a commit and a branch '.+' cannot be created from it)",
            R::RefNotFound,
        ),
        (
            r"(?im)^[ \t]*![ \t]+\[remote rejected\]",
            R::PushRejectedByRemote,
        ),
        (
            r"(?im)^[ \t]*![ \t]+\[rejected\][^\n]*\((?:non-fast-forward|fetch first)\)[\s\S]*^error: failed to push some refs",
            R::PushRejectedNonFastForward,
        ),
    ]
    .into_iter()
    .map(|(source, reason)| (pattern(source), reason))
    .collect()
});

/// Only git's own diagnostic lines are matched: hooks can print anything.
pub(crate) fn classify_git_failure(stderr: &str) -> Option<GitFailureReason> {
    let plain = COLOR.replace_all(stderr, "");
    let diagnostics = plain
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| {
            DIAGNOSTIC.is_match(line)
                || (!line.starts_with("remote:") && SSH_REFUSAL.is_match(line))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if diagnostics.is_empty() {
        return None;
    }
    if is_non_repository(&diagnostics) {
        return Some(GitFailureReason::NotARepository);
    }
    REASONS
        .iter()
        .find(|(regex, reason)| {
            regex.is_match(&diagnostics)
                && !(*reason == GitFailureReason::RefNotFound
                    && NOT_A_COMMIT.is_match(&diagnostics))
        })
        .map(|(_, reason)| *reason)
}

pub(crate) fn failure_detail(reason: Option<GitFailureReason>) -> &'static str {
    match reason {
        Some(GitFailureReason::PushRejectedByRemote) => {
            "The remote rejected the push. Push this branch from a terminal to see the server's message."
        }
        Some(GitFailureReason::PushRejectedNonFastForward) => {
            "The remote has commits this branch doesn't have. Pull or rebase, then push again."
        }
        Some(GitFailureReason::ConfigLocked) => {
            "Another Git process kept the repository's config locked. Wait for it to finish, then retry."
        }
        _ => "Git command exited with a non-zero status.",
    }
}

/// Splits a stream at `\r` and `\n`, skipping empty lines, for progress
/// callbacks. A line past 64 KiB is dropped.
pub(crate) struct Lines<F> {
    pending: Vec<u8>,
    overflowed: bool,
    emit: F,
}

impl<F: FnMut(&str)> Lines<F> {
    pub fn new(emit: F) -> Self {
        Self {
            pending: Vec::new(),
            overflowed: false,
            emit,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            if byte == b'\r' || byte == b'\n' {
                self.finish();
            } else if !self.overflowed {
                self.pending.push(byte);
                if self.pending.len() > 64 * 1024 {
                    self.pending.clear();
                    self.overflowed = true;
                }
            }
        }
    }

    pub fn finish(&mut self) {
        if !self.pending.is_empty() {
            (self.emit)(&String::from_utf8_lossy(&self.pending));
            self.pending.clear();
        }
        self.overflowed = false;
    }
}
