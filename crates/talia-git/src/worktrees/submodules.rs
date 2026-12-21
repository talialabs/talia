//! Filling a new worktree's submodules. Failures are logged and reported, not
//! returned: the worktree is usable without them.

use std::ffi::OsString;
use std::path::Path;

use super::{PROJECT_FILE_NAME, WorktreeEvent, WorktreeProgress, WorktreeSettings};
use crate::core::{Exec, Lines, failure_detail};
use crate::driver::{GitDriver, resolve_path, split_nul};
use crate::error::{Error, Result};
use crate::project_file::{SubmoduleMode, parse_project_file};
use talia_prims::js::trim as js_trim;

/// A declared path that stays strictly inside the repository.
fn inside_repository(declared: &str) -> Option<String> {
    if declared.starts_with('/') {
        return None;
    }
    let mut segments = Vec::new();
    for segment in declared.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/")).filter(|p| !p.is_empty())
}

impl GitDriver {
    /// Whether HEAD has a `.gitmodules`; sparse patterns can leave it out of
    /// the working tree.
    async fn has_gitmodules(&self, repository: &Path) -> Result<bool> {
        let exec = Exec::new(
            "GitVcsDriver.findSubmodules",
            repository,
            ["ls-tree", "-z", "HEAD", "--", ":/.gitmodules"],
        );
        Ok(!self.stdout(exec).await?.is_empty())
    }

    pub(super) async fn update_submodules(
        &self,
        worktree: &Path,
        settings: &WorktreeSettings,
        progress: Option<&WorktreeProgress>,
    ) -> Result<()> {
        let report = |event: WorktreeEvent<'_>| {
            if let Some(progress) = progress {
                progress(event);
            }
        };
        match self.has_gitmodules(worktree).await {
            Err(error) if error.is_cancelled() => return Err(error),
            Ok(true) => {}
            _ => return Ok(()),
        }
        let mut from_file = None;
        if settings.submodules.is_none() {
            let object = format!("HEAD:{PROJECT_FILE_NAME}");
            let exec = Exec::new(
                "GitVcsDriver.createWorktree.readProjectFile",
                worktree,
                ["show", &object],
            )
            .allow_failure();
            match self.run_git(exec).await {
                Err(error) if error.is_cancelled() => return Err(error),
                Ok(ran) if ran.exit_code == 0 => match parse_project_file(&ran.stdout) {
                    Some(file) => from_file = file.submodules,
                    None => {
                        tracing::warn!("t3.json is invalid; initializing submodules recursively");
                    }
                },
                _ => {}
            }
        }
        let mode = settings.submodules.or(from_file).unwrap_or_default();
        if mode == SubmoduleMode::None {
            report(WorktreeEvent::SubmodulesDisabled {
                by_project_file: from_file.is_some(),
            });
            return Ok(());
        }
        report(WorktreeEvent::SubmodulesStarted);

        let filled = async {
            // Registering the URLs writes the shared config; cloning does not.
            let exec = Exec::new(
                "GitVcsDriver.createWorktree.initSubmodules",
                worktree,
                ["submodule", "init"],
            )
            .writes_shared_config();
            self.run_git(exec).await?;
            self.check_out_unchecked(worktree, mode, progress).await?;
            self.run_submodule_update(worktree, &[], mode, progress)
                .await
        }
        .await;
        match filled {
            Ok(()) => report(WorktreeEvent::SubmodulesFinished {
                ok: true,
                detail: None,
            }),
            Err(error) if error.is_cancelled() => return Err(error),
            Err(error) => {
                tracing::warn!(%error, "worktree submodule checkout failed");
                match self.check_out_unchecked(worktree, mode, progress).await {
                    Err(retry) if retry.is_cancelled() => return Err(retry),
                    Err(retry) => {
                        tracing::warn!(error = %retry, "could not check out the cloned submodules");
                    }
                    Ok(()) => {}
                }
                report(WorktreeEvent::SubmodulesFinished {
                    ok: false,
                    detail: Some(&error.to_string()),
                });
            }
        }
        Ok(())
    }

    async fn run_submodule_update(
        &self,
        repository: &Path,
        paths: &[String],
        mode: SubmoduleMode,
        progress: Option<&WorktreeProgress>,
    ) -> Result<()> {
        let mut args: Vec<OsString> = ["submodule", "update", "--init"].map(Into::into).into();
        if mode == SubmoduleMode::Recursive {
            args.push("--recursive".into());
        }
        if progress.is_some() {
            args.push("--progress".into());
        }
        if !paths.is_empty() {
            // A clone left behind already has HEAD at the gitlink, so git would
            // skip it. Literal, so `lib[1]` cannot also match `lib1`.
            args.extend(["--force", "--checkout", "--"].map(Into::into));
            args.extend(paths.iter().map(|p| format!(":(literal){p}").into()));
        }
        let lines = || {
            progress.map(|progress| {
                Lines::new(move |line: &str| progress(WorktreeEvent::SubmoduleLine(line)))
            })
        };
        let (mut out, mut err) = (lines(), lines());
        let mut out_sink = out.as_mut().map(|lines| |chunk: &[u8]| lines.push(chunk));
        let mut err_sink = err.as_mut().map(|lines| |chunk: &[u8]| lines.push(chunk));
        let mut exec = Exec::new(
            "GitVcsDriver.createWorktree.updateSubmodules",
            repository,
            args,
        )
        .no_timeout();
        if let (Some(out_sink), Some(err_sink)) = (out_sink.as_mut(), err_sink.as_mut()) {
            exec = exec.stable().truncate();
            exec.on_stdout = Some(out_sink);
            exec.on_stderr = Some(err_sink);
        }
        let result = self.run_git(exec).await;
        for lines in [out.as_mut(), err.as_mut()].into_iter().flatten() {
            lines.finish();
        }
        result.map(|_| ())
    }

    /// Submodules of `repository` that have a clone but no index were never
    /// checked out; recursive mode looks inside the checked-out ones too.
    async fn check_out_unchecked(
        &self,
        repository: &Path,
        mode: SubmoduleMode,
        progress: Option<&WorktreeProgress>,
    ) -> Result<()> {
        let mut pending = vec![repository.to_owned()];
        while let Some(repository) = pending.pop() {
            if !self.has_gitmodules(&repository).await? {
                continue;
            }
            let mut unchecked = Vec::new();
            for path in self.submodule_paths(&repository).await? {
                let folder = repository.join(&path);
                if !tokio::fs::try_exists(folder.join(".git"))
                    .await
                    .unwrap_or(false)
                {
                    continue;
                }
                let exec = Exec::new(
                    "GitVcsDriver.createWorktree.findSubmoduleIndex",
                    &folder,
                    ["rev-parse", "--git-path", "index"],
                );
                let index = resolve_path(&folder, js_trim(&self.stdout(exec).await?));
                if !tokio::fs::try_exists(index).await.unwrap_or(false) {
                    unchecked.push(path);
                } else if mode == SubmoduleMode::Recursive {
                    pending.push(folder);
                }
            }
            if !unchecked.is_empty() {
                self.run_submodule_update(&repository, &unchecked, mode, progress)
                    .await?;
            }
        }
        Ok(())
    }

    /// The gitlinks of HEAD that `.gitmodules` of HEAD declares.
    async fn submodule_paths(&self, repository: &Path) -> Result<Vec<String>> {
        const OPERATION: &str = "GitVcsDriver.createWorktree.listSubmodules";
        const ARGS: [&str; 6] = [
            "config",
            "-z",
            "--blob",
            "HEAD:.gitmodules",
            "--get-regexp",
            "^submodule\\..*\\.path$",
        ];
        let exec = Exec::new(OPERATION, repository, ARGS).allow_failure();
        let listed = self.run_git(exec).await?;
        // Exit 1 means no submodule declares a path.
        if listed.exit_code != 0 && listed.exit_code != 1 {
            return Err(Error::from(listed.failure(
                OPERATION,
                repository,
                ARGS.len(),
                failure_detail(None),
            )));
        }
        let records = if listed.exit_code == 0 {
            split_nul(&listed.stdout, false)
        } else {
            Vec::new()
        };
        // Records are "submodule.<name>.path\n<path>".
        let declared: Vec<String> = records
            .iter()
            .filter_map(|record| inside_repository(record.split_once('\n')?.1))
            .collect();
        if declared.is_empty() {
            return Ok(declared);
        }
        let mut args = vec!["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--"];
        args.extend(declared.iter().map(String::as_str));
        let exec = Exec::new("GitVcsDriver.createWorktree.listGitlinks", repository, args);
        let entries = self.stdout(exec).await?;
        Ok(split_nul(&entries, false)
            .iter()
            .filter(|entry| entry.starts_with("160000 "))
            .filter_map(|entry| Some(entry.split_once('\t')?.1.to_owned()))
            .filter(|path| declared.contains(path))
            .collect::<Vec<_>>())
    }
}
