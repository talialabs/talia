//! What a commit would hold, staged in an index and an object folder of our own
//! so that asking leaves nothing behind (`prepareCommitContext`).

use std::ffi::OsString;
use std::path::Path;

use crate::core::Exec;
use crate::diffs::collapse_binary_format_patches;
use crate::driver::{GitDriver, resolve_path, strip_newline};
use crate::error::{GitCommandError, Result};
use crate::process::Env;
use crate::review::copy_index;
use crate::text::ascii_trim;

use super::refusal;
use super::stage::{COMMIT_DIFF, PRIVATE_INDEX};

const OPERATION: &str = "GitVcsDriver.prepareCommitContext";
const PATCH_MAX_OUTPUT_BYTES: usize = 49_000;
const METADATA_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// What a commit message is written from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitContext {
    pub staged_summary: String,
    pub staged_patch: String,
}

fn files_failed(cwd: &Path, error: &std::io::Error) -> GitCommandError {
    GitCommandError {
        cause: Some(Box::new(("PlatformError", error.to_string()))),
        ..refusal(
            OPERATION,
            "git",
            cwd,
            "Failed to prepare the temporary commit index.",
        )
    }
}

/// An entry of the list of object folders, quoted as git quotes one that needs
/// it, so that a path holding the separator stays one entry.
pub(crate) fn quoted(entry: &str) -> String {
    if entry.starts_with('"') {
        return entry.to_owned();
    }
    let escaped = entry.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

impl GitDriver {
    /// `None` when there is nothing to commit. With `files` only those count;
    /// without `include_patch` the patch is left empty.
    pub async fn prepare_commit_context(
        &self,
        cwd: &Path,
        files: Option<&[String]>,
        include_patch: bool,
    ) -> Result<Option<CommitContext>> {
        let failed = |error: std::io::Error| files_failed(cwd, &error);
        let paths = self
            .git_paths(
                "GitVcsDriver.prepareCommitContext.gitPaths",
                cwd,
                &["index", "objects"],
            )
            .await?;
        let physical = tokio::fs::canonicalize(cwd).await.map_err(failed)?;
        let index = resolve_path(&physical, paths.first().map_or("", String::as_str));
        let objects = resolve_path(&physical, paths.get(1).map_or("", String::as_str));
        let folder = self
            .scratch_in(&self.temp_folder(), "commit-index")
            .map_err(failed)?;
        let counted = Exec::new(
            "GitVcsDriver.prepareCommitContext.alternates",
            cwd,
            ["count-objects", "-v"],
        );
        let counted = self.stdout(counted).await?;
        let own_objects = folder.path().join("objects");
        tokio::fs::create_dir(&own_objects).await.map_err(failed)?;
        let repository_objects = objects.to_string_lossy();
        let alternates: Vec<String> = std::iter::once(repository_objects.as_ref())
            .chain(
                counted
                    .split('\n')
                    .filter_map(|line| line.strip_prefix("alternate: ")),
            )
            .map(quoted)
            .collect();
        let own_index = folder.path().join("index");
        let env = Env::from([
            ("GIT_INDEX_FILE".into(), own_index.clone().into_os_string()),
            ("GIT_OBJECT_DIRECTORY".into(), own_objects.into_os_string()),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
                OsString::from(alternates.join(":")),
            ),
        ]);
        if tokio::fs::try_exists(&index).await.map_err(failed)? {
            copy_index(&index, &own_index).map_err(failed)?;
            let args = [&PRIVATE_INDEX[..], &["update-index", "--no-split-index"]].concat();
            let exec = Exec::new(
                "GitVcsDriver.prepareCommitContext.expandSplitIndex",
                cwd,
                args,
            );
            self.run_git(exec.env(&env)).await?;
        } else {
            let args = [&PRIVATE_INDEX[..], &["read-tree", "--empty"]].concat();
            let exec = Exec::new("GitVcsDriver.prepareCommitContext.emptyIndex", cwd, args);
            self.run_git(exec.env(&env)).await?;
        }
        self.stage_changes(cwd, files, Some(&env)).await?;

        let diff = |args: &[&'static str]| [&COMMIT_DIFF[..], &["--cached"], args].concat();
        let exec = Exec::new(
            "GitVcsDriver.prepareCommitContext.stagedSummary",
            cwd,
            diff(&["--name-status"]),
        )
        .env(&env)
        .max_output(METADATA_MAX_OUTPUT_BYTES);
        let staged_summary = talia_prims::js::trim(&self.stdout(exec).await?).to_owned();
        if staged_summary.is_empty() {
            const MERGE_HEAD: &str = "GitVcsDriver.prepareCommitContext.mergeHead";
            let merging = self.is_merging(cwd, &physical, MERGE_HEAD).await?;
            if !merging.map_err(failed)? {
                return Ok(None);
            }
        }
        if !include_patch {
            return Ok(Some(CommitContext {
                staged_summary,
                staged_patch: String::new(),
            }));
        }
        let exec = Exec::new(
            "GitVcsDriver.prepareCommitContext.stagedPatch",
            cwd,
            diff(&["--no-color", "--patch", "--minimal"]),
        )
        .env(&env)
        .max_output(PATCH_MAX_OUTPUT_BYTES)
        .truncate();
        let patch = self.stdout(exec).await?;
        Ok(Some(CommitContext {
            staged_summary,
            staged_patch: collapse_binary_format_patches(&patch),
        }))
    }

    /// Like `git commit`, a merge resolved to `HEAD`'s tree is still a commit.
    /// The inner error is that of looking for the file.
    pub(super) async fn is_merging(
        &self,
        cwd: &Path,
        physical: &Path,
        operation: &'static str,
    ) -> Result<std::io::Result<bool>> {
        let exec = Exec::new(operation, cwd, ["rev-parse", "--git-path", "MERGE_HEAD"]);
        let listed = self.stdout(exec).await?;
        let file = resolve_path(physical, ascii_trim(strip_newline(&listed)));
        Ok(tokio::fs::try_exists(file).await)
    }
}
