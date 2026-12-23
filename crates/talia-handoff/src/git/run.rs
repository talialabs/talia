//! One `git` command of a move: hooks and fsmonitor off, never asking for a
//! password.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use talia_git::{AsStored, Done, Env, GitDriver, Invoke};
use tokio_util::sync::CancellationToken;

use crate::refusal::Refusal;

const TIMEOUT: Duration = Duration::from_secs(120);

/// Git 2.55+ switches that shut off hooks even from unseen conditional includes.
const HOOK_EVENTS: [&str; 5] = [
    "post-checkout",
    "reference-transaction",
    "post-merge",
    "post-rewrite",
    "post-index-change",
];

#[derive(Clone)]
pub(super) struct Repo {
    driver: GitDriver,
    /// `-c` options before every command.
    config: Vec<String>,
    env: Vec<(&'static str, OsString)>,
}

/// `git <step> failed.`
fn step(args: &[&str]) -> Refusal {
    let mut rest = args.iter();
    let mut name = "git";
    while let Some(arg) = rest.next() {
        match *arg {
            "-c" | "--git-dir" => {
                rest.next();
            }
            "--no-optional-locks" => {}
            other => {
                name = other;
                break;
            }
        }
    }
    Refusal::refused(format!("git {name} failed."))
}

fn filters_failed(error: &talia_git::Error) -> Refusal {
    tracing::warn!(%error, "the files under a git filter could not be looked after");
    // Said for a person, about one file.
    if let talia_git::Error::Git(error) = error {
        return Refusal::refused(error.detail.clone());
    }
    Refusal::refused("The files under a Git filter could not be read.")
}

impl Repo {
    pub fn new(driver: GitDriver) -> Self {
        let mut config = vec!["core.hooksPath=/dev/null".to_owned()];
        config.extend(HOOK_EVENTS.map(|event| format!("hook.{event}.enabled=false")));
        // A relative one would run a file the other side sent.
        config.push("core.fsmonitor=false".to_owned());
        config.push("submodule.recurse=false".to_owned());
        let env = [
            ("GCM_INTERACTIVE", "never"),
            ("GIT_ASKPASS", ""),
            ("GIT_LFS_SKIP_SMUDGE", "1"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("SSH_ASKPASS", ""),
            ("SSH_ASKPASS_REQUIRE", "never"),
        ];
        Self {
            driver,
            config,
            env: env.map(|(name, value)| (name, value.into())).into(),
        }
    }

    /// A handle whose commands are stopped, process group and all, when
    /// `stop` fires.
    pub fn stopped_by(&self, stop: &CancellationToken) -> Self {
        let mut repo = self.clone();
        repo.driver = self.driver.with_cancel(stop.clone());
        repo
    }

    pub fn var(&self, name: &'static str, value: impl Into<OsString>) -> Self {
        let mut repo = self.clone();
        repo.env.push((name, value.into()));
        repo
    }

    pub fn config(mut self, entry: impl Into<String>) -> Self {
        self.config.push(entry.into());
        self
    }

    fn invoke<'a>(&self, cwd: &'a Path, args: &[&str]) -> Invoke<'a> {
        let config = self.config.iter().flat_map(|entry| ["-c", entry.as_str()]);
        let all: Vec<&str> = config.chain(args.iter().copied()).collect();
        let mut invoke = Invoke::new("HandoffGit", cwd, all).timeout(TIMEOUT);
        invoke = invoke.env(&self.own_env());
        invoke
    }

    pub async fn run(&self, cwd: &Path, args: &[&str]) -> Result<Done, Refusal> {
        let done = self.driver.run(self.invoke(cwd, args)).await;
        done.map_err(|error| {
            tracing::warn!(%error, "a git step of a move failed");
            step(args)
        })
    }

    /// As [`Repo::run`], but a non-zero exit is an answer.
    pub async fn answer(&self, cwd: &Path, args: &[&str]) -> Result<Done, Refusal> {
        let invoke = self.invoke(cwd, args).allow_failure();
        self.driver.run(invoke).await.map_err(|_| step(args))
    }

    pub async fn ok(&self, cwd: &Path, args: &[&str]) -> bool {
        let done = self.answer(cwd, args).await;
        done.is_ok_and(|done| done.exit_code == 0)
    }

    /// The output without the space around it.
    pub async fn out(&self, cwd: &Path, args: &[&str]) -> Result<String, Refusal> {
        Ok(self.run(cwd, args).await?.stdout.trim().to_owned())
    }

    /// A path printed on one line: only the line's end is cut off.
    pub async fn path(&self, cwd: &Path, args: &[&str]) -> Result<String, Refusal> {
        let mut out = self.run(cwd, args).await?.stdout;
        if out.ends_with('\n') {
            out.pop();
        }
        if out.ends_with('\r') {
            out.pop();
        }
        Ok(out)
    }

    /// The whole output, however long, for what `input` says.
    pub async fn bytes(
        &self,
        cwd: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, Refusal> {
        let mut all = Vec::new();
        let mut sink = |chunk: &[u8]| all.extend_from_slice(chunk);
        let mut invoke = self.invoke(cwd, args).on_stdout(&mut sink);
        invoke.stdin = input;
        self.driver.run(invoke).await.map_err(|_| step(args))?;
        Ok(all)
    }

    /// The whole output, cut at every `end`.
    pub async fn records(
        &self,
        cwd: &Path,
        args: &[&str],
        end: u8,
    ) -> Result<Vec<String>, Refusal> {
        let all = self.bytes(cwd, args, None).await?;
        Ok(all
            .split(|byte| *byte == end)
            .filter(|record| !record.is_empty())
            .map(|record| String::from_utf8_lossy(record).into_owned())
            .collect())
    }

    /// The hooks named in the configuration seen from `cwd`, off.
    pub async fn without_hooks_of(self, cwd: &Path) -> Result<Self, Refusal> {
        self.without_hooks_seen(cwd, &[]).await
    }

    /// As [`Repo::without_hooks_of`], of the configuration that `options` of
    /// git make visible from `cwd`.
    pub async fn without_hooks_seen(
        mut self,
        cwd: &Path,
        options: &[&str],
    ) -> Result<Self, Refusal> {
        let unread = || Refusal::refused("Could not read Git hook configuration.");
        let mut args = options.to_vec();
        args.extend([
            "config",
            "--null",
            "--get-regexp",
            "^hook\\..+\\.(command|event|enabled)$",
        ]);
        let listed = self.answer(cwd, &args).await?;
        if listed.exit_code == 1 && listed.stdout.is_empty() {
            return Ok(self);
        }
        if listed.exit_code != 0 || listed.stdout_truncated {
            return Err(unread());
        }
        let mut names: Vec<&str> = Vec::new();
        for record in listed.stdout.split('\0').filter(|it| !it.is_empty()) {
            let key = record.split_once('\n').map_or(record, |(key, _)| key);
            let name = key
                .strip_prefix("hook.")
                .and_then(|rest| rest.rsplit_once('.'))
                .map(|(name, _)| name)
                .filter(|name| !name.is_empty() && !name.contains('='));
            let name = name.ok_or_else(unread)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        for name in names {
            self.config.push(format!("hook.{name}.enabled=false"));
        }
        Ok(self)
    }

    /// Every filter named in the configuration seen from `cwd`, off: a
    /// filter whose command is a path would run a file the other side sent.
    pub async fn without_filters_of(mut self, cwd: &Path) -> Result<Self, Refusal> {
        let unread = || Refusal::refused("Could not read Git filter configuration.");
        let args = [
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            "^filter\\..+\\.(clean|smudge|process|required)$",
        ];
        let listed = self.answer(cwd, &args).await?;
        if listed.exit_code == 1 && listed.stdout.is_empty() {
            return Ok(self);
        }
        if listed.exit_code != 0 || listed.stdout_truncated {
            return Err(unread());
        }
        let mut names: Vec<&str> = Vec::new();
        for key in listed.stdout.split('\0').filter(|it| !it.is_empty()) {
            let name = key
                .strip_prefix("filter.")
                .and_then(|rest| rest.rsplit_once('.'))
                .map(|(name, _)| name)
                // `-c` cuts an entry at its first `=`.
                .filter(|name| !name.is_empty() && !name.contains('='));
            let name = name.ok_or_else(unread)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        for name in names {
            for (variable, value) in [
                ("clean", ""),
                ("smudge", ""),
                ("process", ""),
                ("required", "false"),
            ] {
                self.config
                    .push(format!("filter.{name}.{variable}={value}"));
            }
        }
        Ok(self)
    }

    /// With the filters of the configuration again.
    pub fn with_filters(&self) -> Self {
        let mut repo = self.clone();
        repo.config.retain(|entry| !entry.starts_with("filter."));
        repo
    }

    fn own_env(&self) -> Env {
        let env = self.env.iter();
        env.map(|(name, value)| ((*name).into(), value.clone()))
            .collect()
    }

    /// The files at `top` that an earlier move brought and that still are as
    /// Git stores them, for the index this handle works on. See
    /// [`GitDriver::as_stored`].
    pub async fn as_stored(&self, top: &Path, forced: &[String]) -> Result<Vec<AsStored>, Refusal> {
        let found = async {
            match self.driver.as_stored_list(top).await? {
                Some(list) => self.driver.as_stored(&list, &self.own_env(), forced).await,
                None => Ok(Vec::new()),
            }
        };
        found.await.map_err(|error| filters_failed(&error))
    }

    /// [`GitDriver::index_as_stored`], for the index this handle works on.
    pub async fn index_as_stored(&self, top: &Path, files: &[AsStored]) -> Result<(), Refusal> {
        let env = self.own_env();
        let done = self.driver.index_as_stored(top, files, &env, &self.config);
        done.await.map_err(|error| filters_failed(&error))
    }

    /// The objects of the files' bytes, without any filter.
    pub async fn object_ids(&self, top: &Path, paths: &[&Path]) -> Result<Vec<String>, Refusal> {
        let ids = self.driver.object_ids(top, paths).await;
        ids.map_err(|error| filters_failed(&error))
    }

    pub async fn list_as_stored(&self, top: &Path, files: &[AsStored]) -> Result<(), Refusal> {
        let done = self.driver.list_as_stored(top, files).await;
        done.map_err(|error| filters_failed(&error))
    }

    pub async fn remote_url(&self, cwd: &Path, name: &str) -> Option<String> {
        let done = self
            .answer(cwd, &["remote", "get-url", "--", name])
            .await
            .ok()?;
        let url = done.stdout.trim();
        (done.exit_code == 0 && !url.is_empty()).then(|| url.to_owned())
    }

    /// The remote `branch` pushes to and pulls from, if it names one.
    pub async fn configured_remote(&self, cwd: &Path, branch: Option<&str>) -> Option<String> {
        let key = format!("branch.{}.remote", branch?);
        let done = self.answer(cwd, &["config", "--get", &key]).await.ok()?;
        let name = done.stdout.trim();
        (done.exit_code == 0 && !name.is_empty()).then(|| name.to_owned())
    }

    /// See [`GitDriver::private_repository_of`].
    pub async fn private_repository_of(
        &self,
        cwd: &Path,
        source: &str,
        branch: Option<&str>,
        target: Option<&str>,
    ) -> Result<Option<String>, Refusal> {
        let driver = &self.driver;
        let found = driver.private_repository_of(cwd, source, branch, target);
        let found = found.await;
        found.map_err(|error| {
            tracing::warn!(%error, "could not tell whether a branch is private");
            Refusal::refused("Could not read whether this work is of a private repository.")
        })
    }

    /// See [`GitDriver::write_private_note`].
    pub async fn write_private_note(
        &self,
        cwd: &Path,
        branch: &str,
        repository: &str,
    ) -> Result<(), Refusal> {
        let written = self
            .driver
            .write_private_note(cwd, branch, repository)
            .await;
        written.map_err(|error| {
            tracing::warn!(%error, "could not note a private branch");
            Refusal::refused("git config failed.")
        })
    }

    /// The first of these that is a remote of the repository.
    pub async fn first_remote(&self, cwd: &Path, names: &[Option<&str>]) -> Option<String> {
        for name in names.iter().flatten() {
            if self.remote_url(cwd, name).await.is_some() {
                return Some((*name).to_owned());
            }
        }
        None
    }
}
