//! `getReviewDiffPreview`: the uncommitted changes and the branch against its
//! base, or one commit.

use std::collections::HashSet;
use std::path::Path;

use sha2::{Digest as _, Sha256};
use talia_contracts::{GitRefName, TrimmedNonEmptyString};
use talia_contracts_rpc::{
    ReviewDiffChangeType, ReviewDiffFileStat, ReviewDiffPreviewInput,
    ReviewDiffPreviewInputFileSourceKind as FileSource, ReviewDiffPreviewInputSourceKind,
    ReviewDiffPreviewResult, ReviewDiffPreviewResultCompletionMode as CompletionMode,
    ReviewDiffPreviewSource, ReviewDiffPreviewSourceKind,
};
use tokio::sync::Mutex;

use crate::core::{Exec, Ran};
use crate::diffs::collapse_binary_format_patches;
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;
use crate::status::parse::{Numstat, is_unborn_head, parse_numstat_records};

use super::fingerprint::{Fingerprints, Shown, Sides};
use super::untracked::Untracked;
use super::{
    FILE_MAX_OUTPUT_BYTES, Kept, METADATA_MAX_OUTPUT_BYTES, TRACKED_TTL_MS, TrackedDiff,
    change_type, commit_error, number,
};

const PATCH_MAX_OUTPUT_BYTES: usize = 120_000;

/// The diff every comparison runs, so no user setting changes its shape.
const DIFF_ARGS: [&str; 14] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "diff",
    "--find-renames",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

fn stat_files(parsed: &Numstat) -> Vec<ReviewDiffFileStat> {
    parsed
        .files
        .iter()
        .map(|file| ReviewDiffFileStat {
            path: file.path.clone(),
            previous_path: file.previous_path.clone(),
            change_type: file.status.as_deref().map(change_type),
            additions: number(file.additions),
            deletions: number(file.deletions),
            fingerprint: None,
        })
        .collect()
}

fn diff_hash(diff: &str, files: &[ReviewDiffFileStat]) -> String {
    let json = talia_json::to_string(&(diff, files)).unwrap_or_default();
    Sha256::digest(json.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The files a complete read has that the tracked read did not, when every
/// tracked one is in it unchanged.
fn appended(
    tracked: &[ReviewDiffFileStat],
    complete: &[ReviewDiffFileStat],
) -> Option<Vec<ReviewDiffFileStat>> {
    let key = |file: &ReviewDiffFileStat| talia_json::to_string(file).unwrap_or_default();
    let complete_keys: HashSet<String> = complete.iter().map(key).collect();
    let tracked_keys: HashSet<String> = tracked.iter().map(key).collect();
    if !tracked_keys.is_subset(&complete_keys) {
        return None;
    }
    let added: Vec<ReviewDiffFileStat> = complete
        .iter()
        .filter(|file| !tracked_keys.contains(&key(file)))
        .cloned()
        .collect();
    (added.len() + tracked.len() == complete.len()).then_some(added)
}

fn ref_name(value: &str) -> Option<GitRefName> {
    GitRefName::new(value).ok()
}

fn source_id(value: &str) -> Result<TrimmedNonEmptyString> {
    TrimmedNonEmptyString::new(value).map_err(|_| {
        Error::from(GitCommandError::new(
            "GitVcsDriver.getReviewDiffPreview",
            "git diff",
            Path::new(""),
            "Could not describe the diff.",
        ))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Patch,
    Metadata,
    /// The bounded patch without file statistics.
    Partial,
}

struct Review {
    base_ref: Option<String>,
    merge_base: Option<String>,
}

struct Stats {
    reference: String,
    files: Vec<ReviewDiffFileStat>,
    shown: Vec<Option<Shown>>,
}

/// What the commands of one request have in common.
struct Comparison<'a> {
    driver: &'a GitDriver,
    cwd: &'a Path,
    ignore_whitespace: bool,
    path_args: &'a [String],
    patch_args: &'static [&'static str],
    patch_limit: usize,
    single_file: bool,
    fingerprints: Mutex<Fingerprints>,
}

impl Comparison<'_> {
    fn args<'b>(&'b self, then: &[&'b str]) -> Vec<&'b str> {
        let mut args = DIFF_ARGS.to_vec();
        if self.ignore_whitespace {
            args.push("--ignore-all-space");
        }
        args.extend_from_slice(then);
        args
    }

    fn with_paths<'b>(&'b self, mut args: Vec<&'b str>) -> Vec<&'b str> {
        args.push("--");
        args.extend(self.path_args.iter().map(String::as_str));
        args
    }

    async fn numstat(&self, operation: &'static str, reference: &str, env: &Env) -> Result<Ran> {
        let args = self.args(&["--raw", "--no-abbrev", "--numstat", "-z", reference]);
        let exec = Exec::new(operation, self.cwd, self.with_paths(args))
            .env(env)
            .allow_failure()
            .max_output(METADATA_MAX_OUTPUT_BYTES);
        self.driver.run_git(exec).await
    }

    async fn stats(
        &self,
        context: &mut Fingerprints,
        reference: &str,
        env: &Env,
        probe_eol: bool,
    ) -> Result<Stats> {
        const OPERATION: &str = "GitVcsDriver.getReviewDiffPreview.stat";
        let mut reference = reference.to_owned();
        let mut ran = self.numstat(OPERATION, &reference, env).await?;
        if ran.exit_code != 0 && reference == "HEAD" && is_unborn_head(&ran.stderr) {
            reference = self.driver.review_empty_tree(self.cwd).await?;
            ran = self
                .numstat(
                    "GitVcsDriver.getReviewDiffPreview.unbornStat",
                    &reference,
                    env,
                )
                .await?;
        }
        if ran.exit_code != 0 {
            return Err(Error::from(GitCommandError {
                exit_code: Some(ran.exit_code),
                ..GitCommandError::new(
                    OPERATION,
                    "git diff --numstat",
                    self.cwd,
                    "Could not read complete diff statistics.",
                )
            }));
        }
        let parsed = parse_numstat_records(&ran.stdout);
        let sides = Sides {
            compares_worktree: true,
            probe_eol,
            env,
        };
        let (files, shown) = self
            .driver
            .attach_fingerprints(context, &parsed, stat_files(&parsed), sides)
            .await?;
        Ok(Stats {
            reference,
            files,
            shown,
        })
    }

    async fn patch(&self, reference: &str, env: &Env, allow_failure: bool) -> Result<Ran> {
        let mut args = self.args(self.patch_args);
        args.push(reference);
        let mut exec = Exec::new(
            "GitVcsDriver.getReviewDiffPreview.patch",
            self.cwd,
            self.with_paths(args),
        )
        .env(env)
        .max_output(self.patch_limit)
        .cut()
        .stop_at_limit();
        if allow_failure {
            exec = exec.allow_failure();
        }
        let mut ran = self.driver.run_git(exec).await?;
        ran.stdout = collapse_binary_format_patches(&ran.stdout);
        Ok(ran)
    }

    /// One side. `indexed` is the stat already made against the same ref.
    async fn tracked(
        &self,
        reference: Option<&str>,
        env: &Env,
        mode: Mode,
        indexed: Option<(&str, &Stats)>,
    ) -> Result<TrackedDiff> {
        let Some(reference) = reference else {
            return Ok(TrackedDiff {
                files: Some(Vec::new()),
                ..TrackedDiff::default()
            });
        };
        if mode == Mode::Partial {
            let mut ran = self.patch(reference, env, true).await?;
            if ran.exit_code != 0 && reference == "HEAD" && is_unborn_head(&ran.stderr) {
                let empty = self.driver.review_empty_tree(self.cwd).await?;
                ran = self.patch(&empty, env, true).await?;
            }
            if ran.exit_code != 0 {
                return Err(Error::from(GitCommandError {
                    exit_code: Some(ran.exit_code),
                    ..GitCommandError::new(
                        "GitVcsDriver.getReviewDiffPreview.patch",
                        "git diff --patch",
                        self.cwd,
                        "Could not read the diff.",
                    )
                }));
            }
            return Ok(TrackedDiff {
                stdout: ran.stdout,
                truncated: ran.stdout_truncated,
                files: Some(Vec::new()),
            });
        }
        let reused = indexed
            .filter(|(indexed_ref, _)| env.is_empty() && *indexed_ref == reference)
            .map(|(_, stats)| stats);
        let fresh;
        let stats = match reused {
            Some(stats) => stats,
            None => {
                let mut context = self.fingerprints.lock().await;
                fresh = self.stats(&mut context, reference, env, true).await?;
                &fresh
            }
        };
        if mode == Mode::Metadata || stats.files.is_empty() {
            return Ok(TrackedDiff {
                files: Some(stats.files.clone()),
                ..TrackedDiff::default()
            });
        }
        let patch = self.patch(&stats.reference, env, false).await?;
        let mut files = stats.files.clone();
        if self.single_file && files.iter().any(|file| file.fingerprint.is_some()) {
            let mut context = self.fingerprints.lock().await;
            context.forget();
            let after = self
                .stats(&mut context, &stats.reference, env, false)
                .await?;
            files = self
                .driver
                .confirm_fingerprints(
                    self.cwd,
                    files,
                    &stats.shown,
                    &patch.stdout,
                    env,
                    &after.files,
                )
                .await?;
        }
        Ok(TrackedDiff {
            stdout: patch.stdout,
            truncated: patch.stdout_truncated,
            files: Some(files),
        })
    }
}

impl GitDriver {
    pub async fn review_diff_preview(
        &self,
        input: &ReviewDiffPreviewInput,
    ) -> Result<ReviewDiffPreviewResult> {
        let cwd = Path::new(input.cwd.as_str());
        let file = input.file.as_ref();
        let path_args: Vec<String> = file
            .map(|file| {
                std::iter::once(&file.path)
                    .chain(file.previous_path.iter().filter(|path| !path.is_empty()))
                    .map(|path| format!(":(top,literal){path}"))
                    .collect()
            })
            .unwrap_or_default();
        let selected = file.map(|file| match file.source_kind {
            FileSource::WorkingTree => ReviewDiffPreviewSourceKind::WorkingTree,
            FileSource::BranchRange => ReviewDiffPreviewSourceKind::BranchRange,
            FileSource::Commit => ReviewDiffPreviewSourceKind::Commit,
        });
        let asked = input.source_kind.map(|kind| match kind {
            ReviewDiffPreviewInputSourceKind::WorkingTree => {
                ReviewDiffPreviewSourceKind::WorkingTree
            }
            ReviewDiffPreviewInputSourceKind::BranchRange => {
                ReviewDiffPreviewSourceKind::BranchRange
            }
        });
        if let (Some(asked), Some(selected)) = (asked, selected)
            && asked != selected
        {
            return Err(Error::from(GitCommandError::new(
                "GitVcsDriver.getReviewDiffPreview",
                "git diff",
                cwd,
                "Review source selectors must agree.",
            )));
        }
        let source_kind = selected.or(asked);
        let commit_sha = input.commit_sha.as_ref().and_then(Option::as_ref);
        let base_ref = input.base_ref.as_ref().and_then(Option::as_ref);
        let preview_merge_base = input
            .merge_base
            .as_deref()
            .filter(|_| file.is_some_and(|file| file.source_kind == FileSource::BranchRange));
        let of_commit =
            commit_sha.is_some() || selected == Some(ReviewDiffPreviewSourceKind::Commit);
        let needs_current_branch = !of_commit
            && source_kind != Some(ReviewDiffPreviewSourceKind::WorkingTree)
            && preview_merge_base.is_none();
        let reuses_tracked = file.is_none() && commit_sha.is_none();
        let tracked_only = input.tracked_only == Some(true);
        let metadata_only = input.metadata_only == Some(true);
        let key = talia_json::to_string(&(
            input.cwd.as_str(),
            base_ref.map(GitRefName::as_str),
            input.source_kind,
            input.ignore_whitespace == Some(true),
            metadata_only,
            input.include_file_fingerprints == Some(true),
        ))
        .unwrap_or_default();
        let kept = input
            .completion_token
            .as_deref()
            .filter(|_| reuses_tracked && !tracked_only)
            .and_then(|token| self.review.take(token))
            .filter(|kept| kept.key == key && self.clock.now_millis() <= kept.expires_at);
        let empty = |sources| ReviewDiffPreviewResult {
            cwd: input.cwd.clone(),
            generated_at: self.now(),
            sources,
            incomplete: None,
            completion_token: None,
            completion_mode: None,
        };
        let (worktree_root, current_branch) = match &kept {
            Some(kept) => (kept.worktree_root.clone(), kept.current_branch.clone()),
            None => {
                let repository = self.review_repository(cwd, needs_current_branch).await?;
                let Some(repository) = repository else {
                    return Ok(empty(Vec::new()));
                };
                (repository.worktree_root, repository.current_branch)
            }
        };
        let cwd = worktree_root.as_path();

        let comparison = Comparison {
            driver: self,
            cwd,
            ignore_whitespace: input.ignore_whitespace == Some(true),
            path_args: &path_args,
            patch_args: if file.is_some() && input.include_file_fingerprints == Some(true) {
                &["--patch", "--full-index"]
            } else {
                &["--patch"]
            },
            patch_limit: if file.is_some() {
                FILE_MAX_OUTPUT_BYTES
            } else {
                PATCH_MAX_OUTPUT_BYTES
            },
            single_file: file.is_some(),
            fingerprints: Mutex::new(Fingerprints::new(
                cwd,
                input.include_file_fingerprints == Some(true),
                file.is_some(),
            )),
        };

        if of_commit {
            let commit_only = file.is_none_or(|file| file.source_kind == FileSource::Commit);
            let (Some(sha), true) = (commit_sha, commit_only) else {
                return Err(commit_error(cwd, "Selected commit request is invalid.").into());
            };
            let source = self
                .review_commit_source(&comparison, sha, metadata_only && file.is_none())
                .await?;
            return Ok(empty(vec![source]));
        }

        let dirty_ref =
            (source_kind != Some(ReviewDiffPreviewSourceKind::BranchRange)).then_some("HEAD");
        let review = match &kept {
            Some(kept) => Review {
                base_ref: kept.against_base_ref.clone(),
                merge_base: kept.against_merge_base.clone(),
            },
            None if source_kind == Some(ReviewDiffPreviewSourceKind::WorkingTree) => Review {
                base_ref: base_ref.map(|name| name.as_str().to_owned()),
                merge_base: None,
            },
            None => match preview_merge_base {
                Some(merge_base) => Review {
                    base_ref: base_ref.map(|name| name.as_str().to_owned()),
                    merge_base: Some(merge_base.to_owned()),
                },
                None => {
                    let against = self
                        .review_merge_base(
                            cwd,
                            current_branch.as_deref(),
                            base_ref.map(GitRefName::as_str),
                        )
                        .await?;
                    Review {
                        base_ref: against.base_ref,
                        merge_base: Some(against.merge_base),
                    }
                }
            },
        };

        // A file the preview did not list as new is stat-ed against the real
        // index first: an indexed path is listed as anything but deleted.
        let indexed_ref = file
            .filter(|_| !tracked_only)
            .filter(|file| {
                file.change_type
                    .is_some_and(|change| change != ReviewDiffChangeType::New)
            })
            .and_then(|_| {
                dirty_ref
                    .map(str::to_owned)
                    .or_else(|| review.merge_base.clone())
            });
        let indexed_stats = match &indexed_ref {
            Some(reference) => {
                let mut context = comparison.fingerprints.lock().await;
                Some(
                    comparison
                        .stats(&mut context, reference, &Env::new(), true)
                        .await?,
                )
            }
            None => None,
        };
        let indexed = indexed_stats.as_ref().is_some_and(|stats| {
            stats.files.iter().any(|stat| {
                file.is_some_and(|file| file.path == stat.path)
                    && stat
                        .change_type
                        .is_some_and(|change| change != ReviewDiffChangeType::Deleted)
            })
        });

        let untracked = if tracked_only || indexed {
            Untracked::Ready {
                index: None,
                omitted: false,
            }
        } else {
            let only = file.map(|file| file.path.as_str());
            self.untracked_review_index(cwd, &path_args, only, &[])
                .await?
        };
        // Untracked files left out make the file list partial.
        let complete = matches!(untracked, Untracked::Ready { omitted: false, .. });
        let index = match &untracked {
            Untracked::Ready { index, .. } => index.as_ref(),
            Untracked::Unavailable(reason) => {
                tracing::debug!(%reason, "untracked files are not in the preview");
                None
            }
        };
        let env = index
            .map(super::untracked::TempIndex::env)
            .unwrap_or_default();

        let (dirty, base, unchanged) = match &kept {
            Some(kept) if complete && index.is_none() => {
                (kept.dirty.clone(), kept.base.clone(), true)
            }
            _ => {
                let mode = if !complete {
                    Mode::Partial
                } else if metadata_only && file.is_none() {
                    Mode::Metadata
                } else {
                    Mode::Patch
                };
                let indexed = indexed_ref.as_deref().zip(indexed_stats.as_ref());
                let merge_base = review.merge_base.as_deref();
                let (mut dirty, mut base) = if merge_base == dirty_ref {
                    let both = comparison.tracked(dirty_ref, &env, mode, indexed).await?;
                    (both.clone(), both)
                } else {
                    tokio::try_join!(
                        comparison.tracked(dirty_ref, &env, mode, indexed),
                        comparison.tracked(merge_base, &env, mode, indexed),
                    )?
                };
                if !complete {
                    for (side, reference) in [(&mut dirty, dirty_ref), (&mut base, merge_base)] {
                        if reference.is_some() {
                            side.files = None;
                            side.truncated = true;
                        }
                    }
                }
                (dirty, base, false)
            }
        };

        let completion_delta = input.completion_delta == Some(true);
        if unchanged && completion_delta {
            return Ok(ReviewDiffPreviewResult {
                completion_mode: Some(CompletionMode::Unchanged),
                ..empty(Vec::new())
            });
        }
        let completion_token =
            (tracked_only && reuses_tracked && dirty.files.is_some() && base.files.is_some()).then(
                || {
                    let token = self.ids.v4();
                    self.review.keep(
                        token.clone(),
                        Kept {
                            key,
                            expires_at: self.clock.now_millis() + TRACKED_TTL_MS,
                            worktree_root: worktree_root.clone(),
                            current_branch: current_branch.clone(),
                            against_base_ref: review.base_ref.clone(),
                            against_merge_base: review.merge_base.clone(),
                            dirty: dirty.clone(),
                            base: base.clone(),
                        },
                    );
                    token
                },
            );

        let deferred = |files: &Option<Vec<ReviewDiffFileStat>>| {
            (metadata_only && file.is_none() && files.is_some()).then_some(true)
        };
        let title = match review.base_ref.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => format!("Changes vs {name}"),
            None => "Changes".to_owned(),
        };
        let mut sources = vec![
            ReviewDiffPreviewSource {
                id: source_id("working-tree")?,
                kind: ReviewDiffPreviewSourceKind::WorkingTree,
                title: source_id("Uncommitted")?,
                commit_subject: None,
                base_ref: ref_name("HEAD"),
                head_ref: None,
                merge_base: None,
                diff_hash: source_id(&diff_hash(
                    &dirty.stdout,
                    dirty.files.as_deref().unwrap_or_default(),
                ))?,
                patches_deferred: deferred(&dirty.files),
                diff: dirty.stdout,
                truncated: dirty.truncated,
                files: dirty.files,
            },
            ReviewDiffPreviewSource {
                id: source_id("branch-range")?,
                kind: ReviewDiffPreviewSourceKind::BranchRange,
                title: source_id(&title)?,
                commit_subject: None,
                base_ref: review.base_ref.as_deref().and_then(ref_name),
                head_ref: ref_name(current_branch.as_deref().unwrap_or("HEAD")),
                merge_base: review.merge_base.clone(),
                diff_hash: source_id(&diff_hash(
                    &base.stdout,
                    base.files.as_deref().unwrap_or_default(),
                ))?,
                patches_deferred: deferred(&base.files),
                diff: base.stdout,
                truncated: base.truncated,
                files: base.files,
            },
        ];
        if let Some(asked) = asked {
            sources.retain(|source| source.kind == asked);
        }

        if let Some(kept) = &kept
            && completion_delta
            && metadata_only
            && file.is_none()
            && sources.iter().all(|source| source.files.is_some())
        {
            let delta: Option<Vec<ReviewDiffPreviewSource>> = sources
                .iter()
                .map(|source| {
                    let before = if source.kind == ReviewDiffPreviewSourceKind::WorkingTree {
                        &kept.dirty.files
                    } else {
                        &kept.base.files
                    };
                    let added = appended(before.as_deref()?, source.files.as_deref()?)?;
                    Some(ReviewDiffPreviewSource {
                        files: Some(added),
                        ..source.clone()
                    })
                })
                .collect();
            if let Some(delta) = delta {
                let additions = delta
                    .iter()
                    .any(|source| source.files.as_ref().is_some_and(|f| !f.is_empty()));
                return Ok(ReviewDiffPreviewResult {
                    completion_mode: Some(if additions {
                        CompletionMode::AppendFiles
                    } else {
                        CompletionMode::Unchanged
                    }),
                    ..empty(if additions { delta } else { Vec::new() })
                });
            }
        }

        Ok(ReviewDiffPreviewResult {
            incomplete: tracked_only.then_some(true),
            completion_token,
            ..empty(sources)
        })
    }

    async fn review_commit_source(
        &self,
        comparison: &Comparison<'_>,
        sha: &str,
        patches_deferred: bool,
    ) -> Result<ReviewDiffPreviewSource> {
        let cwd = comparison.cwd;
        let commit = self.review_commit(cwd, sha).await?;
        let subject = self.review_commit_subject(cwd, &commit.sha).await?;
        let args = |then: &[&'static str]| {
            let mut args = DIFF_ARGS.to_vec();
            args.push("--ignore-submodules=none");
            if comparison.ignore_whitespace {
                args.push("--ignore-all-space");
            }
            args.extend_from_slice(then);
            args
        };
        let stats = async |context: &mut Fingerprints| {
            let mut stat = args(&["--raw", "--no-abbrev", "--numstat", "-z"]);
            stat.extend([commit.parent.as_str(), commit.sha.as_str()]);
            let exec = Exec::new(
                "GitVcsDriver.getReviewDiffPreview.commitStat",
                cwd,
                comparison.with_paths(stat),
            )
            .max_output(METADATA_MAX_OUTPUT_BYTES);
            let ran = self.run_git(exec).await?;
            let parsed = parse_numstat_records(&ran.stdout);
            let env = Env::new();
            let sides = Sides {
                compares_worktree: false,
                probe_eol: false,
                env: &env,
            };
            self.attach_fingerprints(context, &parsed, stat_files(&parsed), sides)
                .await
        };
        let mut context = comparison.fingerprints.lock().await;
        let (mut files, shown) = stats(&mut context).await?;
        let (diff, truncated) = if patches_deferred {
            (String::new(), false)
        } else {
            let mut patch = args(comparison.patch_args);
            patch.extend([commit.parent.as_str(), commit.sha.as_str()]);
            let exec = Exec::new(
                "GitVcsDriver.getReviewDiffPreview.commitPatch",
                cwd,
                comparison.with_paths(patch),
            )
            .max_output(comparison.patch_limit)
            .cut();
            let ran = self.run_git(exec).await?;
            (
                collapse_binary_format_patches(&ran.stdout),
                ran.stdout_truncated,
            )
        };
        // Attributes and config can still change what git diffs between two
        // fixed commits.
        if comparison.single_file && files.iter().any(|file| file.fingerprint.is_some()) {
            context.forget();
            let (after, _) = stats(&mut context).await?;
            files = self
                .confirm_fingerprints(cwd, files, &shown, &diff, &Env::new(), &after)
                .await?;
        }
        let short: String = commit.sha.chars().take(7).collect();
        Ok(ReviewDiffPreviewSource {
            id: source_id(&commit.sha)?,
            kind: ReviewDiffPreviewSourceKind::Commit,
            title: source_id(&format!("Commit {short}"))?,
            commit_subject: TrimmedNonEmptyString::new(talia_prims::js::trim(&subject)).ok(),
            base_ref: ref_name(&commit.parent),
            head_ref: ref_name(&commit.sha),
            merge_base: None,
            diff_hash: source_id(&diff_hash(&diff, &files))?,
            diff,
            truncated,
            patches_deferred: patches_deferred.then_some(true),
            files: Some(files),
        })
    }
}
