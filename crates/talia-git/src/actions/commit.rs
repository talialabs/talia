//! The commit of the panel (`commit`).

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::core::Exec;
use crate::driver::{GitDriver, split_nul, strip_newline};
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;
use crate::text::ascii_trim;

use super::refusal;
use super::stage::{COMMIT_DIFF, Selection};
use super::watch::ProgressSink;

const OPERATION: &str = "GitVcsDriver.commit";
const SYNC: &str = "GitVcsDriver.commit.syncSelectedIndex";
const METADATA_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// The line git reports a commit with, the object id in full.
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
    Regex::new(r"(?m)^\[[^\r\n]*? ([0-9a-f]{40}(?:[0-9a-f]{24})?)\](?: |$)").unwrap()
});

/// What to stage before committing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stage<'a> {
    /// Only these, repository-relative; all of the work tree without any.
    pub files: Option<&'a [String]>,
    /// Nothing has shown yet that there is anything to commit.
    pub unverified: bool,
}

#[derive(Default)]
pub struct CommitOptions<'a> {
    /// Refuse when another branch is checked out.
    pub expected_branch: Option<&'a str>,
    /// Absent: what is staged is committed.
    pub stage: Option<Stage<'a>>,
    pub timeout: Option<Duration>,
    /// Hears git's output and the hooks as they run.
    pub progress: Option<ProgressSink<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Committed {
    pub commit_sha: String,
    /// The commit is there, but the index could not be brought in line.
    pub index_sync_failed: bool,
}

/// The message body without blank lines around it.
fn trimmed_body(body: &str) -> &str {
    let mut rest = body;
    while let Some((line, after)) = rest.split_once('\n') {
        if !line.bytes().all(|b| matches!(b, b' ' | b'\t')) {
            break;
        }
        rest = after;
    }
    talia_prims::js::trim_end(rest)
}

/// `path` and every folder it is in.
fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .filter(|(at, _)| *at > 0)
        .map(|(at, _)| &path[..at])
}

impl GitDriver {
    async fn require_branch(&self, cwd: &Path, expected: Option<&str>) -> Result<()> {
        let Some(expected) = expected else {
            return Ok(());
        };
        let exec = Exec::new(
            "GitVcsDriver.commit.branch",
            cwd,
            ["symbolic-ref", "--quiet", "HEAD"],
        )
        .timeout(Duration::from_secs(5))
        .allow_failure();
        let ran = self.run_git(exec).await?;
        let branch = (ran.exit_code == 0)
            .then(|| ascii_trim(&ran.stdout).strip_prefix("refs/heads/"))
            .flatten();
        if branch == Some(expected) {
            return Ok(());
        }
        let detail = format!(
            "{expected} is no longer checked out at {}. Nothing was committed.",
            cwd.display()
        );
        Err(GitCommandError {
            argument_count: Some(1),
            ..refusal(OPERATION, "git", cwd, detail)
        }
        .into())
    }

    /// Stages and commits. `None` when staging found no changes. A commit that
    /// fails leaves the index as it was.
    pub async fn commit(
        &self,
        cwd: &Path,
        subject: &str,
        body: &str,
        options: CommitOptions<'_>,
    ) -> Result<Option<Committed>> {
        self.require_branch(cwd, options.expected_branch).await?;
        if let Some(stage) = options.stage
            && stage.unverified
        {
            let args = [&COMMIT_DIFF[..], &["--cached", "--quiet"]].concat();
            let exec = Exec::new("GitVcsDriver.commit.indexChanges", cwd, args).allow_failure();
            // Staging an empty result would overwrite what is already staged,
            // so a scratch index is asked first.
            if self.run_git(exec).await?.exit_code != 0
                && self
                    .prepare_commit_context(cwd, stage.files, false)
                    .await?
                    .is_none()
            {
                return Ok(None);
            }
        }
        let expected_branch = options.expected_branch;
        let stage = options.stage;
        let mut snapshot = match stage {
            Some(_) => Some(self.snapshot_index(cwd).await?),
            None => None,
        };
        let made = async {
            let selection = match stage {
                Some(stage) => self.stage_changes(cwd, stage.files, None).await?,
                None => None,
            };
            if let Some(snapshot) = &mut snapshot {
                self.record_staged(snapshot).await?;
            }
            if !self.has_staged_changes(cwd, selection.as_ref()).await?
                && !self.merging(cwd).await?
            {
                return Ok(None);
            }
            // Staging can take a while, and another client may switch meanwhile.
            self.require_branch(cwd, expected_branch).await?;
            let mut args: Vec<OsString> = Vec::new();
            if selection.is_some() {
                args.extend(["-c".into(), "core.abbrev=no".into()]);
            }
            // Git labels the bytes of `-m` with `i18n.commitEncoding` without
            // converting them.
            let commit = ["-c", "i18n.commitEncoding=UTF-8", "commit", "-m", subject];
            args.extend(commit.map(OsString::from));
            let body = trimmed_body(body);
            if !body.is_empty() {
                args.extend(["-m".into(), body.into()]);
            }
            if let Some(selection) = &selection {
                args.push("--only".into());
                args.extend(selection.args.iter().cloned());
            }
            let mut exec = Exec::new("GitVcsDriver.commit.commit", cwd, args)
                .max_output(METADATA_MAX_OUTPUT_BYTES);
            if let Some(selection) = &selection {
                exec = selection.with_stdin(exec);
            }
            if let Some(timeout) = options.timeout {
                exec = exec.timeout(timeout);
            }
            let ran = match options.progress {
                Some(progress) => self.run_watched(exec, progress).await?,
                None => self.run_git(exec).await?,
            };
            Ok::<_, Error>(Some((selection, ran.stdout)))
        }
        .await;
        let (selection, printed) = match made {
            Ok(Some(made)) => made,
            failed => {
                if let Some(snapshot) = snapshot {
                    self.restore_index(snapshot).await;
                }
                return failed.map(|_| None);
            }
        };

        // Git prints the commit it made even when a `post-commit` hook has
        // moved `HEAD` since.
        let mut summaries = SUMMARY.captures_iter(&printed);
        let summary = summaries.next();
        let created = summary
            .filter(|_| selection.is_some() && summaries.next().is_none())
            .and_then(|found| found.get(1).map(|sha| sha.as_str().to_owned()));
        let args: Vec<&str> = match &created {
            Some(sha) => vec!["rev-list", "--parents", "-1", sha, "--"],
            None => vec!["rev-parse", "--verify", "HEAD"],
        };
        let exec = Exec::new("GitVcsDriver.commit.revParseHead", cwd, args);
        let head = self.stdout(exec).await?;
        let mut head = talia_prims::js::trim(&head).split(' ');
        let commit_sha = head.next().unwrap_or_default().to_owned();
        let parent = head.next();
        let index_sync_failed = match &selection {
            None => false,
            Some(selection) => self
                .sync_selected_index(cwd, selection, &commit_sha, parent, created.is_some())
                .await
                .unwrap_or_else(|error| {
                    // The commit is recorded, so this is reported, not raised.
                    tracing::warn!(%error, "committed, but could not sync the index");
                    true
                }),
        };
        Ok(Some(Committed {
            commit_sha,
            index_sync_failed,
        }))
    }

    async fn has_staged_changes(&self, cwd: &Path, selection: Option<&Selection>) -> Result<bool> {
        const CHANGES: &str = "GitVcsDriver.commit.stagedChanges";
        let Some(selection) = selection else {
            let args = [&COMMIT_DIFF[..], &["--cached", "--quiet"]].concat();
            let exec = Exec::new(CHANGES, cwd, args).allow_failure();
            return Ok(self.run_git(exec).await?.exit_code != 0);
        };
        let dry = [
            "commit",
            "--dry-run",
            "--short",
            "--untracked-files=no",
            "--only",
        ];
        let mut args: Vec<OsString> = dry.map(Into::into).to_vec();
        args.extend(selection.args.iter().cloned());
        let exec = Exec::new(CHANGES, cwd, args).truncate();
        match self.run_git(selection.with_stdin(exec)).await {
            Ok(_) => Ok(true),
            Err(Error::Git(error)) if error.exit_code == Some(1) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn merging(&self, cwd: &Path) -> Result<bool> {
        const MERGE_HEAD: &str = "GitVcsDriver.commit.mergeHead";
        let physical = crate::driver::real_path(cwd).await;
        let merging = self.is_merging(cwd, &physical, MERGE_HEAD).await?;
        merging.map_err(|error| {
            GitCommandError {
                cause: Some(Box::new(("PlatformError", error.to_string()))),
                ..refusal(
                    MERGE_HEAD,
                    "git commit",
                    cwd,
                    "Could not check whether a merge is in progress.",
                )
            }
            .into()
        })
    }

    async fn reset_paths(&self, cwd: &Path, paths: &Selection, env: Option<&Env>) -> Result<()> {
        // The real index still needs its shared base until the copy is in place.
        let config: &[&str] = match env {
            Some(_) => &["-c", "splitIndex.sharedIndexExpire=never"],
            None => &[],
        };
        let mut args: Vec<OsString> = config.iter().map(Into::into).collect();
        args.extend(["reset", "--quiet", "HEAD"].map(OsString::from));
        args.extend(paths.args.iter().cloned());
        let mut exec = Exec::new(SYNC, cwd, args);
        if let Some(env) = env {
            exec = exec.env(env);
        }
        self.run_git(paths.with_stdin(exec)).await.map(|_| ())
    }

    /// The paths that differ between what `args` name, and whether the list was
    /// cut off.
    async fn differing(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[&str],
        env: Option<&Env>,
    ) -> Result<(Vec<String>, bool)> {
        let names = ["--name-only", "--no-renames", "-z"];
        let args = [&COMMIT_DIFF[..], &names, args, &["--"]].concat();
        let mut exec = Exec::new(operation, cwd, args)
            .max_output(METADATA_MAX_OUTPUT_BYTES)
            .truncate();
        if let Some(env) = env {
            exec = exec.env(env);
        }
        let ran = self.run_git(exec).await?;
        let mut paths = split_nul(&ran.stdout, ran.stdout_truncated);
        paths.retain(|path| !path.is_empty());
        Ok((paths, ran.stdout_truncated))
    }

    /// After a commit of some files, brings their index entries to the commit,
    /// with whatever a hook added to it. Returns whether something was left.
    async fn sync_selected_index(
        &self,
        cwd: &Path,
        selection: &Selection,
        commit: &str,
        parent: Option<&str>,
        known: bool,
    ) -> Result<bool> {
        if !known {
            self.reset_paths(cwd, selection, None).await?;
            return Ok(false);
        }
        // `--only` commits from a temporary index. Entries left out that already
        // differed from the parent stay, even if a hook committed another
        // version.
        let base = match parent {
            Some(parent) => parent.to_owned(),
            None => strip_newline(&self.review_empty_tree(cwd).await?).to_owned(),
        };
        let (committed, cut) = self
            .differing(
                "GitVcsDriver.commit.committedPaths",
                cwd,
                &[&base, commit],
                None,
            )
            .await?;
        let selected: HashSet<&str> = selection.files.iter().map(String::as_str).collect();
        let is_selected = |path: &str| {
            selected.contains(path) || parents(path).any(|parent| selected.contains(parent))
        };
        let extra: Vec<String> = committed
            .into_iter()
            .filter(|path| !is_selected(path))
            .collect();
        if extra.is_empty() {
            self.reset_paths(cwd, selection, None).await?;
            return Ok(cut);
        }
        let incomplete = self
            .with_locked_index(cwd, async |env| {
                let exec = Exec::new(
                    "GitVcsDriver.commit.checkHead",
                    cwd,
                    ["rev-parse", "--verify", "HEAD"],
                );
                let now = ascii_trim(&self.stdout(exec).await?).to_owned();
                let mut advanced = Vec::new();
                if now != commit {
                    let exec = Exec::new(
                        "GitVcsDriver.commit.checkAncestry",
                        cwd,
                        ["merge-base", "--is-ancestor", commit, &now],
                    )
                    .allow_failure();
                    if self.run_git(exec).await?.exit_code != 0 {
                        self.reset_paths(cwd, selection, Some(&env)).await?;
                        return Ok(false);
                    }
                    let (paths, cut) = self
                        .differing(
                            "GitVcsDriver.commit.advancedPaths",
                            cwd,
                            &[commit, &now],
                            None,
                        )
                        .await?;
                    if cut {
                        self.reset_paths(cwd, selection, Some(&env)).await?;
                        return Ok(true);
                    }
                    advanced = paths;
                }
                let (staged, cut) = self
                    .differing(
                        "GitVcsDriver.commit.stagedPaths",
                        cwd,
                        &["--cached", &base],
                        Some(&env),
                    )
                    .await?;
                if cut {
                    self.reset_paths(cwd, selection, Some(&env)).await?;
                    return Ok(true);
                }
                let excluded: BTreeSet<&str> = staged
                    .iter()
                    .filter(|path| !is_selected(path))
                    .chain(&advanced)
                    .map(String::as_str)
                    .collect();
                let folders: HashSet<&str> =
                    excluded.iter().flat_map(|path| parents(path)).collect();
                // A hook can put a file where a folder was, or the reverse.
                let safe = extra.iter().filter(|path| {
                    !excluded.contains(path.as_str())
                        && !folders.contains(path.as_str())
                        && !parents(path).any(|parent| excluded.contains(parent))
                });
                let paths: Vec<String> = selection.files.iter().chain(safe).cloned().collect();
                let paths = Selection::new(&paths, selection.from_stdin);
                self.reset_paths(cwd, &paths, Some(&env)).await?;
                Ok(false)
            })
            .await?;
        Ok(cut || incomplete)
    }
}

#[cfg(test)]
mod tests {
    use super::{SUMMARY, parents, trimmed_body};

    #[test]
    fn bodies() {
        assert_eq!(trimmed_body("\n \t\n    code\ntext \n\n"), "    code\ntext");
        assert_eq!(trimmed_body("  \n"), "");
    }

    #[test]
    fn folders_of_a_path() {
        assert_eq!(parents("a/b/c").collect::<Vec<_>>(), ["a", "a/b"]);
    }

    #[test]
    fn finds_the_commit_git_reports() {
        let sha = "0123456789012345678901234567890123456789";
        let printed = format!("noise\n[detached HEAD {sha}] subject\n 1 file changed\n");
        assert_eq!(&SUMMARY.captures(&printed).expect("a commit")[1], sha);
    }
}
