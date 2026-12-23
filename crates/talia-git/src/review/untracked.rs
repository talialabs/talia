//! An index of our own that holds the untracked files as intended additions, so
//! `git diff` shows them (`prepareReviewIndex`). The user's index is copied,
//! never written.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path, split_nul};
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;

use super::METADATA_MAX_OUTPUT_BYTES;

const MAX_FILES: usize = 5_000;
/// `git diff` reads every untracked byte, so more stays out of the index.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// A folder that goes when the read is over.
#[derive(Debug)]
pub(crate) struct TempIndex {
    folder: PathBuf,
}

impl TempIndex {
    fn path(&self) -> PathBuf {
        self.folder.join("index")
    }

    pub fn env(&self) -> Env {
        Env::from([("GIT_INDEX_FILE".into(), self.path().into_os_string())])
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.folder) {
            tracing::debug!(%error, "could not remove a review index");
        }
    }
}

#[derive(Debug)]
pub(crate) enum Untracked {
    /// The untracked files cannot be counted, and why.
    Unavailable(String),
    /// `index` is `None` when there is nothing to add.
    Ready {
        index: Option<TempIndex>,
        omitted: bool,
    },
}

const NOTHING: Untracked = Untracked::Ready {
    index: None,
    omitted: false,
};

/// Keeps the time: a newer one can make git trust racily clean entries.
///
/// The bytes are read and written: `std::fs::copy` clones the file on a Mac,
/// which the system tells to whoever watches the index, so that a watched
/// checkout read its status again without end.
pub(crate) fn copy_index(from: &Path, to: &Path) -> io::Result<()> {
    let modified = std::fs::metadata(from)?.modified()?;
    let seconds = modified
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let time = UNIX_EPOCH + Duration::from_secs(seconds);
    let mut file = std::fs::File::create(to)?;
    std::io::copy(&mut std::fs::File::open(from)?, &mut file)?;
    file.set_times(
        std::fs::FileTimes::new()
            .set_accessed(time)
            .set_modified(time),
    )
}

impl GitDriver {
    fn scratch_folder(&self) -> io::Result<TempIndex> {
        let base = self.vcs.settings.env.get(std::ffi::OsStr::new("TMPDIR"));
        let base = base.map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
        let name = format!(
            "talia-review-index-{}-{}",
            std::process::id(),
            self.ids.v4()
        );
        let folder = base.join(name);
        std::fs::DirBuilder::new().create(&folder)?;
        Ok(TempIndex { folder })
    }

    /// `only` is the one path a file read asks about, and `config` is what git
    /// is told for the reads of the work tree.
    pub(crate) async fn untracked_review_index(
        &self,
        cwd: &Path,
        path_args: &[String],
        only: Option<&str>,
        config: &[&str],
    ) -> Result<Untracked> {
        // Only the untracked path itself in the pathspec: a rename's tracked
        // previous path needs its real index entry.
        let isolated = only.is_some() && path_args.len() == 1;
        let list = async |with_tree: bool| {
            let mut args = config.to_vec();
            args.extend(["ls-files", "--others", "--exclude-standard"]);
            if with_tree {
                args.push("--with-tree=HEAD");
            }
            args.extend(["-z", "--"]);
            args.extend(path_args.iter().map(String::as_str));
            let mut exec = Exec::new("GitVcsDriver.review.listUntracked", cwd, args)
                .max_output(METADATA_MAX_OUTPUT_BYTES);
            if with_tree {
                exec = exec.allow_failure();
            }
            self.run_git(exec).await
        };
        // An index of one file skips the read of staged deletions, so
        // `--with-tree` drops them here. It fails only without a `HEAD`.
        let listed = match list(isolated).await {
            Ok(ran) if isolated && ran.exit_code != 0 => list(false).await,
            listed => listed,
        };
        let listed = match listed {
            Ok(ran) => ran,
            Err(Error::Git(error)) => {
                return Ok(Untracked::Unavailable(format!(
                    "Could not list untracked files: {}",
                    error.detail
                )));
            }
            Err(error) => return Err(error),
        };
        // A nested repository is listed with a slash its diff path lacks.
        let paths: Vec<String> = split_nul(&listed.stdout, listed.stdout_truncated)
            .into_iter()
            .filter(|path| {
                only.is_none_or(|only| path == only || path.strip_suffix('/') == Some(only))
            })
            .collect();
        if paths.is_empty() {
            return Ok(NOTHING);
        }
        if paths.len() > MAX_FILES {
            return Ok(Untracked::Unavailable(
                "Too many untracked files to count.".to_owned(),
            ));
        }
        self.review_index(cwd, paths, isolated, config).await
    }

    /// Without the paths that are staged as deleted: they never enter the
    /// index, so their copies must not spend the budget.
    async fn without_staged_deletions(
        &self,
        cwd: &Path,
        paths: Vec<String>,
    ) -> Result<Vec<String>> {
        let exec = Exec::new(
            "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.stagedDeletions",
            cwd,
            [
                "diff",
                "--cached",
                "--no-renames",
                "--name-only",
                "--diff-filter=D",
                "-z",
                "HEAD",
                "--",
            ],
        )
        .allow_failure()
        .max_output(METADATA_MAX_OUTPUT_BYTES);
        let staged = self.run_git(exec).await?;
        let deleted: HashSet<&str> = staged
            .stdout
            .split('\0')
            .filter(|p| !p.is_empty())
            .collect();
        Ok(paths
            .into_iter()
            .filter(|path| !deleted.contains(path.as_str()))
            .collect())
    }

    /// A nested repository without commits cannot be indexed.
    async fn is_indexable(&self, cwd: &Path, path: &str) -> Result<bool> {
        if !path.ends_with('/') {
            return Ok(true);
        }
        let folder = resolve_path(cwd, path);
        let exec = Exec::new(
            "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.nestedRepositoryHead",
            &folder,
            ["rev-parse", "--verify", "--quiet", "HEAD"],
        )
        .allow_failure();
        Ok(self.run_git(exec).await?.exit_code != 1)
    }

    async fn review_index(
        &self,
        cwd: &Path,
        paths: Vec<String>,
        isolated: bool,
        config: &[&str],
    ) -> Result<Untracked> {
        let paths = if isolated {
            paths
        } else {
            self.without_staged_deletions(cwd, paths).await?
        };
        let mut sizes = Vec::new();
        for path in paths {
            if !self.is_indexable(cwd, &path).await? {
                continue;
            }
            match tokio::fs::symlink_metadata(resolve_path(cwd, &path)).await {
                Ok(meta) => {
                    let size = if meta.is_file() { meta.len() } else { 0 };
                    sizes.push((path, size));
                }
                // Gone since it was listed: adding it would fail all of them.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => sizes.push((path, 0)),
            }
        }
        // Smallest first, so which fit does not depend on how their names sort.
        sizes.sort_by_key(|(_, size)| *size);
        let total = sizes.len();
        let mut bytes = 0;
        let adding: Vec<String> = sizes
            .into_iter()
            .take_while(|(_, size)| {
                bytes += size;
                bytes <= MAX_BYTES
            })
            .map(|(path, _)| path)
            .collect();
        let omitted = adding.len() < total;
        if adding.is_empty() {
            return Ok(Untracked::Ready {
                index: None,
                omitted,
            });
        }
        let prepared = |detail: io::Error| {
            Error::from(GitCommandError {
                cause: Some(Box::new(("PlatformError", detail.to_string()))),
                ..GitCommandError::new(
                    "GitVcsDriver.prepareReviewIndex",
                    "git diff",
                    cwd,
                    "Could not prepare the review index.",
                )
            })
        };
        let scratch = self.scratch_folder().map_err(prepared)?;
        let env = scratch.env();
        const TEMP_INDEX_CONFIG: [&str; 4] = [
            "-c",
            "core.splitIndex=false",
            "-c",
            "splitIndex.sharedIndexExpire=never",
        ];
        if !isolated {
            let exec = Exec::new(
                "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.indexPath",
                cwd,
                ["rev-parse", "--git-path", "index"],
            );
            let value = self.stdout(exec).await?;
            let index = resolve_path(cwd, value.strip_suffix('\n').unwrap_or(&value));
            if tokio::fs::try_exists(&index).await.map_err(prepared)? {
                copy_index(&index, &scratch.path()).map_err(prepared)?;
            } else {
                let exec = Exec::new(
                    "GitVcsDriver.review.emptyIndex",
                    cwd,
                    ["read-tree", "--empty"],
                )
                .env(&env);
                self.run_git(exec).await?;
            }
            let mut args = TEMP_INDEX_CONFIG.to_vec();
            args.extend(["update-index", "--no-split-index"]);
            let exec = Exec::new(
                "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.expandSplitIndex",
                cwd,
                args,
            )
            .env(&env);
            self.run_git(exec).await?;
        }
        // A sparse checkout refuses to add files outside its cone.
        let sparse = self.git_at_least(cwd, 34).await?;
        let mut args: Vec<OsString> = TEMP_INDEX_CONFIG.map(OsString::from).to_vec();
        args.extend(["-c", "core.preloadIndex=false"].map(OsString::from));
        args.extend(config.iter().map(OsString::from));
        if !sparse {
            args.extend(["-c", "core.sparseCheckout=false"].map(OsString::from));
        }
        args.extend(["--literal-pathspecs", "add"].map(OsString::from));
        if sparse {
            args.push("--sparse".into());
        }
        args.extend(
            [
                "--intent-to-add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ]
            .map(OsString::from),
        );
        let input = format!("{}\0", adding.join("\0"));
        let exec = Exec::new(
            "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.addUntracked",
            cwd,
            args,
        )
        .env(&env)
        .stdin(input.as_bytes())
        .allow_failure();
        if self.run_git(exec).await?.exit_code != 0 {
            return Ok(Untracked::Unavailable(
                "Untracked files changed while they were being counted.".to_owned(),
            ));
        }
        Ok(Untracked::Ready {
            index: Some(scratch),
            omitted,
        })
    }
}
