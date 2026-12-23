//! Staging the work tree into a scratch index and committing it.

use super::prepared;
use super::*;
use std::pin::pin;
use tokio::sync::Notify;

const GITLINK: &str = "160000";

/// A path of a commit that an index lacks or has as something else.
struct Missing {
    mode: String,
    oid: String,
    /// Relative to the folder.
    name: String,
    is_gone: bool,
}

/// What a restore of `missing` removes to make room: a folder in the place of the
/// file, or something else in the place of a folder above it.
fn in_the_way(cwd: &Path, missing: &Missing) -> Option<String> {
    let name = missing.name.as_str();
    let ends = name.match_indices('/').map(|(at, _)| at);
    for end in ends.chain([name.len()]) {
        let kind = std::fs::symlink_metadata(cwd.join(&name[..end])).ok()?;
        // A submodule goes into the folder that is there.
        let has_room = if end == name.len() && missing.mode != GITLINK {
            !kind.is_dir()
        } else {
            kind.is_dir()
        };
        if !has_room {
            return Some(name[..end].to_owned());
        }
    }
    None
}

impl GitDriver {
    pub(super) async fn capture_config(&self, cwd: &Path) -> Result<Done> {
        self.vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    [
                        "config",
                        "--null",
                        "--get-regexp",
                        r"^(core\.(sparsecheckout|autocrlf|eol|filemode|symlinks|ignorecase|precomposeunicode|checkstat|trustctime|ignorestat|attributesfile|checkroundtripencoding)|filter\..*)$",
                    ],
                )
                .allow_failure(),
            )
            .await
    }

    /// The top of a work tree is never ignored.
    async fn is_workspace_ignored(&self, cwd: &Path, prefix: &str) -> Result<bool> {
        let Some(name) = prefix.strip_suffix('/').and_then(|p| p.rsplit('/').next()) else {
            return Ok(false);
        };
        let kept = self
            .filter_ignored_paths(cwd, &[format!("../{name}")])
            .await?;
        Ok(kept.is_empty())
    }

    /// Snapshots `cwd` as `capture.checkpoint_ref`. Returns the range from the
    /// previous checkpoint, or `None` when there is none to compare with.
    pub fn capture_checkpoint<'a>(&'a self, capture: &'a Capture) -> CaptureFuture<'a> {
        Box::pin(async move { self.capture_or_tell(capture, &mut None).await })
    }

    /// [`Self::capture_checkpoint`]. When `git add` ran out of time, `slow` is what
    /// [`Self::prepare_objects`] goes on with.
    pub async fn capture_or_tell(
        &self,
        capture: &Capture,
        slow: &mut Option<SlowStaging>,
    ) -> Result<Option<CheckpointRange>> {
        let own = self.capture_alone(capture, None, slow).await?;
        self.capture_submodules(capture, own.top_level.as_deref())
            .await?;
        Ok(own.range)
    }

    /// Stages the folder once more, with minutes instead of seconds, and keeps only
    /// the objects: the next capture finds them and is done in time. Files can
    /// change meanwhile, so this writes no tree, no index and no ref.
    pub async fn prepare_objects(&self, slow: &SlowStaging) -> Result<()> {
        let capture = &slow.capture;
        let cwd = capture.cwd.as_path();
        let exclusions = self.exclusions(capture).await?;
        let repo = self.capture_repository(cwd).await?;
        if repo.common_dir != slow.common_dir {
            return Ok(());
        }
        let (config, workspace_ignored) = tokio::join!(
            self.capture_config(cwd),
            self.is_workspace_ignored(cwd, &repo.prefix),
        );
        let config = config?.stdout;
        let store = self.private_store(cwd, &repo).await?;
        let staging = Staging {
            workspace_ignored: workspace_ignored?,
            limit: PREPARATION_TIMEOUT,
            recovery_limit: PREPARATION_TIMEOUT,
            ..self.staging(cwd, &config, &store).await?
        };
        self.fill_index(&staging, &repo, &store, capture).await?;
        self.stage_with_recovery(&staging, &exclusions).await?;
        // Not those of LFS: its filter runs again in the next capture.
        store.publish(cwd).await
    }

    /// Snapshots `cwd` as `checkpoint_ref` before a restore of `target`, with the
    /// files that only `target` has and git ignores by now. Fails when git cannot
    /// read a file: the restore would delete it. Returns `cwd` and the submodules
    /// that were saved with it: also those that only `target` has, as after a turn
    /// that deleted `.gitmodules`. `exclude_paths` as in [`Restore`].
    pub fn save_files<'a>(
        &'a self,
        cwd: &'a Path,
        checkpoint_ref: &'a str,
        target: &'a str,
        exclude_paths: &'a [String],
    ) -> Saved<'a> {
        Box::pin(async move {
            let capture = Capture {
                cwd: cwd.to_owned(),
                checkpoint_ref: checkpoint_ref.to_owned(),
                exclude_paths: exclude_paths.to_vec(),
                ..Capture::default()
            };
            let commit = self.resolve_checkpoint_commit(cwd, target).await?;
            let before = BeforeRestore { target: commit };
            let own = self
                .capture_alone(&capture, Some(&before), &mut None)
                .await?;
            let mut submodules = { self.present_submodules(cwd, own.top_level.as_deref()) }.await?;
            if let Some(commit) = &before.target {
                let restored = self.checked_out_gitlinks(cwd, commit).await;
                submodules.extend(restored.or_else(ignore_unless_cancelled)?);
            }
            submodules.sort();
            submodules.dedup();
            let mut saved = vec![SavedFolder {
                cwd: cwd.to_owned(),
                ignored: own.ignored,
            }];
            for submodule in submodules {
                let saving = self.save_files(&submodule, checkpoint_ref, target, &[]);
                match saving.await {
                    Ok(inner) => saved.extend(inner),
                    Err(error) => {
                        tracing::warn!(
                            cwd = %submodule.display(),
                            error = &error as &dyn std::error::Error,
                            "the files of a submodule could not be saved"
                        );
                        self.not_captured(&submodule, checkpoint_ref, error).await?;
                    }
                }
            }
            Ok(saved)
        })
    }

    /// The folders that others snapshot. git add rejects a pathspec naming an
    /// ignored one.
    async fn exclusions(&self, capture: &Capture) -> Result<Vec<String>> {
        if capture.exclude_paths.is_empty() {
            return Ok(Vec::new());
        }
        let kept = self.filter_ignored_paths(&capture.cwd, &capture.exclude_paths);
        Ok(excluded(&kept.await?))
    }

    /// Where a capture writes until all of it is there.
    async fn private_store(&self, cwd: &Path, repo: &Repo) -> Result<Store> {
        let id = self.ids.v4();
        let index = repo.common_dir.join(format!("t3-checkpoint-index-{id}"));
        let shared = repo.common_dir.join("objects");
        let private = shared.join(format!("tmp_objdir-t3-checkpoint-{id}"));
        let mut scratch = Scratch {
            files: vec![index.clone(), index.with_added_extension("lock")],
            directory: None,
        };
        create_private_directory(&private)
            .await
            .map_err(|source| storage(cwd, "isolate", source))?;
        scratch.directory = Some(private.clone());
        Ok(Store {
            id,
            index,
            shared,
            // git-lfs copies files into its storage while hashing them.
            private_lfs: private.join("lfs"),
            private,
            scratch,
        })
    }

    /// For a checkpoint of a folder that git does not ignore.
    async fn staging<'a>(
        &self,
        cwd: &'a Path,
        config: &'a str,
        store: &Store,
    ) -> Result<Staging<'a>> {
        let mut env = Env::new();
        env.insert("GIT_INDEX_FILE".into(), store.index.clone().into());
        env.insert("GIT_OBJECT_DIRECTORY".into(), store.private.clone().into());
        // A filter must not publish refs that depend on a disposable store.
        env.insert("GIT_QUARANTINE_PATH".into(), store.private.clone().into());
        let quoted = patch_path::quote(&store.shared.to_string_lossy());
        let alternates = if quoted.starts_with('"') {
            quoted
        } else {
            format!("\"{quoted}\"")
        };
        env.insert("GIT_ALTERNATE_OBJECT_DIRECTORIES".into(), alternates.into());
        for (key, value) in IDENTITY {
            env.insert(key.into(), value.into());
        }
        let lfs = [("lfs.storage", store.private_lfs.clone().into_os_string())];
        for (key, value) in git_config_entries(&self.vcs.settings.env, &lfs) {
            env.insert(key.into(), value);
        }

        let mut sparse = config_enabled(config, "core.sparsecheckout");
        if sparse {
            let help = self
                .vcs
                .run(Invoke::new(CAPTURE, cwd, ["add", "-h"]).allow_failure())
                .await?;
            let text = help.stdout + &help.stderr;
            sparse = text.contains("--sparse") || text.contains("--[no-]sparse");
        }
        Ok(Staging {
            cwd,
            config,
            env,
            index: store.index.clone(),
            sparse,
            workspace_ignored: false,
            whole: false,
            limit: DEFAULT_TIMEOUT,
            recovery_limit: RECOVERY_TIMEOUT,
        })
    }

    /// Everything that `git add` starts from.
    async fn fill_index(
        &self,
        staging: &Staging<'_>,
        repo: &Repo,
        store: &Store,
        capture: &Capture,
    ) -> Result<()> {
        if repo.head_exists {
            self.prepare_index(staging, repo, &store.scratch).await?;
        }
        let ignore_case = config_enabled(staging.config, "core.ignorecase");
        self.seed_staged_additions(staging, &capture.exclude_paths, ignore_case)
            .await
    }

    /// Without the submodules.
    pub(super) async fn capture_alone(
        &self,
        capture: &Capture,
        before: Option<&BeforeRestore>,
        slow: &mut Option<SlowStaging>,
    ) -> Result<Alone> {
        let cwd = capture.cwd.as_path();
        let exclusions = self.exclusions(capture).await?;
        let repo = self.capture_repository(cwd).await?;
        let moves = async {
            match repo.head {
                Some(_) => self.head_moves(cwd).await,
                None => Vec::new(),
            }
        };
        let (moves, config, workspace_ignored) = tokio::join!(
            moves,
            self.capture_config(cwd),
            self.is_workspace_ignored(cwd, &repo.prefix),
        );
        let (config, workspace_ignored) = (config?, workspace_ignored?);

        let store = self.private_store(cwd, &repo).await?;
        let staging = Staging {
            workspace_ignored,
            whole: before.is_some(),
            ..self.staging(cwd, &config.stdout, &store).await?
        };
        self.fill_index(&staging, &repo, &store, capture).await?;
        if let Some(target) = before.and_then(|before| before.target.as_deref()) {
            self.seed_target(&staging, target).await?;
        }
        if workspace_ignored {
            let tracked = self
                .vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        cwd,
                        args([&INDEX_CONFIG, &["ls-files", "--cached", "-z", "--", "."]]),
                    )
                    .env(&staging.env)
                    .max_output(1),
                )
                .await?;
            if tracked.stdout.is_empty() {
                return Err(Error::Unsupported {
                    operation: CAPTURE,
                    detail: "The workspace directory is ignored by its Git repository.".to_owned(),
                });
            }
        }

        let all_moves: Vec<&HeadMove> = moves.iter().collect();
        let mark = mark_of(&all_moves, repo.head.as_deref());
        if let Err(error) = self.stage_with_recovery(&staging, &exclusions).await {
            if matches!(error, Error::Timeout { .. }) {
                *slow = Some(SlowStaging {
                    capture: capture.clone(),
                    common_dir: repo.common_dir,
                });
            }
            return Err(error);
        }
        let ignored = match before {
            Some(before) => {
                if let Some(target) = &before.target {
                    self.check_room(&staging, target, &exclusions).await?;
                }
                self.ignored(&staging).await?
            }
            None => HashSet::new(),
        };

        let tree = self
            .vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([&INDEX_CONFIG, DURABLE_WRITE, &["write-tree"]]),
                )
                .env(&staging.env),
            )
            .await?
            .stdout
            .trim()
            .to_owned();
        if tree.is_empty() {
            return Err(Error::exit(
                CAPTURE,
                "git write-tree",
                cwd,
                0,
                "git write-tree returned an empty tree oid.",
            ));
        }

        let previous = self.previous_checkpoint(capture).await?;
        let turn_start = match (&mark, &previous) {
            (Some(_), Some(previous)) => self
                .turn_start(&staging, &capture.checkpoint_ref, previous, &moves)
                .await
                .or_else(ignore_unless_cancelled)?,
            _ => None,
        };

        let parent_head = if !repo.head_exists || repo.head.is_some() {
            repo.head.clone().unwrap_or_default()
        } else if previous.is_none() {
            String::new()
        } else {
            self.resolve_head_commit(cwd).await?.unwrap_or_default()
        };
        // HEAD is the first parent, so list_authored_paths sees how it moved.
        let mut commit_args = args([DURABLE_WRITE, &["commit-tree", &tree]]);
        if repo.head_exists {
            let parent = if parent_head.is_empty() {
                "HEAD"
            } else {
                &parent_head
            };
            commit_args.extend(["-p".into(), parent.into()]);
        }
        if let Some(start) = &turn_start {
            commit_args.extend(["-p".into(), start.commit.clone().into()]);
        }
        let message = checkpoint_message(&capture.checkpoint_ref, mark.as_deref());
        commit_args.extend(["-m".into(), message.into()]);
        let commit = self
            .vcs
            .run(Invoke::new(CAPTURE, cwd, commit_args).env(&staging.env))
            .await?
            .stdout
            .trim()
            .to_owned();
        if commit.is_empty() {
            return Err(Error::exit(
                CAPTURE,
                "git commit-tree",
                cwd,
                0,
                "git commit-tree returned an empty commit oid.",
            ));
        }

        self.publish_lfs_objects(cwd, &repo.common_dir, &store.private_lfs, &store.id)
            .await?;
        store.publish(cwd).await?;
        let update = args([
            DURABLE_WRITE,
            &["update-ref", &capture.checkpoint_ref, &commit],
        ]);
        self.git(CAPTURE, cwd, update).await?;
        drop(store);

        let range = previous.map(|previous| {
            let start_tree = turn_start.as_ref().map(|s| s.tree.as_str());
            CheckpointRange {
                unchanged: tree == start_tree.unwrap_or(&previous.tree),
                from: turn_start
                    .as_ref()
                    .map_or(previous.commit.clone(), |s| s.commit.clone()),
                to: commit.clone(),
                from_captured_at: previous.captured_at.clone(),
                start_head: turn_start
                    .as_ref()
                    .map_or(previous.head.clone(), |s| s.landed_on.clone()),
                end_head: parent_head.clone(),
            }
        });
        Ok(Alone {
            range,
            top_level: repo.top_level,
            ignored,
        })
    }

    /// What `target` has and the index lacks or has as something else.
    async fn missing_of(
        &self,
        staging: &Staging<'_>,
        target: &str,
        exclusions: &[String],
    ) -> Result<Vec<Missing>> {
        let diff = [
            "diff-index",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--diff-filter=DT",
            "--relative",
            "-z",
            target,
            "--",
            ".",
        ];
        let mut command = args([&INDEX_CONFIG, &diff]);
        command.extend(exclusions.iter().map(OsString::from));
        let missing = Invoke::new(CAPTURE, staging.cwd, command).env(&staging.env);
        let missing = self.vcs.run(missing.max_output(usize::MAX)).await?;
        // `:oldmode newmode oldoid newoid status` and the path, by turns.
        let records = split_nul(&missing.stdout, false);
        let missing = records
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|[head, name]| {
                let fields: Vec<_> = head.trim_start_matches(':').split(' ').collect();
                let [mode, _, oid, _, status] = fields[..] else {
                    return None;
                };
                Some(Missing {
                    mode: mode.to_owned(),
                    oid: oid.to_owned(),
                    name: name.clone(),
                    is_gone: status == "D",
                })
            });
        Ok(missing.collect())
    }

    /// Adds the files of `target` that are there and that the index lacks. Git
    /// can ignore them by now, and `add` stages only tracked ones of those.
    async fn seed_target(&self, staging: &Staging<'_>, target: &str) -> Result<()> {
        let missing = self.missing_of(staging, target, &[]).await?;
        let mut names = Vec::new();
        for Missing {
            mode, oid, name, ..
        } in missing.into_iter().filter(|it| it.is_gone)
        {
            // In place of a folder it would drop what the index has below it.
            let there = tokio::fs::symlink_metadata(staging.cwd.join(&name)).await;
            if mode != GITLINK && there.is_ok_and(|there| !there.is_dir()) {
                names.push(format!("{mode} {oid}\t{name}"));
            }
        }
        if names.is_empty() {
            return Ok(());
        }
        let prefix = self.prefix(CAPTURE, staging.cwd).await?;
        let input: String = { names.iter() }
            .map(|name| name.replacen('\t', &format!("\t{prefix}"), 1) + "\0")
            .collect();
        self.index_info(CAPTURE, staging.cwd, &staging.env, input.as_bytes())
            .await
    }

    /// Fails when something that the snapshot lacks is where `target` has a file,
    /// or a file where it has a folder. Git removes it to make room, also what it
    /// ignores and whole repositories, and nothing could bring it back.
    async fn check_room(
        &self,
        staging: &Staging<'_>,
        target: &str,
        exclusions: &[String],
    ) -> Result<()> {
        let missing = self.missing_of(staging, target, exclusions).await?;
        let cwd = staging.cwd.to_owned();
        let places = blocking(move || {
            let places = missing.iter().filter_map(|it| in_the_way(&cwd, it));
            Ok(places.collect::<BTreeSet<_>>())
        });
        let places = places
            .await
            .map_err(|source| storage(staging.cwd, "look at", source))?;
        let places: Vec<_> = places.into_iter().collect();
        for places in places.chunks(500) {
            let of_places = |options: &[&str]| {
                let mut command = args([&INDEX_CONFIG, &["ls-files", "-z"], options, &["--"]]);
                command.extend(places.iter().map(|it| format!(":(literal){it}").into()));
                command
            };
            let list = async |options: &[&str]| {
                self.names(CAPTURE, staging.cwd, of_places(options), &staging.env)
                    .await
            };
            let unsaved = list(&["--others"]).await?.into_iter().next();
            // The snapshot has only the commit of a repository.
            let repository = |entry: Vec<u8>| {
                let name = entry.strip_prefix(b"160000 ")?;
                let name = name.splitn(2, |byte| *byte == b'\t').last();
                name.map(<[u8]>::to_vec)
            };
            let unsaved = match unsaved {
                Some(name) => Some(name),
                None => { list(&["--stage"]).await?.into_iter() }.find_map(repository),
            };
            if let Some(name) = unsaved {
                let name = String::from_utf8_lossy(&name);
                let detail = format!(
                    "{} is in the way of what the checkpoint has there, and git does not track it. Move it to another place first",
                    name.trim_end_matches('/')
                );
                return Err(Error::exit(CAPTURE, "git ls-files", staging.cwd, 1, detail));
            }
        }
        Ok(())
    }

    pub(super) async fn prefix(&self, operation: &'static str, cwd: &Path) -> Result<String> {
        let prefix = args([&["rev-parse", "--show-prefix"]]);
        let prefix = self.git(operation, cwd, prefix).await?;
        Ok(strip_newline(&prefix.stdout).to_owned())
    }

    /// Adds `mode oid\tpath` records to the scratch index of `env`.
    pub(super) async fn index_info(
        &self,
        operation: &'static str,
        cwd: &Path,
        env: &Env,
        records: &[u8],
    ) -> Result<()> {
        let full: &[&str] = &["-c", "index.sparse=false"];
        let update = args([&INDEX_CONFIG, full, &["update-index", "-z", "--index-info"]]);
        let update = Invoke::new(operation, cwd, update);
        self.vcs.run(update.env(env).stdin(records)).await?;
        Ok(())
    }

    /// What git ignores in the folder and the index lacks.
    async fn ignored(&self, staging: &Staging<'_>) -> Result<HashSet<Vec<u8>>> {
        let listing = [
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
            "--",
            ".",
        ];
        let listing = args([&INDEX_CONFIG, &listing]);
        let names = { self.names(CAPTURE, staging.cwd, listing, &staging.env) }.await?;
        Ok(names.into_iter().collect())
    }

    /// The NUL-separated output of a command, as bytes.
    pub(super) async fn names(
        &self,
        operation: &'static str,
        cwd: &Path,
        command: Vec<OsString>,
        env: &Env,
    ) -> Result<Vec<Vec<u8>>> {
        let mut names = Vec::new();
        let mut records = Records::default();
        let mut record = |record: &[u8]| names.push(record.to_owned());
        let mut sink = |chunk: &[u8]| records.push(chunk, &mut record);
        let listing = Invoke::new(operation, cwd, command).env(env);
        self.vcs
            .run(listing.max_output(1).on_stdout(&mut sink))
            .await?;
        Ok(names)
    }

    /// Fills the scratch index from the user's, keeping its stat cache, or
    /// from HEAD.
    async fn prepare_index(
        &self,
        staging: &Staging<'_>,
        repo: &Repo,
        scratch: &Scratch,
    ) -> Result<()> {
        let reused = self
            .reuse_user_index(staging, repo)
            .await
            .or_else(|error| {
                if error.is_cancelled() {
                    Err(error)
                } else {
                    Ok(false)
                }
            })?;
        if reused {
            return Ok(());
        }
        let cwd = staging.cwd;
        if staging.sparse {
            let cone = self
                .vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        cwd,
                        ["config", "--bool", "core.sparseCheckoutCone"],
                    )
                    .allow_failure(),
                )
                .await?;
            // Rebuilding a non-cone index loses exclusions.
            if cone.stdout.trim() != "true" {
                return Err(Error::exit(
                    CAPTURE,
                    "git read-tree",
                    cwd,
                    1,
                    "Cannot rebuild a checkpoint index for non-cone sparse checkout.",
                ));
            }
        }
        scratch.remove_files();
        let read: &[&str] = if staging.sparse {
            &["-c", "index.sparse=true", "read-tree", "--reset", "HEAD"]
        } else {
            &["read-tree", "HEAD"]
        };
        self.vcs
            .run(Invoke::new(CAPTURE, cwd, args([&INDEX_CONFIG, read])).env(&staging.env))
            .await?;
        Ok(())
    }

    /// `false` when the user's index cannot be used.
    async fn reuse_user_index(&self, staging: &Staging<'_>, repo: &Repo) -> Result<bool> {
        let cwd = staging.cwd;
        let user_index = match &repo.index_path {
            Some(path) => path.clone(),
            None => {
                let done = self
                    .git(
                        CAPTURE,
                        cwd,
                        args([&["rev-parse", "--path-format=absolute", "--git-path", "index"]]),
                    )
                    .await?;
                PathBuf::from(done.stdout.trim())
            }
        };
        let Ok(millis) = modified_millis(&user_index).await else {
            return Ok(false);
        };
        // Below the source's time, preserving git's racy-clean check.
        let index_time = (millis - 1).div_euclid(1000);
        if index_time <= 0 {
            return Ok(false);
        }
        if !staging.sparse
            && !staging.workspace_ignored
            && repo.top_level.is_some()
            && let Some(head) = &repo.head
        {
            let source = prepared::Source {
                cwd,
                index_path: &user_index,
                head,
                config: staging.config,
                index_time,
            };
            if self.take_prepared(source, &staging.index).await {
                // `checkpoint.prepared` of upstream's span.
                tracing::debug!(cwd = %cwd.display(), "checkpoint.prepared");
                return Ok(true);
            }
        }
        if tokio::fs::copy(&user_index, &staging.index).await.is_err() {
            return Ok(false);
        }
        self.vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([&INDEX_CONFIG, &["read-tree", "--reset", "HEAD"]]),
                )
                .env(&staging.env),
            )
            .await?;
        if set_times(&staging.index, index_time).await.is_err() {
            return Ok(false);
        }

        // Flagged entries hide edits from add -A: re-add them with no stat cache.
        let sparse = staging.sparse;
        let mut fallback = false;
        let mut flagged_bytes = 0;
        let mut flagged = Vec::new();
        let mut skipped = Vec::new();
        let mut records = Records::default();
        let mut record = |record: &[u8]| {
            let Some(&tag) = record.first() else { return };
            if tag == b's' && sparse {
                // index-info cannot keep skip-worktree and drop the other bit.
                fallback = true;
            }
            if fallback || !is_flagged_tag(tag) {
                return;
            }
            let is_skip = tag == b'S' && sparse;
            if !is_skip {
                flagged_bytes += record.len();
                fallback = flagged_bytes > FLAGGED_INDEX_ENTRIES_MAX_BYTES;
            }
            // Sparse directory entries stay collapsed.
            if is_skip && record.last() == Some(&b'/') {
                return;
            }
            // Drop the tag, leaving index-info's `mode oid stage\tpath`.
            match std::str::from_utf8(record.get(2..).unwrap_or_default()) {
                Ok(entry) if is_skip => skipped.push(entry.to_owned()),
                Ok(entry) => flagged.push(entry.to_owned()),
                Err(_) => fallback = true,
            }
        };
        let mut sink = |chunk: &[u8]| records.push(chunk, &mut record);
        self.vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([
                        &INDEX_CONFIG,
                        &["ls-files", "--full-name", "--sparse", "--stage", "-v", "-z"],
                    ]),
                )
                .env(&staging.env)
                .max_output(4_096)
                .on_stdout(&mut sink),
            )
            .await?;
        if fallback {
            return Ok(false);
        }
        if !skipped.is_empty() {
            let paths: Vec<String> = skipped
                .iter()
                .map(|entry| {
                    entry
                        .split_once('\t')
                        .map_or(entry.as_str(), |(_, path)| path)
                        .to_owned()
                })
                .collect();
            let selected = self
                .sparse_selected(CAPTURE, cwd, &paths, &INDEX_CONFIG, &staging.env)
                .await?;
            flagged.extend(
                skipped
                    .into_iter()
                    .zip(&paths)
                    .filter(|(_, path)| selected.contains(*path))
                    .map(|(entry, _)| entry),
            );
        }
        if !flagged.is_empty() {
            // Flagged gitlinks keep the fresh-index behaviour.
            if flagged.iter().any(|entry| entry.starts_with("160000 ")) {
                return Ok(false);
            }
            let input = flagged.join("\0") + "\0";
            self.vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        cwd,
                        args([&INDEX_CONFIG, &["update-index", "-z", "--index-info"]]),
                    )
                    .env(&staging.env)
                    .stdin(input.as_bytes()),
                )
                .await?;
            if set_times(&staging.index, index_time).await.is_err() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Which of `paths` the sparse-checkout rules select.
    pub(super) async fn sparse_selected(
        &self,
        operation: &'static str,
        cwd: &Path,
        paths: &[String],
        config: &[&str],
        env: &Env,
    ) -> Result<HashSet<String>> {
        let input = paths.join("\0") + "\0";
        let done = self
            .vcs
            .run(
                Invoke::new(
                    operation,
                    cwd,
                    args([config, &["sparse-checkout", "check-rules", "-z"]]),
                )
                .env(env)
                .stdin(input.as_bytes())
                // check-rules echoes a subset of its input.
                .max_output(input.len())
                .fail_over_limit(),
            )
            .await?;
        Ok(split_nul(&done.stdout, false).into_iter().collect())
    }

    /// Adds staged-only paths that HEAD omits and `add -A` would skip (a
    /// `git add -f` of an ignored file), which a restore would then delete.
    async fn seed_staged_additions(
        &self,
        staging: &Staging<'_>,
        exclude_paths: &[String],
        ignore_case: bool,
    ) -> Result<()> {
        let cwd = staging.cwd;
        let scope: Vec<String> = std::iter::once(".".to_owned())
            .chain(excluded(exclude_paths))
            .collect();
        let scope: Vec<&str> = scope.iter().map(String::as_str).collect();
        let ignored = if staging.workspace_ignored {
            None
        } else {
            // core.quotePath keeps the listing ASCII.
            let listing = self
                .vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        cwd,
                        args([
                            &[
                                "-c",
                                "core.quotePath=true",
                                "ls-files",
                                "--cached",
                                "--ignored",
                                "--exclude-standard",
                                "--full-name",
                                "--",
                            ],
                            &scope,
                        ]),
                    )
                    .var("GIT_OPTIONAL_LOCKS", "0")
                    .max_output(usize::MAX),
                )
                .await?;
            let paths: HashSet<String> = listing
                .stdout
                .split('\n')
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
            if paths.is_empty() {
                return Ok(());
            }
            Some(paths)
        };

        // Git's core.ignorecase folds ASCII letters only.
        let decode = |quoted: &str| -> Option<String> {
            if !quoted.starts_with('"') {
                return Some(quoted.to_owned());
            }
            Some(patch_path::unquote(quoted)).filter(|path| !path.contains('\u{fffd}'))
        };
        let ignored_folded: Option<HashSet<String>> =
            ignored.as_ref().filter(|_| ignore_case).map(|paths| {
                paths
                    .iter()
                    .filter_map(|quoted| decode(quoted))
                    .map(|path| path.to_ascii_lowercase())
                    .collect()
            });
        let filter = if ignore_case {
            "--diff-filter=AD"
        } else {
            "--diff-filter=A"
        };
        let diff = self
            .vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([
                        &[
                            "-c",
                            "core.quotePath=true",
                            "-c",
                            "diff.relative=false",
                            "diff",
                            "--cached",
                            "--raw",
                            "--no-abbrev",
                            "--no-renames",
                            "--ignore-submodules=none",
                            "--no-color",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--ita-visible-in-index",
                            filter,
                            "--",
                        ],
                        &scope,
                    ]),
                )
                .var("GIT_OPTIONAL_LOCKS", "0")
                .max_output(if ignored.is_none() {
                    WORKSPACE_FILES_MAX_OUTPUT_BYTES
                } else {
                    usize::MAX
                })
                .fail_over_limit(),
            )
            .await?;
        let mut additions = Vec::new();
        let mut deletions = Vec::new();
        for line in diff.stdout.split('\n') {
            // `:oldmode newmode oldoid newoid status\tpath`
            let Some((meta, quoted)) = line.strip_prefix(':').and_then(|l| l.split_once('\t'))
            else {
                continue;
            };
            let fields: Vec<&str> = meta.split(' ').collect();
            let [old_mode, new_mode, old_oid, new_oid, status] = fields[..] else {
                continue;
            };
            if status == "A" && old_mode == "000000" {
                if ignored.as_ref().is_some_and(|set| !set.contains(quoted)) {
                    continue;
                }
                additions.push((new_mode, new_oid, quoted, decode(quoted)));
            } else if ignore_case && status == "D" && new_mode == "000000" {
                let decoded = decode(quoted);
                if let Some(folded) = &ignored_folded
                    && decoded
                        .as_ref()
                        .is_none_or(|p| !folded.contains(&p.to_ascii_lowercase()))
                {
                    continue;
                }
                deletions.push((old_oid, quoted, decoded));
            }
        }
        if additions.is_empty() {
            return Ok(());
        }
        let seeded: HashSet<String> = additions
            .iter()
            .filter_map(|entry| entry.3.as_ref())
            .map(|path| path.to_ascii_lowercase())
            .collect();
        let mut updates = String::new();
        for (oid, quoted, decoded) in &deletions {
            if decoded
                .as_ref()
                .is_some_and(|p| seeded.contains(&p.to_ascii_lowercase()))
            {
                updates.push_str(&format!("0 {oid}\t{quoted}\n"));
            }
        }
        for (mode, oid, quoted, _) in &additions {
            updates.push_str(&format!("{mode} {oid}\t{quoted}\n"));
        }
        let index_time = modified_millis(&staging.index)
            .await
            .map_or(0, |millis| millis.div_euclid(1000));
        self.vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([
                        &INDEX_CONFIG,
                        &["-c", "index.sparse=false", "update-index", "--index-info"],
                    ]),
                )
                .env(&staging.env)
                .stdin(updates.as_bytes()),
            )
            .await?;
        if index_time > 0 {
            let _ = set_times(&staging.index, index_time).await;
        }
        Ok(())
    }

    async fn stage_files(
        &self,
        staging: &Staging<'_>,
        exclusions: &[String],
        ignore_errors: bool,
    ) -> Result<()> {
        let mut command = args([
            &INDEX_CONFIG,
            DURABLE_WRITE,
            // safecrlf=true would refuse LF files under CRLF conversion.
            &["-c", "core.safecrlf=false", "add"],
        ]);
        if ignore_errors {
            command.push("--ignore-errors".into());
        }
        if staging.sparse {
            command.push("--sparse".into());
        }
        // add -A rejects ignored directories even when they hold tracked files.
        command.push(if staging.workspace_ignored {
            "-u".into()
        } else {
            "-A".into()
        });
        command.extend(["--".into(), ".".into()]);
        command.extend(exclusions.iter().map(OsString::from));
        match self.within_limit(staging, command).await {
            // With --ignore-errors, exit 1 only reports the skipped files.
            Err(Error::Exit(error)) if ignore_errors && error.exit_code == 1 && !staging.whole => {
                Ok(())
            }
            other => other.map(drop),
        }
    }

    /// Runs a command for as long as `staging` may take, by the driver's clock.
    async fn within_limit(&self, staging: &Staging<'_>, command: Vec<OsString>) -> Result<Done> {
        let (cwd, limit) = (staging.cwd, staging.limit);
        // With `-C` and the folder.
        let argument_count = command.len() + 2;
        let stop = self.vcs.cancel.child_token();
        let git = self.with_cancel(stop.clone());
        let started = Notify::new();
        let mut on_spawn = || started.notify_one();
        let mut invoke = Invoke::new(CAPTURE, cwd, command).env(&staging.env);
        invoke.timeout = limit;
        invoke.on_spawn = Some(&mut on_spawn);
        let mut run = pin!(git.vcs.run(invoke));
        let is_over = async {
            started.notified().await;
            self.clock.sleep(limit).await;
        };
        tokio::select! {
            biased;
            done = run.as_mut() => return done,
            () = is_over => stop.cancel(),
        }
        match run.await {
            Err(Error::Cancelled) if !self.vcs.cancel.is_cancelled() => Err(Error::Timeout {
                at: Box::new(Invocation {
                    operation: CAPTURE,
                    command: "git".to_owned(),
                    cwd: cwd.to_owned(),
                    argument_count,
                }),
                timeout_ms: u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
            }),
            done => done,
        }
    }

    /// Stages everything, retrying without unborn embedded repositories, which
    /// git cannot add.
    async fn stage_with_recovery(
        &self,
        staging: &Staging<'_>,
        exclusions: &[String],
    ) -> Result<()> {
        let original = match self.stage_files(staging, exclusions, false).await {
            Err(error @ Error::Exit(_)) => error,
            other => return other,
        };
        let recovery = async {
            let untracked = self
                .vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        staging.cwd,
                        [
                            "ls-files",
                            "--others",
                            "--exclude-standard",
                            "-z",
                            "--",
                            ".",
                        ],
                    )
                    .env(&staging.env)
                    .max_output(WORKSPACE_FILES_MAX_OUTPUT_BYTES),
                )
                .await?;
            if untracked.stdout_truncated {
                return Ok(false);
            }
            let candidates: Vec<String> = split_nul(&untracked.stdout, false)
                .into_iter()
                .filter(|entry| entry.ends_with('/'))
                .collect();
            if candidates.len() > RECOVERY_MAX_CANDIDATES {
                return Ok(false);
            }
            let mut unborn = Vec::new();
            for entry in candidates {
                let nested = resolve_path(staging.cwd, &entry);
                if tokio::fs::try_exists(nested.join(".git"))
                    .await
                    .unwrap_or(false)
                    && !self.has_head_commit(&nested, &Env::new()).await?
                {
                    unborn.push(format!(":(exclude,literal){entry}"));
                }
            }
            let mut all = exclusions.to_vec();
            all.extend(unborn);
            self.stage_files(staging, &all, true).await?;
            Ok(true)
        };
        match tokio::time::timeout(staging.recovery_limit, recovery).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Err(error)) => Err(error),
            Ok(Ok(false)) | Err(_) => Err(original),
        }
    }

    async fn previous_checkpoint(&self, capture: &Capture) -> Result<Option<Previous>> {
        let Some(previous) = &capture.previous_checkpoint_ref else {
            return Ok(None);
        };
        // A turn start takes precedence over the last completion.
        let mut command = args([&[
            "-c",
            "log.showSignature=false",
            "log",
            "--no-walk=unsorted",
            "--ignore-missing",
            "--format=%H %T %ct %P%n%B%x00",
        ]]);
        if let Some(start) = &capture.turn_start_ref {
            command.push(format!("{start}^{{commit}}").into());
        }
        command.extend([format!("{previous}^{{commit}}").into(), "--".into()]);
        let done = self
            .vcs
            .run(Invoke::new(CAPTURE, &capture.cwd, command).allow_failure())
            .await;
        let done = match done {
            Ok(done) if done.exit_code == 0 => done,
            Err(error) if error.is_cancelled() => return Err(error),
            _ => return Ok(None),
        };
        let message = done.stdout.split('\0').next().unwrap_or_default();
        let header = message.split('\n').next().unwrap_or_default();
        let mut fields = header.split(' ');
        let mut field = || fields.next().unwrap_or_default().to_owned();
        let (commit, tree, captured_at, head) = (field(), field(), field(), field());
        Ok((!commit.is_empty() && !tree.is_empty()).then(|| Previous {
            commit,
            tree,
            captured_at,
            head,
            message: message.to_owned(),
        }))
    }

    /// The previous checkpoint with the branch switches since it applied, so
    /// files a switch rewrote do not count as the turn's.
    async fn turn_start(
        &self,
        staging: &Staging<'_>,
        checkpoint_ref: &str,
        previous: &Previous,
        moves: &[HeadMove],
    ) -> Result<Option<TurnStart>> {
        let Some((marked_at, marked_count)) = head_mark(&previous.message) else {
            return Ok(None);
        };
        let Some(oldest) = moves.iter().rposition(|m| m.at == marked_at) else {
            return Ok(None);
        };
        // A scan that ended inside the marked second cannot place the count.
        if oldest == HEAD_MOVES_SCAN_LIMIT - 1 {
            return Ok(None);
        }
        let Some(since) = (oldest + 1).checked_sub(marked_count) else {
            return Ok(None);
        };
        if moves.get(since).map(|m| m.to.as_str()) != Some(previous.head.as_str()) {
            return Ok(None);
        }
        let switches: Vec<(&str, &str)> = (0..since)
            .rev()
            .filter_map(|index| {
                let step = &moves[index];
                let from = moves[index + 1].to.as_str();
                (step.reason.starts_with("checkout: moving from ") && from != step.to)
                    .then_some((from, step.to.as_str()))
            })
            .collect();
        let Some(&(_, landed_on)) = switches.last() else {
            return Ok(None);
        };

        let cwd = staging.cwd;
        let full: &[&str] = &["-c", "index.sparse=false"];
        self.vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([&INDEX_CONFIG, full, &["read-tree", &previous.tree]]),
                )
                .env(&staging.env),
            )
            .await?;
        for (from, to) in &switches {
            let changes = self
                .vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        cwd,
                        [
                            "-c",
                            "core.quotePath=true",
                            "diff-tree",
                            "-r",
                            "--no-renames",
                            from,
                            to,
                        ],
                    )
                    .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES)
                    .fail_over_limit(),
                )
                .await?;
            // Each changed path takes the destination's version; mode 000000
            // drops it. A switch leaves a submodule's checkout where it was.
            let entries: String = changes
                .stdout
                .split('\n')
                .filter_map(|line| {
                    let (meta, path) = line.strip_prefix(':')?.split_once('\t')?;
                    let fields: Vec<&str> = meta.split(' ').collect();
                    let [old_mode, new_mode, _, oid, _] = fields[..] else {
                        return None;
                    };
                    (old_mode != "160000" && new_mode != "160000")
                        .then(|| format!("{new_mode} {oid}\t{path}\n"))
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            self.vcs
                .run(
                    Invoke::new(
                        CAPTURE,
                        cwd,
                        args([&INDEX_CONFIG, full, &["update-index", "--index-info"]]),
                    )
                    .env(&staging.env)
                    .stdin(entries.as_bytes()),
                )
                .await?;
        }
        let tree = self
            .vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([&INDEX_CONFIG, DURABLE_WRITE, &["write-tree"]]),
                )
                .env(&staging.env),
            )
            .await?
            .stdout
            .trim()
            .to_owned();
        if tree.is_empty() || tree == previous.tree {
            return Ok(None);
        }
        let message = format!("t3 checkpoint turn start ref={checkpoint_ref}");
        let date = format!("{} +0000", previous.captured_at);
        let commit = self
            .vcs
            .run(
                Invoke::new(
                    CAPTURE,
                    cwd,
                    args([
                        DURABLE_WRITE,
                        &[
                            "commit-tree",
                            &tree,
                            "-p",
                            landed_on,
                            "-p",
                            &previous.commit,
                            "-m",
                            &message,
                        ],
                    ]),
                )
                .env(&staging.env)
                // list_authored_paths reads newer commits as the turn's own.
                .var("GIT_COMMITTER_DATE", date),
            )
            .await?
            .stdout
            .trim()
            .to_owned();
        Ok((!commit.is_empty()).then(|| TurnStart {
            commit,
            tree,
            landed_on: landed_on.to_owned(),
        }))
    }

    async fn publish_lfs_objects(
        &self,
        cwd: &Path,
        common_dir: &Path,
        private_lfs: &Path,
        id: &str,
    ) -> Result<()> {
        let source = private_lfs.join("objects");
        let root = source.clone();
        let objects = blocking(move || lfs_objects(&root))
            .await
            .map_err(|error| storage(cwd, "publish", error))?;
        if objects.is_empty() {
            return Ok(());
        }
        let configured = self
            .vcs
            .run(
                Invoke::new(CAPTURE, cwd, ["config", "--null", "--get", "lfs.storage"])
                    .allow_failure(),
            )
            .await?;
        let configured = configured.stdout.split('\0').next().unwrap_or_default();
        let storage_dir = resolve_path(common_dir, non_empty_or(configured, "lfs").as_str());
        let id = id.to_owned();
        blocking(move || {
            for entry in objects {
                let from = source.join(&entry);
                let to = storage_dir.join("objects").join(&entry);
                if to.exists() {
                    continue;
                }
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if std::fs::rename(&from, &to).is_err() && !to.exists() {
                    // lfs.storage may be on another volume.
                    let partial = to.with_added_extension(&id);
                    let moved =
                        std::fs::copy(&from, &partial).and_then(|_| std::fs::rename(&partial, &to));
                    let _ = std::fs::remove_file(&partial);
                    moved?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| storage(cwd, "publish", error))
    }

    /// The tree records only each submodule's HEAD, so submodules keep their
    /// own ref. One that cannot be captured drops it, so restore leaves it.
    async fn capture_submodules(&self, capture: &Capture, top_level: Option<&Path>) -> Result<()> {
        for cwd in self.present_submodules(&capture.cwd, top_level).await? {
            let own = Capture {
                cwd: cwd.clone(),
                checkpoint_ref: capture.checkpoint_ref.clone(),
                ..Capture::default()
            };
            if let Err(error) = self.capture_checkpoint(&own).await {
                self.not_captured(&cwd, &capture.checkpoint_ref, error)
                    .await?;
            }
        }
        Ok(())
    }

    /// Drops the ref of a submodule that could not be captured.
    async fn not_captured(&self, cwd: &Path, checkpoint_ref: &str, error: Error) -> Result<()> {
        ignore_unless_cancelled::<()>(error)?;
        let refs = [checkpoint_ref.to_owned()];
        let dropped = self.delete_checkpoint_refs(cwd, &refs).await;
        dropped.or_else(ignore_unless_cancelled)
    }

    async fn present_submodules(
        &self,
        cwd: &Path,
        top_level: Option<&Path>,
    ) -> Result<Vec<PathBuf>> {
        if let Some(top) = top_level
            && !tokio::fs::try_exists(top.join(".gitmodules"))
                .await
                .unwrap_or(true)
        {
            return Ok(Vec::new());
        }
        let submodules = self.list_submodules(cwd).await;
        submodules.or_else(ignore_unless_cancelled)
    }

    /// The submodules of `commit` that are checked out, also if `.gitmodules` does
    /// not list them.
    pub(super) async fn checked_out_gitlinks(
        &self,
        cwd: &Path,
        commit: &str,
    ) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        let mut records = Records::default();
        let mut record = |record: &[u8]| {
            // `160000 commit <oid>\t<path>`
            if record.starts_with(b"160000 ")
                && let Ok(entry) = std::str::from_utf8(record)
                && let Some((_, path)) = entry.split_once('\t')
            {
                paths.push(resolve_path(cwd, path));
            }
        };
        let mut sink = |chunk: &[u8]| records.push(chunk, &mut record);
        self.vcs
            .run(
                Invoke::new(
                    "GitVcsDriver.checkpoints.listSubmodules",
                    cwd,
                    ["ls-tree", "-r", "-z", commit],
                )
                .max_output(4_096)
                .on_stdout(&mut sink),
            )
            .await?;
        let mut checked_out = Vec::new();
        for path in paths {
            if tokio::fs::try_exists(path.join(".git"))
                .await
                .unwrap_or(false)
            {
                checked_out.push(path);
            }
        }
        Ok(checked_out)
    }

    pub(super) async fn list_submodules(&self, cwd: &Path) -> Result<Vec<PathBuf>> {
        let done = self
            .git(
                "GitVcsDriver.checkpoints.listSubmodules",
                cwd,
                args([&[
                    "submodule",
                    "foreach",
                    "--quiet",
                    r#"printf "%s\0" "$displaypath""#,
                ]]),
            )
            .await?;
        // `../` marks submodules outside a nested workspace.
        Ok(done
            .stdout
            .split('\0')
            .filter(|entry| !entry.is_empty() && !entry.starts_with("../"))
            .map(|entry| resolve_path(cwd, entry))
            .collect())
    }

    pub(super) async fn has_gitlinks(&self, cwd: &Path) -> Result<bool> {
        let done = self
            .git(
                "GitVcsDriver.checkpoints.hasGitlinks",
                cwd,
                args([&["ls-files", "--format=%(objectmode)", "-z"]]),
            )
            .await;
        match done {
            Ok(done) => Ok(done.stdout_truncated || done.stdout.contains("160000\0")),
            Err(error) if error.is_cancelled() => Err(error),
            Err(_) => Ok(true),
        }
    }
}
