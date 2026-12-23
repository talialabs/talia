//! The repository's push hooks are its owner's code: what a push would run,
//! and a push that runs only what a person approved (`readPushHooks`,
//! `approvedHooksDirectory` and `hookLimits` of `GitVcsDriverCore.ts`).
//!
//! A file or setting that cannot be read fails, rather than counting as no
//! hook. A driver made by [`GitDriver::pushing_approved`] starts no hook for
//! any command; only its push may run the approved ones, and it reads them
//! again as the last step before git is started.

use std::borrow::Cow;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};
use talia_prims::js;

use super::Scratch;
use crate::driver::{ConfiguredHook, GitDriver, PUSH_HOOK_NAMES, resolve_path};
use crate::error::{Error, GitCommandError, Result};
use crate::vcs::Invoke;

const OPERATION: &str = "GitVcsDriver.pushHooks";

/// What husky 9 and Vite+ install as every hook: it sources `h` beside it, and
/// that runner starts the script of the hook's name one directory up.
const SHIM_FOR_SCRIPT_ABOVE: &str = "#!/usr/bin/env sh\n. \"$(dirname \"$0\")/h\"";

/// A script that does nothing has to have run by then.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// What a push would run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushHooks {
    /// The files the digest covers: the hooks git starts and, for husky's
    /// shim, the runner and script it names (nothing those go on to run).
    pub files: Vec<String>,
    /// The hooks of git's configuration, by name and command.
    pub commands: Vec<(String, String)>,
    /// What one approval is given for.
    pub digest: String,
}

/// Why a driver from [`GitDriver::pushing_approved`] refused to push.
#[derive(Clone, Debug, Default)]
pub struct Refusal(Arc<Mutex<Option<PushHooks>>>);

impl Refusal {
    /// The hooks that are there and were not approved, when that is why.
    pub fn take(&self) -> Option<PushHooks> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    fn set(&self, hooks: PushHooks) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(hooks);
    }
}

/// What a driver knows of the approval its push goes by.
pub(crate) struct Approval {
    digest: Option<String>,
    /// The driver with the repository's hooks as they are.
    repository: GitDriver,
    state_dir: PathBuf,
    refused: Refusal,
}

/// What is there to run.
struct Found {
    /// Every hook of the configuration, for turning the others off.
    configured: Vec<ConfiguredHook>,
    /// The hook files git starts.
    files: Vec<(&'static str, PathBuf)>,
    run: Option<PushHooks>,
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Over the contents of the files, then each configured hook of a push with
/// the points that start it: the same command moved to another is a change.
fn digest(covered: &[(String, Vec<u8>)], on_push: &[&ConfiguredHook]) -> String {
    let files = covered
        .iter()
        .map(|(file, contents)| format!("{file}\0{}", hex(contents)));
    let commands = on_push.iter().map(|hook| {
        let events = hook.push_events.join(",");
        format!("hook\0{}\0{}\0{events}", hook.name, hook.command)
    });
    let parts: Vec<String> = files.chain(commands).collect();
    hex(parts.join("\n").as_bytes())
}

/// The file's contents; `None` when there is no such file, or `runnable` and
/// git would skip it.
fn hook_file(file: &Path, runnable: bool) -> io::Result<Option<Vec<u8>>> {
    let info = match fs::metadata(file) {
        Ok(info) => info,
        // Absent, or a hooks path that is not a folder, such as `/dev/null`.
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if !info.is_file() || (runnable && info.permissions().mode() & 0o111 == 0) {
        return Ok(None);
    }
    fs::read(file).map(Some)
}

fn is_shim(contents: &[u8]) -> bool {
    let text = String::from_utf8_lossy(contents);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    js::trim(&text.replace("\r\n", "\n")) == SHIM_FOR_SCRIPT_ABOVE
}

/// The hooks git would start from `folder`, and every file the digest covers.
type Covered = (Vec<(&'static str, PathBuf)>, Vec<(String, Vec<u8>)>);

fn hook_files(folder: &Path, cwd: &Path) -> Result<Covered> {
    let read = |file: &Path, runnable: bool| {
        hook_file(file, runnable).map_err(|error| {
            let detail = format!("Could not read the hook {}.", file.display());
            Error::from(GitCommandError {
                cause: Some(Box::new(("PlatformError", error.to_string()))),
                ..GitCommandError::new(OPERATION, "git rev-parse", cwd, detail)
            })
        })
    };
    let mut hooks = Vec::new();
    let mut covered: Vec<(String, Vec<u8>)> = Vec::new();
    let mut cover = |file: &Path, contents: Vec<u8>| {
        let file = file.to_string_lossy().into_owned();
        match covered.iter_mut().find(|(known, _)| *known == file) {
            Some(known) => known.1 = contents,
            None => covered.push((file, contents)),
        }
    };
    for name in PUSH_HOOK_NAMES {
        let file = folder.join(name);
        let Some(contents) = read(&file, true)? else {
            continue;
        };
        let shim = is_shim(&contents);
        cover(&file, contents);
        hooks.push((name, file));
        if !shim {
            continue;
        }
        let above = folder.parent().unwrap_or(folder).join(name);
        for named in [folder.join("h"), above] {
            if let Some(more) = read(&named, false)? {
                cover(&named, more);
            }
        }
    }
    Ok((hooks, covered))
}

impl GitDriver {
    /// What a push from `cwd` would run, `None` for nothing. Only a driver
    /// whose hooks are the repository's own can tell.
    pub async fn push_hooks(&self, cwd: &Path) -> Result<Option<PushHooks>> {
        Ok(self.find_push_hooks(cwd).await?.run)
    }

    async fn find_push_hooks(&self, cwd: &Path) -> Result<Found> {
        let args = ["rev-parse", "--git-path", "hooks"];
        let located = self.run(Invoke::new(OPERATION, cwd, args)).await?;
        let answer = located.stdout.strip_suffix('\n').unwrap_or(&located.stdout);
        let answer = answer.strip_suffix('\r').unwrap_or(answer);
        if answer.is_empty() || located.stdout_truncated {
            let detail = "Could not find the repository's hooks directory.";
            return Err(GitCommandError::new(OPERATION, "git rev-parse", cwd, detail).into());
        }
        // Without `--path-format`, the path is absolute or from `cwd`.
        let folder = resolve_path(cwd, answer);
        let (files, covered) = hook_files(&folder, cwd)?;
        let configured = self.configured_hooks(cwd).await?;
        let on_push: Vec<&ConfiguredHook> = configured
            .iter()
            .filter(|hook| !hook.push_events.is_empty())
            .collect();
        let run = (!files.is_empty() || !on_push.is_empty()).then(|| PushHooks {
            digest: digest(&covered, &on_push),
            files: covered.into_iter().map(|(file, _)| file).collect(),
            commands: on_push
                .iter()
                .map(|hook| (hook.name.clone(), hook.command.clone()))
                .collect(),
        });
        Ok(Found {
            configured,
            files,
            run,
        })
    }

    /// This driver with every hook off, whose pushes from `cwd` run the hooks
    /// `digest` was taken of and no others. A push that finds other hooks, or
    /// any with no digest, fails and leaves them in the [`Refusal`].
    pub async fn pushing_approved(
        &self,
        cwd: &Path,
        digest: Option<String>,
        state_dir: PathBuf,
    ) -> Result<(Self, Refusal)> {
        let refused = Refusal::default();
        let mut limited = self.without_hooks_of(cwd).await?;
        limited.approval = Some(Arc::new(Approval {
            digest,
            repository: self.clone(),
            state_dir,
            refused: refused.clone(),
        }));
        Ok((limited, refused))
    }

    /// The driver a push from `cwd` goes through, with what has to live until
    /// git has ended.
    pub(super) async fn for_push<'a>(
        &'a self,
        operation: &'static str,
        cwd: &Path,
    ) -> Result<(Cow<'a, Self>, Option<Scratch>)> {
        let Some(approval) = &self.approval else {
            return Ok((Cow::Borrowed(self), None));
        };
        // Read again, as the last step before git is started.
        let found = approval.repository.find_push_hooks(cwd).await?;
        let Some(run) = found.run else {
            let none = approval.repository.without_hooks_of(cwd).await?;
            return Ok((Cow::Owned(none), None));
        };
        let refused = |detail: &str, cause: Option<String>| {
            Error::from(GitCommandError {
                cause: cause.map(|cause| Box::new(("PlatformError", cause))),
                ..GitCommandError::new(operation, "git", cwd, detail)
            })
        };
        if approval.digest.as_deref() != Some(&run.digest) {
            approval.refused.set(run);
            let detail =
                "The repository's push hooks changed before the push started. Nothing was pushed.";
            return Err(refused(detail, None));
        }
        let folder = self
            .launchers(&approval.state_dir, &found.files)
            .map_err(|error| {
                let detail = "Could not prepare the approved push hooks. Nothing was pushed.";
                refused(detail, Some(error.to_string()))
            })?;
        if let Err(cause) = self.starts(folder.path(), START_TIMEOUT).await {
            let detail = "Could not start the repository's push hooks from the server's state \
                          directory. Nothing was pushed.";
            return Err(refused(detail, Some(cause)));
        }
        let off = found.configured.iter().filter(|hook| {
            let approved = run.commands.iter().any(|(name, _)| *name == hook.name);
            !approved
        });
        let mut driver = approval.repository.clone();
        driver.vcs = driver
            .vcs
            .with_hooks_path(folder.path().as_os_str())
            .without_configured_hooks(off.map(|hook| hook.name.as_str()));
        Ok((Cow::Owned(driver), Some(folder)))
    }

    /// One launcher per approved hook, each starting the hook by its own path
    /// as husky's `$0` lookups need.
    fn launchers(
        &self,
        state_dir: &Path,
        hooks: &[(&'static str, PathBuf)],
    ) -> io::Result<Scratch> {
        let parent = state_dir.join("push-hooks");
        fs::create_dir_all(&parent)?;
        let folder = self.scratch_in(&parent, "push")?;
        for (name, file) in hooks {
            let target = file.to_string_lossy().replace('\'', "'\\''");
            let script = format!("#!/bin/sh\nexec '{target}' \"$@\"\n");
            write_script(&folder.path().join(name), &script)?;
        }
        Ok(folder)
    }

    /// Git skips a hook it may not execute, so a script written the same way
    /// has to have run.
    pub(crate) async fn starts(
        &self,
        folder: &Path,
        limit: Duration,
    ) -> std::result::Result<(), String> {
        // Not a hook's name, so git would not start it.
        let probe = folder.join("started");
        write_script(&probe, "#!/bin/sh\nexit 0\n").map_err(|error| error.to_string())?;
        let mut attempts = 0;
        let mut child = loop {
            let spawned = tokio::process::Command::new(&probe)
                .current_dir(folder)
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn();
            match spawned {
                Ok(child) => break child,
                // A child another thread forked holds the file open for a moment.
                Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && attempts < 100 => {
                    attempts += 1;
                    tokio::task::yield_now().await;
                }
                Err(error) => return Err(error.to_string()),
            }
        };
        let status = tokio::select! {
            status = child.wait() => status.map_err(|error| error.to_string())?,
            () = self.clock.sleep(limit) => return Err("timed out".to_owned()),
        };
        fs::remove_file(&probe).map_err(|error| error.to_string())?;
        match status.success() {
            true => Ok(()),
            false => Err(status.to_string()),
        }
    }
}

pub(crate) fn write_script(file: &Path, script: &str) -> io::Result<()> {
    fs::write(file, script)?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o755))
}
