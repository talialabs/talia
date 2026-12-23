//! The `git` command as upstream's `vcs/VcsProcess.ts` runs it: the hardened
//! environment, bounded concurrency and typed failures. Checkpoints and the
//! other driver operations go through here.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use talia_prims::meter;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::error::{Error, ExitError, FailureKind, Invocation, Result};
use crate::process::{self, ChunkSink, Env, OutputMode, RunError};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_000_000;
pub const OUTPUT_TRUNCATED_MARKER: &str = "\n\n[truncated]";
const CONCURRENCY: usize = 8;
/// Characters of [`ExitError::said`].
const SAID_LENGTH: usize = 300;

pub const CHECKPOINT_CAPTURE_OPERATION: &str = "GitVcsDriver.checkpoints.captureCheckpoint";

pub const GIT_INDEX_LOCKED_DETAIL: &str =
    "Git's index is locked. Wait for other Git operations to finish, then try again.";

pub const WORKSPACE_HARDENED_CONFIG: [&str; 4] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.untrackedCache=false",
];

/// Variables that would point git somewhere other than its `cwd`.
pub(crate) const REPOSITORY_SELECTORS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

pub(crate) const SERVER_GIT_CONFIG: [(&str, &str); 3] = [
    ("safe.bareRepository", "explicit"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
];

fn static_regex(pattern: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(pattern).unwrap()
}

static TRANSIENT_LOCK: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r#"(?i)unable to create [^\n]*\.lock['"]?: file exists"#));
static TRANSIENT_MISSING: LazyLock<Regex> = LazyLock::new(|| {
    static_regex(r"(?i)(?:unable to stat|lstat\(|error: open\()[^\n]+: no such file or directory")
});
static INDEX_LOCKED: LazyLock<Regex> = LazyLock::new(|| {
    static_regex(
        r#"(?im)^fatal: unable to create ['"][^\r\n]*[/\\]index\.lock['"]: file exists\.?\r?$"#,
    )
});

/// Appends `GIT_CONFIG_KEY_n` entries after any the environment already has,
/// returning what to set. An unreadable count is left for git to report.
pub(crate) fn git_config_entries(
    env: &Env,
    entries: &[(&str, OsString)],
) -> Vec<(String, OsString)> {
    let inherited = match env.get(OsStr::new("GIT_CONFIG_COUNT")) {
        None => "",
        Some(value) => match value.to_str() {
            Some(value) => value,
            None => return Vec::new(),
        },
    };
    let count = if inherited.is_empty() {
        0
    } else {
        let number = inherited.trim_start_matches([' ', '\t', '\r', '\n', '\u{b}', '\u{c}']);
        let valid = match number.strip_prefix('-') {
            Some(zeros) => !zeros.is_empty() && zeros.bytes().all(|b| b == b'0'),
            None => {
                let digits = number.strip_prefix('+').unwrap_or(number);
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            }
        };
        match number.parse::<u64>() {
            Ok(count) if valid => count,
            _ if valid && number.starts_with('-') => 0,
            _ => return Vec::new(),
        }
    };
    let mut result = vec![(
        "GIT_CONFIG_COUNT".to_owned(),
        OsString::from((count + entries.len() as u64).to_string()),
    )];
    for (offset, (key, value)) in entries.iter().enumerate() {
        let index = count + offset as u64;
        result.push((format!("GIT_CONFIG_KEY_{index}"), OsString::from(key)));
        result.push((format!("GIT_CONFIG_VALUE_{index}"), value.clone()));
    }
    result
}

/// What the server's git commands inherit. All of it is injected.
#[derive(Clone, Debug)]
pub struct GitSettings {
    /// The environment the server runs in.
    pub env: Env,
    /// Repository discovery stops here (upstream passes the T3 home).
    pub ceiling: Option<PathBuf>,
    /// The git executable, found on `PATH` when it is a bare name.
    pub program: PathBuf,
}

impl GitSettings {
    pub fn new(env: Env) -> Self {
        Self {
            env,
            ceiling: None,
            program: PathBuf::from("git"),
        }
    }
}

/// One git invocation. `args` follow `git -C <cwd>`.
pub struct Invoke<'a> {
    pub operation: &'static str,
    pub cwd: &'a Path,
    pub args: Vec<OsString>,
    pub stdin: Option<&'a [u8]>,
    /// Set over the server's environment.
    pub env: Env,
    pub allow_non_zero_exit: bool,
    pub timeout: Duration,
    pub max_output_bytes: usize,
    pub output_mode: OutputMode,
    pub append_truncation_marker: bool,
    pub on_stdout: Option<ChunkSink<'a>>,
    pub on_spawn: Option<&'a mut (dyn FnMut() + Send)>,
}

impl<'a> Invoke<'a> {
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
            allow_non_zero_exit: false,
            timeout: DEFAULT_TIMEOUT,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            output_mode: OutputMode::Truncate,
            append_truncation_marker: false,
            on_stdout: None,
            on_spawn: None,
        }
    }

    pub fn env(mut self, env: &Env) -> Self {
        self.env.extend(env.clone());
        self
    }

    pub fn var(mut self, key: &str, value: impl Into<OsString>) -> Self {
        self.env.insert(key.into(), value.into());
        self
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
        self.timeout = timeout;
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output_bytes = bytes;
        self
    }

    pub fn fail_over_limit(mut self) -> Self {
        self.output_mode = OutputMode::Error;
        self
    }

    pub fn mark_truncation(mut self) -> Self {
        self.append_truncation_marker = true;
        self
    }

    pub fn on_stdout(mut self, sink: ChunkSink<'a>) -> Self {
        self.on_stdout = Some(sink);
        self
    }
}

#[derive(Debug)]
pub struct Done {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stdout_invalid_utf8: bool,
}

/// Caller operations are diagnostic strings; only known ones may become metric
/// labels (`gitMetricOperations`).
fn label(operation: &str) -> &str {
    const KNOWN: [&str; 16] = [
        CHECKPOINT_CAPTURE_OPERATION,
        "GitVcsDriver.checkpoints.deleteCheckpointRefs",
        "GitVcsDriver.checkpoints.diffCheckpoints",
        "GitVcsDriver.checkpoints.hasHeadCommit",
        "GitVcsDriver.checkpoints.listAuthoredPaths",
        "GitVcsDriver.checkpoints.resolveCheckpointCommit",
        "GitVcsDriver.checkpoints.resolveGitCommonDir",
        "GitVcsDriver.checkpoints.resolveHeadCommit",
        "GitVcsDriver.checkpoints.restoreCheckpoint",
        "GitVcsDriver.detectRepository",
        "GitVcsDriver.filterIgnoredPaths",
        "GitVcsDriver.initRepository",
        "GitVcsDriver.isInsideWorkTree",
        "GitVcsDriver.listRemotes",
        "GitVcsDriver.listWorkspaceFiles",
        "GitVcsDriver.resolveGitCommonDir",
    ];
    if KNOWN.contains(&operation) {
        operation
    } else {
        "other"
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VcsProcess {
    pub settings: Arc<GitSettings>,
    permits: Arc<Semaphore>,
    pub cancel: CancellationToken,
    /// Where git takes hooks from, when that is not for the configuration to
    /// say.
    hooks_path: Option<OsString>,
}

impl VcsProcess {
    pub fn new(settings: GitSettings) -> Self {
        Self {
            settings: Arc::new(settings),
            permits: Arc::new(Semaphore::new(CONCURRENCY)),
            cancel: CancellationToken::new(),
            hooks_path: None,
        }
    }

    /// With a limit of its own: what runs here neither waits for the other
    /// commands nor holds them up.
    pub(crate) fn apart(mut self) -> Self {
        self.permits = Arc::new(Semaphore::new(CONCURRENCY));
        self
    }

    pub fn without_hooks(self) -> Self {
        self.with_hooks_path(OsStr::new("/dev/null"))
    }

    /// Git takes the repository's hook files from `folder`.
    pub(crate) fn with_hooks_path(mut self, folder: &OsStr) -> Self {
        self.hooks_path = Some(folder.to_owned());
        self
    }

    /// What goes before a command's own arguments. On the command line, which
    /// every git reads and which wins over all other configuration: the
    /// environment's entries are unknown before 2.31 and lose to an inherited
    /// `GIT_CONFIG_PARAMETERS`.
    pub(crate) fn overrides(&self) -> impl Iterator<Item = OsString> {
        let set = self.hooks_path.as_ref().map(|folder| {
            let mut entry = OsString::from("core.hooksPath=");
            entry.push(folder);
            [OsString::from("-c"), entry]
        });
        set.into_iter().flatten()
    }

    /// Turns off configured hooks by name. Git reads these from the
    /// environment since 2.31, well before it had configured hooks.
    pub(crate) fn without_configured_hooks<'a>(
        mut self,
        names: impl Iterator<Item = &'a str>,
    ) -> Self {
        let keys: Vec<String> = names.map(|name| format!("hook.{name}.enabled")).collect();
        if keys.is_empty() {
            return self;
        }
        let off: Vec<(&str, OsString)> = keys
            .iter()
            .map(|key| (key.as_str(), OsString::from("false")))
            .collect();
        let mut settings = (*self.settings).clone();
        let entries = git_config_entries(&settings.env, &off);
        let entries = entries.into_iter();
        settings
            .env
            .extend(entries.map(|(key, value)| (key.into(), value)));
        self.settings = Arc::new(settings);
        self
    }

    pub(crate) fn without_variable(mut self, name: &str) -> Self {
        let mut settings = (*self.settings).clone();
        settings.env.remove(OsStr::new(name));
        self.settings = Arc::new(settings);
        self
    }

    /// The environment of a command: the server's without repository
    /// selectors, then the command's own, then the server's git config.
    pub fn environment(&self, own: &Env) -> Env {
        let mut env = self.settings.env.clone();
        for name in REPOSITORY_SELECTORS {
            env.remove(OsStr::new(name));
        }
        env.insert("LANGUAGE".into(), "C".into());
        env.extend(own.clone());
        let mut merged = self.settings.env.clone();
        merged.extend(own.clone());
        let entries = SERVER_GIT_CONFIG.map(|(k, v)| (k, OsString::from(v)));
        for (key, value) in git_config_entries(&merged, &entries) {
            env.insert(key.into(), value);
        }
        if let Some(ceiling) = &self.settings.ceiling {
            let mut value = ceiling.clone().into_os_string();
            if let Some(inherited) = merged.get(OsStr::new("GIT_CEILING_DIRECTORIES"))
                && !inherited.is_empty()
            {
                value.push(":");
                value.push(inherited);
            }
            env.insert("GIT_CEILING_DIRECTORIES".into(), value);
        }
        env
    }

    /// Runs one of the server's git commands.
    pub async fn run(&self, mut invoke: Invoke<'_>) -> Result<Done> {
        let _permit = tokio::select! {
            () = self.cancel.cancelled() => return Err(Error::Cancelled),
            permit = self.permits.acquire() => permit.map_err(|_| Error::Cancelled)?,
        };
        let env = self.environment(&invoke.env);
        let mut args = vec![OsString::from("-C"), invoke.cwd.as_os_str().to_owned()];
        args.extend(self.overrides());
        args.append(&mut invoke.args);
        // Checkpoint captures lose races with a user's own git commands.
        let retries =
            if invoke.operation == CHECKPOINT_CAPTURE_OPERATION && invoke.on_stdout.is_none() {
                2
            } else {
                0
            };
        let mut attempt = 0;
        loop {
            let result = self.run_counted(&mut invoke, &args, &env).await;
            match result {
                Err(Error::Exit(error)) if error.retryable && attempt < retries => {
                    attempt += 1;
                    tokio::select! {
                        () = self.cancel.cancelled() => return Err(Error::Cancelled),
                        () = tokio::time::sleep(Duration::from_millis(75)) => {}
                    }
                }
                other => return other,
            }
        }
    }

    /// One git process, counted by upstream's label: without the wait for a
    /// slot, and every try by itself (`VcsProcess.ts:384-398`).
    async fn run_counted(
        &self,
        invoke: &mut Invoke<'_>,
        args: &[OsString],
        env: &Env,
    ) -> Result<Done> {
        let labels = vec![("operation", label(invoke.operation).to_owned())];
        // A command that exits with a failure counts as one, though it answers.
        let counted = async {
            match self.run_once(invoke, args, env).await {
                Ok(done) if done.exit_code == 0 => Ok(done),
                other => Err(other),
            }
        };
        let timer = Some(&meter::GIT_DURATION);
        match meter::measured(&meter::GIT_COMMANDS, timer, labels, counted).await {
            Ok(done) => Ok(done),
            Err(other) => other,
        }
    }

    async fn run_once(
        &self,
        invoke: &mut Invoke<'_>,
        args: &[OsString],
        env: &Env,
    ) -> Result<Done> {
        let at = || {
            Box::new(Invocation {
                operation: invoke.operation,
                command: "git".to_owned(),
                cwd: invoke.cwd.to_owned(),
                // The command's own, without what was put before them.
                argument_count: args.len() - self.overrides().count(),
            })
        };
        let spec = process::Spec {
            program: &self.settings.program,
            args,
            env,
            cwd: None,
            stdin: invoke.stdin,
            timeout: Some(invoke.timeout),
            max_output_bytes: invoke.max_output_bytes,
            output_mode: invoke.output_mode,
            truncated_marker: if invoke.append_truncation_marker {
                OUTPUT_TRUNCATED_MARKER
            } else {
                ""
            },
            stop_at_limit: false,
            cancel: &self.cancel,
            on_stderr: None,
            on_stdout: match invoke.on_stdout.as_mut() {
                Some(sink) => Some(&mut **sink),
                None => None,
            },
            on_spawn: match invoke.on_spawn.as_mut() {
                Some(hook) => Some(&mut **hook),
                None => None,
            },
        };
        let output = process::run(spec).await.map_err(|error| match error {
            RunError::Spawn(source) => Error::Spawn { at: at(), source },
            RunError::Stdin { bytes, source } => Error::StdinWrite {
                at: at(),
                bytes,
                source,
            },
            RunError::Read { stream, source } => Error::OutputRead {
                at: at(),
                stream,
                source,
            },
            RunError::OutputLimit {
                stream,
                max_bytes,
                observed_bytes,
            } => Error::OutputLimit {
                at: at(),
                stream,
                max_bytes,
                observed_bytes,
            },
            RunError::Timeout(limit) => Error::Timeout {
                at: at(),
                timeout_ms: u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
            },
            RunError::Cancelled => Error::Cancelled,
        })?;
        let Some(exit_code) = output.code else {
            return Err(Error::MissingExitCode { at: at() });
        };
        if exit_code != 0 && !invoke.allow_non_zero_exit {
            let kind = classify(&output.stderr);
            let locked = INDEX_LOCKED.is_match(&output.stderr);
            let detail = match kind {
                _ if locked => GIT_INDEX_LOCKED_DETAIL,
                FailureKind::Authentication => "Authentication failed.",
                FailureKind::RateLimited => "API rate limit exceeded.",
                FailureKind::NotFound => "VCS resource not found.",
                FailureKind::CommandFailed => "Process exited with a non-zero status.",
            };
            return Err(Error::Exit(Box::new(ExitError {
                at: *at(),
                exit_code,
                detail: detail.to_owned(),
                said: output.stderr.chars().take(SAID_LENGTH).collect(),
                failure_kind: Some(kind),
                retryable: kind == FailureKind::CommandFailed
                    && (TRANSIENT_LOCK.is_match(&output.stderr)
                        || TRANSIENT_MISSING.is_match(&output.stderr)),
                stderr_length: Some(output.stderr.encode_utf16().count()),
                stderr_truncated: Some(output.stderr_truncated),
            })));
        }
        Ok(Done {
            exit_code,
            stdout: output.stdout,
            stderr: output.stderr,
            stdout_truncated: output.stdout_truncated,
            stdout_invalid_utf8: output.stdout_invalid_utf8,
        })
    }
}

fn classify(stderr: &str) -> FailureKind {
    let text = stderr.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    if has(&[
        "authentication failed",
        "not logged in",
        "no oauth token",
        "unauthorized",
    ]) {
        FailureKind::Authentication
    } else if has(&[
        "api rate limit",
        "rate limit exceeded",
        "secondary rate limit",
        "too many requests",
        "http 429",
    ]) {
        FailureKind::RateLimited
    } else {
        FailureKind::CommandFailed
    }
}
