//! `getReviewDiffFileContents`: both sides of one file, so the panel can show
//! the lines a hunk leaves out.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::GitRefName;
use talia_contracts_rpc::{
    ReviewDiffChangeType, ReviewDiffFileContentsInput, ReviewDiffFileContentsResult,
    ReviewDiffPreviewSourceKind,
};

use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path};
use crate::error::{Error, GitCommandError, Result};
use crate::git_text;

use super::FILE_MAX_OUTPUT_BYTES;

#[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
static IDENT_KEYWORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$Id:[^$\n]*\$").unwrap());

fn file_error(input: &ReviewDiffFileContentsInput, detail: impl Into<String>) -> Error {
    Error::from(GitCommandError::new(
        "GitVcsDriver.getReviewDiffFileContents",
        "git",
        Path::new(input.cwd.as_str()),
        detail,
    ))
}

/// A failure while the work tree file was read, by the step that failed.
fn stage_error(
    input: &ReviewDiffFileContentsInput,
    stage: &'static str,
    detail: String,
    cause: Option<io::Error>,
) -> Error {
    let operation = match stage {
        "path.resolve" => "GitVcsDriver.getReviewDiffFileContents.workingTree.path.resolve",
        "fs.realPath" => "GitVcsDriver.getReviewDiffFileContents.workingTree.fs.realPath",
        "fs.stat" => "GitVcsDriver.getReviewDiffFileContents.workingTree.fs.stat",
        _ => "GitVcsDriver.getReviewDiffFileContents.workingTree.fs.readFile",
    };
    Error::from(GitCommandError {
        cause: cause.map(|cause| Box::new(("PlatformError", cause.to_string()))),
        ..GitCommandError::new(operation, stage, Path::new(input.cwd.as_str()), detail)
    })
}

impl GitDriver {
    async fn file_at_revision(
        &self,
        input: &ReviewDiffFileContentsInput,
        revision: &str,
        path: &str,
    ) -> Result<String> {
        let spec = format!("{revision}:{path}");
        let exec = Exec::new(
            "GitVcsDriver.getReviewDiffFileContents.revision",
            Path::new(input.cwd.as_str()),
            ["show", "--end-of-options", &spec],
        )
        .max_output(FILE_MAX_OUTPUT_BYTES);
        let contents = self.stdout(exec).await?;
        if contents.contains('\0') {
            return Err(file_error(
                input,
                format!("Cannot expand binary file '{path}'."),
            ));
        }
        Ok(contents)
    }

    /// Undoes `ident` expansion, which the diff's side of the file never has.
    async fn without_ident(&self, root: &Path, path: &str, contents: String) -> Result<String> {
        if !contents.contains("$Id:") {
            return Ok(contents);
        }
        let collapsed = IDENT_KEYWORD.replace_all(&contents, "$$Id$$");
        if collapsed == contents {
            return Ok(contents);
        }
        let collapsed = collapsed.into_owned();
        let exec = Exec::new(
            "GitVcsDriver.getReviewDiffFileContents.workingTree.ident",
            root,
            ["check-attr", "-z", "ident", "filter", "--", path],
        );
        let attributes = self.stdout(exec).await?;
        let fields: Vec<&str> = attributes.split('\0').collect();
        if fields.get(2) != Some(&"set") || fields.get(5) != Some(&"unspecified") {
            return Ok(contents);
        }
        // `filter=unspecified` reads like no filter.
        let exec = Exec::new(
            "GitVcsDriver.getReviewDiffFileContents.workingTree.filters",
            root,
            [
                "config",
                "--name-only",
                "--get-regexp",
                r"^filter\.unspecified\.",
            ],
        )
        .allow_failure();
        let filters = self.run_git(exec).await?;
        if filters.exit_code != 1 || !filters.stdout.is_empty() {
            return Ok(contents);
        }
        // Keywords that do not overlap, so `ident` runs once on the real file.
        let flag = format!("--path={path}");
        let hash = async |operation, probe: &'static [u8]| {
            let args = ["hash-object", "--stdin", &flag];
            self.stdout(Exec::new(operation, root, args).stdin(probe))
                .await
        };
        let (canonical, plain) = tokio::try_join!(
            hash(
                "GitVcsDriver.getReviewDiffFileContents.workingTree.canonicalHash",
                b"$Id: probe $",
            ),
            hash(
                "GitVcsDriver.getReviewDiffFileContents.workingTree.collapsedHash",
                b"$Id$",
            ),
        )?;
        Ok(if canonical == plain {
            collapsed
        } else {
            contents
        })
    }

    async fn work_tree_file(
        &self,
        input: &ReviewDiffFileContentsInput,
        root: &Path,
        is_internal: &(dyn Fn(&Path) -> bool + Send + Sync),
    ) -> Result<String> {
        let path = input.new_path.as_str();
        let outside = || format!("Diff file '{path}' resolves outside the review workspace.");
        let requested = resolve_path(root, path);
        if !requested.starts_with(root) {
            return Err(stage_error(input, "path.resolve", outside(), None));
        }
        let unresolved = |cause| {
            stage_error(
                input,
                "fs.realPath",
                format!("Could not resolve diff file '{path}'."),
                Some(cause),
            )
        };
        let real_root: PathBuf = tokio::fs::canonicalize(root).await.map_err(unresolved)?;
        let target = tokio::fs::canonicalize(&requested)
            .await
            .map_err(unresolved)?;
        if !target.starts_with(&real_root) {
            return Err(stage_error(input, "fs.realPath", outside(), None));
        }
        if is_internal(&target) {
            return Err(stage_error(
                input,
                "fs.realPath",
                format!("Diff file '{path}' is not available."),
                None,
            ));
        }
        let meta = tokio::fs::metadata(&target).await.map_err(|cause| {
            stage_error(
                input,
                "fs.stat",
                format!("Could not inspect diff file '{path}'."),
                Some(cause),
            )
        })?;
        if !meta.is_file() {
            let detail = format!("Diff path '{path}' is not a file.");
            return Err(stage_error(input, "fs.stat", detail, None));
        }
        if meta.len() > FILE_MAX_OUTPUT_BYTES as u64 {
            let detail = format!("Diff file '{path}' exceeds the 1 MB expansion limit.");
            return Err(stage_error(input, "fs.stat", detail, None));
        }
        let bytes = tokio::fs::read(&target).await.map_err(|cause| {
            stage_error(
                input,
                "fs.readFile",
                format!("Could not read diff file '{path}'."),
                Some(cause),
            )
        })?;
        if bytes.contains(&0) {
            let detail = format!("Cannot expand binary file '{path}'.");
            return Err(stage_error(input, "fs.readFile", detail, None));
        }
        let contents = git_text::decode(&bytes, false);
        self.without_ident(root, path, contents).await
    }

    /// `is_internal` keeps the server's own files from being read.
    pub async fn review_diff_file_contents(
        &self,
        input: &ReviewDiffFileContentsInput,
        is_internal: &(dyn Fn(&Path) -> bool + Send + Sync),
    ) -> Result<ReviewDiffFileContentsResult> {
        let cwd = Path::new(input.cwd.as_str());
        let exec = Exec::new(
            "GitVcsDriver.getReviewDiffFileContents.repositoryRoot",
            cwd,
            ["rev-parse", "--show-toplevel"],
        );
        let shown = self.stdout(exec).await?;
        let root = PathBuf::from(shown.strip_suffix('\n').unwrap_or(&shown));
        if root.as_os_str().is_empty() {
            return Err(file_error(
                input,
                "Could not resolve the Git repository root.",
            ));
        }
        let added = input.change_type == ReviewDiffChangeType::New;
        let deleted = input.change_type == ReviewDiffChangeType::Deleted;
        let base_ref = input.base_ref.as_ref().map(GitRefName::as_str);
        let old = async |revision: &str| {
            if added {
                return Ok(String::new());
            }
            self.file_at_revision(input, revision, &input.old_path)
                .await
        };

        if input.source_kind == ReviewDiffPreviewSourceKind::Commit {
            let Some(head) = &input.head_ref else {
                return Err(file_error(input, "Selected commit is no longer available."));
            };
            let commit = self.review_commit(cwd, head.as_str()).await?;
            if base_ref != Some(commit.parent.as_str()) {
                return Err(file_error(
                    input,
                    "Selected commit changed. Refresh the comparison.",
                ));
            }
            let new = async {
                if deleted {
                    return Ok(String::new());
                }
                self.file_at_revision(input, &commit.sha, &input.new_path)
                    .await
            };
            let (old, new) = tokio::join!(old(&commit.parent), new);
            return Ok(ReviewDiffFileContentsResult {
                old_contents: old?,
                new_contents: new?,
            });
        }

        let revision = if input.source_kind == ReviewDiffPreviewSourceKind::WorkingTree {
            base_ref.unwrap_or("HEAD").to_owned()
        } else {
            self.review_merge_base(cwd, None, base_ref)
                .await?
                .merge_base
        };
        let new = async {
            if deleted {
                return Ok(String::new());
            }
            self.work_tree_file(input, &root, is_internal).await
        };
        // When both fail, upstream reports the file system's answer, which
        // comes before git has started.
        let (old, new) = tokio::join!(old(&revision), new);
        let new_contents = new?;
        Ok(ReviewDiffFileContentsResult {
            old_contents: old?,
            new_contents,
        })
    }
}
