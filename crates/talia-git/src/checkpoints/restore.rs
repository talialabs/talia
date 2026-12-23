//! Putting a work tree back, and diffs between checkpoints.

use std::os::unix::ffi::OsStringExt as _;

use super::*;

/// With this in the user's config, git would write into submodules before anyone
/// has looked whether they were saved.
const ALONE: [&str; 2] = ["-c", "submodule.recurse=false"];

impl GitDriver {
    /// Puts the files and index of `cwd` back to a checkpoint, and those of its
    /// submodules. `None` when there is none to restore.
    pub fn restore_checkpoint<'a>(&'a self, restore: &'a Restore) -> Restored<'a> {
        Box::pin(async move {
            let cwd = restore.cwd.as_path();
            let mut commit = self
                .resolve_checkpoint_commit(cwd, &restore.checkpoint_ref)
                .await?;
            if commit.is_none() && restore.fallback_to_head {
                commit = self.resolve_head_commit(cwd).await?;
            }
            let Some(commit) = commit else {
                return Ok(None);
            };
            // Folders with checkpoints of their own are left alone.
            let mut scope = vec![".".to_owned()];
            scope.extend(excluded(&restore.exclude_paths));

            let saved = match &restore.submodules {
                Submodules::Saved(saved) => saved.iter().find(|saved| saved.cwd == cwd),
                Submodules::Listed | Submodules::These(_) => None,
            };
            let started = AtomicBool::new(false);
            let result = self.restore_to(cwd, &commit, &scope, saved, &started);
            let result = result.await;
            if let Err(error) = &result
                && error.is_cancelled()
                && started.load(Ordering::Relaxed)
            {
                // Leave no half-staged restore behind.
                let cleanup = self.with_cancel(CancellationToken::new());
                let _ = cleanup.reset_index(cwd, &scope).await;
            }
            let mut done = RestoredFiles {
                exposed: result?,
                ..RestoredFiles::default()
            };
            // The root is restored, so a failing submodule must not hide that.
            let submodules = match &restore.submodules {
                Submodules::These(submodules) => submodules.clone(),
                _ if !self.has_gitlinks(cwd).await? => Vec::new(),
                _ => match self.list_submodules(cwd).await {
                    Ok(submodules) => submodules,
                    Err(error) if error.is_cancelled() => return Err(error),
                    // `.gitmodules` cannot be read, or lacks one.
                    Err(error) => match self.checked_out_gitlinks(cwd, &commit).await {
                        Ok(submodules) => submodules,
                        Err(also) if also.is_cancelled() => return Err(also),
                        Err(_) => {
                            done.failed.push(error);
                            Vec::new()
                        }
                    },
                },
            };
            for submodule in submodules {
                let own = Restore {
                    cwd: submodule,
                    checkpoint_ref: restore.checkpoint_ref.clone(),
                    submodules: match &restore.submodules {
                        // Those within are among them.
                        Submodules::These(_) => Submodules::These(Vec::new()),
                        other => other.clone(),
                    },
                    ..Restore::default()
                };
                match self.restore_submodule(&own).await {
                    Ok(None) => {}
                    Ok(Some(inner)) => {
                        done.submodules.push(own.cwd.clone());
                        done.submodules.extend(inner.submodules);
                        done.failed.extend(inner.failed);
                        done.exposed.extend(inner.exposed);
                    }
                    Err(error) if error.is_cancelled() => return Err(error),
                    Err(error) => {
                        tracing::warn!(
                            cwd = %own.cwd.display(),
                            error = &error as &dyn std::error::Error,
                            "a submodule was not put back to its checkpoint"
                        );
                        done.failed.push(error);
                    }
                }
            }
            Ok(Some(done))
        })
    }

    /// Deletes what a restore exposed, as upstream does right away.
    pub async fn remove_exposed(&self, cwd: &Path, restored: RestoredFiles) {
        let (cwd, files) = (cwd.to_owned(), restored.exposed);
        let removing = blocking(move || {
            for file in files {
                if let Err(error) = std::fs::remove_file(&file) {
                    tracing::warn!(file = %file.display(), %error, "a file of an undone turn stays");
                    continue;
                }
                let folders = file.ancestors().skip(1);
                for folder in folders.take_while(|folder| *folder != cwd) {
                    // Git keeps no empty folders.
                    if std::fs::remove_dir(folder).is_err() {
                        break;
                    }
                }
            }
            Ok(())
        });
        let _ = removing.await;
    }

    async fn restore_submodule(&self, own: &Restore) -> Result<Option<RestoredFiles>> {
        if let Submodules::Saved(saved) = &own.submodules
            && !saved.iter().any(|saved| saved.cwd == own.cwd)
            && self
                .has_checkpoint_ref(&own.cwd, &own.checkpoint_ref)
                .await?
        {
            let detail = "The submodule's present files could not be saved first.";
            return Err(Error::exit(RESTORE, "git restore", &own.cwd, 1, detail));
        }
        self.restore_checkpoint(own).await
    }

    async fn reset_index(&self, cwd: &Path, scope: &[String]) -> Result<()> {
        // clean can remove './' itself.
        recreate(cwd).await?;
        let mut command = args([&ALONE, &["reset", "--quiet", "--"]]);
        command.extend(scope.iter().map(OsString::from));
        self.git(RESTORE, cwd, command).await?;
        Ok(())
    }

    async fn restore_to(
        &self,
        cwd: &Path,
        commit: &str,
        scope: &[String],
        saved: Option<&SavedFolder>,
        started: &AtomicBool,
    ) -> Result<Vec<PathBuf>> {
        let scope: Vec<&str> = scope.iter().map(String::as_str).collect();
        let with_tree = format!("--with-tree={commit}");
        let tracked = self
            .vcs
            .run(
                Invoke::new(
                    RESTORE,
                    cwd,
                    args([&["ls-files", "--cached", &with_tree, "-z", "--"], &scope]),
                )
                .max_output(1),
            )
            .await?;
        // An empty index and checkpoint leave restore nothing to match.
        if !tracked.stdout.is_empty() {
            let config = self
                .vcs
                .run(
                    Invoke::new(
                        RESTORE,
                        cwd,
                        [
                            "config",
                            "--null",
                            "--get-regexp",
                            r"^core\.(sparsecheckout|ignorecase)$",
                        ],
                    )
                    .allow_failure(),
                )
                .await?;
            let sparse = config_enabled(&config.stdout, "core.sparsecheckout");
            let ignore_case = config_enabled(&config.stdout, "core.ignorecase");
            let base: &[&str] = &[
                ALONE[0],
                ALONE[1],
                "restore",
                "--source",
                commit,
                "--worktree",
                "--staged",
            ];
            // Outside sparse checkout every skip-worktree bit was set by hand.
            let all: &[&str] = if sparse {
                &["--"]
            } else {
                &["--ignore-skip-worktree-bits", "--"]
            };
            self.restore_all(cwd, args([base, all, &scope]), started)
                .await?;
            recreate(cwd).await?;
            // On a case-insensitive volume, removing `a` can delete the `A`
            // just written; a second pass writes back what is missing.
            if ignore_case {
                let missing = self
                    .vcs
                    .run(
                        Invoke::new(
                            RESTORE,
                            cwd,
                            args([&["ls-files", "--deleted", "-z", "--"], &scope]),
                        )
                        .max_output(1),
                    )
                    .await?;
                if !missing.stdout.is_empty() {
                    self.restore_all(cwd, args([base, all, &scope]), started)
                        .await?;
                }
            }
            if sparse {
                let manual = match self.manually_skipped(cwd, &scope).await {
                    Ok(manual) => manual,
                    // Old git keeps the plain restore's result.
                    Err(error) => {
                        ignore_unless_cancelled::<()>(error)?;
                        Vec::new()
                    }
                };
                if !manual.is_empty() {
                    let input: String = manual
                        .iter()
                        .map(|entry| format!(":(top,literal){entry}\0"))
                        .collect();
                    let command = args([
                        base,
                        &[
                            "--ignore-skip-worktree-bits",
                            "--pathspec-from-file=-",
                            "--pathspec-file-nul",
                        ],
                    ]);
                    self.vcs
                        .run(Invoke::new(RESTORE, cwd, command).stdin(input.as_bytes()))
                        .await?;
                }
            }
        }
        self.clean(cwd, commit, &scope, saved, started).await
    }

    async fn restore_all(
        &self,
        cwd: &Path,
        command: Vec<OsString>,
        started: &AtomicBool,
    ) -> Result<()> {
        let mut mark = || started.store(true, Ordering::Relaxed);
        let mut invoke = Invoke::new(RESTORE, cwd, command);
        invoke.on_spawn = Some(&mut mark);
        self.vcs.run(invoke).await?;
        Ok(())
    }

    /// Skip-worktree paths the sparse rules select.
    async fn manually_skipped(&self, cwd: &Path, scope: &[&str]) -> Result<Vec<String>> {
        let mut skipped = Vec::new();
        let mut records = Records::default();
        let mut record = |record: &[u8]| {
            // Directory entries are exclusions; stdin cannot carry non-UTF-8.
            if matches!(record.first(), Some(b'S' | b's'))
                && record.last() != Some(&b'/')
                && let Ok(entry) = std::str::from_utf8(record.get(2..).unwrap_or_default())
            {
                skipped.push(entry.to_owned());
            }
        };
        let mut sink = |chunk: &[u8]| records.push(chunk, &mut record);
        self.vcs
            .run(
                Invoke::new(
                    RESTORE,
                    cwd,
                    args([
                        &["ls-files", "--full-name", "--sparse", "-v", "-z", "--"],
                        scope,
                    ]),
                )
                .max_output(4_096)
                .on_stdout(&mut sink),
            )
            .await?;
        if skipped.is_empty() {
            return Ok(skipped);
        }
        let selected = self
            .sparse_selected(RESTORE, cwd, &skipped, &[], &Env::new())
            .await?;
        skipped.retain(|path| selected.contains(path));
        Ok(skipped)
    }

    /// What git would remove now although it ignored it when the folder was saved.
    async fn exposed(
        &self,
        cwd: &Path,
        commit: &str,
        scope: &[&str],
        saved: Option<&SavedFolder>,
    ) -> Result<Exposed> {
        let Some(saved) = saved.filter(|saved| !saved.ignored.is_empty()) else {
            return Ok(Exposed::default());
        };
        let listing = ["ls-files", "--others", "--exclude-standard", "-z", "--"];
        let listing = args([&listing, scope]);
        let mut names = self.names(RESTORE, cwd, listing, &Env::new()).await?;
        // A repository in it ends with `/`, and git does not remove it.
        names.retain(|name| !name.ends_with(b"/") && saved.ignores(name));
        if names.is_empty() {
            return Ok(Exposed::default());
        }
        // Git removes nothing that an index has. An entry needs the id of some
        // object, and its length depends on the repository.
        let id = self.ids.v4();
        let index = { self.git_common_dir(cwd).await? }.join(format!("t3-restore-index-{id}"));
        let env = Env::from([("GIT_INDEX_FILE".into(), index.clone().into())]);
        let scratch = Scratch {
            files: vec![index.clone(), index.with_added_extension("lock")],
            directory: None,
        };
        let read = args([&INDEX_CONFIG, &["read-tree", commit]]);
        self.vcs
            .run(Invoke::new(RESTORE, cwd, read).env(&env))
            .await?;
        let prefix = self.prefix(RESTORE, cwd).await?;
        let mut records = Vec::new();
        for name in &names {
            records.extend_from_slice(format!("100644 {commit}\t{prefix}").as_bytes());
            records.extend_from_slice(name);
            records.push(0);
        }
        self.index_info(RESTORE, cwd, &env, &records).await?;
        let files = names
            .into_iter()
            .map(|name| cwd.join(OsString::from_vec(name)));
        Ok(Exposed {
            files: files.collect(),
            env,
            _index: scratch,
        })
    }

    /// Removes untracked files, then resets the index. Gives the files that it
    /// left because `saved` does not have them.
    async fn clean(
        &self,
        cwd: &Path,
        commit: &str,
        scope: &[&str],
        saved: Option<&SavedFolder>,
        started: &AtomicBool,
    ) -> Result<Vec<PathBuf>> {
        let owned: Vec<String> = scope.iter().map(|s| (*s).to_owned()).collect();
        let removed = |out: &str| out.split('\n').any(|line| line.starts_with("Removing "));
        let run = async |env: &Env| {
            let mut mark = || started.store(true, Ordering::Relaxed);
            let mut invoke = Invoke::new(RESTORE, cwd, args([&["clean", "-fd", "--"], scope]))
                .env(env)
                .var("LC_ALL", "C")
                .allow_failure();
            invoke.on_spawn = Some(&mut mark);
            self.vcs.run(invoke).await
        };
        let mut exposed = self.exposed(cwd, commit, scope, saved).await?;
        let mut cleaned = run(&exposed.env).await?;
        // Removing a new .gitignore exposes the files it hid.
        for _ in 1..4 {
            if cleaned.exit_code != 0 || !removed(&cleaned.stdout) {
                break;
            }
            recreate(cwd).await?;
            exposed = self.exposed(cwd, commit, scope, saved).await?;
            cleaned = run(&exposed.env).await?;
        }
        if cleaned.exit_code == 0 && removed(&cleaned.stdout) {
            recreate(cwd).await?;
            let remaining = self
                .vcs
                .run(
                    Invoke::new(RESTORE, cwd, args([&["clean", "-dn", "--"], scope]))
                        .env(&exposed.env)
                        .var("LC_ALL", "C"),
                )
                .await?;
            if remaining
                .stdout
                .split('\n')
                .any(|line| line.starts_with("Would remove "))
            {
                self.reset_index(cwd, &owned).await?;
                return Err(Error::exit(
                    RESTORE,
                    "git clean",
                    cwd,
                    0,
                    "Could not clean the checkpoint workspace: untracked files remain.",
                ));
            }
        }
        if cleaned.exit_code != 0 {
            // Git can remove every child, then fail to remove './' itself.
            let warning = cleaned.stderr.trim();
            let emptied = cleaned.exit_code == 1
                && !warning.contains('\n')
                && warning
                    .strip_prefix("warning: failed to remove ./: ")
                    .is_some_and(|rest| !rest.is_empty())
                && is_empty_directory(cwd).await;
            if !emptied {
                self.reset_index(cwd, &owned).await?;
                return Err(Error::exit(
                    RESTORE,
                    "git clean",
                    cwd,
                    cleaned.exit_code,
                    non_empty_or(warning, "Could not clean the checkpoint workspace."),
                ));
            }
        }
        self.reset_index(cwd, &owned).await?;
        Ok(exposed.files)
    }

    /// Where the range really starts: the second parent of `to` when it was
    /// built on `from`, else `from`.
    pub(super) async fn resolve_turn_start(
        &self,
        cwd: &Path,
        from: &str,
        to: &str,
    ) -> Result<String> {
        let from_spec = format!("{from}^{{commit}}");
        let to_spec = format!("{to}^2");
        let done = self
            .vcs
            .run(
                Invoke::new(
                    "GitVcsDriver.checkpoints.resolveTurnStart",
                    cwd,
                    [
                        "-c",
                        "log.showSignature=false",
                        "log",
                        "--no-walk=unsorted",
                        "--format=%H %P",
                        &from_spec,
                        &to_spec,
                    ],
                )
                .allow_failure(),
            )
            .await?;
        let mut lines = done.stdout.trim_end().split('\n');
        let from_commit = lines.next().and_then(|l| l.split(' ').next());
        let start: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
        Ok(
            if done.exit_code == 0 && start.get(2).copied() == from_commit {
                start[0].to_owned()
            } else {
                from.to_owned()
            },
        )
    }

    /// A patch or `--numstat -z` output between two checkpoints.
    pub async fn diff_checkpoints(&self, diff: &CheckpointDiff) -> Result<String> {
        if diff.file_paths.as_ref().is_some_and(Vec::is_empty) {
            return Ok(String::new());
        }
        let cwd = diff.cwd.as_path();
        let exclusions = excluded(&diff.exclude_paths);
        let mut from = match &diff.range {
            Some(range) => range.from.clone(),
            None => {
                self.resolve_turn_start(cwd, &diff.from_ref, &diff.to_ref)
                    .await?
            }
        };
        if diff.fallback_from_to_head
            && diff.range.is_none()
            && self
                .resolve_checkpoint_commit(cwd, &diff.from_ref)
                .await?
                .is_none()
        {
            from = self.resolve_head_commit(cwd).await?.ok_or_else(|| {
                Error::exit(
                    DIFF,
                    "git diff",
                    cwd,
                    1,
                    "Checkpoint ref is unavailable for diff operation.",
                )
            })?;
        }
        let numstat = diff.format == DiffFormat::Numstat;
        let format: &[&str] = if numstat {
            &["--numstat", "-z"]
        } else {
            &["--patch"]
        };
        let to = diff
            .range
            .as_ref()
            .map_or(diff.to_ref.as_str(), |range| &range.to);
        let mut command = args([
            &[
                "-c",
                "diff.relative=false",
                "-c",
                "diff.suppressBlankEmpty=false",
                "diff",
            ],
            format,
            &[
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--submodule=short",
            ],
            &PATCH_PREFIX_ARGS,
        ]);
        if diff.ignore_whitespace {
            command.push("--ignore-all-space".into());
        }
        command.extend([
            format!("{from}^{{commit}}").into(),
            format!("{to}^{{commit}}").into(),
        ]);
        // Paths are repository-relative, while cwd can be a subdirectory.
        if let Some(files) = &diff.file_paths {
            command.push("--".into());
            command.extend(files.iter().map(|f| format!(":(top,literal){f}").into()));
            command.extend(exclusions.iter().map(OsString::from));
        } else if !exclusions.is_empty() {
            command.extend(["--".into(), ":(top)".into()]);
            command.extend(exclusions.iter().map(OsString::from));
        }
        let mut invoke = Invoke::new(DIFF, cwd, command).allow_failure().max_output(
            diff.max_output_bytes
                .unwrap_or(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES),
        );
        if numstat {
            invoke = invoke.fail_over_limit();
        }
        let done = self.vcs.run(invoke).await?;
        if done.exit_code != 0 {
            return Err(Error::exit(
                DIFF,
                "git diff",
                cwd,
                done.exit_code,
                non_empty_or(
                    done.stderr.trim(),
                    "Checkpoint ref is unavailable for diff operation.",
                ),
            ));
        }
        Ok(done.stdout)
    }
}

/// See [`RestoredFiles::exposed`].
#[derive(Default)]
struct Exposed {
    files: Vec<PathBuf>,
    /// Of git commands that have to leave them.
    env: Env,
    _index: Scratch,
}
